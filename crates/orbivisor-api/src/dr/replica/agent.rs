//! 복제 에이전트(계획 196 §2.3): 맡은 복제마다 정한 간격으로 회차를 돈다. 운영 쪽 세션에서 바뀐 곳만 머리에 쓰고, 모든 디스크에 같은
//! 태그의 스냅샷을 찍어 시점으로 적고, 세션을 commit해 다음 증분의 기준을 남긴다.
//!
//! 어디서 끊겨도 앞 시점은 그대로다. 머리는 반쯤 새것일 수 있지만 기준이 그대로라 다음 회차가 같은 구역을 다시 받는다. commit의 답을
//! 잃으면 다음 회차가 그 세션(`pending`)을 먼저 기준으로 써 본다.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::Storage;
use orbivisor_types::backup_api::{DataInfo, parse_checkpoint};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::disk_key::Purpose;
use orbivisor_types::dr::replica::{
    ReplicaDisk, ReplicaPhase, ReplicaPoint, ReplicationPolicy, VmReplica, VmReplicaSpec,
    VmReplicaStatus, due, expired, parse_point_tag, point_tag, protect_before,
    protect_last,
};
use orbivisor_types::dr::{DrRunSpec, RecoveryPlan, RecoveryPlanSpec};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{
    PoolBackend, StoragePool, StoragePoolSpec, Volume, VolumePhase, VolumeSpec, pool_usable_on,
};
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use sha2::{Digest, Sha256};
use tokio::sync::{oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::head::{Head, Mode};
use super::source::{RoundError, SourceSession, Want};
use crate::backups::now;
use crate::error::ApiError;
use crate::fleet_tunnel::Bucket;
use crate::state::AppState;
use crate::tasks::create_task;

/// 풀이 이만큼(%) 차면 새 시점을 만들지 않고, 더 차면 회차를 돌지 않는다. 가득 찬 thin 풀은 이미 있는 시점까지 망가뜨린다.
const POOL_NO_POINTS: u64 = 85;
const POOL_STOP: u64 = 95;
/// 옮기는 동안 멈춤을 보는 간격
const PAUSE_POLL: Duration = Duration::from_millis(500);
/// 실패한 회차의 세션을 닫으며 운영 쪽의 답을 기다리는 시간. 답이 없으면 다음 회차가 닫는다.
const ABORT_WAIT: Duration = Duration::from_secs(3);
/// 시점들의 VM 설정을 더한 크기의 한도. Raft 기록 하나에 든다.
const MAX_SETTINGS: usize = 4 << 20;
/// 한 회차에 디스크의 이만큼(%) 넘게 바뀌면 의심하고 그 앞 시점을 지킨다.
const SUSPICIOUS: u64 = 30;
const PROTECT_SECS: u64 = 7 * 86_400;
/// 볼륨을 만들기까지
const CREATE_WAIT: Duration = Duration::from_secs(600);
/// 켜지 않은 VM을 다시 견주기까지: 견주는 데 걸린 시간의 이 배수와 이 시간 가운데 긴 것
const IDLE_FACTOR: u32 = 10;
const IDLE_MIN: Duration = Duration::from_secs(600);
/// Raft에 두는 오류·경고 글의 길이
const MAX_TEXT: usize = 500;

#[derive(Debug, Clone)]
pub struct ReplicaAgentConfig {
    pub tick: Duration,
    /// 동시에 도는 회차
    pub parallel: usize,
    /// 회차 중 아직 이 노드가 맡았는지 다시 확인하는 간격
    pub fence: Duration,
    pub qemu_nbd: PathBuf,
    /// 유닉스 소켓을 두는 곳
    pub run_dir: PathBuf,
}

impl ReplicaAgentConfig {
    pub fn new(qemu_nbd: PathBuf, run_dir: PathBuf) -> Self {
        Self {
            tick: Duration::from_secs(2),
            parallel: 4,
            fence: Duration::from_secs(10),
            qemu_nbd,
            run_dir,
        }
    }
}

/// 노드마다 하나. 그 노드가 맡은 복제의 회차를 돈다.
pub struct ReplicaAgent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl ReplicaAgent {
    pub fn spawn(
        state: Arc<AppState>,
        storage: Arc<dyn Storage>,
        config: ReplicaAgentConfig,
    ) -> Self {
        let (shutdown, rx) = oneshot::channel();
        let agent = Arc::new(Agent {
            state,
            storage,
            config,
            idle: Mutex::default(),
        });
        Self {
            shutdown,
            task: tokio::spawn(run(agent, rx)),
        }
    }

    /// 도는 회차가 다음 구역에서 멈추기를 기다린다.
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

struct Agent {
    state: Arc<AppState>,
    storage: Arc<dyn Storage>,
    config: ReplicaAgentConfig,
    /// 꺼진 VM의 마지막 견주기(복제 id별)
    idle: Mutex<HashMap<Uuid, Idle>>,
}

/// 꺼진 채 바뀌지 않은 VM은 회차마다 디스크를 다 견주지 않는다.
#[derive(Clone, Copy)]
struct Idle {
    /// 견준 때의 운영 쪽 VM revision(켜고 끄거나 되돌리면 바뀐다)
    revision: u64,
    at: Instant,
    took: Duration,
}

async fn run(agent: Arc<Agent>, mut shutdown: oneshot::Receiver<()>) {
    let mut interval = tokio::time::interval(agent.config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let (stop, stopped) = watch::channel(false);
    let mut rounds = JoinSet::new();
    let mut running = BTreeSet::new();
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = interval.tick() => {}
            Some(done) = rounds.join_next() => {
                if let Ok(id) = done {
                    running.remove(&id);
                }
                continue;
            }
        }
        // 회차가 패닉으로 끝났으면 id를 모르므로 다 끝났을 때 비운다.
        if rounds.is_empty() {
            running.clear();
        }
        let room = agent.config.parallel.saturating_sub(rounds.len());
        match agent.due(&running) {
            Ok(due) => {
                for (replica, policy, plan) in due.into_iter().take(room) {
                    running.insert(replica.id);
                    let (agent, stopped) = (agent.clone(), stopped.clone());
                    rounds.spawn(async move {
                        agent.round(&replica, &policy, &plan, stopped).await;
                        replica.id
                    });
                }
            }
            Err(e) => tracing::warn!(error = %e, "cannot read the replicas"),
        }
    }
    let _ = stop.send(true);
    while rounds.join_next().await.is_some() {}
}

impl Agent {
    /// 이제 돌 회차(오래 기다린 것부터): 복제와 그 규칙, 계획
    fn due(
        &self,
        running: &BTreeSet<Uuid>,
    ) -> Result<Vec<(VmReplica, ReplicationPolicy, RecoveryPlan)>, ClusterError> {
        let cluster = &self.state.cluster;
        let (_, mut replicas) = cluster.list::<VmReplicaSpec>()?;
        let me = cluster.id().0;
        replicas.retain(|r| r.spec.node == me && !r.spec.paused && !running.contains(&r.id));
        if replicas.is_empty() || crate::restore_hold::active(cluster) {
            return Ok(Vec::new());
        }
        replicas.sort_by_key(|r| r.status.last_try);
        let (_, plans) = cluster.list::<RecoveryPlanSpec>()?;
        let now = now();
        Ok(replicas
            .into_iter()
            .filter_map(|r| {
                let plan = plans.iter().find(|p| p.id == r.spec.plan)?;
                let policy = plan.spec.replication.clone()?;
                due(&r.status, policy.interval_secs, now).then(|| (r, policy, plan.clone()))
            })
            .collect())
    }

    async fn round(
        &self,
        replica: &VmReplica,
        policy: &ReplicationPolicy,
        plan: &RecoveryPlan,
        stop: watch::Receiver<bool>,
    ) {
        let _head = super::failover::lock(replica.id).await;
        let started = now();
        let round = Round {
            agent: self,
            id: replica.id,
            policy,
            started,
            began: Instant::now(),
            bucket: policy
                .bandwidth_mib
                .and_then(|mib| Bucket::new(u64::from(mib) << 20)),
            stop,
            checked: Mutex::new(Instant::now()),
        };
        let (error, stopped) = match round.run(plan).await {
            Ok(()) => return,
            // 맡지 않게 된 복제에는 아무것도 적지 않는다.
            Err(RoundError::Cancelled) => return,
            Err(RoundError::Retry(e)) => (e, false),
            Err(RoundError::Stop(e)) => (e, true),
        };
        let error = clip(&error);
        if replica.status.error.as_ref() != Some(&error) {
            tracing::warn!(vm = %replica.spec.vm, error = %error, "a replication round failed");
        }
        let noted = round
            .update(|s| {
                s.error = Some(error.clone());
                s.failures = s.failures.saturating_add(1);
                s.last_try = Some(started);
                if stopped {
                    s.phase = ReplicaPhase::Failed;
                }
            })
            .await;
        if let Err(e) = noted {
            tracing::warn!(vm = %replica.spec.vm, error = %e, "cannot record a failed replication round");
        }
    }
}

/// 도는 회차 하나
pub(super) struct Round<'a> {
    agent: &'a Agent,
    /// `VmReplica`의 id
    id: Uuid,
    policy: &'a ReplicationPolicy,
    /// 시작한 때(유닉스 초). 시점을 잡기 전이므로 시점의 때로 적어도 더 새것으로 보이지 않는다.
    started: u64,
    began: Instant,
    bucket: Option<Bucket>,
    stop: watch::Receiver<bool>,
    checked: Mutex<Instant>,
}

