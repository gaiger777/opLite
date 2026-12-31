//! 노드의 반복 작업(계획 203 §3·§4): 이 노드에서 도는 VM의 1분 쓰기를 보고 의심되면 사건을 연다. 사건이 막으라는 VM은 틱마다 다시
//! 맞춘다(그사이 단 NIC도 막히게).
//!
//! 배운 평소는 이 노드의 파일 하나에 둔다. 처음 보는 VM이면 다른 노드에 물어 가장 새것을 이어받으므로, VM이 옮겨 다녀도 배움이
//! 처음부터 다시 시작되지 않는다.

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orbivisor_cluster::types::{NodeId, Rejection};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::DiskCounters;
use orbivisor_peer::{WriteWatchReply, WriteWatchRequest, WriteWatchSource};
use orbivisor_types::guest_tools::clip;
use orbivisor_types::node::{NodeSpec, RANSOMWARE_GUARD};
use orbivisor_types::ransomware::writes::{
    DecoyWatch, Minute, QUIET_BYTES, WatchRecord, WriteGuard,
};
use orbivisor_types::ransomware::{
    CanarySignal, Evidence, MAX_REASON, RansomwareIncident, RansomwareIncidentSpec,
    RansomwareIncidentStatus, RansomwarePolicy, RansomwarePolicySpec, policy_for, restraint,
    tolerated,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use tokio::sync::{Mutex as AsyncMutex, Semaphore, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

use crate::backups::now;
use crate::cluster::missing_feature;
use crate::state::AppState;

/// 다른 노드에 평소를 묻는 시간
const ASK_TIMEOUT: Duration = Duration::from_secs(3);
/// 사건을 적기 전에 이 노드의 목록이 최신이 되기를 기다리는 시간
const READ_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct RansomwareWatchConfig {
    pub tick: Duration,
    /// 한 VM을 보는 간격. 판정의 한도가 1분에 쓴 양이므로 시험에서만 바꾼다.
    pub period: Duration,
    /// 미끼 파일을 보는 간격
    pub decoy_period: Duration,
    /// 표본을 위해 새로 쓴 곳을 모으는 시간
    pub window: Duration,
    /// 동시에 읽는 표본
    pub parallel: usize,
    /// 배운 것을 파일에 쓰는 간격
    pub save: Duration,
}

impl Default for RansomwareWatchConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(5),
            period: Duration::from_secs(60),
            decoy_period: Duration::from_secs(10),
            window: Duration::from_secs(5),
            parallel: 8,
            save: Duration::from_secs(600),
        }
    }
}

/// VM들의 쓰기를 보고 배운 것
pub struct WriteWatchBook {
    path: PathBuf,
    vms: Mutex<HashMap<Uuid, Watched>>,
}

#[derive(Default)]
struct Watched {
    guard: WriteGuard,
    /// 마지막으로 본 시각(유닉스 초)
    at: u64,
    /// 이 노드에서 지금 도는 QEMU의 마지막 계수. 처음 보거나 다시 켰거나 옮겨 왔으면 없다.
    last: Option<(Instant, DiskCounters)>,
    /// 이 노드에 온 뒤로 다른 노드에 평소를 물었는가
    met: bool,
    /// 의심스럽거나 재지 못한 쓰기가 이어지기 시작한 시각(유닉스 초)
    suspicious_since: Option<u64>,
    /// 의심스러운 쓰기가 시작되기 전에 게스트 에이전트가 포트를 열고 있었는가
    agent_open: Option<bool>,
    decoys: Option<DecoyWatch>,
    /// 게스트에 둔 미끼가 있다(지금 에이전트가 답하지 않더라도).
    decoys_left: bool,
    /// 미끼가 모두 온전했던 마지막 시각(유닉스 초)
    decoys_intact_at: Option<u64>,
    /// 미끼를 마지막으로 본 때
    decoys_at: Option<Instant>,
}

impl Watched {
    fn from_record(r: WatchRecord) -> Self {
        Self {
            guard: WriteGuard::new(r.baseline),
            at: r.at,
            decoys: r.decoys,
            decoys_left: r.decoys_left,
            decoys_intact_at: r.decoys_intact_at,
            ..Self::default()
        }
    }
}

