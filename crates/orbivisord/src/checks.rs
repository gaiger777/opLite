//! HA 상태 검사의 노드 쪽 검사기(설계 §8.2). [`CHECK_INTERVAL`]마다 켜진 `HaCheck`와 클러스터 링크의 자동 검사
//! (`cluster-link-<n>`)를 이 노드의 대상으로 동시에 돌려 결과를 리스 갱신에 싣고(`Cluster::set_lease_checks`),
//! 저장된 것과 다르면 `NodeStatus.checks`에 쓴다(화면용). 인터페이스 목록(`NodeStatus.interfaces`, lldpd가 있으면
//! LLDP 이웃도 — 계획 75)도 여기서 쓰고, 본딩 상태가 바뀌면 감사 항목과 기록 Task(`bond-degraded`)로 알린다. 노드
//! CPU 탐침(계획 63, [`CpuWatch`])도 회차마다 거두어 카탈로그를 올리고 `NodeStatus.cpu`를 쓴다. 노드 NUMA 토폴로지 탐침(계획 64, [`TopologyWatch`])도
//! 회차마다 노드 설정 `host_resources`를 적용하고 30초마다 다시 읽어 `NodeStatus.topology`를 쓴다. 노드 SDN 에이전트(계획 65,
//! [`SdnReport`])가 읽은 `NodeStatus.sdn`도 여기서 쓴다. 위트니스는 띄우지 않는다.
//!
//! 다중 조건 검사(계획 82 §8.2, `when`)는 트리의 노드 잎(`link`·`ping`·`pool`·`cluster_link`)을 같은 회차에 따로 재서 잎 결과
//! 목록(`CheckReport.parts`, 깊이 우선 차례)과 잰 spec 리비전(`rev`)으로 보낸다(`state`는 `unknown` — 리더가 트리를 평가한다).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use orbivisor_api::AuditLog;
use orbivisor_api::audit::system_entry;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_driver::{Hypervisor, NetFs, PING_TIMEOUT, PROBE_TIMEOUT, ProbeError};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::ha_check::tree::{HaCondition, leaf_name};
use orbivisor_types::ha_check::{AUTO_PREFIX, CheckReport, CheckState, HaCheckSpec, HaCheckTarget};
use orbivisor_types::host_trust::{NodeAttestation, NodeExecWatch};
use orbivisor_types::lockdown::{LockdownSettings, NodeLockdown};
use orbivisor_types::node::{
    BondState, BondStatus, FirmwareCaps, HA_CHECKS, LldpNeighbor, NodeHotplug, NodeInterface,
    NodeSecurity, NodeSpec, PortState,
};
use orbivisor_types::numa::HostResources;
use orbivisor_types::resource::Resource;
use orbivisor_types::share::NodeShares;
use orbivisor_types::storage::{IscsiTarget, PoolBackend, StoragePool, StoragePoolSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::attest::{AttestEnv, Wanted};
use crate::bootstrap;
use crate::cpu::{self, CpuWatch, Probed};
use crate::exec_watch::ExecEnv;
use crate::lockdown::LockdownEnv;
use crate::sdn::{self, SdnReport};
use crate::security::SecurityEnv;
use crate::topology::{self, PROBE_EVERY, TopologyWatch};
use orbivisor_driver::container::ProbeEnv;
use orbivisor_types::container::NodeContainers;

/// 검사 회차의 간격
pub const CHECK_INTERVAL: Duration = Duration::from_secs(5);
/// `ip -j -d addr show`로 인터페이스 목록을 다시 읽는 간격(그 사이 회차는 sysfs만 다시 읽는다)
pub const INTERFACES_EVERY: Duration = Duration::from_secs(30);
/// 공유 LVM 풀의 PV 장치(`pvs`)를 다시 읽는 간격
const PVS_EVERY: Duration = Duration::from_secs(60);
/// 클러스터 링크의 호스트 이름을 푸는 시간
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(2);
/// `ip`를 기다리는 시간
const IP_TIMEOUT: Duration = Duration::from_secs(5);
/// 본딩의 새 상태가 이만큼의 회차(15초) 이어져야 알린다(흔들리는 포트가 알림을 쏟아내지 않게).
const BOND_STEADY_ROUNDS: u32 = 3;
/// `lldpcli`가 없을 때 `PATH`에서 다시 찾는 간격(lldpd를 설치하면 다시 시작하지 않아도 이웃이 보이게)
const LLDPCLI_SEARCH_EVERY: Duration = Duration::from_secs(300);
/// 본딩마다 저하·끊김 알림(감사 항목·기록 Task)의 최소 간격
const BOND_ALERT_EVERY: Duration = Duration::from_secs(600);
/// 잠금 모드를 다시 맞추는 회차 수(60초)
const LOCKDOWN_EVERY: u32 = 12;
/// 보안 사실을 다시 읽는 회차 수(5분, 계획 104 §3)
const SECURITY_EVERY: u32 = 60;
/// 컨테이너를 켤 수 있는지 다시 보는 회차
const CONTAINERS_EVERY: u32 = 12;
/// 공유 폴더를 쓸 수 있는지 다시 보는 회차(virtiofsd를 설치하면 다시 시작하지 않아도 보이게)
const SHARES_EVERY: u32 = 12;
/// TPM quote 하나(AK 읽기·만들기, 신원 읽기·비밀 풀기 포함)의 시간 한도(계획 105 §3.2 — 리더는 2분을 기다린다)
const ATTEST_TIMEOUT: Duration = Duration::from_secs(60);
/// quote가 실패한 뒤 다시 하기까지의 회차 수(60초 — 리더는 challenge에 2분을 기다린다)
const ATTEST_RETRY: u32 = 12;
/// 실행 파일 감시의 간격(회차, 1분)
const EXEC_EVERY: u32 = 12;

/// 검사기 설정
#[derive(Debug, Clone)]
pub struct CheckerConfig {
    /// 시스템 `ping`(`[ha] ping`)
    pub ping: PathBuf,
    /// sysfs·procfs의 뿌리(`ha-it`은 `[test] health_root`)
    pub net: NetFs,
    /// NFS 풀의 마운트 지점이 있는 디렉터리(`{data_dir}/pools`)
    pub mount_root: PathBuf,
    /// 클러스터 링크의 호스트(`Config::cluster_hosts`, 앞이 `cluster-link-1`)
    pub hosts: Vec<String>,
    /// 이 노드의 핫플러그 능력(계획 54). 노드 상태의 값이 다르면(이 필드를 모르는 옛 리더가 상태를 다시 써 지웠으면)
    /// 결과를 쓸 때 다시 쓴다. None이면 건드리지 않는다.
    pub hotplug: Option<NodeHotplug>,
    /// 이 노드의 TPM·Secure Boot 능력(계획 59). 핫플러그 능력처럼 노드 상태의 값이 다르면 다시 쓴다. None이면 건드리지
    /// 않는다.
    pub firmware_caps: Option<FirmwareCaps>,
    /// 이 노드의 기밀 컴퓨팅 능력(계획 106 §3). `firmware_caps`처럼 노드 상태의 값이 다르면 다시 쓴다. None이면(x86_64 KVM
    /// 노드가 아님) 건드리지 않는다.
    pub confidential: Option<orbivisor_types::cvm::NodeConfidential>,
    /// 컨테이너를 켤 수 있는지 살피기(계획 175, Linux). None이면 하지 않고 `NodeStatus.containers`를 건드리지 않는다.
    pub containers: Option<ProbeEnv>,
    /// 공유 폴더가 있는 VM을 켤 수 있는지 살핀다(계획 194, Linux). 거짓이면 `NodeStatus.shares`를 건드리지 않는다.
    pub shares: bool,
    /// tap에 tc 속도 제한을 걸 수 있는지(계획 67 §8.2). 모든 노드가 `sdn-services`를 알 때만 `NodeStatus.qos`에 쓴다
    /// (다르면 다시 쓴다). None이면 건드리지 않는다.
    pub qos: Option<bool>,
    /// VM QEMU의 격리(계획 98). 다르면(옛 리더가 모르는 필드를 버리고 다시 씀) `NodeStatus.qemu_isolation`에 다시 쓴다.
    /// None이면 건드리지 않는다.
    pub qemu_isolation: Option<orbivisor_types::node::QemuIsolation>,
    /// 노드 SDN 에이전트가 읽은 상태(계획 65). 없거나 아직 읽지 않았으면 `NodeStatus.sdn`을 건드리지 않는다.
    pub sdn: Option<SdnReport>,
    /// 잠금 모드 맞추기(계획 104, Linux). None이면 하지 않고 `NodeStatus.lockdown`을 건드리지 않는다.
    pub lockdown: Option<LockdownEnv>,
    /// 보안 사실 수집(계획 104 §3, Linux). None이면 하지 않고 `NodeStatus.security`를 건드리지 않는다.
    pub security: Option<SecurityEnv>,
    /// TPM quote로 리더의 challenge에 답하기(계획 105 §3.2, Linux). None이면 하지 않고 `NodeStatus.attestation`을 건드리지
    /// 않는다.
    pub attest: Option<AttestEnv>,
    /// 실행 파일 감시(계획 170, Linux). None이면 하지 않고 `NodeStatus.exec_watch`를 건드리지 않는다.
    pub exec_watch: Option<ExecEnv>,
}

/// 디렉터리 풀 probe. 시험은 멈추는 가짜로 바꾼다.
pub trait DirProbe: Send + Sync + 'static {
    /// 블로킹이고 멈춘 NFS에서는 끝나지 않을 수 있다.
    fn probe(&self, dir: &Path, file: &str) -> std::io::Result<()>;
}

/// 실제 파일시스템([`orbivisor_driver::probe_dir`])
pub struct SystemProbe;

impl DirProbe for SystemProbe {
    fn probe(&self, dir: &Path, file: &str) -> std::io::Result<()> {
        orbivisor_driver::probe_dir(dir, file)
    }
}

/// 검사 반복 작업
pub struct HealthChecker {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl HealthChecker {
    pub fn spawn(
        cluster: Arc<Cluster>,
        node_name: String,
        config: CheckerConfig,
        audit: Arc<AuditLog>,
        cpu: Option<CpuWatch>,
        topology: Option<TopologyWatch>,
        pins: Option<Arc<dyn Hypervisor>>,
    ) -> Self {
        let mut state = State::new(cluster, node_name, config, audit);
        state.cpu = cpu;
        state.topology = topology;
        state.pins = pins.map(PinWatch::new);
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, rx)),
        }
    }

    /// 멈춘다. 멈춘 probe 작업은 기다리지 않는다.
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(mut state: State, mut shutdown: oneshot::Receiver<()>) {
    let mut interval = tokio::time::interval(CHECK_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        tokio::select! {
            _ = &mut shutdown => return,
            _ = run_once(&mut state) => {}
        }
    }
}

/// 클러스터 링크의 호스트. `ips`가 None이면 아직 풀지 못한 것이다(다음 회차에 다시 푼다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub name: String,
    pub ips: Option<Vec<IpAddr>>,
}

/// 검사 회차 사이에 남기는 것
pub struct State {
    cluster: Arc<Cluster>,
    node: Uuid,
    name: String,
    config: CheckerConfig,
    audit: Arc<AuditLog>,
    probe: Arc<dyn DirProbe>,
    /// 부르는 명령(시험은 가짜 스크립트로 바꾼다)
    ip: PathBuf,
    pvs: PathBuf,
    rados: PathBuf,
    /// NFS·공유 LVM·RBD 풀 검사를 하는지(Linux)
    linux: bool,
    probe_timeout: Duration,
    hosts: Vec<Host>,
    /// 마지막으로 읽은 인터페이스 목록(모두, 노드 상태에는 64개까지). 한 번도 읽지 못했으면 None이다(노드
    /// 상태의 목록을 지우지 않는다).
    interfaces: Option<Vec<NodeInterface>>,
    /// 이 노드에서 본 인터페이스 이름(저장된 노드 상태의 목록에서 시작해 다시 시작해도 남는다). 본 적 없는
    /// 인터페이스의 `link` 검사와 핑의 `via`는 `unknown`(노드마다 이름이 다를 수 있다), 본 뒤에 사라진 것은
    /// `failing`이다.
    seen: HashSet<String>,
    /// 자동 검사 이름 → 마지막으로 짝지은 인터페이스(주소를 잃은 인터페이스도 계속 검사한다)
    auto_ifaces: HashMap<String, String>,
    /// 마지막으로 `ip`를 부른 때
    interfaces_at: Option<Instant>,
    /// 마지막 `ip` 실패(같은 실패를 회차마다 적지 않는다)
    ip_error: Option<String>,
    /// LLDP 이웃을 묻는 `lldpcli`(계획 75)
    lldpcli: Lldpcli,
    /// 마지막 `lldpcli` 실패(같은 실패를 회차마다 적지 않는다)
    lldp_error: Option<String>,
    /// 도는 `lldpcli`(검사 회차를 막지 않게 따로 돈다 — 리뷰 1)
    lldp_task: Option<JoinHandle<Result<BTreeMap<String, LldpNeighbor>, ProbeError>>>,
    /// 마지막으로 받은 LLDP 이웃(실패하면 비움)
    lldp_last: BTreeMap<String, LldpNeighbor>,
    /// 검사 이름 → (실패·degraded 상태, 노드 시계로 시작된 유닉스 초)
    since: HashMap<String, (CheckState, u64)>,
    /// 시간 안에 끝나지 않은 디렉터리 probe(디렉터리별). 끝날 때까지 새로 띄우지 않는다.
    stuck: HashMap<PathBuf, JoinHandle<std::io::Result<()>>>,
    /// VG → (읽은 때, PV 장치 또는 오류). 다시 읽기가 실패하면 지난 장치를 둔다.
    pvs_cache: HashMap<String, (Instant, Result<Vec<String>, String>)>,
    /// 본딩 상태 알림
    bonds: BondWatch,
    /// 노드 CPU 탐침(계획 63). 없으면 `NodeStatus.cpu`를 건드리지 않는다.
    cpu: Option<CpuWatch>,
    /// 노드 NUMA 토폴로지 탐침(계획 64, Linux). 없으면 `NodeStatus.topology`를 건드리지 않는다.
    topology: Option<TopologyWatch>,
    /// 도는 VM의 스레드 고정 맞추기(계획 64). 없으면 하지 않는다.
    pins: Option<PinWatch>,
    /// 잠금 모드 맞추기(계획 104). 없으면 하지 않는다.
    lockdown: Option<LockdownWatch>,
    /// 보안 사실 수집(계획 104). 없으면 하지 않는다.
    security: Option<SecurityWatch>,
    /// 컨테이너를 켤 수 있는지 살피기(계획 175). 없으면 하지 않는다.
    containers: Option<ContainerWatch>,
    /// 공유 폴더 살피기(계획 194). 없으면 하지 않는다.
    shares: Option<ShareWatch>,
    /// 리더의 challenge에 TPM quote로 답하기(계획 105). 없으면 하지 않는다.
    attest: Option<AttestWatch>,
    /// 실행 파일 감시(계획 170). 없으면 하지 않는다.
    exec_watch: Option<ExecWatch>,
}

/// 잠금 모드를 [`LOCKDOWN_EVERY`] 회차(60초)마다, 설정이나 비상 해제 표시가 바뀌면 곧바로 맞춘다(설계 §2.2). 맞추기는 명령을
/// 부르므로 검사 회차를 막지 않게 따로 돈다.
pub struct LockdownWatch {
    env: LockdownEnv,
    rounds: u32,
    /// 마지막으로 맞출 때의 설정과 비상 해제 표시, 노드 경고문(계획 127)(한 번도 맞추지 않았으면 None)
    applied: Option<(Option<LockdownSettings>, bool, Option<String>)>,
    task: Option<JoinHandle<Option<NodeLockdown>>>,
    /// 마지막 맞추기의 결과(한 번도 끝나지 않았으면 None — 노드 상태를 건드리지 않는다)
    report: Option<Option<NodeLockdown>>,
}

impl LockdownWatch {
    pub fn new(env: LockdownEnv) -> Self {
        Self {
            env,
            rounds: 0,
            applied: None,
            task: None,
            report: None,
        }
    }

    async fn poll(&mut self, want: Option<LockdownSettings>, banner: Option<String>) {
        if let Some(task) = &self.task {
            if !task.is_finished() {
                return;
            }
            match self.task.take().unwrap().await {
                Ok(report) => self.report = Some(report),
                Err(e) => tracing::warn!(error = %e, "the lockdown pass failed"),
            }
        }
        self.rounds += 1;
        let key = (want, self.env.released(), banner);
        if self.applied.as_ref() == Some(&key) && self.rounds < LOCKDOWN_EVERY {
            return;
        }
        self.rounds = 0;
        let env = self.env.clone();
        let want = key.0.clone();
        let banner = key.2.clone();
        self.applied = Some(key);
        self.task = Some(tokio::spawn(async move {
            // 로그인 경고문(계획 127)을 SSH·콘솔에: 잠금 모드와 같은 sshd 드롭인 길이다.
            for e in crate::lockdown::reconcile_banner(&env, banner.as_deref()).await {
                tracing::warn!(error = %e, "the login notice is not shown on this node");
            }
            crate::lockdown::reconcile(&env, want.as_ref()).await
        }));
    }
}

