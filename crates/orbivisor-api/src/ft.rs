//! 무중단 이중화(FT, 계획 177)의 판정. 두 노드의 관리자가 심장 박동을 주고받고, 상대를 잃으면 혼자 이어 가겠다는 기록을 Raft에 쓴다. 기록은
//! 리비전 확인이라 한쪽만 이긴다. 쓰지 못한 쪽은 이어 가지 않는다.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::ft_gate::Gate;
use orbivisor_driver::qemu::ft::FtSeat;
use orbivisor_driver::{DriverError, Hypervisor, QemuHypervisor, StopMode};
use orbivisor_peer::{FtBeat, FtSource};
use orbivisor_reconciler::FtGuard;
use orbivisor_types::ft::{FtEvent, FtFailover, FtReason, FtRefusal, FtState, FtStatus, step};
use orbivisor_types::runtime::{NicBackend, VmRuntimeSpec};
use orbivisor_types::vm::VmSpec;
use tokio::time::Instant;
use uuid::Uuid;

/// 박동을 보내는 간격
pub const BEAT_EVERY: Duration = Duration::from_millis(200);
/// 이만큼 듣지 못하면 상대를 잃은 것으로 본다.
pub const LOST_AFTER: Duration = Duration::from_secs(1);
/// 보조는 이만큼 늦게 기록을 쓴다. 둘 다 살아 있으면 주가 이긴다.
pub const SECONDARY_WAITS: Duration = Duration::from_millis(500);

/// 이 노드의 저장소가 다른 노드의 쓰기를 따라잡기를 기다리는 시간
const CATCH_UP: Duration = Duration::from_secs(5);
/// 주의 QEMU가 꺼진 뒤 보조가 이어 가기를 기다리는 시간. 지나면 보조도 없는 것으로 보고 기록을 쓴 뒤 주의 디스크로 다시 켠다.
const COLD_START_AFTER: Duration = Duration::from_secs(10);