impl WriteWatchBook {
    /// 앞서 배운 것을 읽어 연다. 읽을 수 없으면 처음부터 배운다.
    pub fn open(path: PathBuf) -> Self {
        let records: Vec<WatchRecord> = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|e| {
                tracing::warn!(path = %path.display(), error = %e, "cannot read what was learned about disk writes; learning again");
                Vec::new()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "cannot read what was learned about disk writes; learning again");
                Vec::new()
            }
        };
        let vms = (records.into_iter())
            .map(|r| (r.vm, Watched::from_record(r)))
            .collect();
        Self {
            path,
            vms: Mutex::new(vms),
        }
    }

    pub fn records(&self) -> Vec<WatchRecord> {
        let vms = self.vms.lock().unwrap();
        vms.iter()
            .map(|(vm, w)| WatchRecord {
                vm: *vm,
                at: w.at,
                watch: w.guard.watch(),
                baseline: w.guard.baseline().clone(),
                decoys: w.decoys.clone(),
                decoys_left: w.decoys_left,
                decoys_intact_at: w.decoys_intact_at,
            })
            .collect()
    }

    /// 더 새로 배운 것이면 이어받는다.
    fn take_over(&self, record: WatchRecord) {
        let mut vms = self.vms.lock().unwrap();
        let known = vms.entry(record.vm).or_default();
        if record.at > known.at {
            *known = Watched::from_record(record);
        }
    }

    /// 지금 계수를 넣고 앞의 계수와의 차이(쓴 양, 읽은 양)를 돌려준다. 표본이 밀려 `period`보다 오래 지났으면 `period` 동안의 양으로
    /// 줄인다. 앞의 것이 없거나 계수가 다시 시작했으면 None이다.
    fn count(
        &self,
        vm: Uuid,
        at: Instant,
        now: DiskCounters,
        period: Duration,
    ) -> Option<(u64, u64)> {
        let mut vms = self.vms.lock().unwrap();
        let watched = vms.entry(vm).or_default();
        let since = |(before, last): (Instant, DiskCounters)| {
            let share = match at.saturating_duration_since(before) {
                passed if passed > period => period.as_secs_f64() / passed.as_secs_f64(),
                _ => 1.0,
            };
            let written = now.wr_bytes.checked_sub(last.wr_bytes)?;
            let read = now.rd_bytes.checked_sub(last.rd_bytes)?;
            Some((
                (written as f64 * share) as u64,
                (read as f64 * share) as u64,
            ))
        };
        let passed = watched.last.replace((at, now)).and_then(since);
        if passed.is_none() {
            watched.agent_open = None;
        }
        passed
    }

    /// 지운 VM의 것은 버리고 파일에 쓴다.
    fn save(&self, cluster: &Cluster) {
        let Ok((_, vms)) = cluster.list::<VmSpec>() else {
            return;
        };
        let alive: BTreeSet<Uuid> = vms.iter().map(|vm| vm.id).collect();
        self.vms.lock().unwrap().retain(|id, _| alive.contains(id));
        let written = serde_json::to_vec(&self.records())
            .map_err(std::io::Error::from)
            .and_then(|raw| replace(&self.path, &raw));
        if let Err(e) = written {
            tracing::warn!(path = %self.path.display(), error = %e, "cannot save what was learned about disk writes");
        }
    }
}

fn replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)
}

impl WriteWatchSource for WriteWatchBook {
    fn read(&self, request: &WriteWatchRequest) -> WriteWatchReply {
        let mut records = self.records();
        if !request.vms.is_empty() {
            records.retain(|r| request.vms.contains(&r.vm));
        }
        WriteWatchReply { records }
    }
}