/// 보안 사실을 처음 회차와 [`SECURITY_EVERY`] 회차(5분)마다 읽는다(설계 §3). 명령을 부르므로 따로 돈다.
pub struct SecurityWatch {
    env: SecurityEnv,
    /// 다음 읽기까지 남은 회차
    wait: u32,
    task: Option<JoinHandle<NodeSecurity>>,
    /// 마지막으로 읽은 사실(한 번도 끝나지 않았으면 None — 노드 상태를 건드리지 않는다)
    report: Option<NodeSecurity>,
}

impl SecurityWatch {
    pub fn new(env: SecurityEnv) -> Self {
        Self {
            env,
            wait: 0,
            task: None,
            report: None,
        }
    }

    async fn poll(&mut self) {
        if let Some(task) = &self.task {
            if !task.is_finished() {
                return;
            }
            match self.task.take().unwrap().await {
                Ok(report) => self.report = Some(report),
                Err(e) => tracing::warn!(error = %e, "reading the security facts failed"),
            }
        }
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        self.wait = SECURITY_EVERY - 1;
        let env = self.env.clone();
        self.task = Some(tokio::spawn(
            async move { crate::security::collect(&env).await },
        ));
    }
}

/// 컨테이너를 켤 수 있는지 [`CONTAINERS_EVERY`] 회차(1분)마다 본다: 꾸러미를 깔거나 실행 파일 감시를 켜면 데몬을 다시 시작하지
/// 않아도 바뀐다. 명령을 부르므로 따로 돈다.
pub struct ContainerWatch {
    env: ProbeEnv,
    wait: u32,
    task: Option<JoinHandle<NodeContainers>>,
    report: Option<NodeContainers>,
}

impl ContainerWatch {
    pub fn new(env: ProbeEnv) -> Self {
        Self {
            env,
            wait: 0,
            task: None,
            report: None,
        }
    }

    async fn poll(&mut self) {
        if let Some(task) = &self.task {
            if !task.is_finished() {
                return;
            }
            match self.task.take().unwrap().await {
                Ok(report) => self.report = Some(report),
                Err(e) => tracing::warn!(error = %e, "the container probe failed"),
            }
        }
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        self.wait = CONTAINERS_EVERY - 1;
        let env = self.env.clone();
        self.task = Some(tokio::spawn(async move {
            orbivisor_driver::container::probe(&env).await
        }));
    }
}

/// 공유 폴더가 있는 VM을 켤 수 있는지를 [`SHARES_EVERY`] 회차마다 본다.
#[derive(Default)]
pub struct ShareWatch {
    wait: u32,
    report: Option<NodeShares>,
}

impl ShareWatch {
    async fn poll(&mut self) {
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        self.wait = SHARES_EVERY - 1;
        self.report = Some(orbivisor_driver::virtiofs::supported().await.into());
    }
}

/// 리더의 challenge에 TPM quote로 답한다(계획 105 §3.2): 호스트 신뢰 모드가 off가 아니고 이 노드의 `NodeTrust`에 아직
/// 답하지 않은 nonce가 있으면 quote를 따로 돌린다([`ATTEST_TIMEOUT`]). 같은 nonce에는 다시 하지 않고, 실패하면
/// [`ATTEST_RETRY`] 회차 뒤 다시 한다.
pub struct AttestWatch {
    env: AttestEnv,
    /// 마지막으로 답한 nonce(다시 시작하면 노드 상태의 attestation에서)
    answered: Option<String>,
    /// 마지막으로 풀어 본 비밀(계획 168 — 비밀마다 한 번)
    activated: Option<String>,
    /// 도는 quote(답하는 것)
    task: Option<(Wanted, JoinHandle<Result<NodeAttestation, String>>)>,
    /// 다시 하기까지 남은 회차
    wait: u32,
    /// 마지막 오류(같은 오류를 되풀이해 적지 않는다)
    error: Option<String>,
    /// 새로 만든 quote(쓰지 않았으면 — 노드 상태와 같으면 쓰지 않는다)
    report: Option<NodeAttestation>,
    /// AK·quote를 실제로 해 본 결과(`NodeSecurity.attest_ready`를 덮어씀). 모드가 off거나 아직 해 보지 않았으면 None.
    ready: Option<bool>,
}

impl AttestWatch {
    pub fn new(env: AttestEnv, answered: Option<String>) -> Self {
        Self {
            env,
            answered,
            activated: None,
            task: None,
            wait: 0,
            error: None,
            report: None,
            ready: None,
        }
    }

    async fn poll(&mut self, want: Option<Wanted>) {
        if let Some((_, task)) = &self.task {
            if !task.is_finished() {
                return;
            }
            let (asked, task) = self.task.take().unwrap();
            match task.await {
                Ok(Ok(att)) => {
                    tracing::info!(nonce = %asked.nonce, "answered the host trust challenge");
                    self.answered = Some(asked.nonce);
                    self.activated = asked.credential;
                    self.report = Some(att);
                    self.ready = Some(true);
                    self.error = None;
                }
                Ok(Err(e)) => {
                    if self.error.as_ref() != Some(&e) {
                        tracing::warn!(error = %e, "cannot quote the TPM for the host trust challenge");
                    }
                    self.error = Some(e);
                    self.ready = Some(false);
                    self.wait = ATTEST_RETRY;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "the TPM quote failed");
                    self.wait = ATTEST_RETRY;
                }
            }
        }
        let Some(want) = want else {
            self.ready = None;
            return;
        };
        if self.answered.as_ref() == Some(&want.nonce)
            && (want.credential.is_none() || self.activated == want.credential)
        {
            return;
        }
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        let env = self.env.clone();
        let asked = want.clone();
        self.task = Some((
            want,
            tokio::spawn(async move {
                let quote = crate::attest::quote(
                    &env,
                    &asked.nonce,
                    &asked.pcrs,
                    asked.credential.as_deref(),
                );
                tokio::time::timeout(ATTEST_TIMEOUT, quote)
                    .await
                    .unwrap_or_else(|_| Err("the TPM quote timed out".into()))
            }),
        ));
    }
}

/// 실행 파일 감시를 [`EXEC_EVERY`] 회차(1분)마다, 설정이나 승인이 바뀌면 곧바로 돌린다(계획 170). 파일을 많이 읽을 수 있어 따로 돈다.
pub struct ExecWatch {
    env: ExecEnv,
    /// 도는 회차가 들고 갔으면 None
    memory: Option<crate::exec_watch::Memory>,
    applied: Option<crate::exec_watch::Wanted>,
    wait: u32,
    task: Option<JoinHandle<(crate::exec_watch::Memory, NodeExecWatch)>>,
    report: Option<NodeExecWatch>,
}

impl ExecWatch {
    pub fn new(env: ExecEnv, saved: Option<&NodeExecWatch>) -> Self {
        Self {
            env,
            memory: Some(crate::exec_watch::Memory::resume(saved)),
            applied: None,
            wait: 0,
            task: None,
            report: None,
        }
    }

    async fn poll(&mut self, want: crate::exec_watch::Wanted) {
        if let Some(task) = &self.task {
            if !task.is_finished() {
                return;
            }
            match self.task.take().unwrap().await {
                Ok((memory, report)) => {
                    self.memory = Some(memory);
                    self.report = Some(report);
                }
                Err(e) => tracing::warn!(error = %e, "the executable watch failed"),
            }
        }
        if self.applied.as_ref() == Some(&want) && self.wait > 0 {
            self.wait -= 1;
            return;
        }
        self.wait = EXEC_EVERY - 1;
        self.applied = Some(want.clone());
        let env = self.env.clone();
        let mut memory = self.memory.take().unwrap_or_default();
        self.task = Some(tokio::spawn(async move {
            let now = unix_now() as i64 * 1000;
            let report = crate::exec_watch::pass(&env, &want, &mut memory, now).await;
            (memory, report)
        }));
    }
}

/// `lldpcli`(계획 75): 처음 쓸 때 `PATH`에서 찾고, 없으면 [`LLDPCLI_SEARCH_EVERY`]마다 다시 찾는다.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Lldpcli {
    Unsearched,
    /// 그때 찾지 못했음
    Missing(Instant),
    At(PathBuf),
}

/// 도는 VM의 스레드 고정을 [`PROBE_EVERY`] 회차(30초)마다, 노드 설정 `host_resources`가 바뀌면 곧바로 맞춘다(§7·§10:
/// 어긋남 고치기, 공유 집합이 바뀐 뒤 다시 걸기).
pub struct PinWatch {
    hv: Arc<dyn Hypervisor>,
    rounds: u32,
    /// 마지막으로 맞출 때의 노드 설정(한 번도 맞추지 않았으면 None)
    applied: Option<Option<HostResources>>,
}

impl PinWatch {
    pub fn new(hv: Arc<dyn Hypervisor>) -> Self {
        Self {
            hv,
            rounds: 0,
            applied: None,
        }
    }

    async fn poll(&mut self, cluster: &Cluster, node: Uuid, resources: Option<&HostResources>) {
        self.rounds += 1;
        let changed = self.applied.as_ref().map(Option::as_ref) != Some(resources);
        if !changed && self.rounds < PROBE_EVERY {
            return;
        }
        self.rounds = 0;
        self.applied = Some(resources.cloned());
        if let Err(e) = orbivisor_reconciler::host_alloc::repin(cluster, &*self.hv, node).await {
            tracing::warn!(error = %e, "cannot check the CPU pinning of the running VMs");
        }
    }
}

impl State {
    pub fn new(
        cluster: Arc<Cluster>,
        node_name: String,
        config: CheckerConfig,
        audit: Arc<AuditLog>,
    ) -> Self {
        let NodeId(node) = cluster.id();
        // 다시 시작한 뒤에도 사라진 인터페이스를 알아보게, 저장된 이 노드의 인터페이스를 본 것으로 둔다.
        let seen = match cluster.get::<NodeSpec>(node) {
            Ok(Some(me)) => me.status.interfaces.into_iter().map(|i| i.name).collect(),
            _ => HashSet::new(),
        };
        let hosts = config
            .hosts
            .iter()
            .map(|h| Host {
                name: h.clone(),
                ips: h.parse::<IpAddr>().ok().map(|ip| vec![ip]),
            })
            .collect();
        let lockdown = config.lockdown.clone().map(LockdownWatch::new);
        let security = config.security.clone().map(SecurityWatch::new);
        let containers = config.containers.clone().map(ContainerWatch::new);
        let shares = config.shares.then(ShareWatch::default);
        // 다시 시작한 뒤 이미 답한 nonce에 다시 답하지 않게 저장된 attestation의 nonce를 둔다.
        let attest = config.attest.clone().map(|env| {
            let answered = match cluster.get::<NodeSpec>(node) {
                // 앞 부팅의 답이면 답하지 않은 것으로 본다(계획 205).
                Ok(Some(me)) => (me.status.attestation)
                    .filter(|a| a.boot_id == crate::host::boot_id())
                    .map(|a| a.nonce),
                _ => None,
            };
            AttestWatch::new(env, answered)
        });
        let exec_watch = config.exec_watch.clone().map(|env| {
            let me = cluster.get::<NodeSpec>(node).ok().flatten();
            ExecWatch::new(env, me.and_then(|m| m.status.exec_watch).as_ref())
        });
        Self {
            cluster,
            node,
            name: node_name,
            config,
            audit,
            probe: Arc::new(SystemProbe),
            ip: "ip".into(),
            pvs: "pvs".into(),
            rados: "rados".into(),
            linux: cfg!(target_os = "linux"),
            probe_timeout: PROBE_TIMEOUT,
            hosts,
            interfaces: None,
            seen,
            auto_ifaces: HashMap::new(),
            interfaces_at: None,
            ip_error: None,
            lldpcli: Lldpcli::Unsearched,
            lldp_error: None,
            lldp_task: None,
            lldp_last: BTreeMap::new(),
            since: HashMap::new(),
            stuck: HashMap::new(),
            pvs_cache: HashMap::new(),
            bonds: BondWatch::default(),
            cpu: None,
            topology: None,
            pins: None,
            lockdown,
            security,
            containers,
            shares,
            attest,
            exec_watch,
        }
    }

    /// 아직 풀지 못한 링크 호스트 이름을 푼다(하나에 2초까지).
    async fn resolve_hosts(&mut self) {
        for host in self.hosts.iter_mut().filter(|h| h.ips.is_none()) {
            let found =
                tokio::time::timeout(RESOLVE_TIMEOUT, tokio::net::lookup_host((&*host.name, 0)))
                    .await;
            match found {
                Ok(Ok(addrs)) => host.ips = Some(addrs.map(|a| a.ip()).collect()),
                Ok(Err(e)) => {
                    tracing::debug!(host = %host.name, error = %e, "cannot resolve a cluster link host")
                }
                Err(_) => {
                    tracing::debug!(host = %host.name, "resolving a cluster link host timed out")
                }
            }
        }
    }

    /// [`INTERFACES_EVERY`]마다 `ip`로 목록을 다시 읽고, 그 사이에는 sysfs로 상태만 새로 고친다. `ip`가 없거나
    /// 실패하면 지난 목록을 둔다.
    async fn refresh_interfaces(&mut self) {
        let due = self
            .interfaces_at
            .is_none_or(|at| at.elapsed() >= INTERFACES_EVERY);
        if due {
            self.interfaces_at = Some(Instant::now());
            let read = ip_addr_json(&self.ip)
                .await
                .and_then(|json| orbivisor_driver::interfaces(&self.config.net, &json));
            match read {
                Ok(mut list) => {
                    self.ask_lldp().await;
                    orbivisor_driver::attach_lldp(&mut list, &self.lldp_last);
                    self.seen.extend(list.iter().map(|i| i.name.clone()));
                    self.interfaces = Some(list);
                    self.ip_error = None;
                    return;
                }
                Err(e) => {
                    if self.ip_error.as_ref() != Some(&e) {
                        tracing::info!(error = %e, "cannot list the network interfaces");
                    }
                    self.ip_error = Some(e);
                }
            }
        }
        let fresh = self.take_lldp().await;
        if let Some(list) = &mut self.interfaces {
            orbivisor_driver::refresh_interfaces(&self.config.net, list);
            if fresh {
                orbivisor_driver::attach_lldp(list, &self.lldp_last);
            }
        }
    }

    /// 끝난 `lldpcli`가 있으면 결과를 받는다(실패하면 이웃을 비운다). 받았으면 참이다.
    async fn take_lldp(&mut self) -> bool {
        if !self.lldp_task.as_ref().is_some_and(JoinHandle::is_finished) {
            return false;
        }
        let task = self.lldp_task.take().expect("finished task");
        let read = task
            .await
            .unwrap_or_else(|e| Err(ProbeError::Failed(format!("lldpcli task: {e}"))));
        match read {
            Ok(neighbors) => {
                self.lldp_last = neighbors;
                self.lldp_error = None;
            }
            Err(e) => {
                let e = e.to_string();
                if self.lldp_error.as_ref() != Some(&e) {
                    tracing::info!(error = %e, "cannot read the LLDP neighbors");
                }
                self.lldp_error = Some(e);
                self.lldp_last.clear();
            }
        }
        true
    }

    /// lldpd가 있으면 이웃을 묻는 `lldpcli`를 따로 띄운다([`INTERFACES_EVERY`]마다, `ip`와 함께 — 앞 것이 아직 돌면 띄우지
    /// 않는다). 결과는 끝난 뒤의 회차가 이름이 같은 인터페이스에 붙인다([`Self::take_lldp`]).
    async fn ask_lldp(&mut self) {
        self.take_lldp().await;
        let search = match &self.lldpcli {
            Lldpcli::Unsearched => true,
            Lldpcli::Missing(at) => at.elapsed() >= LLDPCLI_SEARCH_EVERY,
            Lldpcli::At(_) => false,
        };
        if search {
            let first = self.lldpcli == Lldpcli::Unsearched;
            self.lldpcli = match orbivisor_driver::find_in_path("lldpcli") {
                Some(bin) => Lldpcli::At(bin),
                None => {
                    if first {
                        tracing::info!(
                            "lldpcli not found: install lldpd to see the switch ports of the interfaces"
                        );
                    }
                    Lldpcli::Missing(Instant::now())
                }
            };
        }
        let Lldpcli::At(bin) = &self.lldpcli else {
            return;
        };
        if self.lldp_task.is_none() {
            let bin = bin.clone();
            self.lldp_task = Some(tokio::spawn(async move {
                orbivisor_driver::lldp_neighbors(&bin).await
            }));
        }
    }

    /// 인터페이스 `iface`가 이 노드에 없으면 그 결과다: 본 적이 없으면 `unknown`, 본 뒤 사라졌으면 `failing`.
    /// 있으면 본 것으로 적고 None이다.
    fn missing_iface(&mut self, iface: &str) -> Option<Pending> {
        if self.config.net.sys.join("class/net").join(iface).exists() {
            self.seen.insert(iface.to_string());
            return None;
        }
        Some(if self.seen.contains(iface) {
            Pending::Done(
                CheckState::Failing,
                Some(format!("interface {iface} disappeared from this node")),
            )
        } else {
            Pending::Done(
                CheckState::Unknown,
                Some(format!("interface {iface} not found on this node")),
            )
        })
    }