/// 관리자가 노드의 QEMU에 시키는 일
#[async_trait]
pub trait FtDriver: Send + Sync {
    async fn gate(&self, vm: &VmRuntimeSpec, gate: Gate) -> Result<(), DriverError>;
    /// QEMU가 짝과 떨어졌다고 알렸는지. 이 노드에서 돌지 않으면 오류다.
    fn has_left(&self, vm: Uuid) -> Result<bool, DriverError>;
    async fn take_over(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError>;
    async fn merge(&self, vm: Uuid) -> Result<(), DriverError>;
    async fn merge_offline(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError>;
    fn discard_overlays(&self, vm: Uuid) -> Result<(), DriverError>;
    async fn kill(&self, vm: Uuid) -> Result<(), DriverError>;
    /// 끝난 VM의 tap 규칙을 지운다.
    async fn ungate(&self, vm: &VmRuntimeSpec) -> Result<(), DriverError>;
    /// 연 tap들의 ARP를 커널이 막지 않게 새로 고친다.
    async fn refresh(&self, taps: &[String]) -> Result<(), DriverError>;
    /// 이 노드가 맡았던 보조들
    fn seats(&self) -> Vec<FtSeat>;
}

#[async_trait]
impl FtDriver for QemuHypervisor {
    async fn gate(&self, vm: &VmRuntimeSpec, gate: Gate) -> Result<(), DriverError> {
        self.gate(vm, gate).await
    }
    fn has_left(&self, vm: Uuid) -> Result<bool, DriverError> {
        self.has_left(vm)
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
    async fn refresh(&self, taps: &[String]) -> Result<(), DriverError> {
        self.refresh_taps(taps).await
    }
    fn seats(&self) -> Vec<FtSeat> {
        self.seats()
    }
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
    /// 썼는지 모를 수 있다. 다시 부르면 이미 쓴 것은 그대로 돌려준다.
    #[error(transparent)]
    Cluster(#[from] ClusterError),
}

/// 상대 노드와 박동을 주고받는 길
#[async_trait]
pub trait FtLink: Send + Sync {
    /// `to`에게 `beats`를 보내고 그 노드의 박동을 받는다.
    async fn beat(&self, to: Uuid, beats: Vec<FtBeat>) -> Result<Vec<FtBeat>, String>;
}

/// 답을 기다리는 시간. 이보다 늦은 박동을 기다리느라 다음 것을 미루지 않는다.
const BEAT_TIMEOUT: Duration = Duration::from_millis(400);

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
    /// tap을 열어 두었는지. 아직 손대지 않았으면(방금 맡음) 모른다.
    open: Option<bool>,
    /// 이 회차에서 이긴 뒤의 일을 다 했다.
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
}

pub struct FtManager {
    cluster: Arc<Cluster>,
    driver: Arc<dyn FtDriver>,
    seq: AtomicU64,
    pairs: Mutex<HashMap<Uuid, Pair>>,
    guests: Mutex<HashMap<Uuid, Guest>>,
    /// 보조가 이어 가기를 기다리느라 켜지 않은 VM과 그 회차, 처음 물은 때
    cold: Mutex<HashMap<Uuid, (u64, Instant)>>,
}

impl FtManager {
    pub fn new(cluster: Arc<Cluster>, driver: Arc<dyn FtDriver>) -> Self {
        // 데몬이 다시 떠도 순번이 앞서게 시각에서 시작한다. 0에서 시작하면 상대가 늦게 온 박동으로 알고 버린다.
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Self {
            cluster,
            driver,
            seq: AtomicU64::new(now.map_or(0, |d| d.as_millis() as u64)),
            pairs: Mutex::default(),
            guests: Mutex::default(),
            cold: Mutex::default(),
        }
    }

    /// 이 노드에서 도는 보조를 맡는다.
    pub fn take_seat(&self, seat: FtSeat) {
        self.enroll(seat.spec, Some(seat.volumes), seat.epoch);
    }

    fn enroll(&self, spec: VmRuntimeSpec, seat: Option<Vec<Uuid>>, epoch: u64) {
        let guest = Guest {
            seat,
            epoch,
            open: None,
            settled: None,
            failed: None,
            spec: Arc::new(spec),
        };
        self.guests.lock().unwrap().insert(guest.spec.id, guest);
    }

    fn ft(&self, vm: Uuid) -> Result<Option<FtStatus>, ClusterError> {
        Ok(self.cluster.get::<VmSpec>(vm)?.and_then(|v| v.status.ft))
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
        if ft.is_some_and(|ft| ft.primary == self.cluster.id().0) {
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
            Refresh,
        }
        self.resume().await;
        let mut jobs = Once::default();
        let mut every = tokio::time::interval(BEAT_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            let peers: HashSet<Uuid> = {
                let pairs = self.pairs.lock().unwrap();
                pairs.values().map(|p| p.peer).collect()
            };
            for peer in peers {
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
        let guests: Vec<Guest> = self.guests.lock().unwrap().values().cloned().collect();
        let taps: Vec<String> = guests
            .iter()
            .filter(|g| g.open == Some(true))
            .filter(|g| matches!(self.contact(g.spec.id), None | Some(Contact::Alive)))
            .flat_map(|g| &g.spec.nics)
            .filter_map(|nic| match &nic.backend {
                NicBackend::Tap { ifname, .. } => Some(ifname.clone()),
                _ => None,
            })
            .collect();
        if !taps.is_empty()
            && let Err(e) = self.driver.refresh(&taps).await
        {
            tracing::error!(error = %e, "cannot keep the network of protected VMs open");
        }
    }

    /// 맡은 손님을 기록과 상대의 상태에 맞춰 한 걸음 옮긴다. VM마다 하나씩만 부른다. 실패하면 다시 부르면 된다.
    pub async fn advance(&self, vm: Uuid) -> Result<(), FtError> {
        let Some(guest) = self.guests.lock().unwrap().get(&vm).cloned() else {
            return Ok(());
        };
        let me = self.cluster.id().0;
        let read = self.ft(vm).map_err(RecordError::from)?;
        let left = self.driver.has_left(vm);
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
        let unmerged = ft.overlay.as_ref().is_some_and(|o| o.node == me);
        match ft.state {
            FtState::Solo { node } if node == me => return self.go_alone(&guest, &ft).await,
            // 합치다가 사용자가 풀었다.
            _ if unmerged => return self.go_alone(&guest, &ft).await,
            FtState::Protected if mine => {}
            FtState::Seeding if mine => {
                self.watch(vm, &ft);
                // 보조는 켤 때 막혀 있다.
                return match ft.primary == me {
                    true => self.set_gate(&guest, Gate::Open).await,
                    false => Ok(()),
                };
            }
            // 주는 보호되지 않아도 그대로 돈다.
            _ if ft.primary == me => return self.set_gate(&guest, Gate::Open).await,
            _ => return self.give_up(&guest).await,
        }
        self.watch(vm, &ft);
        if left? {
            self.mark_left(vm);
        }
        match self.contact(vm) {
            Some(Contact::Alive) if ft.primary == me => self.set_gate(&guest, Gate::Open).await,
            Some(Contact::Lost) => self.set_gate(&guest, Gate::Closed).await,
            Some(Contact::Claim) => {
                self.set_gate(&guest, Gate::Closed).await?;
                let disks = guest.seat.clone().unwrap_or_default();
                match self
                    .record(vm, ft.epoch, FtEvent::Claim { node: me, disks })
                    .await
                {
                    Ok(won) => self.go_alone(&guest, &won).await,
                    // 졌다. 이 노드의 저장소에도 이긴 기록이 있으므로 다음 걸음에 물러난다.
                    Err(RecordError::Refused(FtRefusal::Stale { .. })) => Ok(()),
                    Err(e) => Err(e.into()),
                }
            }
            _ => Ok(()),
        }
    }

    async fn set_gate(&self, guest: &Guest, gate: Gate) -> Result<(), FtError> {
        let open = Some(gate == Gate::Open);
        if guest.open != open {
            self.driver.gate(&guest.spec, gate).await?;
            self.edit(guest.spec.id, |g| g.open = open);
        }
        Ok(())
    }

    /// 기록에서 이겼다. 끊긴 뒤 다시 불러도 된다.
    async fn go_alone(&self, guest: &Guest, won: &FtStatus) -> Result<(), FtError> {
        let vm = guest.spec.id;
        if guest.settled == Some(won.epoch) {
            return Ok(());
        }
        self.unwatch(vm);
        self.driver.take_over(&guest.spec).await?;
        self.edit(vm, |g| g.open = Some(true));
        self.driver.merge(vm).await?;
        self.merged(vm, won).await?;
        self.edit(vm, |g| g.settled = Some(won.epoch));
        Ok(())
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
        Ok(self.driver.ungate(&guest.spec).await?)
    }

    fn mark_left(&self, vm: Uuid) {
        if let Some(p) = self.pairs.lock().unwrap().get_mut(&vm) {
            p.left.get_or_insert_with(Instant::now);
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
            disks: Vec::new(),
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
        let quiet = pair.heard.elapsed().checked_sub(LOST_AFTER);
        let wait = if pair.primary {
            Duration::ZERO
        } else {
            SECONDARY_WAITS
        };
        Some(match quiet.max(pair.left.map(|t| t.elapsed())) {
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
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let pairs = self.pairs.lock().unwrap();
        let with_peer = pairs.iter().filter(|(_, p)| p.peer == peer);
        with_peer
            .map(|(vm, p)| FtBeat {
                vm: *vm,
                epoch: p.epoch,
                seq,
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
                && ft.state == FtState::Solo { node: me };
            if won || tried.as_ref() == Some(&ft) {
                return Ok(ft);
            }
            let mut next = step(&ft, me, epoch, &ev)?;
            if next.primary != ft.primary {
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                next.last_failover = Some(FtFailover {
                    at: now.map_or(0, |d| d.as_millis() as u64),
                    from: ft.primary,
                    to: me,
                    took_ms: self.quiet_ms(vm),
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
            return Err("the VM goes on at the other node of its fault tolerance".into());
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
                self.driver.merge_offline(vm).await?;
                self.merged(id, &ft).await
            };
            merged.await.map_err(|e| {
                format!("cannot merge the last failover into the disks, so the VM stays off: {e}")
            })?;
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
}