/// 노드마다 하나
pub struct RansomwareWatch {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl RansomwareWatch {
    pub fn spawn(
        state: Arc<AppState>,
        book: Arc<WriteWatchBook>,
        config: RansomwareWatchConfig,
    ) -> Self {
        let (shutdown, rx) = oneshot::channel();
        let watch = Arc::new(Watch {
            samples: Semaphore::new(config.parallel),
            reports: AsyncMutex::default(),
            state,
            book,
            config,
        });
        Self {
            shutdown,
            task: tokio::spawn(run(watch, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

struct Watch {
    state: Arc<AppState>,
    book: Arc<WriteWatchBook>,
    config: RansomwareWatchConfig,
    samples: Semaphore,
    /// 쓰기와 미끼의 신호가 함께 와도 VM의 사건을 하나만 열게 한다.
    reports: AsyncMutex<()>,
}

async fn run(watch: Arc<Watch>, mut shutdown: oneshot::Receiver<()>) {
    let mut interval = tokio::time::interval(watch.config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut looks: JoinSet<(Uuid, Sign)> = JoinSet::new();
    let mut busy = BTreeSet::new();
    let mut saved = Instant::now();
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = interval.tick() => {}
            Some(done) = looks.join_next() => {
                if let Ok(key) = done {
                    busy.remove(&key);
                }
                continue;
            }
        }
        // 패닉으로 끝난 것은 id를 모르므로 다 끝났을 때 비운다.
        if looks.is_empty() {
            busy.clear();
        }
        let due = tokio::select! {
            _ = &mut shutdown => break,
            due = Box::pin(watch.tick()) => due,
        };
        match due {
            Ok(due) => {
                for look in due {
                    let key = (look.vm.id, look.sign);
                    if busy.insert(key) {
                        let watch = watch.clone();
                        looks.spawn(async move {
                            match look.sign {
                                Sign::Writes => watch.look(&look).await,
                                Sign::Decoys => watch.check_decoys(&look).await,
                            }
                            key
                        });
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "cannot watch the VMs for ransomware"),
        }
        if saved.elapsed() >= watch.config.save {
            watch.book.save(&watch.state.cluster);
            saved = Instant::now();
        }
    }
    looks.shutdown().await;
    watch.book.save(&watch.state.cluster);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sign {
    Writes,
    Decoys,
}

/// 이제 볼 VM 하나와 볼 것
#[derive(Clone)]
struct Look {
    sign: Sign,
    vm: Vm,
    /// 미끼를 치우기만 할 때는 없다.
    policy: Option<RansomwarePolicy>,
    tolerated: u64,
    /// 이 VM의 마지막 사건을 닫은 시각([`last_closed`])
    epoch: u64,
}

impl Watch {
    async fn tick(&self) -> Result<Vec<Look>, ClusterError> {
        let cluster = &self.state.cluster;
        if !missing_feature(cluster, RANSOMWARE_GUARD)?.is_empty() {
            return Ok(Vec::new());
        }
        let me = cluster.id().0;
        let (_, mut vms) = cluster.list::<VmSpec>()?;
        vms.retain(|vm| {
            vm.status.node == Some(me)
                && matches!(vm.status.phase, VmPhase::Running | VmPhase::Migrating)
                && vm.spec.container.is_none()
        });
        let (_, incidents) = cluster.list::<RansomwareIncidentSpec>()?;
        for vm in &vms {
            self.contain(vm, &incidents).await;
        }
        // 보내는 동안에는 NBD와 비트맵을 마이그레이션이 쓰므로 막기만 한다.
        vms.retain(|vm| vm.status.phase == VmPhase::Running);
        let (_, policies) = cluster.list::<RansomwarePolicySpec>()?;
        let now = now();
        let looks: Vec<Look> = (vms.into_iter())
            .map(|vm| Look {
                sign: Sign::Writes,
                policy: policy_for(&policies, &vm).cloned(),
                tolerated: tolerated(&incidents, vm.id, now),
                epoch: last_closed(&incidents, vm.id),
                vm,
            })
            .collect();
        self.meet(&looks).await?;
        let vms = self.book.vms.lock().unwrap();
        let mut due = Vec::new();
        for look in looks {
            let watched = vms.get(&look.vm.id);
            let passed =
                |at: Option<Instant>, period: Duration| at.is_none_or(|at| at.elapsed() >= period);
            let decoys = look.policy.as_ref().is_some_and(|p| p.spec.canary);
            if (decoys || watched.is_some_and(|w| w.decoys_left))
                && passed(watched.and_then(|w| w.decoys_at), self.config.decoy_period)
            {
                due.push(Look {
                    sign: Sign::Decoys,
                    ..look.clone()
                });
            }
            let last = watched.and_then(|w| w.last.as_ref()).map(|(at, _)| *at);
            // FT는 두 쪽의 블록 장치가 같아야 하므로 표본을 뜨지 않는다.
            if look.policy.is_some()
                && look.vm.spec.ft.is_none()
                && passed(last, self.config.period)
            {
                due.push(look);
            }
        }
        Ok(due)
    }

    /// 이 노드에서 처음 보는 VM의 평소를 다른 노드에서 이어받는다. 한 번만 묻고, 답하지 않은 노드의 것은 다시 배운다. 여기를 떠난 VM은
    /// 다시 오면 처음 보는 것이 된다.
    async fn meet(&self, looks: &[Look]) -> Result<(), ClusterError> {
        let new: Vec<Uuid> = {
            let here: BTreeSet<Uuid> = looks.iter().map(|l| l.vm.id).collect();
            let mut vms = self.book.vms.lock().unwrap();
            for (id, watched) in vms.iter_mut() {
                if !here.contains(id) {
                    watched.last = None;
                    watched.decoys_at = None;
                    watched.met = false;
                }
            }
            here.into_iter()
                .filter(|id| !vms.get(id).is_some_and(|w| w.met))
                .collect()
        };
        if new.is_empty() {
            return Ok(());
        }
        for (_, records) in ask_others(&self.state, new.clone()).await? {
            records.into_iter().for_each(|r| self.book.take_over(r));
        }
        let mut vms = self.book.vms.lock().unwrap();
        for id in new {
            vms.entry(id).or_default().met = true;
        }
        Ok(())
    }

    /// VM에 걸린 제한을 사건에 맞추고, 처음 걸었거나 걸지 못했으면 사건에 적는다.
    async fn contain(&self, vm: &Vm, incidents: &[RansomwareIncident]) {
        let applied = self
            .state
            .hv
            .restrain(vm.id, restraint(incidents, vm.id))
            .await;
        if let Err(e) = &applied {
            tracing::warn!(vm = %vm.name, error = %e, "cannot match the VM to its ransomware incident");
        }
        let error = match applied {
            Ok(true) => None,
            // 그새 꺼졌다. 켤 때 다시 건다.
            Ok(false) => return,
            Err(e) => Some(e.to_string()),
        };
        for incident in incidents.iter().filter(|i| i.spec.vm == vm.id) {
            let Some(on) = incident.status.contains() else {
                continue;
            };
            if on.error == error && (error.is_some() || on.applied_at.is_some()) {
                continue;
            }
            let mut status = incident.status.clone();
            if let Some(c) = status.containment.as_mut() {
                if error.is_none() {
                    c.applied_at = c.applied_at.or(Some(now()));
                }
                c.error = error.clone();
            }
            let saved = (self.state.cluster)
                .update_status_checked::<RansomwareIncidentSpec>(
                    incident.id,
                    incident.revision,
                    &status,
                )
                .await;
            match saved {
                // 그새 바뀌었으면 다음 틱에 다시 적는다.
                Ok(_) | Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
                Err(e) => {
                    tracing::warn!(vm = %vm.name, error = %e, "cannot record the containment")
                }
            }
        }
    }

    /// VM의 지난 1분을 보고, 많이 썼으면 새로 쓴 곳의 표본을 읽어 판정한다.
    async fn look(&self, look: &Look) {
        let vm = &look.vm;
        let hv = &self.state.hv;
        let at = Instant::now();
        let counters = match hv.disk_stats(vm.id).await {
            Ok(c) => c,
            Err(e) => {
                tracing::debug!(vm = %vm.name, error = %e, "cannot read the disk counters");
                return;
            }
        };
        let period = self.config.period;
        let Some((written, read)) = self.book.count(vm.id, at, counters, period) else {
            return;
        };
        let mut incompressible = None;
        if written >= QUIET_BYTES
            && let Ok(_permit) = self.samples.acquire().await
        {
            match hv.sample_writes(vm.id, self.config.window).await {
                Ok(share) => incompressible = share,
                Err(e) => {
                    tracing::debug!(vm = %vm.name, error = %e, "cannot sample the written blocks")
                }
            }
        }
        let minute = Minute {
            written,
            read,
            incompressible,
        };
        let open = hv.guest_agent_open(vm.id).await.unwrap_or_default();
        let now = now();
        let unmeasured = written >= QUIET_BYTES && incompressible.is_none();
        let (signal, agent_stopped, since) = {
            let mut vms = self.book.vms.lock().unwrap();
            let watched = vms.entry(vm.id).or_default();
            watched.at = now;
            let signal = watched.guard.observe(minute, look.tolerated);
            // 의심되는 쓰기가 이어지는 동안에는 그 앞의 상태를 남긴다(처음 보는 VM이면 지금 것부터).
            let calm = signal.is_none() && !watched.guard.is_alert();
            let first = now.saturating_sub(period.as_secs());
            watched.suspicious_since = match calm && !unmeasured {
                true => None,
                false => watched.suspicious_since.or(Some(first)),
            };
            if calm || watched.agent_open.is_none() {
                watched.agent_open = open;
            }
            let stopped = watched.agent_open == Some(true) && open == Some(false);
            (signal, stopped, watched.suspicious_since.unwrap_or(first))
        };
        let Some(signal) = signal else {
            return;
        };
        let evidence = Evidence {
            writes: Some(signal),
            agent_stopped,
            ..Default::default()
        };
        if let Err(e) = self.report(look, evidence, since).await {
            tracing::error!(vm = %vm.name, error = %e, "cannot record a suspected ransomware attack");
        }
    }

    /// 게스트의 미끼 파일을 보고, 정책이 쓰지 않게 됐으면 치운다.
    async fn check_decoys(&self, look: &Look) {
        let vm = &look.vm;
        let wanted = look.policy.as_ref().is_some_and(|p| p.spec.canary);
        let answer = (self.state.hv)
            .guest_decoys(vm.id, wanted, look.epoch)
            .await;
        let removed = !wanted && answer.is_ok();
        let (decoys, signal) = match answer {
            _ if !wanted => (None, None),
            Ok(Some(d)) => (
                Some(DecoyWatch::Placed { files: d.placed }),
                CanarySignal::from_guest(d.changed, d.missing),
            ),
            Ok(None) => {
                let reason = "the guest agent does not know decoy files; update the guest tools";
                let reason = reason.to_string();
                (Some(DecoyWatch::Unavailable { reason }), None)
            }
            Err(e) => {
                let reason = clip(&e.to_string(), MAX_REASON);
                (Some(DecoyWatch::Unavailable { reason }), None)
            }
        };
        let now = now();
        let intact_at = {
            let mut vms = self.book.vms.lock().unwrap();
            let watched = vms.entry(vm.id).or_default();
            watched.at = now;
            watched.decoys_at = Some(Instant::now());
            match (&decoys, removed) {
                (_, true) => (watched.decoys_left, watched.decoys_intact_at) = (false, None),
                (Some(DecoyWatch::Placed { .. }), _) => {
                    watched.decoys_left = true;
                    if signal.is_none() {
                        watched.decoys_intact_at = Some(now);
                    }
                }
                _ => {}
            }
            watched.decoys = decoys;
            watched.decoys_intact_at
        };
        let Some(signal) = signal else {
            return;
        };
        let evidence = Evidence {
            canary: Some(signal),
            ..Default::default()
        };
        // 에이전트가 꺼져 있던 동안 바뀌었으면 마지막으로 온전했던 때부터 의심한다.
        let checked = now.saturating_sub(self.config.decoy_period.as_secs());
        let since = intact_at.map_or(checked, |at| at.min(checked));
        if let Err(e) = self.report(look, evidence, since).await {
            tracing::error!(vm = %vm.name, error = %e, "cannot record touched decoy files");
        }
    }

    /// 신호를 VM의 열린 사건에 더한다. 없으면 연다.
    async fn report(
        &self,
        look: &Look,
        evidence: Evidence,
        since: u64,
    ) -> Result<(), ClusterError> {
        let _one = self.reports.lock().await;
        // 앞의 신호가 막 연 사건이 이 노드에도 보이게 한다.
        self.state.cluster.read_index(READ_TIMEOUT).await?;
        report(&self.state.cluster, look, evidence, since).await
    }
}

/// 이 VM의 마지막 사건을 닫은 시각(없으면 0). 미끼 에이전트에 번호로 주어, 닫은 뒤에는 건드려진 미끼를 잊고 새로 두게 한다.
fn last_closed(incidents: &[RansomwareIncident], vm: Uuid) -> u64 {
    (incidents.iter().filter(|i| i.spec.vm == vm))
        .filter_map(|i| i.status.closed.as_ref())
        .map(|c| c.at)
        .max()
        .unwrap_or(0)
}

/// 켜져 있는 다른 노드들이 `vms`에 대해 배운 것. 답하지 않은 노드는 빠진다.
pub(super) async fn ask_others(
    state: &AppState,
    vms: Vec<Uuid>,
) -> Result<Vec<(Uuid, Vec<WatchRecord>)>, ClusterError> {
    let Some(peers) = &state.peers else {
        return Ok(Vec::new());
    };
    let cluster = &state.cluster;
    let members = cluster.members();
    let request = WriteWatchRequest { vms };
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    let ask = nodes
        .iter()
        .filter(|n| n.id != cluster.id().0 && n.status.online && !n.spec.witness)
        .filter_map(|n| Some((n, members.addr(NodeId(n.id))?)))
        .map(async |(node, addr)| {
            let read = peers.read_write_watch(NodeId(node.id), addr, ASK_TIMEOUT, request.clone());
            match read.await {
                Ok(reply) => Some((node.id, reply.unwrap_or_default().records)),
                Err(e) => {
                    tracing::debug!(node = %node.name, error = %e.message(), "cannot ask what a node learned about disk writes");
                    None
                }
            }
        });
    let answers = futures_util::future::join_all(ask).await;
    Ok(answers.into_iter().flatten().collect())
}

async fn report(
    cluster: &Cluster,
    look: &Look,
    evidence: Evidence,
    since: u64,
) -> Result<(), ClusterError> {
    let (vm, Some(policy)) = (&look.vm, &look.policy) else {
        return Ok(());
    };
    for _ in 0..5 {
        let now = now();
        let (_, incidents) = cluster.list::<RansomwareIncidentSpec>()?;
        // 묻는 사이에 사람이 사건을 닫았다. 다음에 새 번호로 묻는다.
        if evidence.canary.is_some() && last_closed(&incidents, vm.id) != look.epoch {
            return Ok(());
        }
        let open = (incidents.iter()).find(|i| i.spec.vm == vm.id && i.status.is_open());
        let Some(open) = open else {
            let spec = RansomwareIncidentSpec {
                vm: vm.id,
                vm_name: vm.name.clone(),
                policy: policy.id,
                policy_name: policy.name.clone(),
                opened_at: now,
                since,
            };
            // 이름의 한도(63자) 안에서
            let short = vm.name.get(..52).unwrap_or(&vm.name);
            let name = format!("{}-{now}", short.trim_end_matches('-'));
            let mut incident: RansomwareIncident = Resource::new(name, spec);
            incident.status = RansomwareIncidentStatus::open(evidence, now);
            tracing::warn!(vm = %vm.name, reason = %incident.status.reason, "suspected ransomware");
            return cluster.create(&incident).await.map(drop);
        };
        let mut status = open.status.clone();
        if !status.add(evidence.clone(), now) {
            return Ok(());
        }
        let saved = cluster
            .update_status_checked::<RansomwareIncidentSpec>(open.id, open.revision, &status)
            .await;
        match saved {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            other => return other.map(drop),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use orbivisor_types::ransomware::writes::{Baseline, WriteWatch};

    use super::*;

    #[test]
    fn only_newer_learning_is_taken_over() {
        let dir = tempfile::tempdir().unwrap();
        let book = WriteWatchBook::open(dir.path().join("write-watch.json"));
        let vm = Uuid::now_v7();
        let record = |at: u64, minutes: u32| {
            let mut bytes = [0; 20];
            bytes[0] = minutes;
            let baseline = serde_json::json!({ "bytes": bytes });
            WatchRecord {
                vm,
                at,
                watch: WriteWatch::Watching,
                baseline: serde_json::from_value::<Baseline>(baseline).unwrap(),
                decoys: None,
                decoys_left: false,
                decoys_intact_at: None,
            }
        };
        let minutes = || book.records()[0].baseline.minutes();
        book.take_over(record(20, 80));
        assert_eq!(minutes(), 80);
        book.take_over(record(10, 500));
        assert_eq!(minutes(), 80, "an older record is ignored");
        book.take_over(record(30, 5));
        assert_eq!(minutes(), 5, "halving can make a newer record smaller");
        let other = WriteWatchRequest {
            vms: vec![Uuid::now_v7()],
        };
        assert!(book.read(&other).records.is_empty());
        assert_eq!(book.read(&Default::default()).records.len(), 1);
    }

    /// 계수가 줄었으면 QEMU가 다시 뜬 것이다.
    #[test]
    fn counters_start_over_with_the_vm() {
        let dir = tempfile::tempdir().unwrap();
        let book = WriteWatchBook::open(dir.path().join("write-watch.json"));
        let vm = Uuid::now_v7();
        let start = Instant::now();
        let count = |secs, written, read| {
            let counters = DiskCounters {
                wr_bytes: written,
                rd_bytes: read,
                ..Default::default()
            };
            let at = start + Duration::from_secs(secs);
            book.count(vm, at, counters, Duration::from_secs(60))
        };
        assert_eq!(count(0, 100, 50), None);
        assert_eq!(count(60, 160, 55), Some((60, 5)));
        assert_eq!(count(120, 10, 60), None);
        assert_eq!(count(180, 15, 60), Some((5, 0)));
        assert_eq!(count(300, 215, 160), Some((100, 50)), "two minutes passed");
    }
}