    /// 자동 검사가 짝지은 인터페이스를 기억한다. 짝을 찾지 못하면(그 인터페이스가 주소를 잃음) 마지막 짝을 계속
    /// 검사한다.
    fn remember_auto(
        &mut self,
        autos: Vec<(String, Result<HaCheckTarget, String>)>,
    ) -> Vec<(String, Result<HaCheckTarget, String>)> {
        autos
            .into_iter()
            .map(|(name, target)| match target {
                Ok(HaCheckTarget::Link { iface }) => {
                    self.auto_ifaces.insert(name.clone(), iface.clone());
                    (name, Ok(HaCheckTarget::Link { iface }))
                }
                Err(e) => match self.auto_ifaces.get(&name) {
                    Some(iface) => (
                        name,
                        Ok(HaCheckTarget::Link {
                            iface: iface.clone(),
                        }),
                    ),
                    None => (name, Err(e)),
                },
                other => (name, other),
            })
            .collect()
    }

    /// 지금 필요한 VG의 PV 장치를 [`PVS_EVERY`]마다(처음엔 곧바로) `pvs`로 다시 읽는다.
    async fn refresh_pvs(&mut self, vgs: Vec<String>) {
        let due: Vec<String> = vgs
            .into_iter()
            .filter(|vg| {
                self.pvs_cache
                    .get(vg)
                    .is_none_or(|(at, _)| at.elapsed() >= PVS_EVERY)
            })
            .collect();
        let bin = self.pvs.clone();
        let results = join_all(due.iter().map(|vg| orbivisor_driver::pvs(&bin, vg))).await;
        let now = Instant::now();
        for (vg, result) in due.into_iter().zip(results) {
            let entry = match (result, self.pvs_cache.remove(&vg)) {
                (Ok(devices), _) => Ok(devices),
                // 지난 장치를 두고 다음 간격에 다시 읽는다.
                (Err(e), Some((_, Ok(devices)))) => {
                    tracing::debug!(vg = %vg, error = %e, "cannot list the physical volumes; keeping the last list");
                    Ok(devices)
                }
                (Err(e), _) => Err(e),
            };
            self.pvs_cache.insert(vg, (now, entry));
        }
    }

    /// 디렉터리 probe를 띄운다. 앞 probe가 아직 멈춰 있으면 띄우지 않고 실패다.
    fn dir_pending(&mut self, dir: PathBuf) -> Pending {
        if let Some(task) = self.stuck.get(&dir) {
            if !task.is_finished() {
                return Pending::Done(CheckState::Failing, Some(not_responding(&dir)));
            }
            self.stuck.remove(&dir);
        }
        let probe = self.probe.clone();
        let file = format!(".orbivisor-health-{}", self.node);
        let probed = dir.clone();
        let task = tokio::task::spawn_blocking(move || probe.probe(&probed, &file));
        Pending::Dir { dir, task }
    }

    /// `pool { name }` 검사를 어떻게 할지 정한다.
    fn pool_pending(&mut self, name: &str, pools: &[StoragePool]) -> Pending {
        let unknown = |e: String| Pending::Done(CheckState::Unknown, Some(e));
        let Some(pool) = pools.iter().find(|p| p.name == name) else {
            return unknown(format!("no pool {name}"));
        };
        if !pool.spec.nodes.is_empty() && !pool.spec.nodes.contains(&self.node) {
            return unknown(format!("this node does not use pool {name}"));
        }
        let unsupported =
            |kind: &str| unknown(format!("{kind} pool checks are not supported on this OS"));
        match &pool.spec.backend {
            PoolBackend::Dir { path } => self.dir_pending(path.clone()),
            PoolBackend::Nfs { .. } if !self.linux => unsupported("nfs"),
            PoolBackend::Cephfs { .. } if !self.linux => unsupported("cephfs"),
            PoolBackend::Nfs { .. } | PoolBackend::Cephfs { .. } => {
                // mountinfo는 실제 경로를 적는다.
                let root = std::fs::canonicalize(&self.config.mount_root)
                    .unwrap_or_else(|_| self.config.mount_root.clone());
                let dir = root.join(pool.id.to_string());
                match std::fs::read_to_string(self.config.net.proc.join("self/mountinfo")) {
                    Ok(text)
                        if orbivisor_driver::mounts::is_pool_mounted(
                            &pool.spec.backend,
                            &text,
                            &dir,
                        ) =>
                    {
                        self.dir_pending(dir)
                    }
                    Ok(_) => {
                        let kind = match pool.spec.backend {
                            PoolBackend::Cephfs { .. } => "cephfs",
                            _ => "nfs",
                        };
                        Pending::Done(
                            CheckState::Failing,
                            Some(format!("{kind} pool is not mounted")),
                        )
                    }
                    Err(e) => Pending::Done(
                        CheckState::Failing,
                        Some(format!("cannot read mountinfo: {e}")),
                    ),
                }
            }
            PoolBackend::LvmShared { .. } if !self.linux => unsupported("lvm-shared"),
            PoolBackend::Rbd { .. } if !self.linux => unsupported("rbd"),
            // NVMe 연결은 아래 `pv_paths`가 살아 있는 컨트롤러로 센다(계획 181).
            PoolBackend::LvmShared { vg, iscsi, .. } => {
                let (state, error) = self.lvm_shared(vg, iscsi.as_ref());
                Pending::Done(state, error)
            }
            PoolBackend::Rbd {
                pool,
                namespace,
                user,
                conf,
            } => Pending::Rados(orbivisor_driver::rados_args(
                pool,
                namespace.as_deref(),
                user.as_deref(),
                conf.as_deref(),
            )),
            _ => unknown("pool checks need a shared pool".into()),
        }
    }

    /// 공유 LVM 풀: iSCSI 세션(있으면)과 VG의 PV 아래 경로(multipath)를 sysfs로 본다.
    fn lvm_shared(&self, vg: &str, iscsi: Option<&IscsiTarget>) -> (CheckState, Option<String>) {
        let net = &self.config.net;
        if let Some(t) = iscsi
            && !orbivisor_driver::iscsi_logged_in(net, &t.target)
        {
            return (
                CheckState::Failing,
                Some(format!("no logged-in iscsi session to {}", t.target)),
            );
        }
        let devices = match self.pvs_cache.get(vg).map(|(_, r)| r) {
            Some(Ok(devices)) => devices,
            Some(Err(e)) => return (CheckState::Unknown, Some(e.clone())),
            None => {
                return (
                    CheckState::Unknown,
                    Some("physical volumes are not known yet".into()),
                );
            }
        };
        if devices.is_empty() {
            return (
                CheckState::Failing,
                Some(format!("volume group {vg} has no physical volumes")),
            );
        }
        let (total, running) = devices.iter().fold((0, 0), |(t, r), dev| {
            let p = orbivisor_driver::pv_paths(net, dev);
            (t + p.total, r + p.running)
        });
        let detail = format!("{running} of {total} paths running");
        if running == 0 {
            (CheckState::Failing, Some(detail))
        } else if running < total {
            (CheckState::Degraded, Some(detail))
        } else {
            (CheckState::Ok, None)
        }
    }

    /// 실패·degraded가 시작된 때. 같은 상태가 이어지면 처음 시각을 둔다.
    fn since(&mut self, name: &str, state: CheckState, now: u64) -> Option<u64> {
        match state {
            CheckState::Failing | CheckState::Degraded => {
                let entry = self.since.entry(name.to_string()).or_insert((state, now));
                if entry.0 != state {
                    *entry = (state, now);
                }
                Some(entry.1)
            }
            CheckState::Ok | CheckState::Unknown => {
                self.since.remove(name);
                None
            }
        }
    }

    /// 본딩 상태가 바뀌어 이어지면([`BondWatch`]) 감사 항목을 적고, `degraded`·`down`이 되었으면 기록 Task도
    /// 쓴다. 알림 간격 안의 저하·끊김은 로그만 남긴다.
    async fn notify_bonds(&mut self) {
        let Some(list) = &self.interfaces else {
            return;
        };
        // 사라진 기억 포트를 그 본딩의 `missing` 구성 포트로(리뷰 2 — 대시보드·`bond_degraded`와 같은 판단)
        let mut list = list.clone();
        if let Ok(Some(me)) = self.cluster.get::<NodeSpec>(self.node) {
            orbivisor_types::physical::mark_missing_members(&me.status.known_ports, &mut list);
        }
        let now: BTreeMap<String, BondStatus> = list
            .iter()
            .filter_map(|i| Some((i.name.clone(), i.bond.clone()?)))
            .collect();
        let changes = self.bonds.observe(Instant::now(), &now);
        for change in changes {
            let action = match change.state {
                BondState::Up => {
                    tracing::info!(bond = %change.bond, "all bond ports are up again");
                    "node.bond-recovered"
                }
                BondState::Degraded => {
                    tracing::warn!(detail = %change.detail, "a bond is degraded");
                    "node.bond-degraded"
                }
                BondState::Down => {
                    tracing::warn!(detail = %change.detail, "a bond is down");
                    "node.bond-down"
                }
                // 이 빌드는 만들지 않는다.
                BondState::Unknown => continue,
            };
            if !change.alert {
                tracing::info!(bond = %change.bond, "not reporting the bond change again within {BOND_ALERT_EVERY:?}");
                continue;
            }
            let target = AuditTarget {
                kind: "nodes".into(),
                key: self.name.clone(),
            };
            self.audit
                .record(system_entry(action, target, change.detail.clone()));
            if change.state != BondState::Up {
                self.record_bond(&change).await;
            }
        }
    }

    /// 기록 Task `bond-degraded`(모든 노드가 `ha-checks`를 알 때만 — 옛 노드는 모르는 Task 종류를 읽지 못한다)
    async fn record_bond(&self, change: &BondChange) {
        match orbivisor_api::cluster::missing_feature(&self.cluster, HA_CHECKS) {
            Ok(old) if old.is_empty() => {}
            Ok(_) => return,
            Err(e) => {
                tracing::warn!(error = %e, "cannot record the bond task");
                return;
            }
        }
        let mut record: Task = Resource::new(
            "",
            TaskSpec {
                op: TaskOp::BondDegraded {
                    bond: change.bond.clone(),
                    ports: change.ports.clone(),
                },
                target: self.node,
                node: self.node,
            },
        );
        record.name = record.id.to_string();
        // 실행기는 끝난 Task를 실행하지 않는다.
        record.status = TaskStatus::record(TaskState::Succeeded, None);
        if let Err(e) = self.cluster.create(&record).await {
            tracing::warn!(error = %e, "cannot record the bond task");
        }
    }

    /// 마지막 CPU 탐침 결과를 쓸 수 있으면(모든 노드가 `cpu-models`를 앎) 그것을 돌려주고, 성공한 탐침의 카탈로그가
    /// 클러스터에 없으면 만든다(janitor가 지웠으면 다시). 만들지 못했으면 None이다(앞 기록을 둔다).
    async fn publish_cpu(&self) -> Option<&Probed> {
        let probed = self.cpu.as_ref()?.last()?;
        if !cpu::cpu_models_ready(&self.cluster, &self.name) {
            return None;
        }
        // 올리지 못했으면 `status.cpu`를 새 해시로 옮기지 않는다(리뷰 2 #2). 다음 회차가 다시 한다.
        if let Probed::Ok { catalog, cpu: now } = probed
            && !cpu::publish(&self.cluster, &now.catalog, catalog).await
        {
            return None;
        }
        Some(probed)
    }

    /// `NodeStatus.checks`·`interfaces`·`hotplug`·`firmware_caps`·`confidential`·`cpu`·`topology`·`sdn`을 저장된 값과 다를 때만 쓴다(인터페이스는 읽은 적이
    /// 있을 때만, 64개까지).
    async fn write_status(&self, checks: &[CheckReport]) {
        let probed = self.publish_cpu().await;
        // 모든 노드가 `numa`를 알 때만 쓴다(계획 64 §6).
        let probed_topology = self
            .topology
            .as_ref()
            .and_then(TopologyWatch::last)
            .filter(|_| topology::numa_ready(&self.cluster, &self.name));
        // 모든 노드가 `sdn`을 알 때만 쓴다(계획 65 §7.2).
        let node_sdn = self
            .config
            .sdn
            .as_ref()
            .and_then(SdnReport::get)
            .filter(|_| sdn::sdn_ready(&self.cluster, &self.name))
            .map(|mut s| {
                // physnet·게이트웨이는 모든 노드가 `sdn-routing`을 알 때만 쓴다(계획 66 §7).
                if !sdn::routing_ready(&self.cluster, &self.name) {
                    s.physnets.clear();
                    s.gateway = false;
                }
                // 잠금 상태·중앙의 상대 주소는 모든 노드가 `sdn-services`를 알 때만(계획 67 §13).
                if !sdn::services_ready(&self.cluster, &self.name) {
                    s.lockdown = None;
                    s.peers.clear();
                    s.raft_peers.clear();
                }
                if !sdn::failover_ready(&self.cluster, &self.name) {
                    s.tunnels_up.clear();
                    s.tunnels_down.clear();
                }
                s
            });
        // 모든 노드가 `sdn-services`를 알 때만 쓴다(계획 67 §13).
        let qos = self
            .config
            .qos
            .filter(|_| sdn::services_ready(&self.cluster, &self.name));
        let interfaces = self
            .interfaces
            .as_deref()
            .map(orbivisor_driver::reported_interfaces);
        let interfaces = interfaces.as_ref();
        // 지금 이 노드에 있는 모든 인터페이스(64개 상한 밖 포함) — 사라진 기억 포트를 가린다.
        let present: Option<BTreeSet<&str>> = self
            .interfaces
            .as_ref()
            .map(|all| all.iter().map(|i| i.name.as_str()).collect());
        // 기억 포트의 쓰임(관리)을 셈할 노드 API 주소
        let address = match self.cluster.get::<NodeSpec>(self.node) {
            Ok(Some(me)) => me.spec.address,
            _ => String::new(),
        };
        let now_ms = unix_now().saturating_mul(1000);
        let written = bootstrap::update_node_status(&self.cluster, |status| {
            let mut changed = false;
            if status.checks != checks {
                status.checks = checks.to_vec();
                changed = true;
            }
            if let Some(list) = interfaces
                && status.interfaces != *list
            {
                status.interfaces = list.clone();
                changed = true;
            }
            // 옛 리더가 모르는 필드를 버리고 상태를 다시 썼으면 핫플러그 능력을 다시 쓴다.
            if let Some(hotplug) = self.config.hotplug
                && status.hotplug != Some(hotplug)
            {
                status.hotplug = Some(hotplug);
                changed = true;
            }
            if let Some(caps) = self.config.firmware_caps
                && status.firmware_caps != Some(caps)
            {
                status.firmware_caps = Some(caps);
                changed = true;
            }
            if let Some(cvm) = &self.config.confidential
                && status.confidential.as_ref() != Some(cvm)
            {
                status.confidential = Some(cvm.clone());
                changed = true;
            }
            if let Some(iso) = &self.config.qemu_isolation
                && status.qemu_isolation.as_ref() != Some(iso)
            {
                status.qemu_isolation = Some(iso.clone());
                changed = true;
            }
            if let Some(probed) = probed {
                let cpu = probed.node_cpu(status.cpu.as_ref());
                if status.cpu.as_ref() != Some(&cpu) {
                    status.cpu = Some(cpu);
                    changed = true;
                }
            }
            if let Some(t) = probed_topology {
                let t = topology::keep_time(status.topology.as_ref(), t);
                if status.topology.as_ref() != Some(&t) {
                    status.topology = Some(t);
                    changed = true;
                }
            }
            if let Some(q) = qos
                && status.qos != q
            {
                status.qos = q;
                changed = true;
            }
            if let Some(report) = self.lockdown.as_ref().and_then(|w| w.report.as_ref())
                && status.lockdown != *report
            {
                status.lockdown = report.clone();
                changed = true;
            }
            if let Some(mut facts) = self.security.as_ref().and_then(|w| w.report.clone()) {
                // AK·quote를 해 본 결과가 장치·도구 확인보다 앞선다(계획 105 §3.2).
                if let Some(ready) = self.attest.as_ref().and_then(|w| w.ready) {
                    facts.attest_ready = Some(ready);
                }
                if status.security.as_ref() != Some(&facts) {
                    status.security = Some(facts);
                    changed = true;
                }
            }
            if let Some(report) = self.containers.as_ref().and_then(|w| w.report.as_ref())
                && status.containers.as_ref() != Some(report)
            {
                status.containers = Some(report.clone());
                changed = true;
            }
            if let Some(report) = self.shares.as_ref().and_then(|w| w.report.as_ref())
                && status.shares.as_ref() != Some(report)
            {
                status.shares = Some(report.clone());
                changed = true;
            }
            if let Some(att) = self.attest.as_ref().and_then(|w| w.report.as_ref())
                && status.attestation.as_ref() != Some(att)
            {
                status.attestation = Some(att.clone());
                changed = true;
            }
            if let Some(report) = self.exec_watch.as_ref().and_then(|w| w.report.as_ref())
                && status.exec_watch.as_ref() != Some(report)
            {
                status.exec_watch = Some(report.clone());
                changed = true;
            }
            if let Some(s) = &node_sdn
                && status.sdn.as_ref() != Some(s)
            {
                status.sdn = Some(s.clone());
                changed = true;
            }
            // 역할이 업링크·underlay·service였던 포트를 기억한다(리뷰 2, 지난 기억에서 이어 감 — 장애 순간 주소가
            // 떨어지거나 netdev가 사라져도 그 역할 그대로 끊김으로 본다). 리더가 `forget-ports`로 지운 것은 다시 넣지
            // 않는다(이 회차가 읽은 상태에 이미 빠져 있다).
            if let Some(present) = &present
                && interfaces.is_some()
            {
                let known =
                    orbivisor_types::physical::remember_ports(status, &address, present, now_ms);
                if status.known_ports != known {
                    status.known_ports = known;
                    changed = true;
                }
            }
            changed
        })
        .await;
        if let Err(e) = written {
            tracing::warn!(
                error = format!("{e:#}"),
                "cannot record the HA check results"
            );
        }
    }
}

