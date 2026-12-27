//! 무중단 이중화(FT, 계획 177)의 판정. 두 노드의 관리자가 심장 박동을 주고받고, 상대를 잃으면 혼자 이어 가겠다는 기록을 Raft에 쓴다. 기록은
//! 리비전 확인이라 한쪽만 이긴다. 쓰지 못한 쪽은 이어 가지 않는다.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::ft_gate::Gate;
use orbivisor_driver::{DriverError, Hypervisor, QemuHypervisor, StopMode};
use orbivisor_peer::{FtBeat, FtSource};
use orbivisor_reconciler::FtGuard;
use orbivisor_types::ft::{FtEvent, FtFailover, FtReason, FtRefusal, FtState, FtStatus, step};
use orbivisor_types::runtime::VmRuntimeSpec;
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
    /// 이긴 뒤 합칠 이 노드의 볼륨. 주로 켠 손님은 비운다.
    volumes: Vec<Uuid>,
    /// 맡을 때의 회차. 저장소가 아직 따라오지 못해 보이는 더 옛 기록으로는 아무것도 하지 않는다.
    epoch: u64,
    /// tap을 열어 두었다.
    open: bool,
    /// 이 회차에서 이긴 뒤의 일을 다 했다.
    settled: Option<u64>,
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

    /// 이 노드에서 도는 `spec`을 맡는다. `status`는 맡는 근거가 된 기록이다. 보조면 `volumes`에 그 디스크의 볼륨을 준다.
    pub fn enroll(&self, spec: Arc<VmRuntimeSpec>, volumes: Vec<Uuid>, status: &FtStatus) {
        let guest = Guest {
            volumes,
            epoch: status.epoch,
            open: status.primary == self.cluster.id().0,
            settled: None,
            spec,
        };
        self.guests.lock().unwrap().insert(guest.spec.id, guest);
    }

    /// 맡은 손님을 기록과 상대의 상태에 맞춰 한 걸음 옮긴다. VM마다 하나씩만 부른다. 실패하면 다시 부르면 된다.
    pub async fn advance(&self, vm: Uuid) -> Result<(), FtError> {
        let Some(guest) = self.guests.lock().unwrap().get(&vm).cloned() else {
            return Ok(());
        };
        let me = self.cluster.id().0;
        let read = self.cluster.get::<VmSpec>(vm).map_err(RecordError::from)?;
        let Some(ft) = read.and_then(|v| v.status.ft) else {
            return Ok(());
        };
        if ft.epoch < guest.epoch {
            return Ok(());
        }
        let left = self.driver.has_left(vm);
        if matches!(left, Err(DriverError::NotRunning(_))) {
            // 이어 갈 손님이 없다. 박동도 멈춰 상대가 이어 가게 한다.
            self.forget(vm);
            return Ok(());
        }
        let mine = ft.primary == me || ft.secondary == Some(me);
        match ft.state {
            FtState::Solo { node } if node == me => return self.go_alone(&guest, &ft).await,
            FtState::Protected if mine => {}
            FtState::Seeding if mine => {
                self.watch(vm, &ft);
                return Ok(());
            }
            // 주는 보호되지 않아도 그대로 돈다.
            _ if ft.primary == me => return Ok(()),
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
                let disks = guest.volumes.clone();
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
        let open = gate == Gate::Open;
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
        self.edit(vm, |g| g.open = true);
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
        self.driver.kill(vm).await?;
        self.forget(vm);
        Ok(())
    }

    fn edit(&self, vm: Uuid, change: impl FnOnce(&mut Guest)) {
        if let Some(guest) = self.guests.lock().unwrap().get_mut(&vm) {
            change(guest);
        }
    }

    fn forget(&self, vm: Uuid) {
        self.unwatch(vm);
        self.guests.lock().unwrap().remove(&vm);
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

#[async_trait]
impl FtGuard for FtManager {
    async fn before_start(&self, vm: &VmRuntimeSpec) -> Result<(), String> {
        let me = self.cluster.id().0;
        let id = vm.id;
        let read = self.cluster.get::<VmSpec>(id).map_err(|e| e.to_string())?;
        // 이중화한 적이 없다.
        let Some(ft) = read.and_then(|v| v.status.ft) else {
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