/// 이 회차가 쓸 머리 하나
struct Target<'a> {
    head: Head<'a>,
    /// 이 회차가 만들었다
    fresh: bool,
    /// 이 회차가 늘렸다
    grown: bool,
}

impl Round<'_> {
    fn cluster(&self) -> &Cluster {
        &self.agent.state.cluster
    }

    /// 이 노드가 아직 맡았으면 지금의 복제. 옮겨졌거나 멈췄거나 없어졌으면 [`RoundError::Cancelled`].
    fn replica(&self) -> Result<VmReplica, RoundError> {
        match self
            .cluster()
            .get::<VmReplicaSpec>(self.id)
            .map_err(retry)?
        {
            Some(r) if r.spec.node == self.cluster().id().0 && !r.spec.paused => Ok(r),
            _ => Err(RoundError::Cancelled),
        }
    }

    /// 계속해도 되는지. 다른 노드로 옮겨진 뒤에도 쓰면 두 노드가 같은 머리에 쓰므로, 과반수에 닿지 못해도 멈춘다. 옮기기는 노드가
    /// 오프라인이 된 뒤 [`ReplicaKeeperConfig::offline_grace`](super::keeper::ReplicaKeeperConfig)를 기다리므로 그보다 훨씬 먼저 멈춘다.
    pub async fn check(&self) -> Result<(), RoundError> {
        if *self.stop.borrow() {
            return Err(RoundError::Cancelled);
        }
        if self.checked.lock().unwrap().elapsed() < self.agent.config.fence {
            return Ok(());
        }
        self.confirm().await
    }

    async fn confirm(&self) -> Result<(), RoundError> {
        self.cluster()
            .read_index(Duration::from_secs(5))
            .await
            .map_err(retry)?;
        self.replica()?;
        *self.checked.lock().unwrap() = Instant::now();
        Ok(())
    }

    /// 복제를 멈추거나 장애 조치할 때까지 기다린다.
    pub async fn interrupted(&self) -> RoundError {
        while !*self.stop.borrow() && !matches!(self.replica(), Err(RoundError::Cancelled)) {
            tokio::time::sleep(PAUSE_POLL).await;
        }
        RoundError::Cancelled
    }

    /// 운영 쪽의 답 `f`를 기다리되, 복제를 멈추거나 장애 조치하면 곧 그만둔다.
    async fn answered<T>(
        &self,
        f: impl Future<Output = Result<T, RoundError>>,
    ) -> Result<T, RoundError> {
        tokio::select! {
            done = f => done,
            e = self.interrupted() => Err(e),
        }
    }

    /// 풀이 [`POOL_STOP`]까지 찰 때까지 기다린다.
    pub async fn filled(&self, pool: &StoragePool) -> RoundError {
        loop {
            tokio::time::sleep(self.agent.config.fence).await;
            if let Err(e @ RoundError::Retry(_)) = self.room(pool).await {
                return e;
            }
        }
    }

    /// 풀이 찬 정도(%). [`POOL_STOP`]부터는 오류다.
    async fn room(&self, pool: &StoragePool) -> Result<u64, RoundError> {
        let used = self.used_percent(pool).await?;
        match used >= POOL_STOP {
            true => Err(RoundError::Retry(format!(
                "storage pool {:?} is {used}% full; replication waits below {POOL_STOP}% so that the recovery points it holds stay intact",
                pool.name
            ))),
            false => Ok(used),
        }
    }

    /// 대역 한도가 있으면 `n`바이트를 받아도 될 때까지 기다린다.
    pub async fn pace(&self, n: usize) {
        if let Some(bucket) = &self.bucket {
            bucket.take(n).await;
        }
    }

    /// 상태를 읽어 `change`로 바꾼다. 그사이 다른 쪽이 썼으면 다시 읽는다.
    async fn update(&self, change: impl Fn(&mut VmReplicaStatus)) -> Result<(), RoundError> {
        loop {
            let replica = self.replica()?;
            let mut status = replica.status.clone();
            change(&mut status);
            let written = self
                .cluster()
                .update_status_checked::<VmReplicaSpec>(self.id, replica.revision, &status)
                .await;
            match written {
                Ok(_) => return Ok(()),
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
                Err(e) => return Err(retry(e)),
            }
        }
    }

    async fn run(&self, plan: &RecoveryPlan) -> Result<(), RoundError> {
        self.confirm().await?;
        // 머리를 기다리는 사이 장애 조치가 기준을 지웠을 수 있다.
        let replica = &self.replica()?;
        let source = &plan.spec.source;
        let remote = self
            .cluster()
            .get_by_name::<RemoteSpec>(source)
            .map_err(retry)?
            .ok_or_else(|| {
                RoundError::Stop(format!(
                    "remote {source:?} is not registered; register the source cluster again"
                ))
            })?;
        let pool = self.pool(&replica.spec.pool)?;
        self.room(&pool).await?;
        let (_, info) = self.cluster().list::<ClusterSpec>().map_err(retry)?;
        let chain = super::chain(info.first().map_or(Uuid::nil(), |c| c.id), &plan.name);
        let session = self
            .answered(self.open(&remote.spec, replica, &chain))
            .await?;
        let done = self
            .copy(&session, remote.spec.identity(), replica, &pool)
            .await;
        if let Err(e) = &done {
            tracing::debug!(vm = %replica.spec.vm, session = %session.id, error = %e, "closing the backup session of a failed round");
            let _ = tokio::time::timeout(ABORT_WAIT, session.abort()).await;
        }
        done
    }

    fn pool(&self, name: &str) -> Result<StoragePool, RoundError> {
        let pool = self
            .cluster()
            .get_by_name::<StoragePoolSpec>(name)
            .map_err(retry)?
            .ok_or_else(|| RoundError::Stop(format!("storage pool {name:?} not found")))?;
        let node = self
            .cluster()
            .get::<NodeSpec>(self.cluster().id().0)
            .map_err(retry)?;
        match node.is_some_and(|n| pool_usable_on(&pool, &n)) {
            true => Ok(pool),
            false => Err(RoundError::Retry(format!(
                "storage pool {name:?} is not ready on this node"
            ))),
        }
    }

    async fn used_percent(&self, pool: &StoragePool) -> Result<u64, RoundError> {
        let c = self.agent.storage.capacity(pool).await.map_err(retry)?;
        let used = c.total_bytes.saturating_sub(c.available_bytes);
        Ok(u64::try_from(u128::from(used) * 100 / u128::from(c.total_bytes.max(1))).unwrap_or(100))
    }

    /// 앞 회차가 commit한 세션부터 이어 본다. commit했는지 모르는 것(`pending`)이 기준이 되지 않으면 그 앞 것으로 다시 연다.
    async fn open(
        &self,
        remote: &RemoteSpec,
        replica: &VmReplica,
        chain: &str,
    ) -> Result<SourceSession, RoundError> {
        let status = &replica.status;
        let mut want = Want {
            vm: &replica.spec.vm,
            known: status.source_vm,
            since: status.pending.or(status.checkpoint),
            chain,
            quiesce: self.policy.quiesce,
        };
        let session = SourceSession::open(remote, &want).await?;
        if session.info.incremental || status.pending.is_none() || status.checkpoint.is_none() {
            return Ok(session);
        }
        session.close().await?;
        want.since = status.checkpoint;
        SourceSession::open(remote, &want).await
    }

    async fn copy(
        &self,
        session: &SourceSession,
        source_ca: &str,
        replica: &VmReplica,
        pool: &StoragePool,
    ) -> Result<(), RoundError> {
        let info = &session.info;
        let mut warnings: Vec<String> = info.warning.iter().cloned().collect();
        let encrypted = info.disks.iter().any(|d| d.encrypted);
        warnings.extend(self.take_over(info).await?);
        let mut targets = Vec::new();
        for d in &info.disks {
            let target = self
                .target(pool, Some(d.volume_id), d.size, d.encrypted)
                .await?;
            targets.push(target);
        }
        let settings = local_settings(session, &targets);
        check_settings(&replica.status, &settings)?;
        // 켜진 적 없이 그대로인 꺼진 VM은 다시 견주지 않는다. 장애 조치하다 만 머리는 되돌아가 있을 수 있다.
        let stopped = info.checkpoint.is_none();
        let known = self.agent.idle.lock().unwrap().get(&self.id).copied();
        let same = stopped
            && replica.status.failover.is_none()
            && known.is_some_and(|k| {
                session.revision == Some(k.revision)
                    && k.at.elapsed() < (k.took * IDLE_FACTOR).max(IDLE_MIN)
            });
        let (mut changed, mut received, mut size) = (0, 0, 0);
        for (i, t) in targets.iter().enumerate() {
            size += session.size(i);
            let zeroed = self.reads_zero(pool, &t.head.volume).await?;
            let mode = match (t.fresh, t.grown) {
                (true, _) if zeroed => Mode::Seed,
                (false, false) if same => continue,
                (false, grown) if info.incremental && (!grown || zeroed) => Mode::Changed,
                _ => Mode::Compare,
            };
            let done = t.head.sync(self, session, i, mode).await?;
            received += done.received;
            // 처음 채우는 것은 바뀐 것이 아니다. 시점이 생긴 뒤의 새 디스크는 앞 시점과 다른 내용이다.
            if !t.fresh || !replica.status.points.is_empty() {
                changed += done.changed;
            }
        }
        if !info.firmware.is_empty() {
            let blob = self.answered(firmware(session)).await?;
            let target = self
                .target(pool, None, blob.len() as u64, encrypted)
                .await?;
            target.head.write(&blob).await?;
            targets.push(target);
        }
        if session
            .settings
            .get("encryption")
            .is_some_and(|e| !e.is_null())
            && !info.firmware.iter().any(|f| f == "tpm")
        {
            warnings.push(
                "the vTPM state is locked with a key of the source cluster and is not replicated; have the recovery key of the guest's disk encryption at hand"
                    .into(),
            );
        }

        self.confirm().await?;
        let used = self.room(pool).await?;
        let point = match used >= POOL_NO_POINTS {
            true => {
                warnings.push(format!(
                    "storage pool {:?} is {used}% full; the replica is updated but no new recovery point is made at {POOL_NO_POINTS}% or more",
                    pool.name
                ));
                None
            }
            false => {
                // 세션의 id는 운영 쪽이 준 것이므로 이 클러스터의 스냅샷에 쓰지 않는다.
                let id = Uuid::now_v7();
                self.snapshot(id, &targets).await?;
                Some(ReplicaPoint {
                    id,
                    at: self.started,
                    consistency: info.consistency,
                    source_stopped: session.stopped,
                    changed_bytes: changed,
                    settings: settings_key(&settings),
                    // 첫 시점은 견줄 앞 시점이 없다(되돌리기는 옛 디스크를 많이 덮어쓴다).
                    suspicious: !replica.status.points.is_empty()
                        && u128::from(changed) * 100 > u128::from(size) * u128::from(SUSPICIOUS),
                    keep_until: None,
                })
            }
        };
        // commit보다 먼저 적는다: 여기서 운영 쪽을 잃어도 방금 만든 시점은 남는다.
        self.update(|s| {
            s.source_vm = Some(session.vm);
            s.source_ca = Some(source_ca.into());
            s.pending = info.checkpoint;
            if let Some(p) = &point {
                if p.suspicious {
                    protect_last(&mut s.points, self.started, PROTECT_SECS);
                }
                if let Some(after) = session.distrust_after {
                    protect_before(&mut s.points, after, self.started + PROTECT_SECS);
                }
                s.settings.insert(p.settings.clone(), settings.clone());
                s.points.push(p.clone());
            }
        })
        .await?;
        self.answered(session.commit()).await?;
        if stopped
            && let Some(revision) = session.revision
            && !same
        {
            let took = self.began.elapsed();
            let idle = Idle {
                revision,
                at: Instant::now(),
                took,
            };
            self.agent.idle.lock().unwrap().insert(self.id, idle);
        }
        let warning = (!warnings.is_empty()).then(|| clip(&warnings.join("; ")));
        let used_points = self.used_points()?;
        self.update(|s| {
            // 꺼진 VM의 세션은 기준을 남기지 않는다. 앞 기준이 살아 있으면 그 뒤 바뀐 것을 다 알려 주므로 그대로 쓴다.
            if info.checkpoint.is_some() {
                s.checkpoint = info.checkpoint;
            }
            s.pending = None;
            let old = expired(&s.points, &self.policy.keep, &used_points, now());
            s.points.retain(|p| !old.contains(&p.id));
            let used: BTreeSet<&String> = s.points.iter().map(|p| &p.settings).collect();
            s.settings.retain(|k, _| used.contains(k));
            s.phase = match s.points.is_empty() {
                true => ReplicaPhase::Seeding,
                false => ReplicaPhase::Ready,
            };
            s.failover = None;
            s.error = None;
            s.warning = warning.clone();
            s.failures = 0;
            // 도는 사이 다시 부른 것은 이 회차가 대신하지 못한다: 곧 한 번 더 돈다.
            if s.last_try.is_some() || replica.status.last_try.is_none() {
                s.last_try = Some(self.started);
            }
            s.last_secs = Some(self.began.elapsed().as_secs());
            s.last_bytes = Some(received);
            s.full_reason = info.full_reason.as_deref().map(clip);
        })
        .await?;
        let heads: Vec<Uuid> = targets.iter().map(|t| t.head.volume.id).collect();
        if let Err(e) = self.sweep(pool, &heads).await {
            tracing::warn!(error = %e, "cannot remove old recovery points of a replica");
        }
        Ok(())
    }

    /// 이 계획의 도는 시험·장애 조치가 고른 시점들
    fn used_points(&self) -> Result<Vec<Uuid>, RoundError> {
        let plan = self.replica()?.spec.plan;
        let (_, runs) = self.cluster().list::<DrRunSpec>().map_err(retry)?;
        let running = runs
            .iter()
            .filter(|r| r.spec.plan == plan && !r.status.state.is_finished());
        let steps = running.flat_map(|r| &r.status.steps);
        Ok(steps.filter_map(|s| s.backup_id).collect())
    }

    /// 되돌리기의 첫 회차: 옛 VM의 디스크를 머리로 적고, 그 VM을 지운 다음에야 복제의 볼륨으로 삼는다. 어디서 끊겨도 디스크는 VM의 것이거나
    /// 복제의 것이고, VM이 있는 동안은 쓰지 않는다. 맞는 디스크가 없으면 VM을 두고 처음부터 받는다(그 까닭을 돌려준다).
    async fn take_over(&self, info: &DataInfo) -> Result<Option<String>, RoundError> {
        let cluster = self.cluster();
        let replica = self.replica()?;
        let Some(old) = replica.spec.reuse else {
            return Ok(None);
        };
        let mut warning = None;
        if let Some(vm) = cluster.get::<VmSpec>(old).map_err(retry)? {
            let refused = |e: ApiError| {
                RoundError::Stop(format!(
                    "cannot take over the disks of VM {:?} on this cluster: {}",
                    vm.name, e.message
                ))
            };
            let disks = super::reuse::disks(cluster, &vm).map_err(retry)?;
            let heads = super::reuse::heads(&disks, &info.disks, &replica.spec.pool, self.id);
            if heads.is_empty() {
                // 앞서 적다 만 짝이 있으면 VM이 쓰는 디스크를 가리킨다.
                super::failover::update_spec(cluster, self.id, |s| s.volumes.clear())
                    .await
                    .map_err(retry)?;
                warning = Some(format!(
                    "no disk of VM {:?} on this cluster fits the source, so everything is copied; delete that VM before a failover",
                    vm.name
                ));
            } else {
                super::failover::check_overwritable(&self.agent.state, &vm).map_err(refused)?;
                super::failover::update_spec(cluster, self.id, |s| s.volumes = heads.clone())
                    .await
                    .map_err(retry)?;
                tracing::info!(vm = %vm.name, "deleting the old VM; its disks receive the replica");
                super::failover::delete_overwritten(&self.agent.state, &vm)
                    .await
                    .map_err(refused)?;
            }
        }
        for d in &self.replica()?.spec.volumes {
            let Some(mut v) = self.volume(d.volume)? else {
                continue;
            };
            let mut mark = async |replica_of| {
                v.spec.replica_of = replica_of;
                let written = cluster.update_spec(v.id, None, v.labels.clone(), &v.spec);
                written.await.map(drop).map_err(retry)
            };
            // 표시한 뒤에는 VM에 붙일 수 없으므로, 그 전에 붙였는지는 표시하고 본다.
            mark(Some(self.id)).await?;
            self.confirm().await?;
            let (_, vms) = cluster.list::<VmSpec>().map_err(retry)?;
            let name = self.volume(d.volume)?.map(|v| v.name).unwrap_or_default();
            let used = |vm: &&Vm| vm.spec.disks.iter().any(|disk| disk.volume == name);
            if let Some(vm) = vms.iter().find(used) {
                mark(None).await?;
                return Err(RoundError::Stop(format!(
                    "volume {name:?} is attached to VM {:?} now; detach it to continue",
                    vm.name
                )));
            }
        }
        super::failover::update_spec(cluster, self.id, |s| s.reuse = None)
            .await
            .map_err(retry)?;
        Ok(warning)
    }

    /// 새로 만들었거나 늘린 곳이 0으로 읽히는지. LUKS raw 볼륨은 쓰지 않은 곳을 풀어 읽으므로 0이 아니다.
    async fn reads_zero(&self, pool: &StoragePool, volume: &Volume) -> Result<bool, RoundError> {
        if volume.spec.encryption.is_some() && volume.spec.format == ImageFormat::Raw {
            return Ok(false);
        }
        self.agent
            .storage
            .target_reads_zero(pool)
            .await
            .map_err(retry)
    }

    /// 운영 쪽 볼륨 `source`(없으면 펌웨어 상태)의 머리. 없으면 만들고 `size`보다 작으면 늘린다.
    async fn target<'s>(
        &'s self,
        pool: &'s StoragePool,
        source: Option<Uuid>,
        size: u64,
        encrypted: bool,
    ) -> Result<Target<'s>, RoundError> {
        let size = size.next_multiple_of(1 << 20);
        let id = self.volume_id(source, encrypted).await?;
        let (mut volume, fresh) = match self.volume(id)? {
            Some(v) if v.status.phase == VolumePhase::Ready => (v, false),
            _ => {
                self.fits(pool, size).await?;
                (self.create(pool, id, size, encrypted).await?, true)
            }
        };
        let grown = volume.spec.size_bytes < size;
        if grown {
            self.fits(pool, size - volume.spec.size_bytes).await?;
            volume = self.grow(pool, volume, size).await?;
        }
        let keys = self.agent.state.keys.as_ref();
        let key = orbivisor_reconciler::resolve::volume_secret(Some(keys as _), &volume)
            .map_err(retry)?;
        let storage = self.agent.storage.as_ref();
        if !storage.supports_snapshots(pool, volume.spec.format) {
            return Err(RoundError::Stop(format!(
                "storage pool {:?} cannot keep recovery points; choose another pool for the plan",
                pool.name
            )));
        }
        Ok(Target {
            head: Head {
                storage,
                qemu_nbd: &self.agent.config.qemu_nbd,
                socket: self
                    .agent
                    .config
                    .run_dir
                    .join(format!("drr-{}.sock", id.simple())),
                pool,
                volume,
                key,
            },
            fresh,
            grown,
        })
    }

    /// 볼륨이 만들 때 크기만큼 차지하는 풀에서 `bytes`를 더 잡아도 [`POOL_STOP`]을 넘지 않는지. 크기는 운영 쪽이 정하므로 풀을 가득
    /// 채울 수 있다. 쓴 만큼만 차지하는 풀은 옮기는 동안 본다([`Self::filled`]).
    async fn fits(&self, pool: &StoragePool, bytes: u64) -> Result<(), RoundError> {
        if !matches!(pool.spec.backend, PoolBackend::LvmShared { .. }) {
            return Ok(());
        }
        let c = self.agent.storage.capacity(pool).await.map_err(retry)?;
        let spare = c.total_bytes / 100 * (100 - POOL_STOP);
        match c.available_bytes >= bytes.saturating_add(spare) {
            true => Ok(()),
            false => Err(RoundError::Retry(format!(
                "storage pool {:?} has {} MiB free, too little for {} MiB more; add space or choose another pool for the plan",
                pool.name,
                c.available_bytes >> 20,
                bytes >> 20
            ))),
        }
    }

    fn volume(&self, id: Uuid) -> Result<Option<Volume>, RoundError> {
        self.cluster().get::<VolumeSpec>(id).map_err(retry)
    }

    /// 머리의 볼륨 id. 볼륨을 만들기 전에 복제에 적으므로, 만들다 끊겨도 다음 회차가 같은 것을 이어 만든다. 운영 쪽이 나중에
    /// 암호화했으면(`encrypted`) 암호화하지 않은 머리는 쓰지 않는다. 그것은 담은 시점이 다 지나면 치워진다.
    async fn volume_id(&self, source: Option<Uuid>, encrypted: bool) -> Result<Uuid, RoundError> {
        loop {
            let replica = self.replica()?;
            for d in replica.spec.volumes.iter().filter(|d| d.source == source) {
                let plain = self.volume(d.volume)?;
                if !encrypted || plain.is_none_or(|v| v.spec.encryption.is_some()) {
                    return Ok(d.volume);
                }
            }
            let mut spec = replica.spec.clone();
            spec.volumes.push(ReplicaDisk {
                source,
                volume: Uuid::now_v7(),
            });
            self.set_spec(&replica, &spec).await?;
        }
    }

    /// 그사이 바뀌었으면 아무것도 하지 않는다(부르는 쪽이 다시 읽는다).
    async fn set_spec(&self, replica: &VmReplica, spec: &VmReplicaSpec) -> Result<(), RoundError> {
        let written = self
            .cluster()
            .update_spec(
                self.id,
                Some(replica.revision),
                replica.labels.clone(),
                spec,
            )
            .await;
        match written {
            Ok(_) | Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => Ok(()),
            Err(e) => Err(retry(e)),
        }
    }

    async fn create(
        &self,
        pool: &StoragePool,
        id: Uuid,
        size: u64,
        encrypted: bool,
    ) -> Result<Volume, RoundError> {
        let state = &self.agent.state;
        if self.volume(id)?.is_none() {
            let encryption = match encrypted {
                false => None,
                true => {
                    let provider = crate::encryption::provider(state, "").map_err(|_| {
                        RoundError::Stop(
                            "the disks of this VM are encrypted; set up a default key provider on this cluster first".into(),
                        )
                    })?;
                    let key = crate::encryption::fresh(state, &provider, id, Purpose::Disk).await;
                    Some(key.map_err(|e| RoundError::Retry(e.message))?)
                }
            };
            let vm: String = self.replica()?.spec.vm.chars().take(40).collect();
            let mut volume: Volume = Resource::new(
                format!("{vm}-dr-{}", &id.simple().to_string()[20..]),
                VolumeSpec {
                    pool: pool.name.clone(),
                    size_bytes: size,
                    format: crate::volumes::pool_default(&state.cluster, pool).map_err(retry)?,
                    content: Default::default(),
                    base: None,
                    encryption,
                    shared: false,
                    replica_of: Some(self.id),
                },
            );
            volume.id = id;
            volume.status.node = Some(state.cluster.id().0);
            state.cluster.create(&volume).await.map_err(retry)?;
        }
        let me = self.cluster().id().0;
        let task = create_task(self.cluster(), TaskOp::VolumeCreate, id, me)
            .await
            .map_err(|e| RoundError::Retry(e.message))?;
        let until = Instant::now() + CREATE_WAIT;
        loop {
            if let Some(v) = self.volume(id)?
                && v.status.phase == VolumePhase::Ready
            {
                return Ok(v);
            }
            let now = self.cluster().get::<TaskSpec>(task.id).map_err(retry)?;
            if now.is_none_or(|t| t.status.state.is_finished() && t.status.error.is_some())
                || Instant::now() > until
            {
                return Err(RoundError::Retry(format!(
                    "cannot create a replica volume in storage pool {:?}; see task {}",
                    pool.name, task.id
                )));
            }
            self.check().await?;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn grow(
        &self,
        pool: &StoragePool,
        volume: Volume,
        size: u64,
    ) -> Result<Volume, RoundError> {
        let failed =
            |e: String| RoundError::Retry(format!("cannot grow volume {:?}: {e}", volume.name));
        let storage = &self.agent.storage;
        let (id, format) = (volume.id, volume.spec.format);
        storage
            .resize_volume(pool, id, format, size)
            .await
            .map_err(|e| failed(e.to_string()))?;
        let mut volume = volume.clone();
        volume.spec.size_bytes = storage
            .volume_info(pool, id, format)
            .await
            .map_or(size, |i| i.virtual_bytes);
        self.cluster()
            .update_spec(id, None, volume.labels.clone(), &volume.spec)
            .await
            .map_err(|e| failed(e.to_string()))?;
        Ok(volume)
    }

    /// 모든 머리에 시점 `id`의 스냅샷을 찍는다. 하나라도 찍지 못하면 찍은 것을 지운다.
    async fn snapshot(&self, id: Uuid, targets: &[Target<'_>]) -> Result<(), RoundError> {
        let (storage, tag) = (&self.agent.storage, point_tag(id));
        for (i, t) in targets.iter().enumerate() {
            let (pool, v) = (t.head.pool, &t.head.volume);
            let made = storage
                .snapshot_create(pool, v.id, v.spec.format, &tag)
                .await;
            let Err(e) = made else { continue };
            for t in &targets[..=i] {
                let v = &t.head.volume;
                let gone = storage
                    .snapshot_delete(pool, v.id, v.spec.format, &tag)
                    .await;
                if let Err(e) = gone {
                    tracing::warn!(volume = %v.name, error = %e, "cannot remove an unfinished recovery point");
                }
            }
            return Err(RoundError::Retry(format!(
                "cannot take a snapshot of volume {:?}: {e}",
                v.name
            )));
        }
        Ok(())
    }

    /// 시점에 없는 스냅샷(지난 시점, 끊긴 회차, 옛 VM의 백업 기준)을 지운다. 이 회차의 머리(`heads`)가 아닌 볼륨(운영 쪽에서 뺀 디스크)은 담은
    /// 시점이 다 지났을 때 복제에서 빼고, 그 볼륨은 리더가 치운다([`super::keeper`]).
    async fn sweep(&self, pool: &StoragePool, heads: &[Uuid]) -> Result<(), RoundError> {
        let storage = &self.agent.storage;
        let replica = self.replica()?;
        let mut spec = replica.spec.clone();
        for d in &replica.spec.volumes {
            let Some(v) = self.volume(d.volume)? else {
                continue;
            };
            let tags = storage.snapshot_tags(pool, v.id, v.spec.format).await;
            let mut points = 0;
            for tag in tags.map_err(retry)? {
                let point = parse_point_tag(&tag);
                if replica.status.points.iter().any(|p| Some(p.id) == point) {
                    points += 1;
                    continue;
                }
                // 넘겨받은 디스크에는 옛 VM의 백업 기준이 남아 있다. 머리로는 백업 세션을 열지 못하므로 쓰는 곳이 없다.
                if point.is_none() && parse_checkpoint(&tag).is_none() {
                    continue;
                }
                storage
                    .snapshot_delete(pool, v.id, v.spec.format, &tag)
                    .await
                    .map_err(retry)?;
            }
            if points == 0 && !heads.contains(&d.volume) {
                spec.volumes.retain(|other| other.volume != d.volume);
            }
        }
        match spec == replica.spec {
            true => Ok(()),
            false => self.set_spec(&replica, &spec).await,
        }
    }
}

/// 펌웨어 볼륨의 내용: `[머리 길이 u64 LE][머리 JSON: [[이름, 길이], …]][내용 …]`
async fn firmware(session: &SourceSession) -> Result<Zeroizing<Vec<u8>>, RoundError> {
    let mut files = Vec::new();
    for name in &session.info.firmware {
        files.push((name, session.firmware(name).await?));
    }
    let head: Vec<(&String, usize)> = files.iter().map(|(n, b)| (*n, b.len())).collect();
    let head = serde_json::to_vec(&head).map_err(retry)?;
    let len = 8 + head.len() + files.iter().map(|(_, b)| b.len()).sum::<usize>();
    // 다시 잡으며 비밀을 남기지 않게 한 번에 잡는다.
    let mut out = Zeroizing::new(Vec::with_capacity(len));
    out.extend((head.len() as u64).to_le_bytes());
    out.extend(head);
    for (_, bytes) in &files {
        out.extend_from_slice(bytes);
    }
    Ok(out)
}

/// 시점에 남길 VM 설정: 디스크의 볼륨 이름을 이 클러스터의 머리로 바꾼다.
fn local_settings(session: &SourceSession, targets: &[Target<'_>]) -> serde_json::Value {
    let mut settings = session.settings.clone();
    let disks = settings.get_mut("disks").and_then(|d| d.as_array_mut());
    for disk in disks.into_iter().flatten() {
        let Some(volume) = disk.get_mut("volume") else {
            continue;
        };
        let at = session.info.disks.iter().position(|d| *volume == d.volume);
        if let Some(t) = at.and_then(|i| targets.get(i)) {
            *volume = t.head.volume.name.clone().into();
        }
    }
    settings
}

/// 시점들의 VM 설정에 `new`를 더해도 [`MAX_SETTINGS`]를 넘지 않는지. 운영 쪽이 회차마다 설정을 바꾸면 끝없이 는다.
fn check_settings(status: &VmReplicaStatus, new: &serde_json::Value) -> Result<(), RoundError> {
    if status.settings.contains_key(&settings_key(new)) {
        return Ok(());
    }
    let kept = status.settings.values().chain([new]);
    match kept.map(|s| s.to_string().len()).sum::<usize>() > MAX_SETTINGS {
        true => Err(RoundError::Stop(format!(
            "the recovery points already hold {} MiB of different VM settings, so no new point is made; if the source VM is meant to change this often, remove it from the plan and add it again",
            MAX_SETTINGS >> 20
        ))),
        false => Ok(()),
    }
}

/// VM 설정의 열쇠. 같은 설정은 한 번만 둔다.
fn settings_key(settings: &serde_json::Value) -> String {
    hex::encode(&Sha256::digest(settings.to_string())[..8])
}

fn retry(e: impl std::fmt::Display) -> RoundError {
    RoundError::Retry(e.to_string())
}

/// 운영 쪽이 준 글이 섞이므로 길이를 막고 제어 문자를 뺀다.
fn clip(text: &str) -> String {
    let text = text.chars().map(|c| if c.is_control() { ' ' } else { c });
    text.take(MAX_TEXT).collect()
}
