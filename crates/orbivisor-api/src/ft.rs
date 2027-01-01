//! 무중단 이중화(FT, 계획 177)의 판정. 두 노드의 관리자가 심장 박동을 주고받고, 상대를 잃으면 혼자 이어 가겠다는 기록을 Raft에 쓴다. 기록은
//! 리비전 확인이라 한쪽만 이긴다. 쓰지 못한 쪽은 이어 가지 않는다.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::ft_gate::{ALIVE, Gate};
use orbivisor_driver::migration::MirrorOptions;
use orbivisor_driver::qemu::ft::{FtLinks, FtProgress, FtSeat, NO_ROOM};
use orbivisor_driver::{DriverError, Hypervisor, QemuHypervisor, StopMode};
use orbivisor_peer::{FtBeat, FtPrepared, FtProgressReply, FtRound, FtSource};
use orbivisor_reconciler::FtGuard;
use orbivisor_types::ft::{FtEvent, FtFailover, FtReason, FtRefusal, FtState, FtStatus, step};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::runtime::{NicBackend, VmRuntimeSpec};
use orbivisor_types::storage::{StoragePoolSpec, VolumeSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use tokio::sync::watch;
use tokio::time::Instant;
use uuid::Uuid;

mod keep;

pub use crate::ft_secondary::FtRoom;
use crate::tasks::ft_protect::FT_VM_LABEL;
pub(crate) use keep::{failed_starts, started_at};

/// 박동을 보내는 간격
pub const BEAT_EVERY: Duration = Duration::from_millis(200);
/// 이만큼 듣지 못하면 상대를 잃은 것으로 본다.
pub const LOST_AFTER: Duration = Duration::from_secs(1);
/// 보조는 이만큼 늦게 기록을 쓴다. 둘 다 살아 있으면 주가 이긴다.
pub const SECONDARY_WAITS: Duration = Duration::from_millis(500);

/// 상대의 데몬이 다시 뜨겠다고 알린 뒤 돌아오기를 기다리는 시간. 그사이 상대 노드가 죽으면 넘어가기가 이만큼 늦는다.
pub const RESTART_GRACE: Duration = Duration::from_secs(20);
/// 다시 뜨는 동안 이 노드의 ARP를 살려 두는 시간. 상대가 기다리기를 그만두기 전에 커널이 막아야 한다.
const HELD_WHILE_AWAY: Duration = Duration::from_secs(17);
/// 떠난다는 말의 답이 이보다 늦으면 ARP를 살려 두지 않는다. 위 두 시간의 차이보다 짧아야 한다.
const LEAVE_ANSWER: Duration = Duration::from_secs(1);

/// 이 노드의 저장소가 다른 노드의 쓰기를 따라잡기를 기다리는 시간
const CATCH_UP: Duration = Duration::from_secs(5);
/// 주의 QEMU가 꺼진 뒤 보조가 이어 가기를 기다리는 시간. 지나면 보조도 없는 것으로 보고 기록을 쓴 뒤 주의 디스크로 다시 켠다.
const COLD_START_AFTER: Duration = Duration::from_secs(10);

/// 보조가 이중화를 시작한 기록이 이 노드에 닿기를 기다리는 시간
const RECORD_WAIT: Duration = Duration::from_secs(10);
/// 이중화하기 전에 앞 회차의 흔적이 치워지기를 기다리는 시간. 합치기는 이보다 오래 걸려도 기다린다.
const SETTLE_WAIT: Duration = Duration::from_secs(30);
/// 보조가 나아가는지 묻는 간격과, 나아가기를 기다리는 시간
const PROGRESS_EVERY: Duration = Duration::from_millis(500);
const PROGRESS_WAIT: Duration = Duration::from_secs(30);
/// 호스트가 꺼질 때 상대가 이어 가기를 기다리는 시간
const HAND_OVER_WAIT: Duration = Duration::from_secs(10);
/// 이 노드가 이겼는데 옮겨 적지 못한 VM을 찾는 간격
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// 저장소에 쓰지 못했을 때 다시 쓰는 간격
const WRITE_AGAIN: Duration = Duration::from_secs(1);

/// 관리자가 노드의 QEMU에 시키는 일
#[async_trait]
pub trait FtDriver: Send + Sync {
    async fn gate(&self, vm: &VmRuntimeSpec, gate: Gate) -> Result<(), DriverError>;
    /// QEMU가 짝과 떨어졌다고 알렸는지. 이 노드에서 돌지 않으면 오류다.
    fn has_left(&self, vm: Uuid) -> Result<bool, DriverError>;
    /// 살아 있는데 다루지 못하는 QEMU에 다시 붙는다.
    async fn reattach(&self, vm: Uuid) -> Result<(), DriverError>;
    async fn take_over(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError>;
    async fn merge(&self, vm: Uuid) -> Result<(), DriverError>;
    async fn merge_offline(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError>;
    fn discard_overlays(&self, vm: Uuid) -> Result<(), DriverError>;
    async fn kill(&self, vm: Uuid) -> Result<(), DriverError>;
    /// 끝난 VM의 tap 규칙을 지운다.
    async fn ungate(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError>;
    /// 짝이 있는 tap들의 ARP를 커널이 `keep` 동안 막지 않게 한다.
    async fn refresh(&self, taps: &[String], keep: Duration) -> Result<(), DriverError>;
    /// 이 노드가 맡았던 보조들
    fn seats(&self) -> Vec<FtSeat>;
    async fn start_secondary(
        &self,
        seat: &FtSeat,
        primary: Uuid,
        room: &dyn FtRoom,
    ) -> Result<FtLinks, DriverError>;
    /// 이중화용 QEMU로 도는지. 일반 QEMU로 도는 VM은 다시 시작해야 짝지을 수 있다.
    async fn can_pair(&self, vm: Uuid) -> Result<bool, DriverError>;
    async fn protect(
        &self,
        vm: Uuid,
        host: &str,
        links: &FtLinks,
        opts: &MirrorOptions,
    ) -> Result<(), DriverError>;
    async fn unprotect(&self, vm: Uuid) -> Result<(), DriverError>;
    async fn progress(&self, vm: Uuid) -> Result<FtProgress, DriverError>;
}

#[async_trait]
impl FtDriver for QemuHypervisor {
    async fn gate(&self, vm: &VmRuntimeSpec, gate: Gate) -> Result<(), DriverError> {
        self.gate(vm, gate).await
    }
    fn has_left(&self, vm: Uuid) -> Result<bool, DriverError> {
        self.has_left(vm)
    }
    async fn reattach(&self, vm: Uuid) -> Result<(), DriverError> {
        self.reattach(vm).await
    }
    async fn take_over(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError> {
        self.take_over(vm).await
    }
    async fn merge(&self, vm: Uuid) -> Result<(), DriverError> {
        self.merge(vm).await
    }
    async fn merge_offline(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError> {
        self.merge_offline(vm).await
    }
    fn discard_overlays(&self, vm: Uuid) -> Result<(), DriverError> {
        self.discard_overlays(vm)
    }
    async fn kill(&self, vm: Uuid) -> Result<(), DriverError> {
        self.stop(vm, StopMode::Kill).await
    }
    async fn ungate(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError> {
        self.ungate(vm).await
    }
    async fn refresh(&self, taps: &[String], keep: Duration) -> Result<(), DriverError> {
        self.refresh_taps(taps, keep).await
    }
    fn seats(&self) -> Vec<FtSeat> {
        self.seats()
    }
    async fn can_pair(&self, vm: Uuid) -> Result<bool, DriverError> {
        self.can_pair(vm).await
    }
    async fn start_secondary(
        &self,
        seat: &FtSeat,
        primary: Uuid,
        room: &dyn FtRoom,
    ) -> Result<FtLinks, DriverError> {
        let (host, ports) = room.listen();
        self.start_secondary(seat, primary, &host, ports).await
    }
    async fn protect(
        &self,
        vm: Uuid,
        host: &str,
        links: &FtLinks,
        opts: &MirrorOptions,
    ) -> Result<(), DriverError> {
        self.protect(vm, host, links, opts).await
    }
    async fn unprotect(&self, vm: Uuid) -> Result<(), DriverError> {
        self.unprotect(vm).await
    }
    async fn progress(&self, vm: Uuid) -> Result<FtProgress, DriverError> {
        self.progress(vm).await
    }
}

/// `since`(유닉스 초) 뒤에 넘어간 적이 있는지. 있으면 디스크가 다른 노드의 다른 볼륨이고, 되돌아와 이름이 같아도 바뀐 블록의 기록은 믿지 않는다.
pub(crate) fn failed_over_since(vm: &Vm, since: Option<u64>) -> bool {
    let last = vm
        .status
        .ft
        .as_ref()
        .and_then(|ft| ft.last_failover.as_ref());
    last.is_some_and(|f| f.at / 1000 >= since.unwrap_or(0))
}

/// 상대와 이어져 있는지
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contact {
    Alive,
    /// 잃었다. tap을 막고 기다린다.
    Lost,
    /// 잃었고 이 노드가 기록을 쓸 때가 됐다.
    Claim,
}

#[derive(Debug, thiserror::Error)]
pub enum RecordError {
    #[error(transparent)]
    Refused(#[from] FtRefusal),
    #[error("the VM is gone or is not fault tolerant")]
    NoRecord,
    #[error("volume {0} of the surviving copy is gone")]
    VolumeGone(Uuid),
    /// 썼는지 모를 수 있다. 다시 부르면 이미 쓴 것은 그대로 돌려준다.
    #[error(transparent)]
    Cluster(#[from] ClusterError),
}

/// 상대 노드와 박동을 주고받는 길
#[async_trait]
pub trait FtLink: Send + Sync {
    /// `to`에게 `beats`를 보내고 그 노드의 박동을 받는다.
    async fn beat(&self, to: Uuid, beats: Vec<FtBeat>) -> Result<Vec<FtBeat>, String>;
    /// `to`에서 도는 보조가 나아간 만큼
    async fn progress(&self, to: Uuid, round: FtRound) -> FtProgressReply;
}

/// 이중화를 시작하는 주가 보조 노드에 시키는 일
#[async_trait]
pub trait FtPartner: Send + Sync {
    /// 노드 `to`에 보조를 띄우고, 이 노드에서 거기에 닿을 호스트와 보조가 듣는 포트를 돌려준다.
    async fn prepare(&self, to: Uuid, round: FtRound) -> Result<(String, FtLinks), FtReason>;
    async fn progress(&self, to: Uuid, round: FtRound) -> FtProgressReply;
}

/// 답을 기다리는 시간. 이보다 늦은 박동을 기다리느라 다음 것을 미루지 않는다.
const BEAT_TIMEOUT: Duration = Duration::from_millis(400);

/// 두 손님이 함께 나아가는지 물을 때 답을 기다리는 시간
const LOOK_TIMEOUT: Duration = Duration::from_secs(2);

/// 노드 사이 RPC로 주고받는다.
pub struct PeerLink {
    pub cluster: Arc<Cluster>,
    pub peers: Arc<orbivisor_peer::Peers>,
}

#[async_trait]
impl FtLink for PeerLink {
    async fn beat(&self, to: Uuid, beats: Vec<FtBeat>) -> Result<Vec<FtBeat>, String> {
        let to = orbivisor_cluster::types::NodeId(to);
        let addr = self.cluster.members().addr(to).map(str::to_string);
        let addr = addr.ok_or("it has no cluster address")?;
        let reply = self.peers.ft_beat(to, &addr, beats, BEAT_TIMEOUT).await;
        reply.map_err(|e| e.message().to_string())
    }

    async fn progress(&self, to: Uuid, round: FtRound) -> FtProgressReply {
        let to = orbivisor_cluster::types::NodeId(to);
        let addr = self.cluster.members().addr(to).map(str::to_string);
        let addr = addr.ok_or("it has no cluster address")?;
        let reply = self.peers.ft_progress(&addr, round, LOOK_TIMEOUT).await;
        reply.map_err(|e| e.message().to_string())?
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FtError {
    #[error(transparent)]
    Record(#[from] RecordError),
    #[error(transparent)]
    Driver(#[from] DriverError),
}

/// 이 노드에서 도는 FT 손님
#[derive(Debug, Clone)]
struct Guest {
    spec: Arc<VmRuntimeSpec>,
    /// 보조로 맡았으면 이긴 뒤 합칠 이 노드의 볼륨
    seat: Option<Vec<Uuid>>,
    /// 맡을 때의 회차. 저장소가 아직 따라오지 못해 보이는 더 옛 기록으로는 아무것도 하지 않는다.
    epoch: u64,
    /// tap을 어떻게 두었는지. 아직 손대지 않았으면(방금 맡음) 모른다.
    gate: Option<Gate>,
    /// 이 회차에서 혼자 도는 데 할 일을 다 했다. 다시 이중화하면 회차가 는다.
    settled: Option<u64>,
    /// 마지막으로 남긴 실패. 걸음마다 같은 말을 남기지 않는다.
    failed: Option<String>,
}

impl Guest {
    /// 기록이 이 손님을 가리키는지. 보조는 맡은 회차의 짝일 때만이다: 새로 시작한 이중화는 보조를 새로 띄운다.
    fn belongs(&self, ft: &FtStatus, me: Uuid) -> bool {
        ft.primary == me
            || (self.seat.is_some()
                && ft.epoch == self.epoch
                && ft.secondary == Some(me)
                && matches!(ft.state, FtState::Seeding | FtState::Protected))
    }
}

/// 이 노드가 함께 돌리는 VM 하나
#[derive(Debug)]
struct Pair {
    epoch: u64,
    peer: Uuid,
    primary: bool,
    heard: Instant,
    /// 상대에게서 들은 가장 큰 순번
    seq: u64,
    /// QEMU가 짝과 떨어졌다고 알린 때. 다시 붙지 못한다.
    left: Option<Instant>,
    /// 상대가 더 새 회차를 말한다. 기록은 이미 바뀌었으므로 저장소가 따라올 때까지 막고 기다린다.
    moved: bool,
    /// 상대의 데몬이 다시 뜨는 중이다. 이때까지는 박동이 없어도 기다린다.
    away: Option<Instant>,
    /// 상대에게 넘기는 중이다. 막고 박동을 보내지 않는다.
    yielding: bool,
    /// 이 회차에서 이어 가겠다고 쓰기 시작했다. 그 쓰기가 늦게 이길 수 있으므로 더는 상대를 기다려 주지 않는다.
    claimed: bool,
}

impl Pair {
    fn waits(&self) -> bool {
        self.away.is_some_and(|until| Instant::now() < until)
    }
}

pub struct FtManager {
    cluster: Arc<Cluster>,
    driver: Arc<dyn FtDriver>,
    /// 보조가 쓸 자리. 없으면 이 노드는 보조를 띄우지 않는다.
    room: Option<Arc<dyn FtRoom>>,
    /// VM마다의 차례. 손님을 옮기고, 이중화를 시작하고, 보조를 띄우는 일은 한 번에 하나다.
    turns: Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>,
    seq: AtomicU64,
    pairs: Mutex<HashMap<Uuid, Pair>>,
    guests: Mutex<HashMap<Uuid, Guest>>,
    /// 보조가 이어 가기를 기다리느라 켜지 않은 VM과 그 회차, 처음 물은 때
    cold: Mutex<HashMap<Uuid, (u64, Instant)>>,
    /// 이 노드가 주인 VM을 지켜본 것
    kept: Mutex<HashMap<Uuid, keep::Kept>>,
    /// 이 데몬이 끝나는 중이다. 박동하지 않는다.
    leaving: AtomicBool,
}

impl FtManager {
    pub fn new(cluster: Arc<Cluster>, driver: Arc<dyn FtDriver>) -> Self {
        // 데몬이 다시 떠도 순번이 앞서게 시각에서 시작한다. 0에서 시작하면 상대가 늦게 온 박동으로 알고 버린다.
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Self {
            cluster,
            driver,
            room: None,
            turns: Mutex::default(),
            seq: AtomicU64::new(now.map_or(0, |d| d.as_millis() as u64)),
            pairs: Mutex::default(),
            guests: Mutex::default(),
            cold: Mutex::default(),
            kept: Mutex::default(),
            leaving: AtomicBool::new(false),
        }
    }

    pub fn with_room(mut self, room: Arc<dyn FtRoom>) -> Self {
        self.room = Some(room);
        self
    }

    async fn turn(&self, vm: Uuid) -> tokio::sync::OwnedMutexGuard<()> {
        let turn = self.turns.lock().unwrap().entry(vm).or_default().clone();
        turn.lock_owned().await
    }

    /// 이 노드에서 도는 보조를 맡는다.
    pub fn take_seat(&self, seat: FtSeat) {
        self.enroll(seat.spec, Some(seat.volumes), seat.epoch);
    }

    fn enroll(&self, spec: VmRuntimeSpec, seat: Option<Vec<Uuid>>, epoch: u64) {
        let guest = Guest {
            seat,
            epoch,
            gate: None,
            settled: None,
            failed: None,
            spec: Arc::new(spec),
        };
        self.guests.lock().unwrap().insert(guest.spec.id, guest);
    }

    fn ft(&self, vm: Uuid) -> Result<Option<FtStatus>, ClusterError> {
        Ok(self.cluster.get::<VmSpec>(vm)?.and_then(|v| v.status.ft))
    }

    /// `spec.disks`의 볼륨. 하나라도 찾지 못하면 비운다: 다음에 이중화할 때 새로 만들면 되고, 이어 가기를 막을 까닭은 아니다.
    fn disks(&self, vm: Uuid) -> Result<Vec<Uuid>, ClusterError> {
        let disks = self.cluster.get::<VmSpec>(vm)?.map(|v| v.spec.disks);
        let mut ids = Vec::new();
        for disk in disks.unwrap_or_default() {
            match self.cluster.get_by_name::<VolumeSpec>(&disk.volume)? {
                Some(volume) => ids.push(volume.id),
                None => return Ok(Vec::new()),
            }
        }
        Ok(ids)
    }

    /// 데몬이 다시 떴을 때 맡았던 보조의 자리로 돌아간다. 기록이 더는 가리키지 않는 보조는 치운다. 주는 reconciler가 다시 붙은 뒤 알린다
    /// ([`FtGuard::running`]).
    pub async fn resume(&self) {
        for seat in self.driver.seats() {
            let vm = seat.spec.id;
            if let Err(e) = self.resume_seat(seat).await {
                tracing::error!(%vm, error = %e, "cannot go back to a protected VM");
            }
        }
    }

    async fn resume_seat(&self, seat: FtSeat) -> Result<(), FtError> {
        let vm = seat.spec.id;
        if !matches!(self.driver.has_left(vm), Err(DriverError::NotRunning(_))) {
            // 기록이 더는 가리키지 않으면 첫 걸음이 과반의 기록을 확인하고 물러난다.
            self.take_seat(seat);
            return Ok(());
        }
        let ft = self.ft(vm).map_err(RecordError::from)?;
        let me = self.cluster.id().0;
        // 두 쪽이 다 꺼졌을 수 있다. 관리자가 이 노드로 이어 가게 하면 켤 때 이 자리를 본다.
        let may_go_on = |ft: &FtStatus| {
            (ft.epoch, &ft.state, ft.secondary) == (seat.epoch, &FtState::Protected, Some(me))
        };
        if ft.as_ref().is_some_and(may_go_on) {
            return Ok(self.driver.ungate(&seat.spec).await?);
        }
        if ft.is_some_and(|ft| ft.primary == me) {
            // 이긴 뒤 꺼졌다. 켜기 전에 합친다([`FtGuard::before_start`]).
            return Ok(());
        }
        tracing::warn!(%vm, "removing what is left of a secondary that no record points to");
        self.driver.ungate(&seat.spec).await?;
        Ok(self.driver.discard_overlays(vm)?)
    }

    /// 데몬이 사는 동안 도는 일: 박동, 맡은 손님마다의 걸음, ARP 새로 고침. 한 VM이나 한 상대가 막혀도 다른 것은 늦지 않는다.
    pub async fn run(self: Arc<Self>, link: Arc<dyn FtLink>) {
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        enum Job {
            Beat(Uuid),
            Advance(Uuid),
            Adopt(Uuid),
            Refresh,
        }
        self.resume().await;
        let mut jobs = Once::default();
        let mut every = tokio::time::interval(BEAT_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let (mut looked, mut seen) = (Instant::now(), None);
        loop {
            every.tick().await;
            // 바뀐 것이 없으면 VM을 다 읽지 않는다.
            if looked.elapsed() >= LOOK_EVERY && seen != Some(self.cluster.revision()) {
                (looked, seen) = (Instant::now(), Some(self.cluster.revision()));
                for (vm, epoch) in self.unadopted() {
                    // 못 옮겼으면 바뀐 것이 없어도 다시 본다.
                    seen = None;
                    let me = self.clone();
                    jobs.start(Job::Adopt(vm), async move {
                        let _turn = me.turn(vm).await;
                        if let Err(e) = me.adopt(vm, epoch).await {
                            tracing::warn!(%vm, error = %e, "cannot move a VM to the node that survived yet");
                        }
                    });
                }
            }
            for peer in self.peers() {
                let (me, link) = (self.clone(), link.clone());
                jobs.start(Job::Beat(peer), async move {
                    match link.beat(peer, me.beats_for(peer)).await {
                        Ok(beats) => me.hear(peer, &beats),
                        Err(e) => tracing::debug!(%peer, error = %e, "no heartbeat"),
                    }
                });
            }
            let guests: Vec<Uuid> = self.guests.lock().unwrap().keys().copied().collect();
            for vm in guests {
                let me = self.clone();
                jobs.start(Job::Advance(vm), async move { me.advance_logged(vm).await });
            }
            let me = self.clone();
            jobs.start(Job::Refresh, async move { me.refresh().await });
        }
    }

    async fn advance_logged(&self, vm: Uuid) {
        let failed = self.advance(vm).await.err().map(|e| e.to_string());
        self.edit(vm, |g| {
            if let Some(e) = &failed
                && g.failed != failed
            {
                tracing::warn!(%vm, error = %e, "fault tolerance cannot go on yet; trying again");
            }
            g.failed = failed;
        });
    }

    /// 말해도 되는 손님의 tap만 살려 둔다. 상대를 잃은 순간부터는 새로 고치지 않으므로, 데몬이 막기 전에 멈춰도 커널이 막는다.
    async fn refresh(&self) {
        self.keep_alive(ALIVE, |_| true).await;
    }

    async fn keep_alive(&self, keep: Duration, which: impl Fn(Uuid) -> bool) {
        let guests: Vec<Guest> = self.guests.lock().unwrap().values().cloned().collect();
        let taps: Vec<String> = guests
            .iter()
            .filter(|g| g.gate == Some(Gate::Paired) && which(g.spec.id))
            .filter(|g| matches!(self.contact(g.spec.id), None | Some(Contact::Alive)))
            .flat_map(|g| &g.spec.nics)
            .filter_map(|nic| match &nic.backend {
                NicBackend::Tap { ifname, .. } => Some(ifname.clone()),
                _ => None,
            })
            .collect();
        if !taps.is_empty()
            && let Err(e) = self.driver.refresh(&taps, keep).await
        {
            tracing::error!(error = %e, "cannot keep the network of protected VMs open");
        }
    }

    /// 데몬이 다시 뜨려고 끝나기 직전에, [`Self::run`]을 멈춘 뒤 부른다. 손님은 그대로 도므로 상대들에게 잠시 기다려 달라고 한다. 답이 없는
    /// 상대는 기다리지 않는다.
    pub async fn leave(&self, link: &dyn FtLink) {
        self.leaving.store(true, Ordering::Relaxed);
        let peers = self.peers();
        futures_util::future::join_all(peers.into_iter().map(|peer| async move {
            let mut beats = self.pairs_with(peer);
            beats.iter_mut().for_each(|b| b.leaving = true);
            let said = Instant::now();
            let waits: HashSet<Uuid> = match link.beat(peer, beats).await {
                Ok(back) => back.iter().filter(|b| b.waits).map(|b| b.vm).collect(),
                Err(e) => {
                    tracing::warn!(%peer, error = %e, "the other node does not know that this daemon restarts; it may take the protected VMs over");
                    return;
                }
            };
            if said.elapsed() < LEAVE_ANSWER {
                self.keep_alive(HELD_WHILE_AWAY, |vm| waits.contains(&vm)).await;
            }
        }))
        .await;
    }

    /// 호스트가 꺼진다. 짝이 있는 이 노드의 손님을 끄지 않고 막은 뒤 박동을 멈춰 상대가 이어 가게 한다. [`Self::run`]을 멈춘 뒤 부른다.
    pub async fn hand_over(&self) {
        self.leaving.store(true, Ordering::Relaxed);
        let me = self.cluster.id().0;
        let paired = |vm: Uuid| matches!(self.ft(vm), Ok(Some(ft)) if ft.primary == me && ft.state == FtState::Protected);
        let guests: Vec<Guest> = self.guests.lock().unwrap().values().cloned().collect();
        let mine: Vec<Guest> = guests.into_iter().filter(|g| paired(g.spec.id)).collect();
        futures_util::future::join_all(mine.iter().map(|guest| async {
            let vm = guest.spec.id;
            tracing::warn!(%vm, "handing a protected VM over to its other node for the host shutdown");
            if let Err(e) = self.set_gate(guest, Gate::Closed).await {
                tracing::warn!(%vm, error = %e, "cannot block the network of a VM that is handed over");
            }
        }))
        .await;
        // 이 노드의 표가 없으면 과반이 안 될 수 있으므로 상대가 기록할 때까지 저장소를 닫지 않는다.
        let deadline = Instant::now() + HAND_OVER_WAIT;
        while mine.iter().any(|g| paired(g.spec.id)) {
            if Instant::now() >= deadline {
                tracing::error!("the other node did not take over every protected VM in time");
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn peers(&self) -> HashSet<Uuid> {
        self.pairs
            .lock()
            .unwrap()
            .values()
            .map(|p| p.peer)
            .collect()
    }

    /// 맡은 손님을 기록과 상대의 상태에 맞춰 한 걸음 옮긴다. 실패하면 다시 부르면 된다.
    pub async fn advance(&self, vm: Uuid) -> Result<(), FtError> {
        let _turn = self.turn(vm).await;
        self.go_on(vm).await
    }

    /// [`Self::advance`]의 걸음. 차례([`Self::turn`])를 쥐고 부른다.
    async fn go_on(&self, vm: Uuid) -> Result<(), FtError> {
        let Some(guest) = self.guests.lock().unwrap().get(&vm).cloned() else {
            return Ok(());
        };
        let me = self.cluster.id().0;
        let read = self.ft(vm).map_err(RecordError::from)?;
        let mut left = self.driver.has_left(vm);
        if matches!(left, Err(DriverError::NotRunning(_))) {
            // 이어 갈 손님이 없다. 박동도 멈춰 상대가 이어 가게 한다.
            return self.forget(&guest).await;
        }
        let Some(ft) = read else {
            // 지운 VM의 보조는 남길 까닭이 없다. 주는 아직 이중화한 적이 없는 VM이다.
            return match guest.seat {
                Some(_) => self.give_up(&guest).await,
                None => self.set_gate(&guest, Gate::Open).await,
            };
        };
        if ft.epoch < guest.epoch {
            return Ok(());
        }
        let mine = guest.belongs(&ft, me);
        if mine && matches!(left, Err(DriverError::NotAttached(_))) {
            if let Err(e) = self.driver.reattach(vm).await {
                // 다루지 못하는 손님으로는 이어 갈 수 없다. 박동을 멈춰 상대가 이어 가게 한다.
                self.unwatch(vm);
                if guest.gate == Some(Gate::Paired) {
                    self.set_gate(&guest, Gate::Closed).await?;
                }
                return Err(e.into());
            }
            left = self.driver.has_left(vm);
        }
        match ft.state {
            FtState::Protected if mine => {}
            FtState::Seeding if mine => {
                self.watch(vm, &ft);
                // 보조는 켤 때 막혀 있다.
                return match ft.primary == me {
                    true => self.set_gate(&guest, Gate::Paired).await,
                    false => Ok(()),
                };
            }
            // 이겼거나, 보호되지 않거나, 사용자가 풀었다. 어디서 끊겼든 짝의 흔적과 합칠 것을 끝까지 치운다.
            _ if ft.primary == me => return self.go_alone(&guest, &ft).await,
            _ => return self.give_up(&guest).await,
        }
        self.watch(vm, &ft);
        if self.yielding(vm) {
            return self.set_gate(&guest, Gate::Closed).await;
        }
        if left? {
            self.mark_left(vm);
        }
        if ft.primary == me && self.partner_drains(&ft).map_err(RecordError::from)? {
            return self.claim(&guest, &ft, FtReason::Drained).await;
        }
        match self.contact(vm) {
            // 다시 뜬 데몬은 상대가 같은 회차임을 들은 뒤에 연다. 그 전에는 상대가 이미 이겼는데 저장소가 뒤처졌을 수 있다.
            Some(Contact::Alive) if ft.primary == me && self.heard(vm) => {
                self.set_gate(&guest, Gate::Paired).await
            }
            Some(Contact::Lost) => self.set_gate(&guest, Gate::Closed).await,
            Some(Contact::Claim) => {
                let lost = self.claiming(vm);
                // 유지보수하는 주가 넘긴 것은 잃은 것이 아니다.
                let handed =
                    ft.primary != self.cluster.id().0 && self.drains(ft.primary).unwrap_or(false);
                let reason = if handed { FtReason::Drained } else { lost };
                self.claim(&guest, &ft, reason).await
            }
            _ => Ok(()),
        }
    }

    /// 막은 뒤 이 노드가 이어 가겠다고 기록하고, 이겼으면 혼자 돌린다.
    async fn claim(&self, guest: &Guest, ft: &FtStatus, reason: FtReason) -> Result<(), FtError> {
        let vm = guest.spec.id;
        self.set_gate(guest, Gate::Closed).await?;
        let claim = FtEvent::Claim {
            node: self.cluster.id().0,
            disks: self.disks(vm).map_err(RecordError::from)?,
            reason: reason.clone(),
        };
        match self.record(vm, ft.epoch, claim).await {
            Ok(won) => {
                tracing::warn!(%vm, ?reason, epoch = won.epoch, "this node goes on alone with a fault tolerant VM");
                self.go_alone(guest, &won).await
            }
            // 졌다. 이 노드의 저장소에도 이긴 기록이 있으므로 다음 걸음에 물러난다.
            Err(RecordError::Refused(FtRefusal::Stale { .. })) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// 보조의 노드를 비우는 중인지. 보조는 옮기지 않고 풀었다가 다른 노드에 다시 짓는다.
    fn partner_drains(&self, ft: &FtStatus) -> Result<bool, ClusterError> {
        ft.secondary.map_or(Ok(false), |id| self.drains(id))
    }

    /// 유지보수 중인 노드인지
    fn drains(&self, node: Uuid) -> Result<bool, ClusterError> {
        let node = self.cluster.get::<NodeSpec>(node)?;
        Ok(node.is_some_and(|n| n.spec.maintenance))
    }

    fn yielding(&self, vm: Uuid) -> bool {
        let pairs = self.pairs.lock().unwrap();
        pairs.get(&vm).is_some_and(|p| p.yielding)
    }

    /// 이 노드에서 보호되어 도는 `vm`을 상대에게 넘기고, 스펙이 그 노드로 옮겨지기를 기다린다. 못 넘기면 이 노드에서 그대로 돈다.
    pub async fn yield_to_partner(&self, vm: Uuid) -> Result<(), FtReason> {
        let me = self.cluster.id().0;
        let ft = self.ft(vm).map_err(FtReason::failed)?;
        let mine = |ft: &FtStatus| ft.primary == me && ft.state == FtState::Protected;
        if !ft.as_ref().is_some_and(mine) || !self.in_touch(vm) {
            return Err(FtReason::failed("the VM is not protected right now"));
        }
        let yields = |on: bool| {
            if let Some(p) = self.pairs.lock().unwrap().get_mut(&vm) {
                p.yielding = on;
            }
        };
        yields(true);
        let deadline = Instant::now() + HAND_OVER_WAIT;
        loop {
            let current = self.cluster.get::<VmSpec>(vm).map_err(FtReason::failed)?;
            let current = current.ok_or_else(|| FtReason::failed("the VM is gone"))?;
            let ft = current.status.ft.unwrap_or_else(|| FtStatus::new(me));
            if ft.primary != me && current.spec.node != Some(me) {
                return Ok(());
            }
            if ft.primary == me && ft.state != FtState::Protected {
                return Err(FtReason::failed("the VM lost its standby meanwhile"));
            }
            if Instant::now() >= deadline {
                yields(false);
                return Err(FtReason::failed("the other node did not take over in time"));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// 이중화를 끈다: 풀고, 짝의 흔적과 합칠 것을 다 치운 뒤, 설정을 지우고 짝이 없는 기록을 남긴다. 도는 손님은 그대로 돈다.
    pub async fn turn_off(&self, vm: Uuid) -> Result<(), FtReason> {
        let free = FtState::Paused { task: None };
        let Some(ft) = self.ft(vm).map_err(FtReason::failed)? else {
            return self.clear_wish(vm).await.map_err(FtReason::failed);
        };
        // 시작하던 Task는 이 기록을 보고 손을 뗀다.
        if ft.state != free {
            let pause = FtEvent::Pause { task: None };
            let paused = self.record(vm, ft.epoch, pause).await;
            paused.map_err(FtReason::failed)?;
        }
        let _turn = self.turn(vm).await;
        let ft = self.alone(vm, &free).await?;
        self.clear_wish(vm).await.map_err(FtReason::failed)?;
        let off = self.record(vm, ft.epoch, FtEvent::Off).await;
        off.map(drop).map_err(FtReason::failed)
    }

    /// 푼 기록 `free`대로 짝의 흔적과 합칠 것이 다 치워져 이 노드의 디스크만으로 온전해지기를 기다린다. 차례([`Self::turn`])를 쥐고 부른다.
    async fn alone(&self, vm: Uuid, free: &FtState) -> Result<FtStatus, FtReason> {
        let me = self.cluster.id().0;
        let deadline = Instant::now() + SETTLE_WAIT;
        let mut step = Ok(());
        loop {
            let ft = self.ft(vm).map_err(FtReason::failed)?;
            let ft = ft.ok_or_else(|| FtReason::failed("the VM is gone"))?;
            if ft.primary != me || ft.state != *free {
                return Err(FtReason::failed(FtRefusal::WrongState));
            }
            // 데몬이 막 다시 떠 아직 맡지 않은 손님은 도는 것으로 보고 기다린다.
            let off = matches!(self.driver.has_left(vm), Err(DriverError::NotRunning(_)));
            match self.guest(vm) {
                Some(g) if g.settled == Some(ft.epoch) && ft.overlay.is_none() => return Ok(ft),
                None if off && ft.overlay.is_none() => return Ok(ft),
                None if off => {
                    return Err(FtReason::failed(
                        "the last failover is not merged into the disks yet; start the VM and try again",
                    ));
                }
                _ => {}
            }
            // 걸음 하나가 기한보다 오래 걸릴 수 있으므로, 다 되었는지 본 뒤에 기한을 본다.
            if Instant::now() >= deadline {
                step.map_err(FtReason::failed)?;
                return Err(FtReason::failed("cannot clear the pair of the VM in time"));
            }
            step = self.go_on(vm).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn clear_wish(&self, vm: Uuid) -> Result<(), RecordError> {
        loop {
            let current = self.cluster.get::<VmSpec>(vm)?;
            let current = current.ok_or(RecordError::NoRecord)?;
            if current.spec.ft.is_none() {
                return Ok(());
            }
            let mut spec = current.spec;
            spec.ft = None;
            let write = self
                .cluster
                .update_spec(vm, Some(current.revision), current.labels, &spec);
            self.written(write.await).await?;
        }
    }

    /// 이 노드의 진 쪽이나 풀린 보조가 볼륨 `volume`을 놓기를 기다린다.
    pub async fn until_free(&self, vm: Uuid, volume: Uuid) -> Result<(), FtReason> {
        let me = self.cluster.id().0;
        let deadline = Instant::now() + SETTLE_WAIT;
        loop {
            let Some(guest) = self.guest(vm) else {
                return Ok(());
            };
            let ft = self.ft(vm).map_err(FtReason::failed)?;
            let busy = match &guest.seat {
                Some(volumes) => volumes.contains(&volume),
                None => ft.is_some_and(|ft| ft.primary != me),
            };
            if !busy {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(FtReason::failed(
                    "the standby of the VM still uses the volume",
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn set_gate(&self, guest: &Guest, gate: Gate) -> Result<(), FtError> {
        if guest.gate != Some(gate) {
            self.driver.gate(&guest.spec, gate).await?;
            self.edit(guest.spec.id, |g| g.gate = Some(gate));
        }
        Ok(())
    }

    /// 이 노드만 돌린다. 끊긴 뒤 다시 불러도 된다.
    async fn go_alone(&self, guest: &Guest, won: &FtStatus) -> Result<(), FtError> {
        let vm = guest.spec.id;
        if guest.settled == Some(won.epoch) {
            return Ok(());
        }
        self.unwatch(vm);
        self.driver.take_over(&guest.spec).await?;
        self.edit(vm, |g| g.gate = Some(Gate::Open));
        self.adopt(vm, won.epoch).await?;
        self.driver.merge(vm).await?;
        self.merged(vm, won).await?;
        self.edit(vm, |g| g.settled = Some(won.epoch));
        Ok(())
    }

    /// 회차 `epoch`에서 이긴 이 노드로 VM과 디스크를 옮겨 적는다. 합치기 전에 한다. 이미 옮긴 것은 다시 쓰지 않으므로 어디서 끊겨도 다시
    /// 부르면 된다.
    async fn adopt(&self, vm: Uuid, epoch: u64) -> Result<(), RecordError> {
        let me = self.cluster.id().0;
        loop {
            let Some(mut current) = self.cluster.get::<VmSpec>(vm)? else {
                return Err(RecordError::NoRecord);
            };
            let ft = current.status.ft.take().ok_or(RecordError::NoRecord)?;
            if ft.epoch < epoch {
                // 이긴 기록이 이 노드의 저장소에 아직 닿지 않았다.
                self.cluster.read_index(CATCH_UP).await?;
                continue;
            }
            let Some(overlay) = ft.overlay.as_ref().filter(|o| o.node == me) else {
                return Ok(());
            };
            let (mut won, mut lost) = (Vec::new(), Vec::new());
            for id in &overlay.disks {
                let volume = self.cluster.get::<VolumeSpec>(*id)?;
                won.push(volume.ok_or(RecordError::VolumeGone(*id))?);
            }
            // 이긴 볼륨에는 어떤 기록에서도 레이블을 붙이지 않는다.
            for id in ft.replicas.iter().filter(|id| !overlay.disks.contains(id)) {
                lost.extend(self.cluster.get::<VolumeSpec>(*id)?);
            }
            // 레이블이 보조의 볼륨이라고 하는 것은 아무도 쓰지 않으면 지워진다. 이긴 볼륨에서는 스펙이 가리키기 전에 떼고, 진 볼륨에는
            // 스펙이 놓은 뒤에 붙인다.
            if let Some(v) = won.iter().find(|v| v.labels.contains_key(FT_VM_LABEL)) {
                let mut labels = v.labels.clone();
                labels.remove(FT_VM_LABEL);
                let write = self
                    .cluster
                    .update_spec(v.id, Some(v.revision), labels, &v.spec);
                self.written(write.await).await?;
                continue;
            }
            let renamed: HashMap<&str, &str> = current
                .spec
                .disks
                .iter()
                .zip(&won)
                .map(|(d, v)| (&d.volume[..], &v.name[..]))
                .collect();
            let mut status = current.status.clone();
            for disk in status.hardware.iter_mut().flat_map(|hw| &mut hw.disks) {
                if let Some(name) = renamed.get(&disk.volume[..]) {
                    disk.volume = name.to_string();
                }
            }
            if status != current.status {
                status.ft = Some(ft);
                let write =
                    self.cluster
                        .update_status_checked::<VmSpec>(vm, current.revision, &status);
                self.written(write.await).await?;
                continue;
            }
            if current.spec.node != Some(me) {
                let mut spec = current.spec.clone();
                spec.node = Some(me);
                for (disk, v) in spec.disks.iter_mut().zip(&won) {
                    disk.volume = v.name.clone();
                }
                if let Some(wish) = &mut spec.ft {
                    // 정해 둔 자리는 뒤집는다. 그대로 두면 자기를 보조로 고르게 된다.
                    if wish.secondary_node.is_some() {
                        wish.secondary_node = ft.secondary;
                    }
                    if let (Some(pool), Some(old)) = (&mut wish.pool, lost.first())
                        && let Some(old) = self
                            .cluster
                            .get_by_name::<StoragePoolSpec>(&old.spec.pool)?
                    {
                        *pool = old.id;
                    }
                }
                let write =
                    self.cluster
                        .update_spec(vm, Some(current.revision), current.labels, &spec);
                self.written(write.await).await?;
                continue;
            }
            let id = vm.to_string();
            if let Some(v) = lost.iter().find(|v| v.labels.get(FT_VM_LABEL) != Some(&id)) {
                let mut labels = v.labels.clone();
                labels.insert(FT_VM_LABEL.into(), id);
                let write = self
                    .cluster
                    .update_spec(v.id, Some(v.revision), labels, &v.spec);
                self.written(write.await).await?;
                continue;
            }
            return Ok(());
        }
    }

    /// 쓴 것이나, 그 사이 다른 쓰기가 있었으면 그것이 이 노드의 저장소에 닿기를 기다린다.
    async fn written(&self, write: Result<u64, ClusterError>) -> Result<(), RecordError> {
        let revision = match write {
            Ok(at) => at,
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { actual, .. })) => actual,
            Err(e) => return Err(e.into()),
        };
        self.cluster.wait_revision(revision, CATCH_UP).await?;
        Ok(())
    }

    /// 이겼는데 옮겨 적지 못한 VM들(그 회차와 함께). 손님이 없어도 옮겨야 다시 켤 수 있다.
    fn unadopted(&self) -> Vec<(Uuid, u64)> {
        let me = self.cluster.id().0;
        let (_, vms) = match self.cluster.list::<VmSpec>() {
            Ok(vms) => vms,
            Err(e) => {
                tracing::error!(error = %e, "cannot list the fault tolerant VMs");
                return Vec::new();
            }
        };
        let mine = vms.into_iter().filter(|vm| vm.spec.node != Some(me));
        mine.filter_map(|vm| {
            let ft = vm.status.ft?;
            (ft.overlay?.node == me).then_some((vm.id, ft.epoch))
        })
        .collect()
    }

    /// 다 합쳤음을 기록한 뒤에만 덧씌움을 지운다.
    async fn merged(&self, vm: Uuid, ft: &FtStatus) -> Result<(), FtError> {
        if ft.overlay.is_some() {
            self.record(vm, ft.epoch, FtEvent::Merged).await?;
        }
        Ok(self.driver.discard_overlays(vm)?)
    }

    /// 상대가 이어 간다. 이 노드의 손님은 다시 말하지 못한다.
    async fn give_up(&self, guest: &Guest) -> Result<(), FtError> {
        let vm = guest.spec.id;
        // QEMU가 이미 끝났으면 tap도 없다. 죽이는 것이 막는 것보다 확실하다.
        if let Err(e) = self.set_gate(guest, Gate::Closed).await {
            tracing::warn!(%vm, error = %e, "cannot block the network of the losing side; killing it");
        }
        // 뒤처진 저장소의 옛 기록일 수 있다. 되돌릴 수 없으므로 과반이 아는 기록을 본 뒤에 죽인다. 그동안은 막혀 있다.
        if !self.confirmed_lost(guest).await? {
            return Ok(());
        }
        tracing::warn!(%vm, "the record no longer points to the copy of the VM on this node; stopping it");
        self.driver.kill(vm).await?;
        // 이긴 적이 없거나 이미 다 합쳤으므로 덧씌움은 버린다.
        self.driver.discard_overlays(vm)?;
        self.forget(guest).await
    }

    async fn confirmed_lost(&self, guest: &Guest) -> Result<bool, FtError> {
        let me = self.cluster.id().0;
        self.cluster
            .read_index(CATCH_UP)
            .await
            .map_err(RecordError::from)?;
        let now = self.ft(guest.spec.id).map_err(RecordError::from)?;
        Ok(now.is_none_or(|ft| ft.epoch >= guest.epoch && !guest.belongs(&ft, me)))
    }

    fn edit(&self, vm: Uuid, change: impl FnOnce(&mut Guest)) {
        if let Some(guest) = self.guests.lock().unwrap().get_mut(&vm) {
            change(guest);
        }
    }

    /// 끝난 손님을 놓는다. 그 사이 다시 켜졌으면 새로 맡으며 tap을 다시 정한다.
    async fn forget(&self, guest: &Guest) -> Result<(), FtError> {
        let vm = guest.spec.id;
        self.unwatch(vm);
        self.guests.lock().unwrap().remove(&vm);
        self.driver.ungate(&guest.spec).await?;
        let ft = self.ft(vm).map_err(RecordError::from)?;
        let me = self.cluster.id().0;
        let volumes = match (&guest.seat, ft) {
            // 이 노드의 VM이다(이긴 보조도). 그 자리는 작업자가 놓는다.
            (_, Some(ft)) if ft.primary == me => None,
            (Some(volumes), _) => Some(volumes.clone()),
            // 진 주의 디스크는 스펙에서 이미 빠져 작업자가 찾지 못한다.
            (None, Some(ft)) if ft.secondary == Some(me) => Some(ft.replicas),
            (None, _) => None,
        };
        if let (Some(room), Some(volumes)) = (&self.room, volumes) {
            room.give_back(vm, &volumes).await;
        }
        Ok(())
    }

    fn guest(&self, vm: Uuid) -> Option<Guest> {
        self.guests.lock().unwrap().get(&vm).cloned()
    }

    /// 이 노드에서 도는 `vm`을 노드 `secondary`의 볼륨 `replicas`와 짝짓는다. 끝나면 보호됨으로 적혀 있고, 실패하거나 `cancel`이 끝나면
    /// 손님은 혼자 그대로 돌고 까닭이 적혀 있다. 걸리는 동안 이 VM의 차례를 쥔다.
    pub async fn protect(
        &self,
        vm: Uuid,
        (secondary, replicas): (Uuid, Vec<Uuid>),
        partner: &dyn FtPartner,
        mut opts: MirrorOptions,
        cancel: impl Future<Output = ()>,
    ) -> Result<(), FtReason> {
        let _turn = self.turn(vm).await;
        let before = self.settled(vm).await?;
        let seed = FtEvent::Seed {
            secondary,
            replicas,
        };
        let seeded = self.record(vm, before.epoch, seed).await;
        let (stop, stopped) = watch::channel(false);
        opts.cancel = Some(stopped.clone());
        let started = async {
            let round = FtRound {
                vm,
                epoch: seeded.map_err(FtReason::failed)?.epoch,
            };
            let pair = self.pair(round, secondary, partner, &opts, stopped);
            tokio::pin!(pair);
            // 드라이버가 손님을 멈춘 사이에 버리지 않게, 그만둘 때도 끝나기를 기다린다.
            let why = tokio::select! {
                done = &mut pair => return done,
                () = cancel => FtReason::failed(crate::tasks::failure::CANCELLED),
                () = self.until_moved(round) => FtReason::failed("fault tolerance was turned off while it was starting"),
            };
            stop.send_replace(true);
            pair.await.map_err(|_| why)
        };
        let done = started.await;
        if let Err(why) = &done {
            self.end_start(vm, why.clone()).await;
        }
        done
    }

    /// 앞 회차의 흔적을 다 치우고 이 노드 혼자 도는 기록을 돌려준다. 기록이 없으면 처음으로 쓴다.
    async fn settled(&self, vm: Uuid) -> Result<FtStatus, FtReason> {
        let me = self.cluster.id().0;
        let deadline = Instant::now() + SETTLE_WAIT;
        loop {
            let ft = match self.ft(vm).map_err(FtReason::failed)? {
                Some(ft) => ft,
                None => self.first_record(vm).await.map_err(FtReason::failed)?,
            };
            // 차례를 쥐고 있으므로 도는 시작은 없다. 시간 안에 못 쓴 줄 안 기록이 늦게 적힌 것이다.
            if ft.primary == me && ft.state == FtState::Seeding {
                self.end_start(vm, FtReason::failed("the start was interrupted"))
                    .await;
                continue;
            }
            let alone = matches!(ft.state, FtState::Unprotected { .. } | FtState::Solo { .. });
            if ft.primary != me || !alone {
                return Err(FtReason::failed(FtRefusal::WrongState));
            }
            let done = |g: Guest| g.settled == Some(ft.epoch);
            if ft.overlay.is_none() && self.guest(vm).is_some_and(done) {
                return Ok(ft);
            }
            let step = self.go_on(vm).await;
            if Instant::now() >= deadline {
                step.map_err(FtReason::failed)?;
                if self.guest(vm).is_none() {
                    return Err(FtReason::failed("the VM does not run on this node"));
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn first_record(&self, vm: Uuid) -> Result<FtStatus, RecordError> {
        loop {
            let current = self.cluster.get::<VmSpec>(vm)?;
            let current = current.ok_or(RecordError::NoRecord)?;
            if let Some(ft) = current.status.ft {
                return Ok(ft);
            }
            let ft = FtStatus::new(self.cluster.id().0);
            let mut status = current.status;
            status.ft = Some(ft.clone());
            let write = self
                .cluster
                .update_status_checked::<VmSpec>(vm, current.revision, &status);
            match write.await {
                Ok(_) => return Ok(ft),
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { actual, .. })) => {
                    self.cluster.wait_revision(actual, CATCH_UP).await?;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// 기록이 이 회차의 이중화를 더는 가리키지 않게 되면(사용자가 풀었다) 돌아온다.
    async fn until_moved(&self, round: FtRound) {
        loop {
            tokio::time::sleep(PROGRESS_EVERY).await;
            let seeding = |ft: FtStatus| {
                ft.epoch == round.epoch && matches!(ft.state, FtState::Seeding | FtState::Protected)
            };
            if let Ok(ft) = self.ft(round.vm)
                && !ft.is_some_and(seeding)
            {
                return;
            }
        }
    }

    /// `Seeding`으로 적힌 뒤 보호됨으로 적기까지
    async fn pair(
        &self,
        round: FtRound,
        secondary: Uuid,
        partner: &dyn FtPartner,
        opts: &MirrorOptions,
        stopped: watch::Receiver<bool>,
    ) -> Result<(), FtReason> {
        let vm = round.vm;
        // 보호됨이 되기 전에 tap에 시간제한이 걸려 있어야 진 쪽의 ARP가 막힌다.
        self.go_on(vm).await.map_err(FtReason::failed)?;
        if self.guest(vm).and_then(|g| g.gate) != Some(Gate::Paired) {
            return Err(FtReason::failed(
                "the VM stopped while it was being protected",
            ));
        }
        let (host, links) = partner.prepare(secondary, round).await?;
        if *stopped.borrow() {
            return Err(FtReason::failed(crate::tasks::failure::CANCELLED));
        }
        self.driver
            .protect(vm, &host, &links, opts)
            .await
            .map_err(FtReason::failed)?;
        self.until_it_runs(round, secondary, partner, &stopped)
            .await?;
        loop {
            match self.record(vm, round.epoch, FtEvent::Protect).await {
                Ok(_) => return Ok(()),
                // 썼는지 모르는 채로 물러나면, 늦게 적힌 보호됨을 보고 보조가 도는 손님을 두고 이어 간다.
                Err(RecordError::Cluster(e)) => {
                    tracing::warn!(%vm, error = %e, "cannot record yet that the VM is protected; trying again");
                    tokio::time::sleep(WRITE_AGAIN).await;
                }
                Err(e) => {
                    let ft = self.ft(vm).map_err(FtReason::failed)?;
                    return match ft {
                        Some(ft) if (ft.epoch, &ft.state) == (round.epoch, &FtState::Protected) => {
                            Ok(())
                        }
                        _ => Err(FtReason::failed(e)),
                    };
                }
            }
        }
    }

    /// 보조의 손님이 두 번 이어 나아가기를 기다린다.
    async fn until_it_runs(
        &self,
        round: FtRound,
        secondary: Uuid,
        partner: &dyn FtPartner,
        stopped: &watch::Receiver<bool>,
    ) -> Result<(), FtReason> {
        let deadline = Instant::now() + PROGRESS_WAIT;
        let (mut last, mut grown) = (None, 0);
        loop {
            match partner.progress(secondary, round).await {
                Ok(p) if p.left => return Err(FtReason::LinkLost),
                Ok(p) if p.colo => {
                    grown += u32::from(last.is_some_and(|before| p.vcpu_ns > before));
                    last = Some(p.vcpu_ns);
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::debug!(vm = %round.vm, error = %e, "cannot ask the secondary how far it is");
                }
            }
            if grown >= 2 {
                return Ok(());
            }
            if *stopped.borrow() {
                return Err(FtReason::failed(crate::tasks::failure::CANCELLED));
            }
            if Instant::now() >= deadline {
                return Err(FtReason::GuestStalled);
            }
            tokio::time::sleep(PROGRESS_EVERY).await;
        }
    }

    /// 끊긴 시작을 치운다: 짝의 흔적을 걷고 까닭을 적는다. 데몬이 다시 떠 끊긴 Task의 정리도 부른다.
    pub async fn fail_start(&self, vm: Uuid, why: FtReason) {
        let _turn = self.turn(vm).await;
        self.end_start(vm, why).await;
    }

    async fn end_start(&self, vm: Uuid, why: FtReason) {
        let me = self.cluster.id().0;
        loop {
            let ft = match self.ft(vm) {
                Ok(Some(ft)) if ft.primary == me && ft.state == FtState::Seeding => ft,
                Ok(_) => return,
                Err(e) => {
                    tracing::error!(%vm, error = %e, "cannot read the record of a fault tolerant VM");
                    return;
                }
            };
            // 못 걷은 것은 기록을 본 걸음이 끝까지 걷는다.
            match self.driver.unprotect(vm).await {
                Ok(()) | Err(DriverError::NotRunning(_)) => {}
                Err(e) => tracing::warn!(%vm, error = %e, "cannot clear a failed start yet"),
            }
            // 보조는 이 기록을 보고 스스로 물러난다.
            match self.record(vm, ft.epoch, FtEvent::Fail(why.clone())).await {
                Err(RecordError::Cluster(e)) => {
                    tracing::warn!(%vm, error = %e, "cannot record yet that the VM is not protected; trying again");
                    tokio::time::sleep(WRITE_AGAIN).await;
                }
                _ => return,
            }
        }
    }

    /// 기록이 `from`의 이 회차와 이 노드를 짝으로 가리키는 VM. 아니면 까닭
    fn my_round(&self, from: Uuid, round: FtRound) -> Result<Option<Vm>, FtReason> {
        let read = self.cluster.get::<VmSpec>(round.vm);
        let vm = read.map_err(FtReason::failed)?;
        let Some(ft) = vm.as_ref().and_then(|v| v.status.ft.as_ref()) else {
            return Ok(None);
        };
        if ft.epoch < round.epoch {
            return Ok(None);
        }
        let mine =
            (ft.epoch, ft.primary, ft.secondary) == (round.epoch, from, Some(self.cluster.id().0));
        match mine && matches!(ft.state, FtState::Seeding | FtState::Protected) {
            true => Ok(vm),
            false => Err(FtReason::failed(
                "the record does not name these two nodes for this start",
            )),
        }
    }

    async fn prepare_seat(&self, from: Uuid, round: FtRound) -> FtPrepared {
        let vm = round.vm;
        let room = self.room.as_ref();
        let room = room.ok_or_else(|| FtReason::failed("this node cannot run a standby"))?;
        if self.leaving.load(Ordering::Relaxed) {
            return Err(FtReason::failed("the other node is shutting down"));
        }
        let deadline = Instant::now() + RECORD_WAIT;
        while self.my_round(from, round)?.is_none() {
            if Instant::now() >= deadline {
                return Err(FtReason::failed("the record did not arrive in time"));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _turn = self.turn(vm).await;
        // 진 보조를 치우는 일이 끝나기 전에 띄우면 그 정리가 새것을 지운다.
        let deadline = Instant::now() + SETTLE_WAIT;
        while let Some(old) = self.guest(vm) {
            if old.epoch >= round.epoch || Instant::now() >= deadline {
                return Err(FtReason::failed(
                    "another copy of the VM is still on this node",
                ));
            }
            if let Err(e) = self.go_on(vm).await {
                tracing::warn!(%vm, error = %e, "cannot clear the last secondary yet");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // 기다리는 사이 바뀌었을 수 있다.
        let current = self.my_round(from, round)?;
        let Some((current, ft)) = current.and_then(|v| Some((v.clone(), v.status.ft?))) else {
            return Err(FtReason::failed("the VM is gone"));
        };
        if ft.state != FtState::Seeding {
            return Err(FtReason::failed(FtRefusal::WrongState));
        }
        let seat = room.take(&current, round.epoch, &ft.replicas).await?;
        match self
            .driver
            .start_secondary(&seat, from, room.as_ref())
            .await
        {
            Ok(links) => {
                room.launched(&current, &seat);
                tracing::info!(%vm, epoch = round.epoch, primary = %from, "this node holds the secondary of a fault tolerant VM");
                self.take_seat(seat);
                Ok(links)
            }
            Err(e) => {
                room.give_back(vm, &seat.volumes).await;
                let e = e.to_string();
                tracing::warn!(%vm, error = %e, "cannot start the secondary of a fault tolerant VM");
                Err(match e.contains(NO_ROOM) {
                    true => FtReason::NoRoom,
                    false => FtReason::Failed { message: e },
                })
            }
        }
    }

    fn mark_left(&self, vm: Uuid) {
        if let Some(p) = self.pairs.lock().unwrap().get_mut(&vm) {
            p.left.get_or_insert_with(Instant::now);
        }
    }

    fn heard(&self, vm: Uuid) -> bool {
        self.pairs
            .lock()
            .unwrap()
            .get(&vm)
            .is_some_and(|p| p.seq > 0)
    }

    /// 이어 가겠다고 쓰기 직전에 부른다. 상대를 잃은 까닭을 돌려준다.
    fn claiming(&self, vm: Uuid) -> FtReason {
        let mut pairs = self.pairs.lock().unwrap();
        let Some(p) = pairs.get_mut(&vm) else {
            return FtReason::PeerLost;
        };
        p.claimed = true;
        match p.heard.elapsed() < LOST_AFTER {
            true => FtReason::LinkLost,
            false => FtReason::PeerLost,
        }
    }

    /// 주의 QEMU가 꺼졌고 기록은 아직 `Protected`다. 보조가 이어 갈 틈을 준 뒤에도 그대로면 이 노드가 이어 간다.
    async fn claim_cold(&self, vm: Uuid, ft: &FtStatus) -> Result<(), String> {
        let since = {
            let mut cold = self.cold.lock().unwrap();
            let entry = cold.entry(vm).or_insert((ft.epoch, Instant::now()));
            if entry.0 != ft.epoch {
                *entry = (ft.epoch, Instant::now());
            }
            entry.1
        };
        if since.elapsed() < COLD_START_AFTER {
            return Err("waiting for the other node of the fault tolerant VM to take over".into());
        }
        let claim = FtEvent::Claim {
            node: self.cluster.id().0,
            disks: self.disks(vm).map_err(|e| e.to_string())?,
            reason: FtReason::Restarted,
        };
        match self.record(vm, ft.epoch, claim).await {
            Ok(_) => {
                self.cold.lock().unwrap().remove(&vm);
                Ok(())
            }
            Err(e) => Err(format!("cannot record that this node goes on alone: {e}")),
        }
    }

    /// `status`대로 `vm`의 상대를 지켜본다. 회차가 바뀌면 방금 들은 것으로 새로 센다. 이 노드가 짝이 아니면 그만 본다.
    pub fn watch(&self, vm: Uuid, status: &FtStatus) {
        let me = self.cluster.id().0;
        let primary = status.primary == me;
        let peer = match status.secondary {
            Some(peer) if primary => peer,
            Some(secondary) if secondary == me => status.primary,
            _ => return self.unwatch(vm),
        };
        let mut pairs = self.pairs.lock().unwrap();
        if let Some(p) = pairs.get(&vm)
            && (p.epoch, p.peer, p.primary) == (status.epoch, peer, primary)
        {
            return;
        }
        pairs.insert(
            vm,
            Pair {
                epoch: status.epoch,
                peer,
                primary,
                heard: Instant::now(),
                seq: 0,
                left: None,
                moved: false,
                away: None,
                yielding: false,
                claimed: false,
            },
        );
    }

    pub fn unwatch(&self, vm: Uuid) {
        self.pairs.lock().unwrap().remove(&vm);
    }

    /// 지켜보지 않는 VM은 `None`
    pub fn contact(&self, vm: Uuid) -> Option<Contact> {
        let pairs = self.pairs.lock().unwrap();
        let pair = pairs.get(&vm)?;
        let waits = pair.waits();
        let quiet = pair.heard.elapsed().checked_sub(LOST_AFTER);
        let quiet = quiet.filter(|_| !waits);
        // 다시 뜨는 주의 ARP는 커널이 아직 살려 두므로, 보조는 QEMU가 끊겼다고 해도 기다린다.
        let left = pair.left.filter(|_| pair.primary || !waits);
        let wait = if pair.primary {
            Duration::ZERO
        } else {
            SECONDARY_WAITS
        };
        Some(match quiet.max(left.map(|t| t.elapsed())) {
            _ if pair.moved => Contact::Lost,
            None => Contact::Alive,
            Some(lost) if lost < wait => Contact::Lost,
            Some(_) => Contact::Claim,
        })
    }

    /// 상대에게서 마지막으로 들은 뒤 지난 시간(ms)
    fn quiet_ms(&self, vm: Uuid) -> u64 {
        let pairs = self.pairs.lock().unwrap();
        pairs
            .get(&vm)
            .map_or(0, |p| p.heard.elapsed().as_millis() as u64)
    }

    /// `peer`에게 보낼 박동
    pub fn beats_for(&self, peer: Uuid) -> Vec<FtBeat> {
        if self.leaving.load(Ordering::Relaxed) {
            return Vec::new();
        }
        self.pairs_with(peer)
    }

    fn pairs_with(&self, peer: Uuid) -> Vec<FtBeat> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let pairs = self.pairs.lock().unwrap();
        let with_peer = pairs.iter().filter(|(_, p)| p.peer == peer && !p.yielding);
        with_peer
            .map(|(vm, p)| FtBeat {
                vm: *vm,
                epoch: p.epoch,
                seq,
                leaving: false,
                waits: p.waits(),
            })
            .collect()
    }

    /// 짝인 노드가 같은 회차에서 보낸 새 박동만 듣는다.
    pub fn hear(&self, from: Uuid, beats: &[FtBeat]) {
        let mut pairs = self.pairs.lock().unwrap();
        for beat in beats {
            let Some(p) = pairs.get_mut(&beat.vm).filter(|p| p.peer == from) else {
                continue;
            };
            if beat.epoch > p.epoch {
                p.moved = true;
            } else if beat.epoch == p.epoch && beat.seq > p.seq {
                p.seq = beat.seq;
                p.heard = Instant::now();
                p.away = (beat.leaving && !p.claimed).then(|| p.heard + RESTART_GRACE);
            }
        }
    }

    /// `epoch`의 기록에 `ev`를 쓴다. 그 사이 다른 쓰기가 있었으면 다시 읽고 판정하므로 두 노드가 함께 불러도 하나만 이긴다. 자기 기록이 이미
    /// 쓰여 있으면(답을 못 받은 앞선 쓰기) 성공이다.
    pub async fn record(&self, vm: Uuid, epoch: u64, ev: FtEvent) -> Result<FtStatus, RecordError> {
        let me = self.cluster.id().0;
        let mut tried = None;
        loop {
            let Some(current) = self.cluster.get::<VmSpec>(vm)? else {
                return Err(RecordError::NoRecord);
            };
            let mut status = current.status;
            let Some(ft) = status.ft.take() else {
                return Err(RecordError::NoRecord);
            };
            // 회차 `epoch`에서 이 상태로 가는 길은 이 노드의 `Claim`뿐이다.
            let won = matches!(ev, FtEvent::Claim { .. })
                && ft.epoch == epoch + 1
                && matches!(ft.state, FtState::Solo { node, .. } if node == me);
            if won || tried.as_ref() == Some(&ft) {
                return Ok(ft);
            }
            // 옮긴 스펙이 적히기 전에 합쳤다고 쓰면, 이긴 볼륨을 아는 곳이 없어진다.
            let settles = matches!(ev, FtEvent::Rehome | FtEvent::Merged);
            if settles && current.spec.node != Some(me) {
                return Err(FtRefusal::NotYours.into());
            }
            let mut next = step(&ft, me, epoch, &ev)?;
            if next.primary != ft.primary && matches!(ev, FtEvent::Claim { .. }) {
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                next.last_failover = Some(FtFailover {
                    at: now.map_or(0, |d| d.as_millis() as u64),
                    from: ft.primary,
                    to: me,
                    took_ms: self.quiet_ms(vm),
                    planned: self.drains(ft.primary)?,
                });
            }
            status.ft = Some(next.clone());
            let write = self
                .cluster
                .update_status_checked::<VmSpec>(vm, current.revision, &status);
            match write.await {
                Ok(_) => return Ok(next),
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { actual, .. })) => {
                    tried = Some(next);
                    self.cluster.wait_revision(actual, CATCH_UP).await?;
                }
                Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {
                    return Err(RecordError::NoRecord);
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
}

/// 같은 일을 겹쳐 하지 않는다. 버려지면 하던 일도 멈춘다(모두 다시 해도 되는 일이다).
struct Once<K> {
    busy: Arc<Mutex<HashSet<K>>>,
    tasks: tokio::task::JoinSet<()>,
}

impl<K> Default for Once<K> {
    fn default() -> Self {
        Self {
            busy: Arc::default(),
            tasks: tokio::task::JoinSet::new(),
        }
    }
}

impl<K: Copy + Eq + Hash + Send + 'static> Once<K> {
    fn start(&mut self, key: K, job: impl Future<Output = ()> + Send + 'static) {
        while self.tasks.try_join_next().is_some() {}
        if !self.busy.lock().unwrap().insert(key) {
            return;
        }
        let busy = self.busy.clone();
        self.tasks.spawn(async move {
            // 일이 패닉해도 다음에 다시 할 수 있게 놓는다.
            let _free = Free(busy, key);
            job.await;
        });
    }
}

struct Free<K: Copy + Eq + Hash>(Arc<Mutex<HashSet<K>>>, K);

impl<K: Copy + Eq + Hash> Drop for Free<K> {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}

#[async_trait]
impl FtGuard for FtManager {
    fn running(&self, vm: &VmRuntimeSpec) {
        self.enroll(vm.clone(), None, 0);
    }

    fn in_touch(&self, vm: Uuid) -> bool {
        let sure = |p: &Pair| p.seq > 0 && !p.claimed;
        self.pairs.lock().unwrap().get(&vm).is_some_and(sure)
            && self.contact(vm) == Some(Contact::Alive)
    }

    fn held_back(&self, vm: Uuid) -> bool {
        self.guest(vm).is_some_and(|g| g.gate == Some(Gate::Closed))
    }

    fn knows(&self, vm: Uuid) -> bool {
        self.guests.lock().unwrap().contains_key(&vm)
    }

    async fn before_start(&self, vm: &VmRuntimeSpec) -> Result<(), String> {
        let me = self.cluster.id().0;
        let id = vm.id;
        // 꺼져 있던 동안 상대가 이어 갔을 수 있다. 뒤처진 저장소만 보고 켜면 두 벌이 되므로 과반이 아는 기록을 본다.
        self.cluster
            .read_index(CATCH_UP)
            .await
            .map_err(|e| format!("cannot confirm which node runs the fault tolerant VM: {e}"))?;
        // 이중화한 적이 없다.
        let Some(ft) = self.ft(id).map_err(|e| e.to_string())? else {
            return Ok(());
        };
        if ft.primary != me {
            if ft.decides() {
                return Err("the VM goes on at the other node of its fault tolerance".into());
            }
            // HA나 관리자가 보호되지 않은 VM을 이 노드로 옮겼다. 다음 짝은 여기서 새로 짓는다.
            return match self.record(id, ft.epoch, FtEvent::Rehome).await {
                Ok(_) => Ok(()),
                Err(e) => Err(format!("cannot record that the VM moved to this node: {e}")),
            };
        }
        match ft.state {
            FtState::Protected => self.claim_cold(id, &ft).await?,
            FtState::Seeding => {
                let stopped = FtReason::Failed {
                    message: "the VM stopped while it was being protected".into(),
                };
                self.record(id, ft.epoch, FtEvent::Fail(stopped))
                    .await
                    .map_err(|e| e.to_string())?;
            }
            _ => {}
        }
        if ft.overlay.as_ref().is_some_and(|o| o.node == me) {
            let merged = async {
                self.adopt(id, ft.epoch).await?;
                self.driver.merge_offline(vm).await?;
                self.merged(id, &ft).await
            };
            merged.await.map_err(|e: FtError| {
                format!("cannot merge the last failover into the disks, so the VM stays off: {e}")
            })?;
        }
        Ok(())
    }

    async fn before_stop(&self, vm: Uuid) -> Result<(), String> {
        let me = self.cluster.id().0;
        let ft = self.ft(vm).map_err(|e| e.to_string())?;
        let Some(ft) = ft.filter(|ft| ft.primary == me) else {
            return Ok(());
        };
        let ev = match ft.state {
            FtState::Protected => FtEvent::Claim {
                node: me,
                disks: self.disks(vm).map_err(|e| e.to_string())?,
                reason: FtReason::Stopped,
            },
            FtState::Seeding => FtEvent::Fail(FtReason::Stopped),
            FtState::Unprotected { .. } | FtState::Solo { .. } | FtState::Paused { .. } => {
                return Ok(());
            }
        };
        match self.record(vm, ft.epoch, ev).await {
            // 상대가 먼저 이어 갔다.
            Ok(_) | Err(RecordError::Refused(FtRefusal::Stale { .. })) => {}
            Err(e) => return Err(e.to_string()),
        }
        let caught_up = self.cluster.read_index(CATCH_UP).await;
        caught_up.map_err(|e| e.to_string())?;
        // 시작하던 Task는 기록을 보고 손을 뗀다. 그 뒤에 짝의 흔적을 걷어야 손님이 제 속도로 꺼진다.
        let turn = tokio::time::timeout(SETTLE_WAIT, self.turn(vm)).await;
        let _turn =
            turn.map_err(|_| "the start of its fault tolerance does not end".to_string())?;
        if let Err(e) = self.go_on(vm).await {
            tracing::warn!(%vm, error = %e, "cannot clear the pair of a VM that is being stopped yet");
        }
        Ok(())
    }
}

#[async_trait]
impl FtSource for FtManager {
    async fn beat(&self, from: Uuid, beats: Vec<FtBeat>) -> Vec<FtBeat> {
        self.hear(from, &beats);
        self.beats_for(from)
    }

    async fn prepare(&self, from: Uuid, round: FtRound) -> FtPrepared {
        self.prepare_seat(from, round).await
    }

    async fn progress(&self, from: Uuid, round: FtRound) -> FtProgressReply {
        match self.my_round(from, round) {
            Ok(Some(_)) => {}
            Ok(None) => return Err("the record did not arrive yet".into()),
            Err(e) => return Err(e.to_string()),
        }
        self.driver
            .progress(round.vm)
            .await
            .map_err(|e| e.to_string())
    }
}