/// 검사 하나를 이번 회차에 어떻게 할지
enum Pending {
    Done(CheckState, Option<String>),
    Ping {
        addresses: Vec<IpAddr>,
        via: Option<String>,
        need: u8,
    },
    Dir {
        dir: PathBuf,
        task: JoinHandle<std::io::Result<()>>,
    },
    Rados(Vec<String>),
}

fn not_responding(dir: &Path) -> String {
    format!("{} is not responding", dir.display())
}

/// 한 회차: 이 노드의 모든 검사를 동시에 돌려 리스 갱신에 싣고, 바뀌었으면 노드 상태에 쓴다. 이 노드에서 도는 VM의
/// 보류 `cpu`도 다시 셈한다. 결과는 이름 순이다.
pub async fn run_once(state: &mut State) -> Vec<CheckReport> {
    if let Some(watch) = &mut state.cpu {
        watch.poll().await;
    }
    if state.topology.is_some() || state.pins.is_some() {
        // 설정을 읽지 못하면 이번 회차는 건너뛴다(없는 것으로 보고 되돌리지 않게).
        match state.cluster.get::<NodeSpec>(state.node) {
            Ok(me) => {
                let resources = me.and_then(|n| n.spec.host_resources);
                if let Some(watch) = &mut state.topology {
                    watch.poll(resources.as_ref(), unix_now()).await;
                }
                if let Some(pins) = &mut state.pins {
                    pins.poll(&state.cluster, state.node, resources.as_ref())
                        .await;
                }
            }
            Err(e) => tracing::warn!(error = %e, "cannot read this node's host resources"),
        }
    }
    if let Some(watch) = &mut state.lockdown {
        // 설정을 읽지 못하면 이번 회차는 건너뛴다(없는 것으로 보고 되돌리지 않게).
        match crate::lockdown::wanted(&state.cluster)
            .and_then(|w| Ok((w, crate::lockdown::banner_wanted(&state.cluster)?)))
        {
            Ok((want, banner)) => watch.poll(want, banner).await,
            Err(e) => tracing::warn!(error = %e, "cannot read the lockdown settings"),
        }
    }
    if let Some(watch) = &mut state.containers {
        watch.poll().await;
    }
    if let Some(watch) = &mut state.shares {
        watch.poll().await;
    }
    if let Some(watch) = &mut state.security {
        watch.poll().await;
    }
    if let Some(watch) = &mut state.attest {
        // 설정·challenge를 읽지 못하면 이번 회차는 건너뛴다.
        match crate::attest::wanted(&state.cluster, state.node) {
            Ok(want) => watch.poll(want).await,
            Err(e) => tracing::warn!(error = %e, "cannot read the host trust challenge"),
        }
    }
    if let Some(watch) = &mut state.exec_watch {
        // 설정·승인을 읽지 못하면 이번 회차는 건너뛴다(꺼진 것으로 보지 않게).
        match crate::exec_watch::wanted(&state.cluster, state.node) {
            Ok(want) => watch.poll(want).await,
            Err(e) => tracing::warn!(error = %e, "cannot read the executable watch settings"),
        }
    }
    state.resolve_hosts().await;
    state.refresh_interfaces().await;
    let checks = match state.cluster.list::<HaCheckSpec>() {
        Ok((_, checks)) => checks,
        Err(e) => {
            tracing::warn!(error = %e, "cannot read the HA checks");
            return state.cluster.lease_checks();
        }
    };
    let mut targets: Vec<(String, Result<HaCheckTarget, String>)> = checks
        .iter()
        .filter(|c| c.spec.enabled)
        .filter_map(|c| Some((c.name.clone(), Ok(c.spec.target_for(&state.name)?.clone()))))
        .collect();
    let interfaces = state.interfaces.as_deref().unwrap_or_default();
    let autos = auto_checks(&state.hosts, interfaces);
    let autos = state.remember_auto(autos);
    // 다중 조건 검사의 노드 잎: (검사 이름, 리비전, 잎 이름들)과 잎마다의 대상. 클러스터 링크 잎은 자동 검사의 대상을 쓴다.
    let mut trees: Vec<(String, u64, Vec<String>)> = Vec::new();
    let mut parts: Vec<Result<HaCheckTarget, String>> = Vec::new();
    for c in checks.iter().filter(|c| c.spec.enabled) {
        let Some(when) = &c.spec.when else {
            continue;
        };
        let leaves = when.node_leaves();
        trees.push((
            c.name.clone(),
            c.revision,
            leaves.iter().map(|l| leaf_name(l)).collect(),
        ));
        parts.extend(leaves.into_iter().map(|l| leaf_target(l, &autos)));
    }
    targets.extend(autos);
    targets.sort_by(|a, b| a.0.cmp(&b.0));
    let singles = targets.len();
    targets.extend(parts.into_iter().map(|t| (String::new(), t)));

    let has_pool = targets
        .iter()
        .any(|(_, t)| matches!(t, Ok(HaCheckTarget::Pool { .. })));
    let pools = if has_pool {
        match state.cluster.list::<StoragePoolSpec>() {
            Ok((_, pools)) => pools,
            Err(e) => {
                tracing::warn!(error = %e, "cannot read the storage pools");
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    if state.linux {
        let vgs: Vec<String> = targets
            .iter()
            .filter_map(|(_, t)| match t {
                Ok(HaCheckTarget::Pool { name }) => pools.iter().find(|p| p.name == *name),
                _ => None,
            })
            .filter_map(|p| match &p.spec.backend {
                PoolBackend::LvmShared { vg, .. } => Some(vg.clone()),
                _ => None,
            })
            .collect();
        state.refresh_pvs(vgs).await;
    }

    let mut pending = Vec::with_capacity(targets.len());
    for (_, target) in &targets {
        let p = match target {
            Err(e) => Pending::Done(CheckState::Unknown, Some(e.clone())),
            Ok(HaCheckTarget::Link { iface }) => state.missing_iface(iface).unwrap_or_else(|| {
                let probe = orbivisor_driver::link_state(&state.config.net, iface);
                Pending::Done(probe.state, probe.error)
            }),
            // 보낼 인터페이스(`via`)가 없으면 링크 검사와 같게 본다.
            Ok(HaCheckTarget::Ping {
                addresses,
                via,
                need,
            }) => via
                .as_deref()
                .and_then(|v| state.missing_iface(v))
                .unwrap_or_else(|| Pending::Ping {
                    addresses: addresses.clone(),
                    via: via.clone(),
                    need: *need,
                }),
            Ok(HaCheckTarget::Pool { name }) => state.pool_pending(name, &pools),
        };
        pending.push(p);
    }

    let deadline = Instant::now() + state.probe_timeout;
    let (ping, rados) = (state.config.ping.clone(), state.rados.clone());
    let results = join_all(
        pending
            .into_iter()
            .map(|p| evaluate(p, &ping, &rados, deadline)),
    )
    .await;

    let now = unix_now();
    let mut reports = Vec::with_capacity(results.len());
    let mut results = results.into_iter();
    for ((name, _), (check_state, error, stuck)) in
        targets.into_iter().take(singles).zip(results.by_ref())
    {
        if let Some((dir, task)) = stuck {
            state.stuck.insert(dir, task);
        }
        let since = state.since(&name, check_state, now);
        reports.push(CheckReport::new(name, check_state, error, since));
    }
    // 다중 조건 검사: 잎 결과를 차례대로 모은다. 오류는 처음으로 통과하지 못한 잎의 것(잎 이름과 함께).
    for (name, rev, leaves) in trees {
        let mut states = Vec::with_capacity(leaves.len());
        let mut first = None;
        for leaf in &leaves {
            let Some((check_state, error, stuck)) = results.next() else {
                break;
            };
            if let Some((dir, task)) = stuck {
                state.stuck.insert(dir, task);
            }
            if first.is_none() && check_state != CheckState::Ok {
                first = Some(match error {
                    Some(e) => format!("{leaf}: {e}"),
                    None => format!("{leaf}: {check_state:?}").to_lowercase(),
                });
            }
            states.push(check_state);
        }
        reports.push(CheckReport::parts(name, states, rev, first));
    }
    reports.sort_by(|a, b| a.name.cmp(&b.name));
    state
        .since
        .retain(|name, _| reports.iter().any(|r| r.name == *name));
    state.cluster.set_lease_checks(reports.clone());
    state.notify_bonds().await;
    state.write_status(&reports).await;
    // 기준·숨김 목록·카탈로그가 바뀌었으면 이 노드에서 도는 VM의 보류 `cpu`를 다시 쓴다(계획 63, 달라졌을 때만).
    if let Err(e) = orbivisor_reconciler::cpu::refresh_pending(&state.cluster, state.node).await {
        tracing::warn!(error = %e, "cannot refresh the pending CPU changes");
    }
    reports
}

/// 정해진 검사 하나를 끝낸다. 시간을 넘긴 디렉터리 probe는 그 작업을 돌려준다(`stuck`에 둔다).
async fn evaluate(
    pending: Pending,
    ping: &Path,
    rados: &Path,
    deadline: Instant,
) -> (
    CheckState,
    Option<String>,
    Option<(PathBuf, JoinHandle<std::io::Result<()>>)>,
) {
    match pending {
        Pending::Done(state, error) => (state, error, None),
        Pending::Ping {
            addresses,
            via,
            need,
        } => {
            let results = join_all(
                addresses
                    .iter()
                    .map(|a| orbivisor_driver::ping(ping, *a, via.as_deref(), PING_TIMEOUT)),
            )
            .await;
            let answered = results.iter().filter(|r| r.is_ok()).count();
            if answered >= usize::from(need) {
                return (CheckState::Ok, None, None);
            }
            // 핑을 돌릴 수 없으면(없음, 권한) 대상의 실패가 아니다.
            if let Some(e) = results.iter().find_map(|r| match r {
                Err(e @ ProbeError::Unavailable(_)) => Some(e),
                _ => None,
            }) {
                return (e.state(), Some(e.to_string()), None);
            }
            let first = results
                .iter()
                .find_map(|r| r.as_ref().err())
                .map(|e| format!(": {e}"))
                .unwrap_or_default();
            let error = format!(
                "{answered} of {} addresses answered{first}",
                addresses.len()
            );
            (CheckState::Failing, Some(error), None)
        }
        Pending::Dir { dir, mut task } => {
            match tokio::time::timeout_at(deadline, &mut task).await {
                Ok(Ok(Ok(()))) => (CheckState::Ok, None, None),
                Ok(Ok(Err(e))) => (
                    CheckState::Failing,
                    Some(format!("{}: {e}", dir.display())),
                    None,
                ),
                Ok(Err(e)) => (CheckState::Failing, Some(e.to_string()), None),
                Err(_) => (
                    CheckState::Failing,
                    Some(not_responding(&dir)),
                    Some((dir, task)),
                ),
            }
        }
        Pending::Rados(args) => match orbivisor_driver::rados(rados, &args).await {
            Ok(()) => (CheckState::Ok, None, None),
            Err(e) => (e.state(), Some(e.to_string()), None),
        },
    }
}

/// 다중 조건 검사의 노드 잎 하나를 잴 대상: `link`·`ping`·`pool`은 같은 대상, `cluster_link(n)`은 자동 검사
/// `cluster-link-<n>`의 대상(없으면 이유 — 모름)
fn leaf_target(
    leaf: &HaCondition,
    autos: &[(String, Result<HaCheckTarget, String>)],
) -> Result<HaCheckTarget, String> {
    match leaf {
        HaCondition::Link { iface } => Ok(HaCheckTarget::Link {
            iface: iface.clone(),
        }),
        HaCondition::Ping {
            addresses,
            via,
            need,
        } => Ok(HaCheckTarget::Ping {
            addresses: addresses.clone(),
            via: via.clone(),
            need: *need,
        }),
        HaCondition::Pool { name, .. } => Ok(HaCheckTarget::Pool { name: name.clone() }),
        HaCondition::ClusterLink { n } => {
            let name = format!("{AUTO_PREFIX}{n}");
            autos.iter().find(|(a, _)| *a == name).map_or_else(
                || Err(format!("this node has no cluster link {n}")),
                |(_, t)| t.clone(),
            )
        }
        other => Err(format!("{} is not measured by the node", other.kind())),
    }
}

/// 클러스터 링크마다의 자동 관리 검사(`cluster-link-1`부터): 그 호스트의 IP를 가진 인터페이스의 `link`. 그런
/// 인터페이스가 없거나 이름을 풀지 못했으면 이유(`unknown`)다.
pub fn auto_checks(
    hosts: &[Host],
    interfaces: &[NodeInterface],
) -> Vec<(String, Result<HaCheckTarget, String>)> {
    hosts
        .iter()
        .enumerate()
        .map(|(i, host)| {
            let name = format!("{AUTO_PREFIX}{}", i + 1);
            let Some(ips) = &host.ips else {
                return (name, Err(format!("cannot resolve {}", host.name)));
            };
            let found = interfaces.iter().find(|iface| {
                iface.addresses.iter().any(|cidr| {
                    let addr = cidr.split_once('/').map_or(cidr.as_str(), |(a, _)| a);
                    addr.parse::<IpAddr>().is_ok_and(|a| ips.contains(&a))
                })
            });
            let target = match found {
                Some(iface) => Ok(HaCheckTarget::Link {
                    iface: iface.name.clone(),
                }),
                None => Err(format!("no interface has address {}", host.name)),
            };
            (name, target)
        })
        .collect()
}

/// 본딩 하나의 상태 바뀜
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BondChange {
    pub bond: String,
    /// 새 상태
    pub state: BondState,
    /// 감사 항목의 설명(`bond0: eno2 down, eno3 lacp_mismatch`)
    pub detail: String,
    /// `up`이 아닌 포트(`eno2: down`)
    pub ports: Vec<String>,
    /// 감사 항목(저하·끊김이면 기록 Task도)을 남긴다. 알림 간격 안의 저하·끊김(나빠진 `degraded → down`은
    /// 빼고)과 알리지 않은 저하·끊김의 회복은 false다(로그만).
    pub alert: bool,
}

/// 본딩 상태 알림. 새 상태가 [`BOND_STEADY_ROUNDS`]회차 이어져야 바뀐 것으로 보고, 저하·끊김 알림은 본딩마다
/// [`BOND_ALERT_EVERY`]에 한 번까지다. 다만 `degraded`에서 `down`으로 나빠지면 간격과 상관없이 알린다. 회복은
/// 저하·끊김을 알렸을 때만 알린다(알리지 않은 저하의 회복만 알리지 않게). 처음 보는 본딩(노드 시작 포함)은 `up`에서
/// 시작한다.
#[derive(Debug, Default)]
pub struct BondWatch {
    bonds: BTreeMap<String, BondTrack>,
}

#[derive(Debug)]
struct BondTrack {
    /// 마지막으로 바뀐 것으로 본 상태
    state: BondState,
    /// 다른 상태와 그 상태가 이어진 회차 수
    pending: Option<(BondState, u32)>,
    /// 마지막 저하·끊김 알림
    alerted: Option<Instant>,
    /// 지금의 저하·끊김을 알렸다(회복은 그때만 알린다).
    reported: bool,
}

impl BondWatch {
    /// 이번 회차의 본딩 상태(`now`, 시각 `at`)를 보고 알릴 바뀜을 돌려준다. 사라진 본딩은 잊는다.
    pub fn observe(&mut self, at: Instant, now: &BTreeMap<String, BondStatus>) -> Vec<BondChange> {
        self.bonds.retain(|name, _| now.contains_key(name));
        let mut changes = vec![];
        for (name, status) in now {
            let track = self.bonds.entry(name.clone()).or_insert(BondTrack {
                state: BondState::Up,
                pending: None,
                alerted: None,
                reported: false,
            });
            if status.state == track.state {
                track.pending = None;
                continue;
            }
            let rounds = match track.pending {
                Some((state, n)) if state == status.state => n + 1,
                _ => 1,
            };
            if rounds < BOND_STEADY_ROUNDS {
                track.pending = Some((status.state, rounds));
                continue;
            }
            let worse = track.state == BondState::Degraded && status.state == BondState::Down;
            track.state = status.state;
            track.pending = None;
            let alert = match status.state {
                BondState::Up => std::mem::take(&mut track.reported),
                BondState::Unknown => false,
                BondState::Degraded | BondState::Down => {
                    worse
                        || track
                            .alerted
                            .is_none_or(|t| at.saturating_duration_since(t) >= BOND_ALERT_EVERY)
                }
            };
            if alert && status.state != BondState::Up {
                track.alerted = Some(at);
                track.reported = true;
            }
            changes.push(BondChange {
                bond: name.clone(),
                state: status.state,
                detail: if status.state == BondState::Up {
                    format!("{name}: all ports up")
                } else {
                    orbivisor_driver::bond_detail(name, status)
                },
                ports: status
                    .ports
                    .iter()
                    .filter(|p| p.state != PortState::Up)
                    .map(|p| {
                        format!(
                            "{}: {}",
                            p.name,
                            orbivisor_driver::hostcheck::port_state_name(p.state)
                        )
                    })
                    .collect(),
                alert,
            });
        }
        changes
    }
}

/// `ip -j -d addr show`의 출력
async fn ip_addr_json(bin: &Path) -> Result<String, String> {
    let run = tokio::process::Command::new(bin)
        .args(["-j", "-d", "addr", "show"])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = match tokio::time::timeout(IP_TIMEOUT, run).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return Err(format!("cannot run ip: {e}")),
        Err(_) => return Err(format!("ip timed out after {IP_TIMEOUT:?}")),
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let line = stderr.lines().map(str::trim).find(|l| !l.is_empty());
        return Err(line.map_or_else(|| format!("ip failed: {}", out.status), str::to_string));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("unexpected ip output: {e}"))
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use orbivisor_api::AuditConfig;
    use orbivisor_types::audit::AuditQuery;
    use orbivisor_types::ha_check::{HaCheckRole, HaCheckSpec};
    use orbivisor_types::node::{InterfaceKind, NodeSpec};

    use super::*;
    use crate::bootstrap::tests::single_node;

    struct Setup {
        dir: tempfile::TempDir,
        cluster: Arc<Cluster>,
        node: Uuid,
        net: NetFs,
        audit: Arc<AuditLog>,
    }

    /// 한 노드 클러스터와 이름 `n1`인 Node(`ha-checks`를 앎), 빈 가짜 sysfs·procfs, 감사 로그
    async fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, NodeId(node)) = single_node(&dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let mut me: orbivisor_types::node::Node = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        me.id = node;
        me.status.features = vec![HA_CHECKS.into()];
        cluster.create(&me).await.unwrap();
        let net = NetFs::under(dir.path().join("root"));
        std::fs::create_dir_all(&net.sys).unwrap();
        std::fs::create_dir_all(&net.proc).unwrap();
        let audit = Arc::new(
            AuditLog::open(AuditConfig {
                dir: dir.path().join("audit"),
                node: "n1".into(),
                max_file_size: 1 << 20,
                max_files: 2,
            })
            .unwrap(),
        );
        Setup {
            dir,
            cluster,
            node,
            net,
            audit,
        }
    }

    impl Setup {
        /// 링크 호스트가 `hosts`인 검사기 상태. `ip`는 없는 명령이다(인터페이스를 모름).
        fn state(&self, hosts: &[&str]) -> State {
            let mut state = State::new(
                self.cluster.clone(),
                "n1".into(),
                CheckerConfig {
                    ping: "/nonexistent/ping".into(),
                    net: self.net.clone(),
                    mount_root: self.dir.path().join("pools"),
                    hosts: hosts.iter().map(|h| h.to_string()).collect(),
                    hotplug: None,
                    firmware_caps: None,
                    confidential: None,
                    qos: None,
                    qemu_isolation: None,
                    lockdown: None,
                    security: None,
                    containers: None,
                    shares: false,
                    attest: None,
                    exec_watch: None,
                    sdn: None,
                },
                self.audit.clone(),
            );
            state.ip = "/nonexistent/ip".into();
            state.lldpcli = Lldpcli::Missing(Instant::now());
            state
        }

        /// 가짜 sysfs에 인터페이스 하나(operstate, carrier)
        fn link(&self, name: &str, operstate: &str, carrier: u8) {
            let dir = self.net.sys.join("class/net").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("operstate"), format!("{operstate}\n")).unwrap();
            std::fs::write(dir.join("carrier"), format!("{carrier}\n")).unwrap();
        }

        async fn check(&self, name: &str, spec: HaCheckSpec) {
            self.cluster
                .create(&Resource::new(name, spec))
                .await
                .unwrap();
        }

        fn node(&self) -> orbivisor_types::node::Node {
            self.cluster.get::<NodeSpec>(self.node).unwrap().unwrap()
        }

        fn tasks(&self) -> Vec<Task> {
            self.cluster.list::<TaskSpec>().unwrap().1
        }

        /// 실행 파일 셸 스크립트를 쓴다(쓰는 동안 연 파일을 다른 스레드의 fork가 물려받지 않게 셸이 쓴다).
        fn script(&self, name: &str, text: &str) -> PathBuf {
            use std::io::Write;
            let path = self.dir.path().join(name);
            let mut sh = std::process::Command::new("/bin/sh")
                .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
                .arg(&path)
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            sh.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
            assert!(sh.wait().unwrap().success());
            path
        }

        /// `ip -j -d addr show` 대신 `json`을 찍는 가짜 `ip`
        fn fake_ip(&self, state: &mut State, json: &str) {
            state.ip = self.script("fake-ip", &format!("#!/bin/sh\ncat <<'EOF'\n{json}\nEOF\n"));
        }
    }

    fn spec(role: HaCheckRole, target: HaCheckTarget) -> HaCheckSpec {
        HaCheckSpec {
            role,
            target: Some(target),
            when: None,
            on_fail: None,
            grace_secs: 10,
            nodes: BTreeMap::new(),
            enabled: true,
            observe: false,
        }
    }

    fn link(iface: &str) -> HaCheckTarget {
        HaCheckTarget::Link {
            iface: iface.into(),
        }
    }

    fn states(reports: &[CheckReport]) -> Vec<(&str, CheckState)> {
        reports.iter().map(|r| (r.name.as_str(), r.state)).collect()
    }

    /// 검사가 없으면 결과가 비고, 리스 갱신에 실을 결과도 비운다.
    #[tokio::test]
    async fn no_checks_report_nothing() {
        let s = setup().await;
        s.cluster
            .set_lease_checks(vec![CheckReport::new("old", CheckState::Ok, None, None)]);
        let mut state = s.state(&[]);
        assert!(run_once(&mut state).await.is_empty());
        assert!(s.cluster.lease_checks().is_empty());
        assert!(s.node().status.checks.is_empty());
    }

    /// 노드 상태의 핫플러그 능력이 지워지면(옛 리더가 다시 씀) 다음 회차에 다시 쓴다. 같으면 쓰지 않는다.
    #[tokio::test]
    async fn the_hotplug_capabilities_are_written_again_when_cleared() {
        let s = setup().await;
        let caps = NodeHotplug {
            cpu: true,
            memory: false,
            memory_prealloc: false,
        };
        let mut state = s.state(&[]);
        state.config.hotplug = Some(caps);
        let firmware = FirmwareCaps {
            tpm: true,
            secure_boot: false,
        };
        state.config.firmware_caps = Some(firmware);
        run_once(&mut state).await;
        assert_eq!(s.node().status.hotplug, Some(caps));
        assert_eq!(s.node().status.firmware_caps, Some(firmware));
        let revision = s.node().revision;
        run_once(&mut state).await;
        assert_eq!(s.node().revision, revision);

        bootstrap::update_node_status(&s.cluster, |status| {
            status.hotplug = None;
            status.firmware_caps = None;
            true
        })
        .await
        .unwrap();
        run_once(&mut state).await;
        assert_eq!(s.node().status.hotplug, Some(caps));
        assert_eq!(s.node().status.firmware_caps, Some(firmware));
    }

    /// 기밀 컴퓨팅 능력(계획 106 §3)도 `firmware_caps`처럼 노드 상태의 값이 다르면(옛 리더가 지움) 다시 쓰고, 같으면 쓰지
    /// 않는다. 능력이 없는 노드(None)는 건드리지 않는다.
    #[tokio::test]
    async fn the_confidential_capabilities_are_written_again_when_cleared() {
        use orbivisor_types::cvm::{CvmState, CvmSupport, NodeConfidential};
        let s = setup().await;
        let support = |state| CvmSupport {
            state,
            reason: None,
            slots: None,
            firmware: None,
            firmware_sha256: None,
            qgs: false,
        };
        let caps = NodeConfidential {
            sev_snp: support(CvmState::Unsupported),
            tdx: support(CvmState::Ready),
        };
        let mut state = s.state(&[]);
        state.config.confidential = Some(caps.clone());
        run_once(&mut state).await;
        assert_eq!(s.node().status.confidential, Some(caps.clone()));
        let revision = s.node().revision;
        run_once(&mut state).await;
        assert_eq!(s.node().revision, revision);
        bootstrap::update_node_status(&s.cluster, |status| {
            status.confidential = None;
            true
        })
        .await
        .unwrap();
        run_once(&mut state).await;
        assert_eq!(s.node().status.confidential, Some(caps.clone()));
        // 능력이 없는 노드의 검사 루프는 적힌 값을 지우지 않는다(등록이 노드 값을 쓴다).
        state.config.confidential = None;
        run_once(&mut state).await;
        assert_eq!(s.node().status.confidential, Some(caps));
    }

    /// 보안 사실(계획 104 §3): 첫 회차에 읽기 시작해 끝난 뒤 회차에 쓰고, 같으면 다시 쓰지 않으며 [`SECURITY_EVERY`]
    /// 회차 뒤에야 다시 읽는다.
    #[tokio::test]
    async fn security_facts_are_read_every_five_minutes_and_written_on_change() {
        let s = setup().await;
        let mut state = s.state(&[]);
        let dir = s.dir.path().join("security");
        std::fs::create_dir_all(dir.join("sys/fs/selinux")).unwrap();
        std::fs::write(dir.join("sys/fs/selinux/enforce"), "1").unwrap();
        let mut watch = SecurityWatch::new(SecurityEnv {
            sys: dir.join("sys"),
            proc: dir.join("proc"),
            sshd: dir.join("none/sshd"),
            timedatectl: dir.join("none/timedatectl"),
            systemctl: dir.join("none/systemctl"),
            attest: None,
        });
        watch.poll().await;
        while !watch.task.as_ref().unwrap().is_finished() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        state.security = Some(watch);
        run_once(&mut state).await;
        let facts = s.node().status.security.unwrap();
        assert_eq!(
            facts.selinux,
            Some(orbivisor_types::node::SelinuxMode::Enforcing)
        );
        assert_eq!(facts.ssh_root_login, Some(false));
        let revision = s.node().revision;
        run_once(&mut state).await;
        assert_eq!(s.node().revision, revision);
        // 바뀌어도 5분이 지나기 전에는 읽지 않는다.
        std::fs::write(dir.join("sys/fs/selinux/enforce"), "0").unwrap();
        let watch = state.security.as_ref().unwrap();
        assert!(watch.task.is_none());
        assert_eq!(watch.wait, SECURITY_EVERY - 3);
    }

    /// 컨테이너를 켤 수 있는지(계획 175): 살핀 결과를 노드 상태에 쓰고 같으면 다시 쓰지 않는다.
    #[tokio::test]
    async fn the_container_probe_is_written_on_change() {
        let s = setup().await;
        let mut state = s.state(&[]);
        let dir = s.dir.path().join("probe");
        let mut watch = ContainerWatch::new(ProbeEnv {
            crun: dir.join("none/crun"),
            ..ProbeEnv::new(&dir.join("sys"), &dir.join("proc"))
        });
        watch.poll().await;
        while !watch.task.as_ref().unwrap().is_finished() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        state.containers = Some(watch);
        run_once(&mut state).await;
        let containers = s.node().status.containers.unwrap();
        assert!(!containers.ready);
        assert_eq!(containers.reason.as_deref(), Some("crun is not installed"));
        let revision = s.node().revision;
        run_once(&mut state).await;
        assert_eq!(s.node().revision, revision);
    }

    /// 호스트 신뢰(계획 105 §3.2): 모드가 off면 challenge가 있어도 quote하지 않는다. 켜면 새 nonce에 한 번 quote해 끝난 뒤
    /// 회차에 `attestation`을 쓰고(`attest_ready`도 참), 같은 nonce에는 다시 하지 않는다. 다시 시작한 감시는 저장된 nonce를
    /// 답한 것으로 본다. 새 nonce면 다시 한다.
    #[tokio::test]
    async fn challenges_are_answered_once_per_nonce() {
        use orbivisor_types::host_trust::{
            Challenge, HostTrustMode, HostTrustSettings, NodeTrust, NodeTrustSpec, NodeTrustStatus,
        };
        use orbivisor_types::settings::{SETTINGS_NAME, Settings, SettingsSpec};

        let s = setup().await;
        let fake = crate::attest::tests::Fake::new();
        let mut state = s.state(&[]);
        let quotes = || {
            std::fs::read_to_string(fake.dir.join("log"))
                .unwrap_or_default()
                .lines()
                .filter(|l| l.starts_with("tpm2_quote"))
                .count()
        };
        let mut trust: NodeTrust = Resource::new("n1", NodeTrustSpec::default());
        trust.id = s.node;
        trust.status.challenge = Some(Challenge {
            nonce: "01".repeat(32),
            issued_at: 1,
        });
        s.cluster.create(&trust).await.unwrap();
        // 보안 사실이 이미 읽혀 있다(장치·도구 확인은 거짓).
        let mut security = SecurityWatch::new(SecurityEnv {
            sys: s.dir.path().join("none"),
            proc: s.dir.path().join("none"),
            sshd: "/nonexistent/sshd".into(),
            timedatectl: "/nonexistent/timedatectl".into(),
            systemctl: "/nonexistent/systemctl".into(),
            attest: None,
        });
        security.report = Some(NodeSecurity {
            attest_ready: Some(false),
            ..Default::default()
        });
        security.wait = SECURITY_EVERY;
        state.security = Some(security);
        state.attest = Some(AttestWatch::new(fake.env.clone(), None));
        let settle = |state: &mut State| {
            let watch = state.attest.as_ref().unwrap();
            watch.task.as_ref().map(|(_, t)| t.is_finished())
        };
        // 모드 off
        run_once(&mut state).await;
        assert!(settle(&mut state).is_none());
        assert_eq!(quotes(), 0);
        let mut settings: Settings = Resource::new(
            SETTINGS_NAME,
            SettingsSpec {
                host_trust: Some(HostTrustSettings {
                    mode: HostTrustMode::Audit,
                    pcrs: vec![0, 7],
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        settings.id = Uuid::new_v4();
        s.cluster.create(&settings).await.unwrap();
        run_once(&mut state).await;
        while settle(&mut state) == Some(false) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(quotes(), 1);
        run_once(&mut state).await;
        let node = s.node();
        let att = node.status.attestation.unwrap();
        assert_eq!(att.nonce, "01".repeat(32));
        assert_eq!(att.pcrs.keys().copied().collect::<Vec<_>>(), [0, 7]);
        assert_eq!(node.status.security.unwrap().attest_ready, Some(true));
        let revision = s.node().revision;
        run_once(&mut state).await;
        run_once(&mut state).await;
        assert_eq!(quotes(), 1);
        assert_eq!(s.node().revision, revision);
        // 다시 시작: 저장된 nonce에는 답하지 않는다.
        let mut config = s.state(&[]).config;
        config.attest = Some(fake.env.clone());
        let mut state = State::new(s.cluster.clone(), "n1".into(), config, s.audit.clone());
        state.ip = "/nonexistent/ip".into();
        state.lldpcli = Lldpcli::Missing(Instant::now());
        assert_eq!(
            state.attest.as_ref().unwrap().answered,
            Some("01".repeat(32))
        );
        run_once(&mut state).await;
        assert!(settle(&mut state).is_none());
        // 새 challenge
        s.cluster
            .update_status::<NodeTrustSpec>(
                s.node,
                &NodeTrustStatus {
                    challenge: Some(Challenge {
                        nonce: "02".repeat(32),
                        issued_at: 2,
                    }),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        run_once(&mut state).await;
        while settle(&mut state) == Some(false) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        run_once(&mut state).await;
        assert_eq!(quotes(), 2);
        assert_eq!(s.node().status.attestation.unwrap().nonce, "02".repeat(32));
        // 같은 challenge에 비밀이 오면 한 번 더 답하고, 비밀이 사라져도 다시 하지 않는다.
        let mut status = s
            .cluster
            .get::<NodeTrustSpec>(s.node)
            .unwrap()
            .unwrap()
            .status;
        status.credential = Some(orbivisor_types::host_trust::Credential {
            blob: "q80=".into(),
            secret_sha256: String::new(),
            ak: String::new(),
            ek: String::new(),
        });
        for credential in [status.credential.clone(), None] {
            status.credential = credential;
            s.cluster
                .update_status::<NodeTrustSpec>(s.node, &status)
                .await
                .unwrap();
            run_once(&mut state).await;
            while settle(&mut state) == Some(false) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            run_once(&mut state).await;
            assert_eq!(quotes(), 3);
            let att = s.node().status.attestation.unwrap();
            assert_eq!(att.activation.as_deref(), Some("abcd"));
        }
    }

    /// quote가 실패하면 `attest_ready`를 거짓으로 쓰고 [`ATTEST_RETRY`] 회차 뒤에 다시 한다.
    #[tokio::test]
    async fn a_failed_quote_is_retried_later() {
        let fake = crate::attest::tests::Fake::new();
        std::fs::write(fake.dir.join("fail-tpm2_quote"), "").unwrap();
        let mut watch = AttestWatch::new(fake.env.clone(), None);
        let want = Some(Wanted {
            nonce: "03".repeat(32),
            pcrs: vec![0],
            credential: None,
        });
        watch.poll(want.clone()).await;
        while !watch.task.as_ref().unwrap().1.is_finished() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        watch.poll(want.clone()).await;
        assert!(watch.task.is_none());
        assert_eq!(watch.ready, Some(false));
        assert!(watch.error.as_ref().unwrap().contains("tpm2_quote broke"));
        // 결과를 거둔 회차도 기다림에 든다.
        assert_eq!(watch.wait, ATTEST_RETRY - 1);
        for _ in 1..ATTEST_RETRY {
            watch.poll(want.clone()).await;
            assert!(watch.task.is_none());
        }
        watch.poll(want.clone()).await;
        assert!(watch.task.is_some());
        // 모드를 끄면 결과를 잊는다(장치·도구 확인을 그대로 쓴다).
        while !watch.task.as_ref().unwrap().1.is_finished() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        watch.poll(None).await;
        assert_eq!(watch.ready, None);
        assert!(watch.report.is_none());
    }

    /// 탐침을 마친 CPU 감시(MockHypervisor)
    async fn cpu_watch(hv: &Arc<orbivisor_driver::MockHypervisor>) -> CpuWatch {
        let mut watch = CpuWatch::new(hv.clone(), "/nonexistent/qemu".into(), "kvm");
        watch.probe_now().await;
        watch
    }

    fn catalogs(s: &Setup) -> Vec<orbivisor_types::cpu::CpuCatalog> {
        s.cluster
            .list::<orbivisor_types::cpu::CpuCatalogSpec>()
            .unwrap()
            .1
    }

    /// 모든 노드가 `cpu-models`를 알면 카탈로그를 해시 이름으로 한 번 올리고 `NodeStatus.cpu`를 쓴다. 지워지면(janitor,
    /// 옛 리더) 다음 회차에 다시 쓴다. 같으면 쓰지 않는다.
    #[tokio::test]
    async fn the_cpu_catalog_is_published_by_hash() {
        let s = setup().await;
        let hv = Arc::new(orbivisor_driver::MockHypervisor::default());
        let mut state = s.state(&[]);
        state.cpu = Some(cpu_watch(&hv).await);
        run_once(&mut state).await;
        let probe = orbivisor_driver::mock_cpu_probe();
        let hash = probe.catalog.hash();
        let cpu = s.node().status.cpu.unwrap();
        assert_eq!(
            (cpu.catalog.as_str(), cpu.accel.as_str()),
            (hash.as_str(), "kvm")
        );
        assert_eq!(cpu.model_id.as_deref(), Some("Mock Intel Xeon"));
        let list = catalogs(&s);
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].name.as_str(), &list[0].spec),
            (hash.as_str(), &probe.catalog)
        );
        assert_eq!(list[0].spec.hash(), list[0].name);
        let revision = s.node().revision;
        run_once(&mut state).await;
        assert_eq!(s.node().revision, revision);
        assert_eq!(catalogs(&s)[0].revision, list[0].revision);

        s.cluster
            .delete::<orbivisor_types::cpu::CpuCatalogSpec>(list[0].id, None)
            .await
            .unwrap();
        bootstrap::update_node_status(&s.cluster, |status| {
            status.cpu = None;
            true
        })
        .await
        .unwrap();
        run_once(&mut state).await;
        assert_eq!(s.node().status.cpu, Some(cpu));
        assert_eq!(catalogs(&s).len(), 1);
        assert_eq!(hv.cpu_probes(), 1);
    }

    /// 관리자 다시 읽기(Task `node-cpu-probe`의 [`crate::cpu::CpuRefresh`]): 검사 회차의 탐침이 다시 읽고, 새 카탈로그와
    /// `NodeStatus.cpu`를 쓴다. 다음 회차도 새 결과를 그대로 둔다(앞 결과로 되돌리지 않는다).
    #[tokio::test]
    async fn a_refresh_reads_again_through_the_checker() {
        use orbivisor_api::CpuRefresher;
        let s = setup().await;
        let hv = Arc::new(orbivisor_driver::MockHypervisor::default());
        let mut state = s.state(&[]);
        let watch = cpu_watch(&hv).await;
        let refresh = watch.refresher(s.cluster.clone(), &state.name);
        state.cpu = Some(watch);
        run_once(&mut state).await;
        let mut newer = orbivisor_driver::mock_cpu_probe();
        newer.catalog.qemu = "9.9.0".into();
        hv.set_cpu_catalog(Ok(newer.clone()));
        let asked = tokio::spawn(async move { refresh.refresh().await });
        while !asked.is_finished() {
            run_once(&mut state).await;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        asked.await.unwrap().unwrap();
        assert_eq!(hv.cpu_probes(), 2);
        let cpu = s.node().status.cpu.unwrap();
        assert_eq!(
            (cpu.qemu.as_str(), cpu.catalog.clone()),
            ("9.9.0", newer.catalog.hash())
        );
        assert!(catalogs(&s).iter().any(|c| c.name == newer.catalog.hash()));
        run_once(&mut state).await;
        assert_eq!(s.node().status.cpu.unwrap().qemu, "9.9.0");
    }

    /// 다른 노드가 이미 같은 카탈로그를 올렸으면 그것을 쓴다.
    #[tokio::test]
    async fn a_catalog_another_node_published_is_reused() {
        let s = setup().await;
        let probe = orbivisor_driver::mock_cpu_probe();
        let hash = probe.catalog.hash();
        s.cluster
            .create(&Resource::new(hash.clone(), probe.catalog.clone()))
            .await
            .unwrap();
        let hv = Arc::new(orbivisor_driver::MockHypervisor::default());
        let mut state = s.state(&[]);
        state.cpu = Some(cpu_watch(&hv).await);
        run_once(&mut state).await;
        assert_eq!(catalogs(&s).len(), 1);
        assert_eq!(s.node().status.cpu.unwrap().catalog, hash);
    }

    /// 옛 노드가 있으면(기능 `cpu-models`를 모름) 읽기만 하고 아무것도 쓰지 않는다. 탐침이 실패하면 앞 카탈로그를 두고
    /// 오류만 쓴다.
    #[tokio::test]
    async fn the_cpu_probe_waits_for_the_feature_and_keeps_the_last_catalog() {
        let s = setup().await;
        let mut old: orbivisor_types::node::Node = Resource::new(
            "n2",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h2:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        old.status.features = vec![HA_CHECKS.into()];
        s.cluster.create(&old).await.unwrap();
        let hv = Arc::new(orbivisor_driver::MockHypervisor::default());
        let mut state = s.state(&[]);
        state.cpu = Some(cpu_watch(&hv).await);
        run_once(&mut state).await;
        assert_eq!(s.node().status.cpu, None);
        assert!(catalogs(&s).is_empty());

        // 옛 노드가 올라옴
        let mut n2 = s.cluster.get_by_name::<NodeSpec>("n2").unwrap().unwrap();
        n2.status
            .features
            .push(orbivisor_types::node::CPU_MODELS.into());
        s.cluster
            .update_status::<NodeSpec>(n2.id, &n2.status)
            .await
            .unwrap();
        run_once(&mut state).await;
        let cpu = s.node().status.cpu.unwrap();
        assert_eq!(catalogs(&s).len(), 1);

        // 다시 읽기가 실패함: 카탈로그는 그대로, 오류만
        hv.set_cpu_catalog(Err("QEMU is gone".into()));
        state.cpu.as_mut().unwrap().probe_now().await;
        run_once(&mut state).await;
        let failed = s.node().status.cpu.unwrap();
        assert_eq!(failed.catalog, cpu.catalog);
        assert_eq!(
            failed.error.as_deref(),
            Some("CPU probe failed: QEMU is gone")
        );
    }

    /// SDN 상태(계획 65): 옛 노드가 있으면(기능 `sdn`을 모름) 쓰지 않는다. 모두 알면 에이전트가 읽은 값을 쓰고, 같으면 다시
    /// 쓰지 않으며, 에이전트가 아직 읽지 않았으면(None) 저장된 값을 지우지 않는다.
    #[tokio::test]
    async fn the_sdn_report_waits_for_the_feature() {
        use orbivisor_types::sdn::{ChassisState, NodeSdn};
        let s = setup().await;
        let mut old: orbivisor_types::node::Node = Resource::new(
            "n2",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h2:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        old.status.features = vec![HA_CHECKS.into()];
        s.cluster.create(&old).await.unwrap();
        let report = SdnReport::default();
        let value = NodeSdn {
            chassis: ChassisState::Ready,
            ovn_version: Some("24.03.8".into()),
            ..NodeSdn::default()
        };
        report.set(Some(value.clone()));
        let mut state = s.state(&[]);
        state.config.sdn = Some(report.clone());
        run_once(&mut state).await;
        assert_eq!(s.node().status.sdn, None);

        let mut n2 = s.cluster.get_by_name::<NodeSpec>("n2").unwrap().unwrap();
        n2.status.features.push(orbivisor_types::node::SDN.into());
        s.cluster
            .update_status::<NodeSpec>(n2.id, &n2.status)
            .await
            .unwrap();
        run_once(&mut state).await;
        assert_eq!(s.node().status.sdn, Some(value.clone()));
        let revision = s.node().revision;
        run_once(&mut state).await;
        assert_eq!(s.node().revision, revision);
        report.set(None);
        run_once(&mut state).await;
        assert_eq!(s.node().status.sdn, Some(value));
    }

    /// physnet·게이트웨이(계획 66 §7): 기능 `sdn-routing`을 모르는 노드가 있으면 그 두 칸만 빼고 쓴다.
    #[tokio::test]
    async fn physnets_wait_for_sdn_routing() {
        use orbivisor_types::sdn::{ChassisState, NodeSdn, PhysnetState};
        let s = setup().await;
        let mut old: orbivisor_types::node::Node = Resource::new(
            "n2",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h2:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        old.status.features = vec![HA_CHECKS.into(), orbivisor_types::node::SDN.into()];
        s.cluster.create(&old).await.unwrap();
        let report = SdnReport::default();
        let value = NodeSdn {
            chassis: ChassisState::Ready,
            physnets: vec![PhysnetState {
                name: "ext".into(),
                bridge: "vmbr1".into(),
                ready: true,
                error: None,
            }],
            gateway: true,
            ..NodeSdn::default()
        };
        report.set(Some(value.clone()));
        let mut state = s.state(&[]);
        state.config.sdn = Some(report.clone());
        run_once(&mut state).await;
        assert_eq!(
            s.node().status.sdn,
            Some(NodeSdn {
                chassis: ChassisState::Ready,
                ..NodeSdn::default()
            })
        );

        let mut n2 = s.cluster.get_by_name::<NodeSpec>("n2").unwrap().unwrap();
        n2.status
            .features
            .push(orbivisor_types::node::SDN_ROUTING.into());
        s.cluster
            .update_status::<NodeSpec>(n2.id, &n2.status)
            .await
            .unwrap();
        run_once(&mut state).await;
        assert_eq!(s.node().status.sdn, Some(value.clone()));

        // 잠금 상태·중앙의 상대 주소(계획 67)는 모든 노드가 `sdn-services`를 알 때만 쓴다.
        let locked = NodeSdn {
            lockdown: Some(orbivisor_types::sdn::LockdownNodeState {
                firewall: true,
                allowed: 2,
                error: None,
            }),
            peers: vec!["10.0.0.2".parse().unwrap()],
            ..value.clone()
        };
        report.set(Some(locked.clone()));
        run_once(&mut state).await;
        assert_eq!(s.node().status.sdn, Some(value));
        n2.status
            .features
            .push(orbivisor_types::node::SDN_SERVICES.into());
        s.cluster
            .update_status::<NodeSpec>(n2.id, &n2.status)
            .await
            .unwrap();
        run_once(&mut state).await;
        assert_eq!(s.node().status.sdn, Some(locked));
    }

    /// tc 속도 제한 능력(계획 67 §8.2): 옛 노드(기능 `sdn-services`를 모름)가 있으면 쓰지 않고, 모두 알면 쓴다. 옛 리더가
    /// 지우면 다시 쓴다.
    #[tokio::test]
    async fn the_qos_capability_waits_for_sdn_services() {
        let s = setup().await;
        let mut old: orbivisor_types::node::Node = Resource::new(
            "n2",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h2:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        old.status.features = vec![HA_CHECKS.into()];
        s.cluster.create(&old).await.unwrap();
        let mut state = s.state(&[]);
        state.config.qos = Some(true);
        run_once(&mut state).await;
        assert!(!s.node().status.qos);

        let mut n2 = s.cluster.get_by_name::<NodeSpec>("n2").unwrap().unwrap();
        n2.status
            .features
            .push(orbivisor_types::node::SDN_SERVICES.into());
        s.cluster
            .update_status::<NodeSpec>(n2.id, &n2.status)
            .await
            .unwrap();
        run_once(&mut state).await;
        assert!(s.node().status.qos);
        bootstrap::update_node_status(&s.cluster, |status| {
            status.qos = false;
            true
        })
        .await
        .unwrap();
        run_once(&mut state).await;
        assert!(s.node().status.qos);
    }

    /// NUMA 토폴로지(계획 64): 옛 노드가 있으면(기능 `numa`를 모름) 읽기만 하고 쓰지 않는다. 모두 알면 쓰고, 같은 값이면
    /// 다시 쓰지 않는다(`probed_at` 그대로). 노드 설정 `host_resources`가 바뀌면 다음 회차에 hugepages를 예약하고 쓴다.
    #[tokio::test]
    async fn the_topology_probe_waits_for_the_feature_and_applies_host_resources() {
        use orbivisor_types::numa::{HostResources, HugepageReserve, PageKind};
        let s = setup().await;
        let mut old: orbivisor_types::node::Node = Resource::new(
            "n2",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h2:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        old.status.features = vec![HA_CHECKS.into()];
        s.cluster.create(&old).await.unwrap();
        // 고정물(x86 2소켓)을 임시 트리로 옮긴다(예약이 그 파일에 쓴다).
        let root = s.dir.path().join("topology");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/topology/x86-2s");
        assert!(
            std::process::Command::new("cp")
                .arg("-R")
                .arg(&fixture)
                .arg(&root)
                .status()
                .unwrap()
                .success()
        );
        let mut state = s.state(&[]);
        state.topology = Some(
            TopologyWatch::new(root.join("sys"), root.join("proc"), true)
                .with_systemd_version(Some(255)),
        );
        run_once(&mut state).await;
        assert_eq!(s.node().status.topology, None);
        assert!(state.topology.as_ref().unwrap().last().is_some());

        // 옛 노드가 올라옴
        let mut n2 = s.cluster.get_by_name::<NodeSpec>("n2").unwrap().unwrap();
        n2.status.features.push(orbivisor_types::node::NUMA.into());
        s.cluster
            .update_status::<NodeSpec>(n2.id, &n2.status)
            .await
            .unwrap();
        run_once(&mut state).await;
        let written = s.node().status.topology.unwrap();
        assert_eq!((written.sockets, written.nodes.len()), (2, 2));
        let revision = s.node().revision;
        run_once(&mut state).await;
        assert_eq!(s.node().revision, revision);

        // 설정: 노드 1에 2M 1024개
        let me = s.node();
        let spec = NodeSpec {
            host_resources: Some(HostResources {
                hugepages: vec![HugepageReserve {
                    size: PageKind::Size2M,
                    count: 1024,
                    host_node: Some(1),
                }],
                ..HostResources::default()
            }),
            ..me.spec
        };
        s.cluster
            .update_spec(me.id, None, me.labels, &spec)
            .await
            .unwrap();
        run_once(&mut state).await;
        let nr = std::fs::read_to_string(
            root.join("sys/devices/system/node/node1/hugepages/hugepages-2048kB/nr_hugepages"),
        )
        .unwrap();
        assert_eq!(nr, "1024\n");
        let t = s.node().status.topology.unwrap();
        assert_eq!(t.nodes[1].pages(PageKind::Size2M), 1024);
        assert!(t.probed_at >= written.probed_at);
    }

    /// 링크 검사: carrier가 0이 되면 다음 회차에 실패이고 시작 시각이 붙으며 노드 상태에 쓴다. 결과가 같으면 다시
    /// 쓰지 않는다.
    #[tokio::test]
    async fn a_link_check_fails_when_the_carrier_drops() {
        let s = setup().await;
        s.link("eth1", "up", 1);
        s.check("stor", spec(HaCheckRole::Storage, link("eth1")))
            .await;
        let mut state = s.state(&[]);

        let reports = run_once(&mut state).await;
        assert_eq!(
            reports,
            [CheckReport::new("stor", CheckState::Ok, None, None)]
        );
        assert_eq!(s.cluster.lease_checks(), reports);
        let node = s.node();
        assert_eq!(node.status.checks, reports);
        // 같은 결과면 쓰지 않는다.
        run_once(&mut state).await;
        assert_eq!(s.node().revision, node.revision);

        s.link("eth1", "up", 0);
        let reports = run_once(&mut state).await;
        assert_eq!(reports[0].state, CheckState::Failing);
        let since = reports[0].since.expect("a failing check has a start");
        assert!(reports[0].error.as_deref().unwrap().contains("carrier 0"));
        assert_eq!(s.cluster.lease_checks(), reports);
        assert_eq!(s.node().status.checks, reports);
        assert_eq!(s.node().status.failing_checks(), ["stor"]);
        // 실패가 이어지면 시작 시각은 그대로이고 다시 쓰지 않는다.
        let revision = s.node().revision;
        let again = run_once(&mut state).await;
        assert_eq!(again[0].since, Some(since));
        assert_eq!(s.node().revision, revision);

        s.link("eth1", "up", 1);
        let reports = run_once(&mut state).await;
        assert_eq!(reports[0].state, CheckState::Ok);
        assert_eq!(reports[0].since, None);
    }

    /// 다중 조건 검사(계획 82 §8.2): 노드 잎(깊이 우선 차례)마다 결과를 `parts`로, 잰 spec 리비전을 `rev`로 보낸다. 상태는
    /// `unknown`(리더가 평가), 오류는 처음으로 통과하지 못한 잎의 것. 하드웨어·전원 잎은 재지 않는다. 없는 클러스터 링크는 모름.
    #[tokio::test]
    async fn a_when_check_reports_its_node_leaves_as_parts() {
        let s = setup().await;
        s.link("eth1", "up", 1);
        s.link("eth2", "up", 0);
        let when = serde_json::from_value(serde_json::json!({"kind": "any", "of": [
            {"kind": "power_off"},
            {"kind": "all", "of": [{"kind": "link", "iface": "eth1"}, {"kind": "link", "iface": "eth2"}]},
            {"kind": "not", "of": [{"kind": "hardware", "component": "fan"}]},
            {"kind": "cluster_link", "n": 9}]}))
        .unwrap();
        let mut c = spec(HaCheckRole::Node, link("x"));
        c.target = None;
        c.when = Some(when);
        s.check("rack", c).await;
        s.check("stor", spec(HaCheckRole::Storage, link("eth1")))
            .await;
        let rev = s
            .cluster
            .get_by_name::<HaCheckSpec>("rack")
            .unwrap()
            .unwrap()
            .revision;
        let mut state = s.state(&[]);
        let reports = run_once(&mut state).await;
        assert_eq!(
            reports,
            [
                CheckReport::parts(
                    "rack",
                    vec![CheckState::Ok, CheckState::Failing, CheckState::Unknown],
                    rev,
                    Some("link(eth2): eth2 is down (operstate up, carrier 0)".into()),
                ),
                CheckReport::new("stor", CheckState::Ok, None, None),
            ],
            "{reports:?}"
        );
        assert_eq!(s.cluster.lease_checks(), reports);
        assert_eq!(s.node().status.checks, reports);
        // 실패한 다중 조건 검사는 노드 상태의 실패 목록에 넣지 않는다(리더가 트리로 정한다).
        assert!(s.node().status.failing_checks().is_empty());
    }

    /// 노드 덮기가 있으면 그 대상을 쓰고, 꺼진 검사는 돌리지 않는다.
    #[tokio::test]
    async fn node_overrides_are_used_and_disabled_checks_are_skipped() {
        let s = setup().await;
        s.link("eth1", "up", 1);
        let mut over = spec(HaCheckRole::Vm, link("eth1"));
        over.nodes.insert("n1".into(), link("eth9"));
        over.nodes.insert("n2".into(), link("eth1"));
        s.check("vmnet", over).await;
        let mut off = spec(HaCheckRole::Vm, link("eth1"));
        off.enabled = false;
        s.check("off", off).await;
        let mut state = s.state(&[]);
        let reports = run_once(&mut state).await;
        // 이 노드에 없는 인터페이스(덮기의 eth9)는 해당 없음이다.
        assert_eq!(states(&reports), [("vmnet", CheckState::Unknown)]);
        assert_eq!(
            reports[0].error.as_deref(),
            Some("interface eth9 not found on this node")
        );
    }

    /// 본 적 없는 인터페이스는 `unknown`(노드마다 이름이 다를 수 있다), 본 뒤에 사라지면 `failing`이다.
    #[tokio::test]
    async fn a_missing_interface_fails_only_after_it_was_seen() {
        let s = setup().await;
        s.check("vmnet", spec(HaCheckRole::Vm, link("eth1"))).await;
        let mut state = s.state(&[]);
        assert_eq!(run_once(&mut state).await[0].state, CheckState::Unknown);
        s.link("eth1", "up", 1);
        assert_eq!(run_once(&mut state).await[0].state, CheckState::Ok);
        std::fs::remove_dir_all(s.net.sys.join("class/net/eth1")).unwrap();
        let reports = run_once(&mut state).await;
        assert_eq!(reports[0].state, CheckState::Failing);
        assert_eq!(
            reports[0].error.as_deref(),
            Some("interface eth1 disappeared from this node")
        );
        // `ip`로 본 인터페이스도 본 것이다.
        let mut fresh = s.state(&[]);
        s.fake_ip(
            &mut fresh,
            r#"[{"ifname":"eth1","operstate":"UP","link_type":"ether"}]"#,
        );
        assert_eq!(run_once(&mut fresh).await[0].state, CheckState::Failing);
    }

    /// 풀어 줄 때까지 막히는 probe(멈춘 NFS처럼). 부른 수를 센다.
    struct StuckProbe {
        calls: AtomicUsize,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl DirProbe for StuckProbe {
        fn probe(&self, _dir: &Path, _file: &str) -> std::io::Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let _ = self.release.lock().unwrap().recv();
            Err(std::io::Error::other("released"))
        }
    }

    /// 풀 검사: 없는 풀·이 노드가 쓰지 않는 풀은 `unknown`, 공유 디렉터리 풀은 probe 파일을 읽어 통과, probe가
    /// 멈추면 시간 뒤 실패이고 끝날 때까지 새로 띄우지 않는다.
    #[tokio::test]
    async fn pool_checks_probe_the_pool_directory() {
        let s = setup().await;
        let shared = s.dir.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        let pool = |nodes: Vec<Uuid>| StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: shared.clone(),
            },
            nodes,
            shared: true,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        };
        s.cluster
            .create(&Resource::new("nas", pool(vec![])))
            .await
            .unwrap();
        s.cluster
            .create(&Resource::new("elsewhere", pool(vec![Uuid::now_v7()])))
            .await
            .unwrap();
        let target = |name: &str| HaCheckTarget::Pool { name: name.into() };
        s.check("a-missing", spec(HaCheckRole::Storage, target("gone")))
            .await;
        s.check(
            "b-elsewhere",
            spec(HaCheckRole::Storage, target("elsewhere")),
        )
        .await;
        s.check("c-nas", spec(HaCheckRole::Storage, target("nas")))
            .await;
        let mut state = s.state(&[]);
        let reports = run_once(&mut state).await;
        assert_eq!(
            states(&reports),
            [
                ("a-missing", CheckState::Unknown),
                ("b-elsewhere", CheckState::Unknown),
                ("c-nas", CheckState::Ok),
            ]
        );
        assert_eq!(reports[0].error.as_deref(), Some("no pool gone"));
        assert_eq!(
            reports[1].error.as_deref(),
            Some("this node does not use pool elsewhere")
        );
        assert!(
            shared
                .join(format!(".orbivisor-health-{}", s.node))
                .exists()
        );

        let (release, rx) = std::sync::mpsc::channel();
        let stuck = Arc::new(StuckProbe {
            calls: AtomicUsize::new(0),
            release: Mutex::new(rx),
        });
        state.probe = stuck.clone();
        state.probe_timeout = Duration::from_millis(200);
        let reports = run_once(&mut state).await;
        let not_responding = format!("{} is not responding", shared.display());
        assert_eq!(reports[2].state, CheckState::Failing);
        assert_eq!(reports[2].error.as_deref(), Some(not_responding.as_str()));
        let reports = run_once(&mut state).await;
        assert_eq!(reports[2].error.as_deref(), Some(not_responding.as_str()));
        assert_eq!(stuck.calls.load(Ordering::SeqCst), 1, "no second probe");
        // 막힌 작업을 풀어 런타임이 끝날 수 있게 한다.
        drop(release);
    }

    /// NFS 풀은 마운트되어 있어야 한다(mountinfo).
    #[tokio::test]
    async fn an_unmounted_nfs_pool_fails() {
        let s = setup().await;
        s.cluster
            .create(&Resource::new(
                "nfs",
                StoragePoolSpec {
                    backend: PoolBackend::Nfs {
                        server: "nas".into(),
                        export: "/srv".into(),
                        options: None,
                    },
                    nodes: vec![],
                    shared: false,
                    backups: false,
                    folder: None,
                    backup_lock_days: None,
                    wipe_on_delete: Default::default(),
                },
            ))
            .await
            .unwrap();
        s.check(
            "nfs",
            spec(
                HaCheckRole::Storage,
                HaCheckTarget::Pool { name: "nfs".into() },
            ),
        )
        .await;
        std::fs::create_dir_all(s.net.proc.join("self")).unwrap();
        std::fs::write(s.net.proc.join("self/mountinfo"), "").unwrap();
        let mut state = s.state(&[]);
        state.linux = true;
        let reports = run_once(&mut state).await;
        assert_eq!(reports[0].state, CheckState::Failing);
        assert_eq!(reports[0].error.as_deref(), Some("nfs pool is not mounted"));
        state.linux = false;
        assert_eq!(run_once(&mut state).await[0].state, CheckState::Unknown);
    }

    /// 핑 검사: `need`개 이상 답해야 통과다.
    #[tokio::test]
    async fn ping_checks_need_enough_answers() {
        let s = setup().await;
        let ping = s.script(
            "fake-ping",
            "#!/bin/sh\nfor last; do :; done\n[ \"$last\" = 192.0.2.1 ]\n",
        );
        let target = |need| HaCheckTarget::Ping {
            addresses: vec!["192.0.2.1".parse().unwrap(), "192.0.2.2".parse().unwrap()],
            via: None,
            need,
        };
        s.check("gw1", spec(HaCheckRole::Vm, target(1))).await;
        s.check("gw2", spec(HaCheckRole::Vm, target(2))).await;
        let mut state = s.state(&[]);
        state.config.ping = ping;
        let reports = run_once(&mut state).await;
        assert_eq!(
            states(&reports),
            [("gw1", CheckState::Ok), ("gw2", CheckState::Failing)]
        );
        assert!(
            reports[1]
                .error
                .as_deref()
                .unwrap()
                .starts_with("1 of 2 addresses answered: ping 192.0.2.2"),
            "{:?}",
            reports[1].error
        );

        // 핑이 없으면 대상의 실패가 아니라 `unknown`이다.
        state.config.ping = s.dir.path().join("none/ping");
        let reports = run_once(&mut state).await;
        assert_eq!(
            states(&reports),
            [("gw1", CheckState::Unknown), ("gw2", CheckState::Unknown)]
        );
        assert_eq!(
            reports[0].error.as_deref(),
            Some("ping not found: install iputils-ping")
        );
    }

    fn iface(name: &str, kind: InterfaceKind, addresses: &[&str]) -> NodeInterface {
        NodeInterface {
            mtu: None,
            parent: None,
            vlan_id: None,
            lldp: None,
            admin_up: None,
            name: name.into(),
            kind,
            state: "up".into(),
            carrier: Some(true),
            speed_mbps: None,
            mac: None,
            master: None,
            addresses: addresses.iter().map(|a| a.to_string()).collect(),
            bond: None,
        }
    }

    /// 자동 검사: 링크마다 그 호스트의 IP를 가진 인터페이스의 링크 검사, 없거나 풀지 못했으면 이유
    #[test]
    fn auto_checks_follow_the_cluster_links() {
        let host = |name: &str, ips: Option<&[&str]>| Host {
            name: name.into(),
            ips: ips.map(|ips| ips.iter().map(|ip| ip.parse().unwrap()).collect()),
        };
        let interfaces = [
            iface("eno1", InterfaceKind::Ethernet, &[]),
            iface(
                "vmbr0",
                InterfaceKind::Bridge,
                &["10.0.0.5/24", "fd00::5/64"],
            ),
            iface("bond1", InterfaceKind::Bond, &["10.1.0.5/24"]),
        ];
        let hosts = [
            host("node1.lan", Some(&["fd00::5"])),
            host("10.1.0.5", Some(&["10.1.0.5"])),
            host("10.2.0.5", Some(&["10.2.0.5"])),
            host("node1-san", None),
        ];
        assert_eq!(
            auto_checks(&hosts, &interfaces),
            [
                ("cluster-link-1".to_string(), Ok(link("vmbr0"))),
                ("cluster-link-2".to_string(), Ok(link("bond1"))),
                (
                    "cluster-link-3".to_string(),
                    Err("no interface has address 10.2.0.5".to_string())
                ),
                (
                    "cluster-link-4".to_string(),
                    Err("cannot resolve node1-san".to_string())
                ),
            ]
        );
    }

    const IP_JSON: &str = r#"[
        {"ifname":"lo","operstate":"UNKNOWN","link_type":"loopback","addr_info":[{"local":"127.0.0.1","prefixlen":8}]},
        {"ifname":"eno1","operstate":"UP","master":"bond0","link_type":"ether","address":"52:54:00:00:00:01"},
        {"ifname":"eno2","operstate":"UP","master":"bond0","link_type":"ether","address":"52:54:00:00:00:02"},
        {"ifname":"bond0","operstate":"UP","link_type":"ether","linkinfo":{"info_kind":"bond"},
         "addr_info":[{"local":"10.0.0.5","prefixlen":24}]}
    ]"#;

    impl Setup {
        /// 가짜 sysfs의 active-backup 본딩 `bond0`(포트 eno1·eno2)
        fn bond(&self, eno2_carrier: u8) {
            self.link("eno1", "up", 1);
            self.link(
                "eno2",
                if eno2_carrier == 1 { "up" } else { "down" },
                eno2_carrier,
            );
            self.link("bond0", "up", 1);
            let dir = self.net.sys.join("class/net/bond0/bonding");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("mode"), "active-backup 1\n").unwrap();
            std::fs::write(dir.join("slaves"), "eno1 eno2\n").unwrap();
        }

        async fn audit_actions(&self) -> Vec<(String, Option<String>)> {
            self.audit.shutdown().await;
            let mut entries = self
                .audit
                .read(AuditQuery {
                    since: 0,
                    until: u64::MAX,
                    user: None,
                    action: None,
                    limit: 100,
                    folders: None,
                    folder_paths: Vec::new(),
                })
                .await
                .unwrap();
            entries.reverse();
            // 감사 사슬을 여는 항목(계획 127-1)은 본딩 감시가 남긴 것이 아니다.
            entries.retain(|e| e.action != "audit.chain-started");
            for e in &entries {
                assert_eq!(
                    e.target,
                    Some(AuditTarget {
                        kind: "nodes".into(),
                        key: "n1".into()
                    })
                );
            }
            entries.into_iter().map(|e| (e.action, e.detail)).collect()
        }
    }

    /// `ip`로 읽은 인터페이스를 노드 상태에 쓰고, 그 IP를 가진 인터페이스로 자동 검사를 만든다.
    #[tokio::test]
    async fn interfaces_are_recorded_and_feed_the_auto_checks() {
        let s = setup().await;
        s.bond(1);
        let mut state = s.state(&["10.0.0.5", "10.9.0.5"]);
        s.fake_ip(&mut state, IP_JSON);
        let reports = run_once(&mut state).await;
        assert_eq!(
            states(&reports),
            [
                ("cluster-link-1", CheckState::Ok),
                ("cluster-link-2", CheckState::Unknown),
            ]
        );
        let interfaces = s.node().status.interfaces;
        let names: Vec<&str> = interfaces.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["eno1", "eno2", "bond0"]);
        assert_eq!(interfaces[2].kind, InterfaceKind::Bond);
        assert_eq!(interfaces[2].bond.as_ref().unwrap().state, BondState::Up);
        // 본딩과 그 구성 포트(업링크)를 기억한다(리뷰 2).
        let known: Vec<(String, Option<String>)> = s
            .node()
            .status
            .known_ports
            .into_iter()
            .map(|k| (k.name, k.bond))
            .collect();
        assert_eq!(
            known,
            [
                ("eno1".to_string(), Some("bond0".to_string())),
                ("eno2".to_string(), Some("bond0".to_string())),
                ("bond0".to_string(), None),
            ]
        );

        // `ip`가 실패해도 기록된 목록은 지우지 않는다.
        state.ip = "/nonexistent/ip".into();
        state.interfaces_at = None;
        run_once(&mut state).await;
        assert_eq!(s.node().status.interfaces, interfaces);
        // 처음부터 `ip`가 없으면 목록을 쓰지 않는다.
        let mut fresh = s.state(&[]);
        run_once(&mut fresh).await;
        assert_eq!(s.node().status.interfaces, interfaces);
    }

    /// 띄운 `lldpcli`가 끝날 때까지 기다린다.
    async fn lldp_done(state: &State) {
        for _ in 0..500 {
            if state.lldp_task.as_ref().is_none_or(JoinHandle::is_finished) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("lldpcli did not finish");
    }

    /// 계획 75: lldpcli가 있으면 `ip`와 함께 따로 띄워 이웃을 묻고(검사 회차를 막지 않음 — 리뷰 1), 끝난 뒤의 회차가 노드
    /// 상태의 인터페이스에 붙인다(짧은 회차에도 남음). 실패하면 이웃 없이 쓴다. 없으면 묻지 않고 5분마다 다시 찾는다.
    #[tokio::test]
    async fn lldp_neighbors_are_attached_to_the_interfaces() {
        let s = setup().await;
        s.bond(1);
        let mut state = s.state(&[]);
        s.fake_ip(&mut state, IP_JSON);
        let lldp = r#"{"lldp":{"interface":{"eno1":{"via":"LLDP","chassis":{"tor-a":{"id":{"type":"mac","value":"00:1c:73:aa:bb:cc"}}},"port":{"id":{"type":"ifname","value":"Gi1/0/12"}}}}}}"#;
        state.lldpcli = Lldpcli::At(s.script(
            "fake-lldpcli",
            &format!("#!/bin/sh\ncat <<'EOF'\n{lldp}\nEOF\n"),
        ));
        run_once(&mut state).await;
        lldp_done(&state).await;
        run_once(&mut state).await;
        let neighbor = |s: &Setup| {
            s.node()
                .status
                .interfaces
                .iter()
                .map(|i| (i.name.clone(), i.lldp.clone()))
                .collect::<Vec<_>>()
        };
        let want = orbivisor_types::node::LldpNeighbor {
            chassis_name: Some("tor-a".into()),
            chassis_id: Some("00:1c:73:aa:bb:cc".into()),
            port_id: Some("Gi1/0/12".into()),
            ..Default::default()
        };
        assert_eq!(
            neighbor(&s),
            [
                ("eno1".to_string(), Some(want.clone())),
                ("eno2".to_string(), None),
                ("bond0".to_string(), None),
            ]
        );
        // 짧은 회차(sysfs만)에도 남는다.
        run_once(&mut state).await;
        assert_eq!(neighbor(&s)[0].1, Some(want));
        // lldpd가 멈추면 다음 `ip` 회차에 이웃이 빈다.
        state.lldpcli = Lldpcli::At(s.script("bad-lldpcli", "#!/bin/sh\nexit 1\n"));
        state.interfaces_at = None;
        run_once(&mut state).await;
        lldp_done(&state).await;
        run_once(&mut state).await;
        assert!(neighbor(&s).iter().all(|(_, n)| n.is_none()));
        assert!(state.lldp_error.is_some());
        // 찾지 못한 뒤 5분이 지나면 다시 찾는다(PATH에 있으면 `At`, 없으면 찾은 때가 새로 바뀜). 5분 안이면 그대로다.
        let recent = Instant::now();
        state.lldpcli = Lldpcli::Missing(recent);
        state.interfaces_at = None;
        run_once(&mut state).await;
        assert_eq!(state.lldpcli, Lldpcli::Missing(recent));
        let long_ago = recent - LLDPCLI_SEARCH_EVERY - Duration::from_secs(1);
        state.lldpcli = Lldpcli::Missing(long_ago);
        state.interfaces_at = None;
        run_once(&mut state).await;
        assert_ne!(state.lldpcli, Lldpcli::Missing(long_ago));
    }

    /// 인터페이스가 64개를 넘어도 자동 검사는 모두에서 찾고, 노드 상태에는 주소가 있는 것을 남긴 64개를 쓴다.
    #[tokio::test]
    async fn auto_checks_see_interfaces_beyond_the_reported_cap() {
        let s = setup().await;
        let links: Vec<String> = (0..70)
            .map(|i| {
                let addr = if i == 69 {
                    r#","addr_info":[{"local":"10.0.0.5","prefixlen":24}]"#
                } else {
                    ""
                };
                format!(r#"{{"ifname":"eth{i}","operstate":"UP","link_type":"ether"{addr}}}"#)
            })
            .collect();
        s.link("eth69", "up", 1);
        let mut state = s.state(&["10.0.0.5"]);
        s.fake_ip(&mut state, &format!("[{}]", links.join(",")));
        let reports = run_once(&mut state).await;
        assert_eq!(states(&reports), [("cluster-link-1", CheckState::Ok)]);
        let interfaces = s.node().status.interfaces;
        assert_eq!(interfaces.len(), orbivisor_types::node::MAX_NODE_INTERFACES);
        assert_eq!(interfaces.last().unwrap().name, "eth69");
    }

    /// 본딩의 새 상태가 세 회차 이어지면 알린다: degraded가 되면 감사 항목과 기록 Task 하나씩, 같은 상태면 없음,
    /// 회복은 감사만. 모든 노드가 `ha-checks`를 알지 않으면 Task를 쓰지 않는다.
    #[tokio::test]
    async fn bond_changes_are_audited_and_recorded() {
        let s = setup().await;
        s.bond(1);
        let mut state = s.state(&[]);
        s.fake_ip(&mut state, IP_JSON);
        run_once(&mut state).await;
        assert!(s.tasks().is_empty(), "a healthy start is not reported");

        s.bond(0);
        run_once(&mut state).await;
        run_once(&mut state).await;
        assert!(s.tasks().is_empty(), "not steady yet");
        run_once(&mut state).await;
        let tasks = s.tasks();
        assert_eq!(tasks.len(), 1);
        assert_eq!(
            tasks[0].spec.op,
            TaskOp::BondDegraded {
                bond: "bond0".into(),
                ports: vec!["eno2: down".into()],
            }
        );
        assert_eq!((tasks[0].spec.target, tasks[0].spec.node), (s.node, s.node));
        assert_eq!(tasks[0].status.state, TaskState::Succeeded);
        run_once(&mut state).await;
        assert_eq!(s.tasks().len(), 1, "the same state is not reported again");

        s.bond(1);
        for _ in 0..3 {
            run_once(&mut state).await;
        }
        assert_eq!(s.tasks().len(), 1, "a recovery has no task");

        // 옛 노드가 있으면 Task 없이 감사만 한다(알림 간격을 새로 시작하려고 새 검사기로).
        bootstrap::update_node_status(&s.cluster, |status| {
            status.features.clear();
            true
        })
        .await
        .unwrap();
        let mut state = s.state(&[]);
        s.fake_ip(&mut state, IP_JSON);
        s.bond(0);
        for _ in 0..3 {
            run_once(&mut state).await;
        }
        assert_eq!(s.tasks().len(), 1);

        assert_eq!(
            s.audit_actions().await,
            [
                (
                    "node.bond-degraded".to_string(),
                    Some("bond0: eno2 down".to_string())
                ),
                (
                    "node.bond-recovered".to_string(),
                    Some("bond0: all ports up".to_string())
                ),
                (
                    "node.bond-degraded".to_string(),
                    Some("bond0: eno2 down".to_string())
                ),
            ]
        );
    }

    /// 처음부터 degraded인 본딩은 이어지면 한 번 알린다.
    #[tokio::test]
    async fn a_bond_degraded_at_start_is_reported_once() {
        let s = setup().await;
        s.bond(0);
        let mut state = s.state(&[]);
        s.fake_ip(&mut state, IP_JSON);
        for _ in 0..5 {
            run_once(&mut state).await;
        }
        assert_eq!(s.tasks().len(), 1);
        assert_eq!(s.audit_actions().await.len(), 1);
    }

    fn bond_status(state: BondState) -> BondStatus {
        BondStatus {
            mode: "802.3ad".into(),
            state,
            ports: vec![
                orbivisor_types::node::BondPort {
                    name: "eno1".into(),
                    state: PortState::Up,
                    speed_mbps: None,
                    aggregator: None,
                },
                orbivisor_types::node::BondPort {
                    name: "eno2".into(),
                    state: if state == BondState::Up {
                        PortState::Up
                    } else {
                        PortState::LacpMismatch
                    },
                    speed_mbps: None,
                    aggregator: None,
                },
            ],
        }
    }

    /// `bond0`이 `state`인 회차
    fn bonds(state: BondState) -> BTreeMap<String, BondStatus> {
        BTreeMap::from([("bond0".to_string(), bond_status(state))])
    }

    /// 새 상태는 세 회차 이어져야 알리고(흔들리는 포트는 알리지 않음), 처음 보는 본딩은 `up`에서 시작한다.
    #[test]
    fn bond_changes_must_be_steady() {
        let t0 = Instant::now();
        let round = |n: u64| t0 + CHECK_INTERVAL * n as u32;
        let mut watch = BondWatch::default();
        assert!(watch.observe(round(0), &bonds(BondState::Up)).is_empty());
        // 흔들림: degraded와 up이 번갈아 오면 알리지 않는다.
        for n in 1..=10 {
            let state = if n % 2 == 1 {
                BondState::Degraded
            } else {
                BondState::Up
            };
            assert!(watch.observe(round(n), &bonds(state)).is_empty(), "{n}");
        }
        assert!(
            watch
                .observe(round(11), &bonds(BondState::Degraded))
                .is_empty()
        );
        assert!(
            watch
                .observe(round(12), &bonds(BondState::Degraded))
                .is_empty()
        );
        let changes = watch.observe(round(13), &bonds(BondState::Degraded));
        assert_eq!(
            changes,
            [BondChange {
                bond: "bond0".into(),
                state: BondState::Degraded,
                detail: "bond0: eno2 lacp_mismatch".into(),
                ports: vec!["eno2: lacp_mismatch".into()],
                alert: true,
            }]
        );
        // 같은 상태가 이어지면 다시 알리지 않는다.
        assert!(
            watch
                .observe(round(14), &bonds(BondState::Degraded))
                .is_empty()
        );

        // 처음부터 degraded인 본딩도 이어지면 한 번 알린다.
        let mut watch = BondWatch::default();
        let first: Vec<usize> = (0..5)
            .map(|n| watch.observe(round(n), &bonds(BondState::Degraded)).len())
            .collect();
        assert_eq!(first, [0, 0, 1, 0, 0]);
    }

    /// 저하·끊김 알림은 본딩마다 10분에 한 번까지(회복 알림은 알린 저하·끊김의 것만).
    #[test]
    fn bond_alerts_are_limited_per_bond() {
        let t0 = Instant::now();
        let mut watch = BondWatch::default();
        let mut steady = |at: Instant, state: BondState| {
            let mut changes = vec![];
            for i in 0..BOND_STEADY_ROUNDS {
                changes.extend(watch.observe(at + CHECK_INTERVAL * i, &bonds(state)));
            }
            assert_eq!(changes.len(), 1, "{state:?}");
            (changes[0].state, changes[0].alert)
        };
        assert_eq!(steady(t0, BondState::Degraded), (BondState::Degraded, true));
        let minute = Duration::from_secs(60);
        assert_eq!(steady(t0 + minute, BondState::Up), (BondState::Up, true));
        // 10분 안의 두 번째 저하·끊김은 알리지 않고(로그만) 그 회복도 알리지 않는다.
        assert_eq!(
            steady(t0 + minute * 2, BondState::Down),
            (BondState::Down, false)
        );
        assert_eq!(
            steady(t0 + minute * 3, BondState::Up),
            (BondState::Up, false)
        );
        assert_eq!(
            steady(t0 + minute * 11, BondState::Degraded),
            (BondState::Degraded, true)
        );
    }

    /// `degraded`에서 `down`으로 나빠지면 알림 간격 안이어도 알리고, 그 회복도 알린다.
    #[test]
    fn a_bond_going_down_is_reported_within_the_alert_interval() {
        let t0 = Instant::now();
        let mut watch = BondWatch::default();
        let mut steady = |at: Instant, state: BondState| {
            let mut changes = vec![];
            for i in 0..BOND_STEADY_ROUNDS {
                changes.extend(watch.observe(at + CHECK_INTERVAL * i, &bonds(state)));
            }
            assert_eq!(changes.len(), 1, "{state:?}");
            (changes[0].state, changes[0].alert)
        };
        let minute = Duration::from_secs(60);
        assert_eq!(steady(t0, BondState::Degraded), (BondState::Degraded, true));
        assert_eq!(
            steady(t0 + minute, BondState::Down),
            (BondState::Down, true)
        );
        assert_eq!(
            steady(t0 + minute * 2, BondState::Up),
            (BondState::Up, true)
        );
        // 간격 안의 저하는 알리지 않지만 그것이 끊김으로 나빠지면 알린다.
        assert_eq!(
            steady(t0 + minute * 3, BondState::Degraded),
            (BondState::Degraded, false)
        );
        assert_eq!(
            steady(t0 + minute * 4, BondState::Down),
            (BondState::Down, true)
        );
        assert_eq!(
            steady(t0 + minute * 5, BondState::Up),
            (BondState::Up, true)
        );
    }

    /// 핑의 `via`가 이 노드에 없으면 링크 검사처럼 본 적이 없으면 `unknown`, 본 뒤 사라졌으면 `failing`이다.
    #[tokio::test]
    async fn a_missing_ping_interface_is_unknown_until_it_was_seen() {
        let s = setup().await;
        let ping = s.script("fake-ping", "#!/bin/sh\nexit 0\n");
        let target = HaCheckTarget::Ping {
            addresses: vec!["192.0.2.1".parse().unwrap()],
            via: Some("eth9".into()),
            need: 1,
        };
        s.check("gw", spec(HaCheckRole::Vm, target)).await;
        let mut state = s.state(&[]);
        state.config.ping = ping;
        let reports = run_once(&mut state).await;
        assert_eq!(states(&reports), [("gw", CheckState::Unknown)]);
        assert_eq!(
            reports[0].error.as_deref(),
            Some("interface eth9 not found on this node")
        );
        s.link("eth9", "up", 1);
        // 있으면 핑한다(macOS의 핑은 `via`를 받지 않아 실패다).
        let state_now = run_once(&mut state).await[0].state;
        let want = if cfg!(target_os = "linux") {
            CheckState::Ok
        } else {
            CheckState::Failing
        };
        assert_eq!(state_now, want);
        std::fs::remove_dir_all(s.net.sys.join("class/net/eth9")).unwrap();
        let reports = run_once(&mut state).await;
        assert_eq!(states(&reports), [("gw", CheckState::Failing)]);
        assert_eq!(
            reports[0].error.as_deref(),
            Some("interface eth9 disappeared from this node")
        );
    }

    /// 다시 시작한 검사기도 저장된 노드 상태의 인터페이스를 본 것으로 둔다: 사라졌으면 `failing`이다.
    #[tokio::test]
    async fn interfaces_recorded_before_a_restart_count_as_seen() {
        let s = setup().await;
        s.link("eth1", "up", 1);
        s.check("vmnet", spec(HaCheckRole::Vm, link("eth1"))).await;
        let mut state = s.state(&[]);
        s.fake_ip(
            &mut state,
            r#"[{"ifname":"eth1","operstate":"UP","link_type":"ether"}]"#,
        );
        assert_eq!(run_once(&mut state).await[0].state, CheckState::Ok);
        assert_eq!(s.node().status.interfaces[0].name, "eth1");
        std::fs::remove_dir_all(s.net.sys.join("class/net/eth1")).unwrap();
        // 새 검사기(`ip` 없음)
        let mut restarted = s.state(&[]);
        let reports = run_once(&mut restarted).await;
        assert_eq!(states(&reports), [("vmnet", CheckState::Failing)]);
        assert_eq!(
            reports[0].error.as_deref(),
            Some("interface eth1 disappeared from this node")
        );
    }

    /// 자동 검사는 짝지은 인터페이스가 주소를 잃어도 그 인터페이스를 계속 검사한다.
    #[tokio::test]
    async fn auto_checks_keep_the_interface_that_lost_its_address() {
        let s = setup().await;
        s.link("eth1", "up", 1);
        let mut state = s.state(&["10.0.0.5"]);
        s.fake_ip(
            &mut state,
            r#"[{"ifname":"eth1","operstate":"UP","link_type":"ether","addr_info":[{"local":"10.0.0.5","prefixlen":24}]}]"#,
        );
        assert_eq!(
            states(&run_once(&mut state).await),
            [("cluster-link-1", CheckState::Ok)]
        );
        s.link("eth1", "down", 0);
        s.fake_ip(
            &mut state,
            r#"[{"ifname":"eth1","operstate":"DOWN","link_type":"ether"}]"#,
        );
        state.interfaces_at = None;
        let reports = run_once(&mut state).await;
        assert_eq!(states(&reports), [("cluster-link-1", CheckState::Failing)]);
        assert!(
            reports[0]
                .error
                .as_deref()
                .unwrap()
                .starts_with("eth1 is down"),
            "{:?}",
            reports[0].error
        );
        // 처음부터 짝이 없으면 그대로 `unknown`이다.
        let mut fresh = s.state(&["10.0.0.5"]);
        s.fake_ip(
            &mut fresh,
            r#"[{"ifname":"eth1","operstate":"DOWN","link_type":"ether"}]"#,
        );
        assert_eq!(
            states(&run_once(&mut fresh).await),
            [("cluster-link-1", CheckState::Unknown)]
        );
    }
}
