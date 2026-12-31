//! 클러스터 멤버로 도는 노드: 노드 간 서버, 클러스터 저장소, reconciler, Task 실행기, HTTPS API,
//! 노드 감시, 예약 스냅샷, 클러스터 정리, HA 복구, 노드별 풀 상태, 사용량 지표, VXLAN 장치, VM 방화벽, APT
//! 업데이트. 위트니스는 노드 간 서버와 클러스터 저장소, 승격, Node 등록만 띄운다.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum::serve::ListenerExt;
use orbivisor_api::cert_keeper::CertKeeper;
use orbivisor_api::cluster::{DEFAULT_JOIN_TTL, issue_join_token};
use orbivisor_api::ft::{FtManager, PeerLink};
use orbivisor_api::{
    ALERTS_DIR, AlertBook, AlertEngine, ApiCertAgent, AppState, AuditLog, BackupJobScheduler,
    Balancer, CephAgent, CephPeerSource, ClusterJanitor, FenceStatusSource, HaManager,
    HaManagerConfig, IncomingConfig, IncomingMigrations, IncomingReplicas, LocalProbe,
    OsPatchAgent, OsPatches, OvnSync, OvnSyncConfig, OvnTransport, PlacementBoard,
    PlacementStatusSource, PowerFence, RemotePoller, ReplicaConfig, ReplicationScheduler,
    RuntimeProbe, S3Agent, S3Gateway, SnapshotScheduler, StorageBalancer, StorageBalancerConfig,
    TaskRunner, TaskRunnerConfig, TelemetryReporter, UefiVarsFetcher, UpdateAgent, Updates,
    VipAgent, VipAgentConfig, VipManager, VipManagerConfig, VmwareScheduler,
};
use orbivisor_cluster::types::{LeaderRequest, NodeId, OrbNode};
use orbivisor_cluster::{
    CATCH_UP_TIMEOUT, Cluster, ClusterConfig, ClusterError, LeaderBridge, Members, RoleKeeper,
    RoleKeeperConfig, Typed, VoterKeeper, VoterKeeperConfig, leader_manages_voters,
};
use orbivisor_driver::container::{ContainerConfig, ContainerHypervisor};
use orbivisor_driver::split::SplitHypervisor;
use orbivisor_driver::{
    DirStorage, DriverError, Hypervisor, IpVip, LvmSharedStorage, LvmThinStorage, QemuHypervisor,
    RbdStorage, StopMode, Storage, Storages, SystemLvm, SystemRbd, SystemZfs, VipRecord,
    ZfsStorage, migration_tls_dir, write_migration_tls,
};
use orbivisor_peer::pki::{
    ClusterCa, NodeTls, PKI_DIR, cert_names, csr_for_key, fingerprint, needs_renewal,
    signed_node_cert,
};
use orbivisor_peer::tls::{ApiCert, TlsListener, api_server_config_with};
use orbivisor_peer::{
    GrpcNetwork, NodeMonitor, NodeMonitorConfig, PeerService, Peers, VarsTemplates, renew_liveness,
};
use orbivisor_reconciler::{
    FirewallGate, FirmwareFetcher, FtGuard, GpuAllocator, GuestInfoSink, HaGuard, HostAllocator,
    Reconciler, ReconcilerConfig,
};
use orbivisor_types::clock::SystemClock;
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::host::same_host;
use orbivisor_types::node::{NodeShutdown, NodeSpec, ShutdownAction};
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::task::TaskSpec;
use orbivisor_types::version::BUILD;
use orbivisor_types::vm::VmSpec;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::bootstrap;
use crate::checks::{CheckerConfig, HealthChecker};
use crate::config::Config;
use crate::cpu::CpuWatch;
use crate::fence_watch::FenceWatch;
use crate::firewall::{FirewallAgent, FirewallRules};
use crate::guest::GuestInfoStore;
use crate::host::Host;
use crate::metrics::history::{DIR as HISTORY_DIR, History, HistoryWriter, PeerPusher, PoolLevels};
use crate::metrics::host as metrics_host;
use crate::metrics::sampler::MetricsSampler;
use crate::metrics::store::{MetricsStore, StoreSource};
use crate::notify::Notifier;
use crate::overlay::{OverlayAgent, cluster_tag};
use crate::pools::{PoolMounter, SanScanner};
use crate::port_mirror::MirrorAgent;
use crate::router_bgp::BgpAgent;
use crate::runtime::{Handles, on, run_on};
use crate::sdn::{SdnAgent, SdnReport};
use crate::shutdown;
use crate::store_watch::StoreWatch;
use crate::topology::TopologyWatch;
use crate::volume_usage::VolumeUsage;
use crate::wire::WireAgent;
use orbivisor_api::usb_agent::UsbAgent;

/// 데이터 디렉터리 아래 클러스터 저장소(Raft 로그와 상태)를 두는 디렉터리
pub const CLUSTER_DIR: &str = "cluster";
/// 데이터 디렉터리 아래 마이그레이션 디스크 기록 파일을 두는 디렉터리(로컬 디스크 마이그레이션 설계 §3.6)
const MIGRATION_DISKS_DIR: &str = "migration-disks";
/// 데이터 디렉터리 아래 복제본 기록 파일과 증분 겹층을 두는 디렉터리(로컬 디스크 복제, 계획 55)
const REPLICAS_DIR: &str = "replicas";
/// 업데이트 묶음의 패키지를 두는 디렉터리(계획 152 — `{data_dir}/updates`)
pub const UPDATES_DIR: &str = "updates";
/// 저장소 백업·복원의 유닉스 소켓 디렉터리(계획 68 — `{data_dir}/backup-run`)
const BACKUP_RUN_DIR: &str = "backup-run";
/// 종료 신호를 받은 뒤 열린 연결(watch, 콘솔)이 끝나기를 기다리는 시간
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// 쓰기가 커밋되기를 기다리는 시간. 리더를 잃으면 새 리더를 뽑는 데 보통 선거 제한 시간의 두 배쯤
/// 걸리므로(openraft는 리더 임기 동안 다른 노드에 투표하지 않는다) 그보다 넉넉히 둔다.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// 시작할 때 저장된 비밀의 키를 다른 노드에게 받느라 기다리는 최대 시간
const SECRET_KEYS_WAIT: Duration = Duration::from_secs(10);
/// 다시 시작한 노드가 Node 리소스를 다시 기록하는 간격(과반수가 없으면 될 때까지)
const REGISTER_RETRY: Duration = Duration::from_secs(2);
/// HA 펜싱을 쓰지 않는 노드(펜싱을 끈 노드, 위트니스)가 생존 표시로 리스를 갱신하는 간격. `HaGuard`의
/// 가장 긴 갱신 간격과 같다(리더는 10초 넘게 갱신이 없으면 오프라인으로 본다).
const LIVENESS_RENEW: Duration = Duration::from_secs(2);
/// 노드의 브리지 목록과 기능 표시(위트니스는 기능 표시만)를 다시 확인하는 간격. 관리자가 브리지를 만들면
/// 이만큼 뒤에 스케줄러가 알고, 옛 버전 리더가 지운 기능 표시는 이만큼 뒤에 되살아난다.
const BRIDGE_REFRESH: Duration = Duration::from_secs(60);
/// 다시 시작한 learner가 승격을 다시 요청하는 간격. 실패할 때마다 두 배로 늘려 최대 시간까지 둔다.
const PROMOTE_RETRY_MIN: Duration = Duration::from_secs(5);
const PROMOTE_RETRY_MAX: Duration = Duration::from_secs(60);

pub fn pki_dir(config: &Config) -> PathBuf {
    config.data_dir.join(PKI_DIR)
}

pub fn cluster_dir(config: &Config) -> PathBuf {
    cluster_dir_of(&config.data_dir)
}

/// `root`에 받아 둔 업데이트 묶음을 확인하고 까는 도구. `updates`는 업데이트를 확인하는 노드의 것(없으면 새로 만든다)
pub fn bundle_tools(
    config: &Config,
    root: &Path,
    updates: Option<Arc<Updates>>,
) -> anyhow::Result<orbivisor_api::BundleTools> {
    Ok(orbivisor_api::BundleTools {
        root: root.into(),
        key: config.security.advisory_key()?,
        units: updates.unwrap_or_else(|| Arc::new(Updates::new(config.updates.units_config()))),
        rpm: config.updates.rpm.clone(),
        rpm_key: orbivisor_api::RPM_KEY.into(),
        os_release: "/etc/os-release".into(),
        build: orbivisor_types::version::BUILD.into(),
        data_format: crate::data_format::DATA_FORMAT,
        exe: "/proc/self/exe".into(),
        local: Some(Arc::new(crate::local_state::LocalRecords {
            config: config.path.clone(),
            data_dir: config.data_dir.clone(),
            run_dir: config.run_dir.clone(),
            cluster_dir: cluster_dir(config),
            replica_dir: config.data_dir.join(REPLICAS_DIR),
            migration_disks: config.data_dir.join(MIGRATION_DISKS_DIR),
        })),
    })
}

/// 데이터 디렉터리 아래 클러스터 저장소 디렉터리
pub fn cluster_dir_of(data_dir: &Path) -> PathBuf {
    data_dir.join(CLUSTER_DIR)
}

/// 노드 인증서에 설정의 이름([`Config::cert_names`], 모든 링크의 호스트)이 빠졌으면 저장소의 클러스터 CA로 같은
/// 키에 다시 서명해(옛 이름에 빠진 이름을 더해) `pki` 디렉터리에 저장하고 새 TLS 자료를 돌려준다. 곧 만료될 때도 그런다.
/// 빠진 것이 없으면 `None`. 클러스터 CA를 아직 모르면(막 합류한 노드) 경고하고 `None`.
fn resign_node_cert(
    cluster: &Cluster,
    config: &Config,
    node: Uuid,
    tls: &NodeTls,
) -> anyhow::Result<Option<NodeTls>> {
    let mut names = cert_names(&tls.cert_pem)?;
    let missing: Vec<String> = config
        .cert_names()
        .into_iter()
        .filter(|want| !names.iter().any(|have| same_host(have, want)))
        .collect();
    if missing.is_empty() && !needs_renewal(&tls.cert_pem)? {
        return Ok(None);
    }
    let Some(info) = cluster.list::<ClusterSpec>()?.1.into_iter().next() else {
        tracing::warn!(
            ?missing,
            "the node certificate lacks some cluster addresses but the cluster CA is not known yet"
        );
        return Ok(None);
    };
    if info.spec.ca_key_pem.is_empty() {
        // 잠긴 클러스터: `CertKeeper`가 요청해 받아 온다(계획 171).
        return Ok(None);
    }
    if !signed_node_cert(&info.spec.ca_cert_pem, &tls.cert_pem, node) {
        // CA를 교체하는 동안 새 CA의 인증서를 옛 CA의 것으로 되돌리지 않는다.
        return Ok(None);
    }
    let ca = ClusterCa {
        cert_pem: info.spec.ca_cert_pem,
        key_pem: info.spec.ca_key_pem,
    };
    names.extend(missing.iter().cloned());
    let cert_pem = ca.sign_node(&csr_for_key(&tls.key_pem)?, node, &names)?;
    NodeTls::save_cert(&pki_dir(config), &cert_pem)?;
    tracing::info!(added = ?missing, "node certificate signed again with the new names");
    Ok(Some(NodeTls {
        cert_pem,
        ..tls.clone()
    }))
}

/// 합류해 받은 노드 TLS 자료를 남긴다. `pki` 디렉터리가 생기면 이 노드는 멤버다. 그 뒤에 죽어 `issued`가 남지 않아도 API
/// 인증서는 다시 받을 수 있고 태그는 복제된 클러스터 정보에서 읽는다.
fn save_joined(
    config: &Config,
    tls: &NodeTls,
    issued: Option<&crate::join::Issued>,
) -> anyhow::Result<()> {
    let dir = pki_dir(config);
    tls.save(&dir)?;
    if let Some(issued) = issued {
        issued.save(&dir)?;
    }
    Ok(())
}

/// 멤버가 되는 방법
pub enum Bootstrap {
    /// 이미 멤버다(다시 시작).
    Restart,
    /// 이 노드 하나로 새 클러스터를 만든다. `sdn`은 제어 소켓 요청의 SDN 칸(계획 92 §4.2 — 없으면 끔)이다.
    Init {
        name: String,
        ca: ClusterCa,
        sdn: Option<bool>,
        /// CA 키를 복구 코드로 잠근다(계획 171).
        lock_ca: bool,
    },
    /// 합류가 받아들여졌다(이 노드는 이미 learner다). 인증서를 저장한 뒤 `via`(받아 준 노드의
    /// 노드 간 주소)로 투표 멤버 승격을 요청한다. `members`(받아 준 클러스터의 Raft 멤버, 옛 노드가 받아 주었으면 빔)는
    /// 멤버십을 받기 전까지 노드 간 호출을 받을 노드다.
    /// `issued`는 미리 서명한 토큰이 준 API 인증서와 클러스터 태그다(계획 171).
    Join {
        via: String,
        members: Vec<Uuid>,
        issued: Option<crate::join::Issued>,
    },
}

/// 새 클러스터를 만든 결과. 사용자에게 한 번만 보여 준다.
pub struct Created {
    pub admin_password: String,
    /// 다음 노드의 합류 URL. CA 키를 잠갔으면 노드마다 관리자가 만든다.
    pub join_url: Option<String>,
    /// CA 키를 푸는 복구 코드(잠갔을 때). 어디에도 저장하지 않는다.
    pub recovery_code: Option<orbivisor_peer::pki::lock::RecoveryCode>,
    pub ca_fingerprint: String,
    /// SDN을 어떻게 했나(요청에 SDN 칸이 없었으면 None)
    pub sdn: Option<bootstrap::InitSdn>,
}

/// 위트니스가 `oplctl cluster init`을 받았을 때의 답
pub const WITNESS_CANNOT_INIT: &str =
    "a witness cannot start a cluster; join an existing cluster instead";

/// 노드에서 노드 간 통신에 쓰는 Raft 설정. 스냅샷 조각은 JSON으로 가므로 작게 둔다.
fn raft_config(witness: bool) -> openraft::Config {
    openraft::Config {
        cluster_name: "opl".into(),
        // 위트니스는 투표는 하지만 스스로 후보가 되지 않는다(빠진 기록을 넘길 때만 `LeaderBridge`가 나서게 한다). 리더 일은
        // 늘 일반 노드가 한다.
        enable_elect: !witness,
        heartbeat_interval: 200,
        election_timeout_min: 1000,
        election_timeout_max: 2000,
        snapshot_max_chunk_size: 1 << 20,
        // 스냅샷 조각마다 걸리는 제한 시간(밀리초). 기본 200ms로는 JSON으로 부푼 1MiB 조각(3.5MiB쯤)이
        // 바쁜 노드에서 끝나지 못할 수 있다.
        install_snapshot_timeout: 10_000,
        ..Default::default()
    }
}

struct Server<E> {
    stop: oneshot::Sender<()>,
    task: JoinHandle<Result<(), E>>,
}

/// 위트니스가 띄우지 않는 것: HTTPS API와 VM·풀을 다스리는 일, 리더의 일
struct Services {
    api: Server<std::io::Error>,
    /// API 이름(클러스터 설정 `api_names`)을 API 인증서에 더한다(관리자 인증서 `[api] tls_cert`를 쓰면
    /// 없다).
    api_cert: Option<ApiCertAgent>,
    reconciler: Reconciler,
    runner: TaskRunner,
    /// 이 노드의 복제본 기록을 청소한다(지운 VM·뺀 대상·뗀 디스크의 복제본, 끝난 회차의 겹층·받는 QEMU).
    replica_sweep: JoinHandle<()>,
    /// 무중단 이중화의 심장 박동과 넘어감(계획 177)
    ft: Option<(Arc<FtManager>, Arc<PeerLink>, JoinHandle<()>)>,
    /// 호스트는 그대로 있고 데몬만 끝난다. FT 상대가 다시 뜨기를 기다리게 한다.
    restarts: bool,
    /// 리소스가 없는 업데이트 묶음 디렉터리를 치운다(계획 152).
    bundle_sweep: JoinHandle<()>,
    /// 파일 복원 도우미 이미지를 검사하고 노드 상태(`NodeStatus.file_restore`)에 쓴다(계획 69).
    file_restore: JoinHandle<()>,
    monitor: NodeMonitor,
    /// 리더가 투표 멤버를 상한(클러스터 설정 `voters`)에 맞춘다.
    voter_keeper: VoterKeeper,
    schedule: SnapshotScheduler,
    janitor: ClusterJanitor,
    /// 리더가 노드 부하의 불균형을 재고 옮기기를 추천하거나 한다.
    balancer: Balancer,
    storage_balancer: StorageBalancer,
    /// 리더가 백업 작업을 실행한다.
    backups: BackupJobScheduler,
    /// 리더가 주기가 지난 로컬 디스크 복제를 요청한다.
    replication: ReplicationScheduler,
    /// 리더가 VMware 이전의 동기화·정리 Task를 만든다(계획 72).
    vmware: VmwareScheduler,
    /// 리더가 복구 계획의 보호 상태(RPO)를 센다(계획 76).
    dr_protection: orbivisor_api::DrProtection,
    dr_replicas: orbivisor_api::ReplicaKeeper,
    /// 이 노드가 맡은 복제의 회차를 돈다(계획 196).
    dr_replica_agent: orbivisor_api::ReplicaAgent,
    /// 리더가 DR 실행(시험·장애 조치·뒷정리)을 진행한다(계획 76).
    dr_scheduler: orbivisor_api::DrScheduler,
    recovery_checks: orbivisor_api::RecoveryCheckScheduler,
    /// 이 노드의 VM들에서 랜섬웨어의 신호를 보고 막은 VM을 맞춘다(계획 203).
    ransomware: orbivisor_api::RansomwareWatch,
    ransomware_responder: orbivisor_api::RansomwareResponder,
    remediations: orbivisor_api::RemediationRunner,
    recovery_proofs: orbivisor_api::RecoveryProofScheduler,
    upgrades: orbivisor_api::UpgradeManager,
    /// 리더가 ACME 인증서를 주문한다(계획 73).
    acme: orbivisor_api::acme::AcmeRenewer,
    drift: orbivisor_api::DriftChecker,
    /// 리더가 SDN 자동 관리(`SdnSpec.auto`)대로 OVN 중앙·chassis Task를 만든다(계획 92).
    sdn_auto: orbivisor_api::SdnAutoKeeper,
    /// 리더가 이미 있는 네트워크의 영역을 만든다(계획 107).
    zones: orbivisor_api::ZoneKeeper,
    shares: orbivisor_api::ShareKeeper,
    buckets: orbivisor_api::BucketKeeper,
    wire_keeper: orbivisor_api::WireKeeper,
    ip_transitions: orbivisor_api::IpTransitionKeeper,
    /// 리더가 노드 그룹 멤버·GPU 풀 상태를 셈한다(계획 94).
    gpu_status: orbivisor_api::GpuStatusKeeper,
    /// 리더가 노드 TPM quote를 검증해 호스트 신뢰를 판정한다(계획 105).
    host_trust: orbivisor_api::HostTrustKeeper,
    /// 모든 노드가 키 공급자의 KEK를 받아 두고 노드 상태 `crypto`를 쓴다(계획 103).
    keys: orbivisor_api::KeyRingKeeper,
    /// 모든 노드가 감사 로그 해시 사슬의 닻을 노드 상태 `audit`에 쓰고 자기 로그를 확인한다(계획 127-1).
    audit_anchor: orbivisor_api::AuditAnchorKeeper,
    /// 리더가 DPM대로 한가한 노드를 대기에 넣고 필요하면 깨운다(계획 93-6).
    power: orbivisor_api::PowerManager,
    pdu: orbivisor_api::pdu::poller::PduPoller,
    /// 리더가 부하 분산기의 자동 확장·축소를 한다(계획 156).
    autoscale: orbivisor_api::AutoscaleKeeper,
    /// ACME HTTP-01 리스너(`[api] http_listen`이 없으면 없다)
    http01: Option<orbivisor_api::acme::http01::Http01Server>,
    /// 리더가 SDN 네트워크를 OVN NB에 맞추고 지운 노드의 SB chassis를 지운다(계획 65).
    ovn_sync: OvnSync,
    /// 리더가 리스가 끝난 노드의 HA VM을 옮긴다(이 노드의 펜싱 설정과 상관없다).
    recovery: HaManager,
    /// 이 노드의 전원 끄기 펜싱을 이웃이 읽을 수 있는지 확인한다.
    fence_watch: FenceWatch,
    /// 이 노드의 HA 검사를 돌려 리스 갱신에 싣고 인터페이스·검사 결과를 노드 상태에 쓴다.
    health: HealthChecker,
    /// 리더가 내장 VIP의 주인을 정한다(이 노드의 `[vip]`과 상관없다).
    vip_manager: VipManager,
    /// 이 노드의 VIP 리스를 갱신하고 VIP를 붙인다(`[vip]`이 없으면 없다).
    vip: VipAgent,
    pools: PoolMounter,
    /// 이 노드가 백업 저장소에 닿는지 노드 상태에 쓴다(계획 68).
    stores: StoreWatch,
    /// 이 노드가 잴 볼륨의 실제 사용을 다시 재어 볼륨 상태에 쓴다.
    volume_usage: VolumeUsage,
    /// 이 노드와 그 VM의 사용량 지표를 잰다.
    metrics: MetricsSampler,
    /// 부하 분산기 측정(계획 178)
    lb_metrics: JoinHandle<()>,
    lb_proxy_metrics: JoinHandle<()>,
    lb_proxy: Option<JoinHandle<()>>,
    /// VM 사용량 계량기의 주기 일(계획 87-3 — 닫기·체크포인트·`Meter` 내기)
    metering: crate::metering::MeteringLoop,
    /// 이 노드의 하드웨어를 읽어 노드 상태에 요약을 쓴다(계획 82, Linux가 아니면 없다).
    hardware: Option<crate::hardware::HardwareWatch>,
    /// 노드 GPU 루프(계획 94-2, Linux만)
    gpu: Option<crate::gpu::GpuKeeper>,
    usb: Option<crate::usb::UsbKeeper>,
    reclaim: Option<crate::reclaim::Reclaimer>,
    /// 지표를 분마다 기록 파일에 쓰고 VM 기록을 주인 노드에 밀어 넘긴다(`[metrics] history = false`면 없다).
    history: Option<HistoryWriter>,
    /// VXLAN 네트워크의 장치를 맞춘다(호스트 네트워크가 없으면 없다).
    overlay: Option<OverlayAgent>,
    wire: Option<WireAgent>,
    mirrors: Option<MirrorAgent>,
    router_bgp: Option<BgpAgent>,
    /// VM 방화벽 규칙을 맞춘다(방화벽이 없으면 없다).
    firewall: Option<FirewallAgent>,
    /// 커널 네트워크 VM NIC의 tap에서 DHCP로 답한다(계획 107 §5 — Linux만).
    dhcp: Option<crate::dhcp::DhcpAgent>,
    /// 단순 NIC의 흐름 기록(NFLOG)을 모은다(계획 89-3 — Linux·방화벽이 있는 노드만).
    #[cfg(target_os = "linux")]
    flows: Option<crate::flows::FlowAgent>,
    /// HA 리스와 watchdog(`[ha] fencing = "off"`면 없다)
    ha: Option<Arc<HaGuard>>,
    /// APT 소스 파일과 주기 업데이트 확인(업데이트가 꺼졌으면 없다)
    updates: Option<UpdateAgent>,
    /// OS 보안 공지의 주기 확인(계획 199 — dnf나 apt가 있는 노드)
    os_patches: Option<OsPatchAgent>,
    /// 게스트 OS의 보안 공지를 하루 한 번 확인한다(계획 199).
    guest_patches: orbivisor_api::GuestPatchAgent,
    /// 관리 Ceph의 클라이언트 설정과 데몬 노드의 `mon_host`를 맞춘다.
    ceph: CephAgent,
    s3: S3Agent,
    /// SDN(OVN) chassis·중앙 단위를 맞추고 상태를 읽는다(Linux가 아니면 없다, 계획 65).
    sdn: Option<SdnAgent>,
    /// 리더가 텔레메트리 보고를 보낸다(설정에서 켰을 때).
    telemetry: TelemetryReporter,
    /// 이 노드의 경보를 평가하고 알림을 보낸다(리더면 리더 경보도).
    alerts: AlertEngine,
    /// 리더가 원격 클러스터의 상태를 모은다.
    remotes: RemotePoller,
    /// API가 멈춘 뒤 남은 감사 항목을 쓰고 닫는다.
    audit: Arc<AuditLog>,
    /// 호스트 종료 정책이 쓴다(비우기 시작, 이 노드의 HA VM 끄기).
    state: Arc<AppState>,
    /// 호스트 종료 정책이 이 노드의 HA VM을 끄라고 했으면 ACPI 종료를 기다리는 시간
    stop_ha_vms: Option<Duration>,
}

impl Services {
    /// `left`면 클러스터에서 빠진 것이다(VXLAN 장치와 방화벽 테이블을 지운다).
    async fn shutdown(mut self, left: bool) {
        // VIP를 먼저 떼어 앞단이 다른 노드로 옮겨 가게 한다.
        self.vip.shutdown().await;
        let _ = self.api.stop.send(());
        if tokio::time::timeout(DRAIN_TIMEOUT, &mut self.api.task)
            .await
            .is_err()
        {
            self.api.task.abort();
        }
        // 조사를 먼저 멈춘다: 도우미가 멈춘 차례를 실패한 조사로 적지 않는다.
        self.remediations.shutdown().await;
        // AI 도우미: 도는 차례를 멈추고 라우터를 놓는다(라우터가 API 상태를 쥐고 있어 놓지 않으면 상태가 남는다).
        self.state.ai.detach();
        // 본딩 알림이 감사 로그에 쓰므로 그보다 먼저 멈춘다.
        self.health.shutdown().await;
        self.audit.shutdown().await;
        if let Some(api_cert) = self.api_cert {
            api_cert.shutdown().await;
        }
        self.monitor.shutdown().await;
        self.voter_keeper.shutdown().await;
        self.schedule.shutdown().await;
        self.janitor.shutdown().await;
        self.balancer.shutdown().await;
        self.storage_balancer.shutdown().await;
        self.backups.shutdown().await;
        self.replication.shutdown().await;
        self.vmware.shutdown().await;
        self.dr_protection.shutdown().await;
        self.dr_replicas.shutdown().await;
        self.dr_replica_agent.shutdown().await;
        self.dr_scheduler.shutdown().await;
        self.recovery_proofs.shutdown().await;
        self.ransomware_responder.shutdown().await;
        self.ransomware.shutdown().await;
        self.recovery_checks.shutdown().await;
        self.upgrades.shutdown().await;
        self.acme.shutdown().await;
        self.drift.shutdown().await;
        self.sdn_auto.shutdown().await;
        self.zones.shutdown().await;
        self.shares.shutdown().await;
        self.buckets.shutdown().await;
        self.wire_keeper.shutdown().await;
        self.ip_transitions.shutdown().await;
        self.gpu_status.shutdown().await;
        self.host_trust.shutdown().await;
        self.keys.shutdown().await;
        // 감사 로그를 닫은 뒤(위)에 마지막 사슬 머리를 닻으로 남긴다(계획 127-1).
        self.audit_anchor.shutdown().await;
        self.power.shutdown().await;
        self.pdu.shutdown().await;
        self.autoscale.shutdown().await;
        if let Some(h) = self.http01 {
            h.shutdown().await;
        }
        self.ovn_sync.shutdown().await;
        self.telemetry.shutdown().await;
        self.alerts.shutdown().await;
        self.remotes.shutdown().await;
        self.recovery.shutdown().await;
        self.fence_watch.shutdown().await;
        self.vip_manager.shutdown().await;
        self.pools.shutdown().await;
        self.stores.shutdown().await;
        self.volume_usage.shutdown().await;
        self.metrics.shutdown().await;
        self.lb_metrics.abort();
        self.lb_proxy_metrics.abort();
        if let Some(t) = &self.lb_proxy {
            t.abort();
        }
        if let Some(hardware) = self.hardware {
            hardware.shutdown().await;
        }
        if let Some(gpu) = self.gpu {
            gpu.shutdown().await;
        }
        if let Some(reclaim) = self.reclaim {
            reclaim.shutdown().await;
        }
        if let Some(usb) = self.usb {
            usb.shutdown().await;
        }
        // 측정기가 멈춘 뒤 마지막 점까지 쓴다.
        if let Some(history) = self.history {
            history.shutdown().await;
        }
        if let Some(updates) = self.updates {
            updates.shutdown().await;
        }
        if let Some(os_patches) = self.os_patches {
            os_patches.shutdown().await;
        }
        self.guest_patches.shutdown().await;
        self.ceph.shutdown().await;
        self.s3.shutdown().await;
        if let Some(bgp) = self.router_bgp {
            bgp.shutdown(left).await;
        }
        if let Some(sdn) = self.sdn {
            sdn.shutdown(left).await;
        }
        if let Some(overlay) = self.overlay {
            overlay.shutdown(left).await;
        }
        // 암호화보다 먼저 치운다(복사본이 평문으로 나가지 않게).
        if let Some(mirrors) = self.mirrors {
            mirrors.shutdown(left).await;
        }
        if let Some(wire) = self.wire {
            wire.shutdown(left).await;
        }
        self.replica_sweep.abort();
        self.bundle_sweep.abort();
        self.file_restore.abort();
        self.runner.shutdown().await;
        self.reconciler.shutdown().await;
        // 마지막 읽기를 부르는 reconciler·Task 실행기가 멈춘 뒤 계량기의 마지막 체크포인트를 쓴다.
        self.metering.shutdown().await;
        // 작업자가 다시 켜지 않게 reconciler를 멈춘 뒤, 도는 HA VM 목록을 닫기(`ha.close()`) 전에 끈다.
        let mut ft = self.ft;
        if let Some(acpi_timeout) = self.stop_ha_vms {
            // 짝이 있는 손님은 끄지 않고 넘긴다. 다른 VM이 꺼지기를 기다리는 동안 이어지게 먼저 한다(계획 177).
            if let Some((ft, _, run)) = ft.take() {
                run.abort();
                let _ = run.await;
                ft.hand_over().await;
            }
            stop_ha_vms(&self.state, self.ha.as_deref(), acpi_timeout).await;
        }
        // 박동이 없는 시간이 짧게, 다른 일을 다 멈춘 뒤에 끝낸다.
        if let Some((ft, link, run)) = ft {
            run.abort();
            let _ = run.await;
            if self.restarts {
                ft.leave(link.as_ref()).await;
            }
        }
        #[cfg(target_os = "linux")]
        if let Some(flows) = self.flows {
            flows.shutdown().await;
        }
        if let Some(dhcp) = self.dhcp {
            dhcp.shutdown().await;
        }
        // 작업자가 모두 멈춘 뒤에 멈춰야 테이블을 지운 뒤 시작 직전 확인이 다시 넣지 않는다.
        if let Some(firewall) = self.firewall {
            firewall.shutdown(left).await;
        }
        // 작업자가 모두 멈춘 뒤에 닫아야 도는 HA VM 목록이 맞다.
        if let Some(ha) = &self.ha {
            ha.close();
        }
    }
}

pub struct Member {
    config: Config,
    cluster: Arc<Cluster>,
    peer: Server<orbivisor_peer::ServeError>,
    /// 위트니스면 없다.
    services: Option<Services>,
    register: JoinHandle<()>,
    promotion: JoinHandle<()>,
    /// 이 노드의 역할(관찰 노드 ↔ 멤버)을 클러스터 정보의 관찰 노드 목록에 맞춘다.
    roles: RoleKeeper,
    /// 위트니스만 가진 기록이 있을 때 위트니스가 잠깐 리더가 되어 넘기고 일반 노드가 이어받는다(계획 197).
    bridge: LeaderBridge,
    /// 생존 표시로만 리스를 갱신한다(HA 펜싱을 쓰는 노드는 `HaGuard`가 갱신하므로 없다).
    liveness: Option<JoinHandle<()>>,
    /// Raft가 멈추면 `exited`로 알린다. 정상 종료는 저장소를 닫기 전에 이것부터 멈춘다.
    raft_watch: JoinHandle<()>,
    /// CA 키가 잠긴 클러스터에서 이 노드의 인증서를 지킨다(계획 171).
    certs: JoinHandle<()>,
    /// 서버 태스크가 끝나거나 Raft가 멈추면 그 이유가 온다.
    exited: mpsc::Receiver<String>,
    /// 노드 2대 넘겨받기 감시(계획 142). 위트니스면 없다.
    failover: Option<JoinHandle<()>>,
}

impl Member {
    /// 멤버로서 시작한다. 인증서가 있으면 멤버로 보므로, 처음 멤버가 되는 경우 `Init`은 마지막에
    /// 노드 인증서를 저장해 도중에 실패하면 이 노드는 계속 미초기화 상태다. `Join`은 이미 learner로
    /// 더해졌으므로 승격을 요청하기 전에 저장한다. 그 뒤에 실패하거나 죽어도 클러스터가 투표 멤버로
    /// 세는 노드가 미초기화로 남지 않고, 다시 시작하면(`Restart`) 승격을 다시 요청한다.
    ///
    /// 서비스를 실행기 셋에 나눠 띄운다(설계 §3.1). Raft(openraft 작업은 `Raft::new`를 부른 실행기에
    /// 생긴다), 노드 간 서버, `HaGuard`, `HaManager`, 노드 감시, 승격은 `rt.core`, API는 `rt.api`, VM·풀을
    /// 다스리는 일과 스케줄러는 `rt.work`에서 돈다. 노드 간 서버가 받은 Raft·리스가 아닌 요청(마이그레이션
    /// 받기, 콘솔 중계, UEFI 변수·감사 로그·지표 읽기)도 `rt.work`에서 돈다.
    ///
    /// `runtimes`는 실행기 확인(`Liveness`)의 마지막 결과로, 헬스 체크(`GET /api/v1/health`)가 본다.
    pub async fn start(
        config: &Config,
        node: Uuid,
        tls: NodeTls,
        bootstrap: Bootstrap,
        rt: &Handles,
        runtimes: Option<Arc<dyn RuntimeProbe>>,
    ) -> anyhow::Result<(Self, Option<Created>)> {
        // 큰 future를 힙에 둔다(디버그 빌드에서 부르는 쪽 스택을 넘지 않게, 계획 62의 `orbivisorctl::run`과 같다).
        Box::pin(Self::start_inner(
            config, node, tls, bootstrap, rt, runtimes,
        ))
        .await
    }

    async fn start_inner(
        config: &Config,
        node: Uuid,
        tls: NodeTls,
        bootstrap: Bootstrap,
        rt: &Handles,
        runtimes: Option<Arc<dyn RuntimeProbe>>,
    ) -> anyhow::Result<(Self, Option<Created>)> {
        // `[telemetry] ca_file`을 읽지 못하면 아무것도 열기 전에 실패한다.
        let telemetry_config = config.telemetry.telemetry_config()?;
        let id = NodeId(node);
        // 멤버십을 받기 전에는 받아 준 클러스터의 멤버만 노드 간 호출을 한다(빠진 노드의 인증서로 가짜 로그를 넣지 못하게).
        // 옛 노드가 받아 주었으면(목록 없음) 남은 목록을 지운다.
        if let Bootstrap::Join { members, .. } = &bootstrap {
            let dir = cluster_dir(config);
            if members.is_empty() {
                orbivisor_cluster::join_peers::remove(&dir)
            } else {
                let members: Vec<NodeId> = members.iter().map(|v| NodeId(*v)).collect();
                orbivisor_cluster::join_peers::write(&dir, &members)
            }
            .context("cannot record the cluster members this node joined")?;
        }
        // Raft·리스 전달·ping 채널의 연결 작업은 core, 콘솔·마이그레이션·감사·지표 채널의 것은 work에서
        // 돈다(처음 연 쪽 실행기와 관계없이).
        let peers = Arc::new(Peers::new(&tls).with_runtimes(rt.core.clone(), rt.work.clone()));
        let mut cluster_config = ClusterConfig::new(id, cluster_dir(config));
        cluster_config.raft = raft_config(config.witness);
        cluster_config.witness = config.witness;
        // 판이 바뀌었으면 저장소를 건드리기 전에(넘겨받기 지킴도 저장소를 고친다) 사본을 남긴다(계획 143-1).
        crate::upgrade_copy::before_open(
            &cluster_config.data_dir,
            BUILD,
            config.skip_upgrade_copy,
        )?;
        // 노드 2대 넘겨받기(계획 142): 저장소를 열기 전에 올라감 표시를 적용하고, 단독 투표 노드면 상대를 먼저 확인한다.
        if !config.witness
            && crate::failover_boot::guard(&cluster_config.data_dir, id, &peers).await?
                == crate::failover_boot::Boot::Held
        {
            cluster_config.raft.enable_elect = false;
        }
        cluster_config.write_timeout = WRITE_TIMEOUT;
        cluster_config.store_cache_bytes = Some(config.runtime.store_cache_bytes());
        let network = GrpcNetwork::new(peers.clone());
        // 디스크 암호화 KEK(계획 103)와 저장된 비밀의 키(계획 172): 드라이버의 state_dir(데이터 디렉터리) 아래 `keys`. API·노드 사이
        // 서버·reconciler·받는 마이그레이션이 함께 쓴다. 클러스터 저장소가 비밀을 읽으므로 먼저 연다.
        let tpm = crate::attest::key_seal(&config.attest.tcti, &config.data_dir);
        let key_ring = orbivisor_api::KeyRing::open(config.data_dir.join("keys")).with_tpm(tpm);
        let key_ring = Arc::new(key_ring);
        // 저장소에 적힌 모드로 연다: 관찰 노드로 내려간 노드는 Raft 없이 투표 멤버 하나를 따른다(설계 §6).
        let cluster = Arc::new(
            run_on(
                &rt.core,
                Cluster::open_node(cluster_config, network, peers.clone()),
            )
            .await?
            .with_forwarder(peers.clone())
            .with_secret_keys(key_ring.clone()),
        );
        if let Err(e) = crate::upgrade_copy::mark_opened(&cluster_dir(config), BUILD) {
            tracing::warn!(error = %e, "cannot record the orbivisord version that opened the cluster store");
        }
        // 멤버십을 가진 저장소로 켜졌으면 합류 때 적어 둔 목록은 더 쓰지 않는다: 남기면 나중에 저장소만 비우고 다시 켤 때
        // 그동안 바뀐 리더를 거절한다.
        let members = cluster.members();
        if !(members.voters.is_empty() && members.learners.is_empty())
            && let Err(e) = orbivisor_cluster::join_peers::remove(&cluster_dir(config))
        {
            tracing::warn!(error = %e, "cannot remove the join-peers list");
        }
        // 노드 간 호출이 멤버십의 링크로 넘어가기를 한다(관찰 노드·위트니스 포함).
        peers.set_link_book(cluster.link_book());
        // 설정에 더한 링크의 이름이 노드 인증서에 없으면 다시 서명해 그것으로 서버를 띄운다. 클라이언트 신원
        // (`peers`)은 옛 인증서 그대로다(이름이 아니라 CA와 CN의 노드 id로 확인된다).
        let tls = if matches!(bootstrap, Bootstrap::Restart) {
            match resign_node_cert(&cluster, config, node, &tls) {
                Ok(Some(new)) => new,
                Ok(None) => tls,
                Err(e) => {
                    tracing::warn!(error = %e, "cannot sign the node certificate again for the new names");
                    tls
                }
            }
        } else {
            tls
        };
        // 역할은 합류할 때 정해진다. 설정만 바꿔 다시 시작하면 아무것도 띄우지 않는다.
        if matches!(bootstrap, Bootstrap::Restart)
            && let Err(e) = bootstrap::check_role(&cluster, config)
        {
            let _ = cluster.shutdown().await;
            return Err(e);
        }
        if config.witness {
            let member = Self::start_witness(config, cluster, peers, tls, bootstrap, rt).await?;
            return Ok((member, None));
        }
        // 포트가 이미 쓰이고 있으면 아무것도 띄우기 전에 실패한다.
        let ports = async {
            let api = TcpListener::bind(config.listen)
                .await
                .with_context(|| format!("cannot listen on {}", config.listen))?;
            let peer = TcpListener::bind(config.cluster_listen)
                .await
                .with_context(|| format!("cannot listen on {}", config.cluster_listen))?;
            // ACME HTTP-01 리스너(계획 73 §11.3 — 선택)
            let http01 = match config.api.http_listen {
                Some(a) => Some(
                    TcpListener::bind(a)
                        .await
                        .with_context(|| format!("cannot listen on {a} (api.http_listen)"))?,
                ),
                None => None,
            };
            anyhow::Ok((api, peer, http01))
        };
        let (api_listener, peer_listener, http01_listener) = match ports.await {
            Ok(listeners) => listeners,
            Err(e) => {
                let _ = cluster.shutdown().await;
                return Err(e);
            }
        };
        // 이 클러스터가 만든 VXLAN 장치의 표시. 남의 관리 이름 브리지는 브리지 목록에서 뺀다.
        let info = cluster.list::<ClusterSpec>()?.1.into_iter().next();
        let told = match &bootstrap {
            Bootstrap::Join {
                issued: Some(issued),
                ..
            } => Some(issued.tag.clone()),
            _ => orbivisor_peer::pki::load_tag(&pki_dir(config))?,
        };
        let tag = match (&info, told) {
            (None, Some(tag)) => Ok(tag),
            _ => cluster_tag(info.as_ref().map(|i| &i.spec), &tls.ca_pem),
        };
        // CA를 교체한 뒤 저장소를 비우고 다시 합류하면 새 CA에서는 이 태그를 뽑지 못한다. 알 때 디스크에 둔다.
        if info.is_some()
            && let Ok(tag) = &tag
            && let Err(e) = orbivisor_peer::pki::save_tag(&pki_dir(config), tag)
        {
            tracing::warn!(error = %e, "cannot keep the cluster tag");
        }
        let host = tag.and_then(|tag| {
            let host = Host::from_config(config, &tag)?;
            Ok((host, tag))
        });
        let (mut host, tag) = match host {
            Ok(host) => host,
            Err(e) => {
                let _ = cluster.shutdown().await;
                return Err(e);
            }
        };
        // 등록 때 방화벽 여부를 기록하므로 등록 전에 찾는다.
        host.detect_firewall(&tag).await;
        host.detect_sandbox(config).await;
        host.detect_qos().await;
        host.detect_vhost_net();
        // 워커와 마이그레이션 받기가 VM을 켜기 직전에 규칙을 넣는다. 에이전트는 아래에서 띄운다.
        let firewall = FirewallRules::new(cluster.clone(), config, &host, tag.clone());
        let gate = firewall.clone().map(|f| f as Arc<dyn FirewallGate>);
        // 살아 있는 VM에 다시 붙으며 띄우는 QMP·모니터 작업이 `work`에 생긴다.
        #[cfg(feature = "chaos-it")]
        let fake_hypervisor = config.test.fake_hypervisor;
        #[cfg(not(feature = "chaos-it"))]
        let fake_hypervisor = false;
        // 무중단 이중화(계획 177)는 QEMU 드라이버를 바로 쓴다.
        let mut ft_driver = None;
        let hv: Arc<dyn Hypervisor> = if fake_hypervisor {
            tracing::warn!("test hook: using the fake hypervisor instead of QEMU");
            Arc::new(orbivisor_driver::MockHypervisor::without_call_records())
        } else {
            match run_on(&rt.work, QemuHypervisor::new(host.qemu_config(config))).await {
                Ok(hv) => {
                    let hv = hv
                        .with_images(
                            config.file_restore_image_dir(),
                            config.containers.allow_emulated_isolation,
                        )
                        .with_emulated_ft(config.ft.allow_emulated);
                    // nftables를 못 쓰는 노드는 두지 않는다(드라이버가 NIC 있는 FT VM을 거절한다).
                    let hv = Arc::new(match &host.firewall {
                        Some(_) => hv.with_ft_gate(Arc::new(orbivisor_driver::Nft::default())),
                        None => hv,
                    });
                    ft_driver = Some(hv.clone());
                    hv
                }
                Err(e) => {
                    let _ = cluster.shutdown().await;
                    return Err(e.into());
                }
            }
        };
        // 컨테이너(계획 175)는 systemd가 있는 노드에서만 켠다.
        let hv: Arc<dyn Hypervisor> = if cfg!(target_os = "linux") && host.systemd_scope {
            let containers = container_config(config, &host, &tag);
            let split = async move {
                let exe = std::env::current_exe()?;
                let containers = ContainerHypervisor::new(containers, exe).await?;
                Ok::<_, DriverError>(SplitHypervisor::new(hv, Arc::new(containers)))
            };
            match run_on(&rt.work, split).await {
                Ok(hv) => Arc::new(hv),
                Err(e) => {
                    let _ = cluster.shutdown().await;
                    return Err(e.into());
                }
            }
        } else {
            hv
        };
        #[cfg(feature = "cpu-it")]
        crate::cpu_hook::set_member(Arc::downgrade(&cluster), &hv);
        // 등록 때 핫플러그 능력을 기록하므로 등록 전에 읽는다(QEMU `-device help`).
        host.hotplug = hv.hotplug_caps().await;
        let hotplug = host.hotplug;
        // TPM·Secure Boot 능력(계획 59, swtpm·`-tpmdev help`·Secure Boot 펌웨어)도 등록 전에 살핀다.
        host.firmware_caps = hv.firmware_caps().await;
        let firmware_caps = host.firmware_caps;
        // 기밀 컴퓨팅 능력(계획 106 §3 — CPU·KVM·`/dev/sev`·QEMU 객체·펌웨어)도 등록 전에 살핀다. 드라이버가 노드 쪽 값을
        // 기억해 기밀 VM을 켤 때 쓴다.
        host.confidential = hv.confidential_caps().await;
        let confidential = host.confidential.clone();
        let file_restore = Arc::new(config.file_restore_state(&host.profile));
        // 컨테이너를 켤 수 있는지(계획 175)도 등록 전에 살핀다. 그 뒤로는 검사 루프가 다시 본다.
        let containers = cfg!(target_os = "linux").then(|| {
            let net = config.checker_net();
            orbivisor_driver::container::ProbeEnv {
                isolation: Some(orbivisor_driver::container::IsolationEnv {
                    accel: host.profile.accel,
                    image: file_restore.clone(),
                    allow_emulated: config.containers.allow_emulated_isolation,
                }),
                ..orbivisor_driver::container::ProbeEnv::new(&net.sys, &net.proc)
            }
        });
        if let Some(env) = &containers {
            host.containers = Some(orbivisor_driver::container::probe(env).await);
        }
        // 공유 폴더(계획 194)도 같다: 등록 전에 한 번, 그 뒤로는 검사 루프.
        if cfg!(target_os = "linux") {
            host.shares = Some(orbivisor_driver::virtiofs::supported().await.into());
        }
        // FT VM을 돌릴 수 있는지(계획 177). 꾸러미를 깔면 데몬을 다시 켜야 알린다. 켤 때 드라이버가 다시 본다.
        if cfg!(target_os = "linux") {
            let ft = orbivisor_driver::qemu::ft::probe(&host.profile, config.ft.allow_emulated);
            host.ft = Some(ft.await);
        }
        let host_qos = host.qos;
        let host_isolation = host.qemu_isolation();
        // CPU 모델·플래그(계획 63)도 등록 전에 한 번 읽는다. 그 뒤로는 검사 루프가 QEMU 바뀜을 보고 다시 읽는다.
        let mut cpu_watch = CpuWatch::new(
            hv.clone(),
            host.profile.qemu_binary.clone(),
            host.profile.accel.as_str(),
        );
        host.cpu = Some(cpu_watch.probe_now().await.clone());
        // NUMA 토폴로지(계획 64, Linux만)도 등록 전에 읽는다. 노드 설정 `host_resources`(hugepages 예약·opld 친화)를 먼저
        // 적용한다. 그 뒤로는 검사 루프가 설정 바뀜과 30초마다 다시 읽는다.
        // 예약 CPU로 좁히기 전의 opld 친화(관리자가 좁힌 그대로)를 적어 둔다 — 고정 없는 VM이 받을 친화다(리뷰 2 N3).
        if cfg!(target_os = "linux") {
            orbivisor_driver::affinity::remember_start(std::path::Path::new("/proc"));
        }
        let mut topology_watch = cfg!(target_os = "linux")
            .then(|| TopologyWatch::new("/sys", "/proc", host.systemd_scope));
        if let Some(watch) = &mut topology_watch {
            let resources = cluster
                .get::<orbivisor_types::node::NodeSpec>(cluster.id().0)
                .ok()
                .flatten()
                .and_then(|n| n.spec.host_resources);
            host.topology = Some(watch.refresh(resources.as_ref(), unix_now()).await.clone());
        }
        // 파일 복원 세션(계획 69)은 opld와 생애를 같이한다: 앞 프로세스의 도우미를 치우고, 이미지를 등록 전에 한 번
        // 검사한다(등록이 `NodeStatus.file_restore`에 쓴다). 그 뒤로는 알림 루프가 manifest 바뀜과 세션 수를 본다.
        let swept = hv.sweep_restore_helpers().await;
        if swept > 0 {
            tracing::info!(
                sessions = swept,
                "removed file restore helpers left by the previous process"
            );
        }
        file_restore.refresh_image().await;
        host.file_restore = Some(file_restore.clone());
        // QEMU가 마이그레이션 TLS에 쓰는 노드 인증서. 드라이버의 state_dir은 데이터 디렉터리다(host.rs).
        let tls_dir = migration_tls_dir(&config.data_dir);
        if let Err(e) = write_migration_tls(&tls_dir, &tls.ca_pem, &tls.cert_pem, &tls.key_pem) {
            let _ = cluster.shutdown().await;
            return Err(
                anyhow::Error::new(e).context(format!("cannot write {}", tls_dir.display()))
            );
        }
        // 계획 20 전에 받은 노드 인증서는 keyEncipherment가 없어 QEMU 8.2 이하의 마이그레이션 TLS가
        // 실패한다. 노드가 클러스터를 나갔다 다시 들어오면 새 인증서를 받는다.
        if let Ok(false) = orbivisor_peer::pki::allows_key_encipherment(&tls.cert_pem) {
            tracing::warn!(
                "this node's certificate lacks the keyEncipherment key usage; live migration over TLS \
                 will fail with QEMU 8.2 or older until the node leaves and rejoins the cluster"
            );
        }
        // NFS 풀의 마운트 지점은 `{data_dir}/pools/{풀 id}`다.
        let mount_root = config.data_dir.join("pools");
        // 풀 백엔드 종류로 나눠 보내는 저장소 하나를 reconciler와 Task 실행기가 함께 쓴다.
        let files: Arc<dyn Storage> = Arc::new(DirStorage::new(&config.qemu_img, &mount_root));
        let lvm = LvmThinStorage::new(&config.qemu_img, Arc::new(SystemLvm));
        let zfs = ZfsStorage::new(&config.qemu_img, Arc::new(SystemZfs));
        let rbd = RbdStorage::new(&config.qemu_img, Arc::new(SystemRbd));
        let lvm_shared = LvmSharedStorage::new(&config.qemu_img, Arc::new(SystemLvm));
        let storage: Arc<dyn Storage> = Arc::new(
            Storages::new(&config.qemu_img, files)
                .with_lvm_thin(Arc::new(lvm))
                .with_zfs(Arc::new(zfs))
                .with_rbd(Arc::new(rbd))
                .with_lvm_shared(Arc::new(lvm_shared)),
        );
        // API 서버, 노드 간 서버, Raft 감시가 보낸다.
        let (exited_tx, exited) = mpsc::channel(3);
        // 노드 할당기(계획 64): 작업자와 받는 쪽이 나눈다. Linux는 `/sys`의 실제 빈 hugepages를 본다. 도는 QEMU와 받는
        // 중인 QEMU의 배치(실행 디렉터리의 기록)는 opld가 다시 떠도 예약으로 남긴다.
        let host_alloc = Arc::new(HostAllocator::new(
            node,
            cfg!(target_os = "linux").then(|| PathBuf::from("/sys")),
        ));
        host_alloc.hold_saved(&*hv).await;
        // 노드 GPU 할당기(계획 94-4): 작업자와 노드 GPU 루프가 잠금을 나눈다. 도는 QEMU의 GPU는 예약으로 남긴다.
        let gpu_alloc = Arc::new(GpuAllocator::new(node, config.gpu_root()));
        gpu_alloc.hold_saved(&*hv).await;
        // USB 장치를 VM에 잇는 에이전트(계획 187, Linux만): 받는 쪽·Task 실행기·노드 간 서버가 함께 쓴다.
        let usb_agent = if cfg!(target_os = "linux") {
            let daemon = std::env::current_exe()?;
            let host = Arc::new(orbivisor_api::usb_agent::UnitUsbHost { daemon });
            let (hv, peers) = (hv.clone(), peers.clone());
            Some(UsbAgent::new(cluster.clone(), hv, peers, host))
        } else {
            None
        };
        // qemu-img·qemu-nbd의 비밀 파일은 `{run_dir}/secrets`(tmpfs)에 둔다.
        orbivisor_driver::set_secret_dir(config.run_dir.join("secrets"));
        // 저장소가 암호화 볼륨을 qemu-img로 열 때(스냅샷·늘리기·복사 — 103-3) 볼륨 기록의 DEK를 이 고리로 푼다.
        orbivisor_driver::add_volume_keys(Arc::new(
            orbivisor_reconciler::resolve::ClusterVolumeKeys {
                cluster: Arc::downgrade(&cluster),
                keys: key_ring.clone(),
            },
        ));
        // 받는 VM은 원본 노드에 배정된 채이므로 reconciler 없이 받는다.
        let incoming = IncomingMigrations::new(
            cluster.clone(),
            hv.clone(),
            IncomingConfig {
                node,
                mount_root: mount_root.clone(),
                storage: storage.clone(),
                listen_host: config.migration_listen_host(),
                ports: config.migration.ports.clone(),
                migration_disks: config.data_dir.join(MIGRATION_DISKS_DIR),
                keys: Some(key_ring.clone()),
            },
        );
        let incoming = match &usb_agent {
            Some(agent) => incoming.with_usb(agent.clone()),
            None => incoming,
        };
        // 복제 회차도 마이그레이션처럼 reconciler 없이 받는다(복제본은 Raft 리소스가 아니다).
        let replicas = IncomingReplicas::new(
            cluster.clone(),
            hv.clone(),
            ReplicaConfig {
                node,
                mount_root: mount_root.clone(),
                storage: storage.clone(),
                listen_host: config.migration_listen_host(),
                ports: config.migration.ports.clone(),
                replica_dir: config.data_dir.join(REPLICAS_DIR),
                keys: Some(key_ring.clone()),
            },
        );
        // 교체한 옛 CA들: 그때의 감사 줄을 확인할 때 쓴다(계획 171).
        let past_cas = match cluster.list::<ClusterSpec>() {
            Ok((_, list)) => list.into_iter().next().map(|c| c.spec.ca_history),
            Err(_) => None,
        }
        .unwrap_or_default();
        // API가 적고, 다른 노드가 노드 간 서버로 읽는다.
        let audit = match config.audit.audit_config(&config.data_dir, &config.name) {
            Some(audit) => {
                let dir = audit.dir.clone();
                // 서명하지 못해도(다른 종류의 노드 키 등) 기록은 이어 간다.
                let signer =
                    orbivisor_types::audit_sign::LineSigner::new(&tls.key_pem, &tls.cert_pem);
                if let Err(e) = &signer {
                    tracing::error!(error = %e, "cannot sign the audit log with the node key; entries are written without signatures");
                }
                let signing = signer.ok().map(|signer| orbivisor_api::AuditSigning {
                    signer,
                    ca_pem: tls.ca_pem.clone(),
                    past_cas,
                    node,
                });
                match AuditLog::open_signed(audit, signing) {
                    Ok(audit) => Arc::new(audit),
                    Err(e) => {
                        let _ = cluster.shutdown().await;
                        return Err(anyhow::Error::new(e)
                            .context(format!("cannot open the audit log in {}", dir.display())));
                    }
                }
            }
            None => Arc::new(AuditLog::disabled()),
        };
        // 경보 장부(계획 60): 경보 엔진이 적고, API와 다른 노드(노드 간 서버)가 읽는다.
        let alert_book =
            open_alert_book(config.data_dir.join(ALERTS_DIR), config.name.clone()).await;
        // 측정기가 적고, API와 다른 노드(노드 간 서버)가 읽는다. 기록 파일(계획 60)의 지난 1시간을 측정기를 띄우기 전에
        // 저장소에 되살린다. 기록을 끄면 파일 없이 메모리 1시간만으로 기록 조회에 답한다.
        let metrics_store = Arc::new(MetricsStore::default());
        let history = {
            let dir = config
                .metrics
                .history
                .then(|| config.data_dir.join(HISTORY_DIR));
            let store = metrics_store.clone();
            let opened = tokio::task::spawn_blocking(move || {
                History::open(dir, store, Arc::new(SystemClock))
            })
            .await;
            match opened {
                Ok(history) => Arc::new(history.with_owner(node, cluster.clone())),
                Err(e) => {
                    let _ = cluster.shutdown().await;
                    return Err(anyhow::anyhow!("opening the metrics history failed: {e}"));
                }
            }
        };
        let metrics_source =
            Arc::new(StoreSource::new(node, metrics_store.clone()).with_history(history.clone()));
        // 전원 끄기 펜싱: API(`fence-test`)와 다른 노드의 이웃 확인이 쓴다.
        // PDU 방법(계획 154)은 API·폴러와 같은 PDU 자물쇠를 쓴다.
        let pdu_memory = Arc::new(orbivisor_api::pdu::PduMemory::default());
        let mirror_totals = Arc::new(orbivisor_api::port_mirrors::MirrorTotals::default());
        let fence: Arc<dyn PowerFence> = Arc::new(orbivisor_api::Fencer {
            pdu: Some(orbivisor_api::pdu::fence::PduFencer {
                cluster: cluster.clone(),
                memory: pdu_memory.clone(),
                audit: audit.clone(),
            }),
            ..config.ha.fencer()
        });
        let cert_desk = Arc::new(orbivisor_api::ca_requests::RequestDesk {
            cluster: cluster.clone(),
        });
        let fence_source = Arc::new(FenceStatusSource {
            cluster: cluster.clone(),
            fence: fence.clone(),
        });
        // 최적 배치 상태: API와 다른 노드(노드 간 서버, 이 노드가 리더일 때)가 같은 게시판을 읽는다.
        let placement = Arc::new(PlacementBoard::default());
        let placement_source = Arc::new(PlacementStatusSource::new(
            cluster.clone(),
            placement.clone(),
        ));
        // fleet 캐시(계획 90-2): 리더의 수집기·API와 다른 노드의 `ReadFleet`(노드 간 서버)이 같은 캐시를 읽는다.
        let fleet = Arc::new(orbivisor_api::FleetCache::default());
        let fleet_source = Arc::new(orbivisor_api::FleetCacheSource::new(
            cluster.clone(),
            fleet.clone(),
        ));
        // 클러스터 사이 옮기기 통로의 받는 끝(계획 90-6): API 끝점과 다른 노드의 `FleetTunnel`(노드 간 서버)이 같은 연결 셈을 쓴다.
        // 받는 소켓은 드라이버의 run_dir 아래 `fleet-in/<vm>/<채널>.sock`.
        let fleet_tunnels = Arc::new(orbivisor_api::FleetTunnels::new(
            cluster.clone(),
            node,
            config.run_dir.clone(),
        ));
        // Ceph Task·에이전트와 API(디스크 목록, Ceph 상태), 다른 노드(노드 간 서버)가 같은 단계들을 쓴다.
        let ceph = Arc::new(config.ceph.host());
        // S3 게이트웨이(계획 195)의 Task와 에이전트가 인증서와 건강을 함께 쓴다.
        let s3 = Arc::new(S3Gateway::new(
            cluster.clone(),
            node,
            ceph.clone(),
            pki_dir(config),
            Arc::new(LocalProbe::new().context("cannot prepare the S3 gateway check")?),
        ));
        // SDN Task와 에이전트가 같은 단계들을 쓴다(계획 65). OVS 포트·chassis의 표시는 클러스터 태그다.
        let ovn = Arc::new(config.sdn.host(&config.data_dir, &tag));
        // 리더 OvnSync는 붙을 때마다 노드 TLS와 OVN CA 옮기기 단계로 만든 TLS로 NB·SB에 붙는다(계획 79 리뷰 2).
        let ovn_sync_config = OvnSyncConfig::new(
            tag.clone(),
            OvnTransport::Tls {
                pki: pki_dir(config),
                cluster: cluster.clone(),
            },
        );
        let sdn_report = SdnReport::default();
        let ceph_source = Arc::new(CephPeerSource::new(cluster.clone(), node, ceph.clone()));
        // SAN 훑어보기(계획 181, Linux만): API와 다른 노드가 같은 처리를 쓴다.
        let (accept_paths, accepts) = tokio::sync::mpsc::channel(8);
        let san_source: Option<Arc<dyn orbivisor_peer::SanSource>> = cfg!(target_os = "linux")
            .then(|| {
                Arc::new(SanScanner::new(
                    &config.data_dir,
                    host.profile.qemu_binary.clone(),
                    accept_paths,
                )) as Arc<dyn orbivisor_peer::SanSource>
            });
        // 실행 기록(계획 170-2 `ReadExecLog`, Linux만): 리더가 PCR 10 quote와 함께 읽는다.
        let exec_log: Option<Arc<dyn orbivisor_peer::ExecLogSource>> = cfg!(target_os = "linux")
            .then(|| {
                let net = config.checker_net();
                Arc::new(crate::exec_log::ExecLog {
                    attest: crate::attest::AttestEnv::new(&config.attest.tcti, &config.data_dir),
                    env: crate::exec_watch::ExecEnv::new(&net.sys, &net.proc, &config.data_dir),
                }) as Arc<dyn orbivisor_peer::ExecLogSource>
            });
        // 토폴로지의 지금 값(계획 64 `ReadTopology`, Linux만): API와 다른 노드가 같은 읽기를 쓴다.
        let topology_source: Option<Arc<dyn orbivisor_peer::TopologySource>> =
            topology_watch.is_some().then(|| {
                Arc::new(crate::topology::LiveSource {
                    cluster: cluster.clone(),
                    node,
                    sys: "/sys".into(),
                    proc: "/proc".into(),
                }) as Arc<dyn orbivisor_peer::TopologySource>
            });
        // 하드웨어 수집기(계획 82, Linux만): 캐시를 지표 측정기(최고 온도)·API·다른 노드(`ReadHardware`)가 함께 읽는다.
        let hardware_config = config.hardware_config();
        // 시험 빌드의 고정 전력(`[test] power_w`)은 수집기가 없어도 캐시를 둔다.
        let hardware_shared = (hardware_config.is_some() || config.fixed_power_w().is_some())
            .then(|| Arc::new(crate::hardware::Shared::default()));
        if let (Some(shared), Some(w)) = (&hardware_shared, config.fixed_power_w()) {
            shared.fix_power(w);
        }
        let hardware_source: Option<Arc<dyn orbivisor_peer::HardwareSource>> =
            hardware_shared.as_ref().map(|shared| {
                Arc::new(crate::hardware::LiveSource {
                    shared: shared.clone(),
                    cluster: cluster.clone(),
                    path: hardware_config
                        .as_ref()
                        .map(|c| c.path.clone())
                        .unwrap_or_default(),
                }) as Arc<dyn orbivisor_peer::HardwareSource>
            });
        // 랜섬웨어 대응이 배운 VM들의 평소(계획 203): 반복 작업이 쓰고 API와 다른 노드(`ReadWriteWatch`)가 읽는다.
        let write_watch = Arc::new(orbivisor_api::WriteWatchBook::open(
            config.data_dir.join("write-watch.json"),
        ));
        // 노드 로그(계획 138-1): API와 다른 노드(`ReadLogs`)가 이 노드의 journald를 읽는다. Linux만(macOS 개발 노드에는
        // journald가 없다 — 409 `logs_unavailable`).
        let logs_source: Option<Arc<dyn orbivisor_peer::NodeLogsSource>> =
            cfg!(target_os = "linux").then(|| {
                Arc::new(orbivisor_driver::journal::Journal::new(Arc::new(
                    orbivisor_driver::ceph::runner::SystemRunner,
                ))) as Arc<dyn orbivisor_peer::NodeLogsSource>
            });
        // 게스트 OS의 보안 패치(계획 199): 확인한 목록과 패치 파일의 사본을 노드의 것과 다른 폴더에 둔다.
        let patch_files = |dir: &str| orbivisor_api::PatchFiles {
            cluster: cluster.clone(),
            node,
            mount_root: mount_root.clone(),
            dir: config.data_dir.join(dir),
            peers: Some(peers.clone()),
            mount: "mount".into(),
            umount: "umount".into(),
            keys: "/etc/pki/rpm-gpg".into(),
        };
        let guest_patches = Arc::new(orbivisor_api::GuestPatches::new(
            hv.clone(),
            patch_files("os-patch-guests"),
            Default::default(),
        ));
        // 게스트 정보 캐시(계획 59): reconciler가 모아 넣고 API와 다른 노드가 읽는다.
        let guest = Arc::new(
            GuestInfoStore::new(cluster.clone(), hv.clone())
                .with_patches(guest_patches.clone())
                .with_tools(crate::guest_tools::find(&config.guest_tools_dir()).map(|t| t.path)),
        );
        // 파일 복원 세션 등록부(계획 69): 세션 Task·API·노드 사이 RPC가 함께 쓴다. 세션 디렉터리는 QEMU 드라이버의
        // run_dir·state_dir(시작 때 `sweep_restore_helpers`가 치우는 자리)이다.
        let file_sessions = Arc::new(orbivisor_api::FileRestoreSessions::new(
            host.file_restore.clone(),
            config.run_dir.clone(),
            config.data_dir.clone(),
        ));
        // AI 도우미(계획 84): 대화·사용량 파일은 이 노드의 `{data_dir}/ai`. API와 노드 사이 RPC(`AiCall`·`AiStream`)가 함께 쓴다.
        let ai = Arc::new(orbivisor_api::ai::service::AiService::new(
            config.data_dir.join("ai"),
        ));
        // 밀어 둔 펌웨어 사본의 변수 크기를 이 노드의 템플릿과 견준다.
        let vars_templates = VarsTemplates {
            uefi: host.profile.uefi_vars_template.clone(),
            secure_boot: host
                .profile
                .secure_boot
                .as_ref()
                .map(|p| p.vars_template.clone()),
        };
        // 흐름 보관(계획 89-5): `{data_dir}/flows.redb`와 수집기의 분 칸. 노드 사이 RPC(`ReadFlows`)·API·경보 `flow_denied`가 읽고
        // 수집 에이전트(Linux)가 쓴다. 수집기가 없는 노드도 보관을 열어 둔다(지난 기록·빈 답).
        let flow_node = Arc::new(crate::flows::query::FlowNode::open(
            &config.data_dir,
            config.flows.store_limits(),
        ));
        // VM 사용량 계량기(계획 87-3): 표본기가 읽기를 넘기고, reconciler·마이그레이션 원본이 끄기 직전에 마지막으로
        // 읽고, 노드 사이 RPC가 열린 칸을 읽는다. 체크포인트·대기열은 `{data_dir}/metering`.
        let host_probe = metrics_host::native();
        let meter_collector = Arc::new(crate::metering::Collector::open(
            node,
            config.data_dir.join("metering"),
            crate::metering::collector::now_ms(),
        ));
        let meter = Arc::new(crate::metering::Meter::new(
            meter_collector.clone(),
            Arc::new(crate::metrics::sampler::LiveReader {
                hv: hv.clone(),
                probe: host_probe.clone(),
                cluster: cluster.clone(),
            }),
        ));
        // UEFI 변수·TPM 상태 파일은 드라이버의 state_dir(데이터 디렉터리)에 있다.
        // 다른 클러스터에서 옮겨 오는 VM(계획 90-7)은 통로 받는 끝과 같은 `{run_dir}/fleet-in/<vm>/`에서 받는다. 받는 쪽 API는
        // 대상 노드가 이 노드면 노드 사이 RPC 대신 같은 받기를 바로 부른다.
        let incoming = Arc::new(
            incoming
                .with_firewall(gate.clone())
                .with_replicas(replicas.clone())
                .with_host_alloc(host_alloc.clone())
                .with_fleet_in(config.run_dir.join("fleet-in")),
        );
        let update_bundles = Arc::new(
            orbivisor_api::BundleFiles::new(cluster.clone(), config.data_dir.join(UPDATES_DIR))
                .with_patch_files(node, mount_root.clone()),
        );
        let proxy_driver = ft_driver.clone();
        let ft = ft_driver
            .map(|hv| Arc::new(FtManager::new(cluster.clone(), hv).with_room(incoming.clone())));
        let mut service = PeerService::new(cluster.clone(), Some(hv.clone()))
            .with_migrations(incoming.clone())
            .with_keks(key_ring.clone())
            .with_replicas(Arc::new(replicas.clone()))
            .with_uefi_vars(config.data_dir.clone())
            .with_firmware_copies(vars_templates)
            .with_guest_agent(guest.clone())
            .with_file_restore(file_sessions.clone())
            .with_ai(ai.clone())
            // VM 내보내기 파일(계획 72): 이 노드의 로컬 풀에 쓴 OVF 패키지를 다른 API 노드가 받아 간다.
            .with_exports(Arc::new(orbivisor_api::ExportFiles {
                cluster: cluster.clone(),
                mount_root: mount_root.clone(),
            }))
            // 상태 백업 파일(계획 143-2): 이 노드의 로컬 백업 풀에 있는 상태 백업 저장소를 다른 API 노드가 읽어 간다.
            .with_state_backups(Arc::new(orbivisor_api::StateBackupFiles {
                cluster: cluster.clone(),
                mount_root: mount_root.clone(),
            }))
            // 업데이트 묶음(계획 152): 다른 노드가 자기에게 맞는 패키지를 가져간다.
            .with_update_bundles(update_bundles.clone())
            .with_audit(audit.clone())
            .with_alerts(Arc::new(alert_book.clone()))
            .with_metrics(metrics_source.clone())
            .with_open_usage(meter_collector.clone())
            .with_flows(flow_node.clone())
            .with_fence(fence_source)
            .with_certs(cert_desk.clone())
            .with_placement(placement_source)
            .with_fleet(fleet_source)
            .with_fleet_tunnels(fleet_tunnels.clone())
            .with_ceph(ceph_source)
            .with_work(rt.work.clone());
        // 노드 간 암호화의 키(계획 182): 위트니스와 macOS는 터널이 없다.
        let wire_keys = Arc::new(crate::wire::KeyBook::default());
        if cfg!(target_os = "linux") && !config.witness {
            service = service.with_wire_keys(wire_keys.clone());
        }
        if let Some(agent) = &usb_agent {
            service = service.with_usb(agent.clone());
        }
        if let Some(ft) = &ft {
            service = service.with_ft(ft.clone());
        }
        if let Some(san) = &san_source {
            service = service.with_san(san.clone());
        }
        if let Some(source) = &topology_source {
            service = service.with_topology(source.clone());
        }
        if let Some(source) = &hardware_source {
            service = service.with_hardware(source.clone());
        }
        service = service.with_write_watch(write_watch.clone());
        if let Some(source) = &exec_log {
            service = service.with_exec_log(source.clone());
        }
        if let Some(source) = &logs_source {
            service = service.with_logs(source.clone());
        }
        let last_os_patches = orbivisor_api::LastOsPatches::default();
        // 설치된 OS 패키지의 이름(계획 199): 폐쇄망의 패치 파일을 만들 스크립트에 담는다.
        let os_packages: Arc<dyn orbivisor_peer::OsPackagesSource> =
            Arc::new(orbivisor_api::OsPackageNames {
                host: (config.updates.os_patch_config()).filter(|c| c.manager().is_some()),
                guests: Some(guest_patches.clone()),
                last: last_os_patches.clone(),
            });
        service = service.with_os_packages(os_packages.clone());
        let peer = on(&rt.core, || {
            serve_peer(peer_listener, &tls, service, exited_tx.clone())
        });

        // 여기서 실패하면 노드 간 서버와 저장소를 닫는다.
        let first_time = !matches!(bootstrap, Bootstrap::Restart);
        let init = matches!(bootstrap, Bootstrap::Init { .. });
        let prepared = async {
            let mut password = None;
            match bootstrap {
                Bootstrap::Restart => {}
                Bootstrap::Init {
                    name,
                    ca,
                    sdn,
                    lock_ca,
                } => {
                    let me = OrbNode::new(config.cluster_links());
                    cluster.initialize(BTreeMap::from([(id, me)])).await?;
                    let secret_key = key_ring
                        .store(&orbivisor_types::disk_key::Kek::generate())
                        .context("cannot write the key of the stored secrets")?;
                    password = Some(
                        bootstrap::create_cluster(
                            &cluster,
                            config,
                            &host,
                            &name,
                            &ca,
                            sdn,
                            lock_ca,
                            Some(secret_key),
                        )
                        .await?,
                    );
                }
                Bootstrap::Join { via, issued, .. } => {
                    save_joined(config, &tls, issued.as_ref())?;
                    if !leader_picks_voters_after_join(&cluster).await {
                        promote(&cluster, &peers, Some(&via)).await?;
                    }
                    bootstrap::register_node(&cluster, config, &host).await?;
                }
            }
            let mut state = AppState::new(
                cluster.clone(),
                node,
                hv.clone(),
                config.data_dir.join("uploads"),
            );
            state.mount_root = mount_root.clone();
            state.peers = Some(peers.clone());
            state.secure_cookies = true;
            state.trusted_proxies = config.api.trusted_proxies.clone();
            state.audit = audit;
            state.trusted_ca_pem = Some(tls.ca_pem.clone());
            state.node_signer =
                orbivisor_types::audit_sign::LineSigner::new(&tls.key_pem, &tls.cert_pem)
                    .ok()
                    .map(Arc::new);
            state.metrics = Some(metrics_source);
            state.open_usage = Some(meter_collector.clone());
            state.flows = Some(flow_node.clone());
            state.flow_source = Some(Arc::new(orbivisor_api::RecordedFlows));
            state.alerts = Some(alert_book);
            state.guest = Some(guest.clone());
            state.file_restore = file_sessions.clone();
            state.ai = ai.clone();
            state.topology = topology_source.clone();
            state.hardware = hardware_source.clone();
            state.write_watch = Some(write_watch.clone());
            state.exec_log = exec_log.clone();
            state.node_logs = logs_source.clone();
            state.os_packages = Some(os_packages.clone());
            state.dpm_history = config.dpm_history();
            state.dpm_minute_secs = config.dpm_minute_secs();
            state.fence = fence;
            state.pdu = pdu_memory;
            state.mirrors = mirror_totals.clone();
            state.placement = placement;
            state.fleet = fleet;
            state.fleet_tunnels = fleet_tunnels;
            state.fleet_receiver = Some(incoming.clone());
            state.keys = key_ring.clone();
            // 권고 파일 확인 키(계획 143-5b — 설정을 읽을 때 이미 확인했다)
            state.advisory_key = config.security.advisory_key()?;
            state.update_bundles = update_bundles.clone();
            // 헬스 체크가 실행기 확인과 HA 리스(아래에서 띄운 뒤)를 본다.
            state.runtimes = runtimes;
            // 노드 2대 넘겨받기(계획 142): 올라가거나 물러날 때 데몬을 다시 시작한다(systemd가 다시 띄운다).
            let restart_tx = exited_tx.clone();
            state.failover = Some(Arc::new(orbivisor_api::failover::Failover::new(
                cluster.clone(),
                cluster_dir(config),
                state.fence.clone(),
                peers.clone(),
                state.audit.clone(),
                Box::new(move |why| {
                    // 가득 찼거나 닫혔으면 데몬이 이미 다른 까닭으로 끝나는 중이다(systemd가 다시 띄운다).
                    if let Err(e) = restart_tx.try_send(why) {
                        tracing::warn!(error = %e, "cannot ask for the two-node takeover restart");
                    }
                }),
                failover_timing(config),
            )));
            let created = match password {
                Some((admin_password, recovery_code, sdn)) => {
                    let join_url = match recovery_code {
                        Some(_) => None,
                        None => {
                            let token = issue_join_token(&state, DEFAULT_JOIN_TTL)
                                .await
                                .map_err(|e| anyhow::anyhow!(e.message))?;
                            Some(token.url)
                        }
                    };
                    Some(Created {
                        admin_password,
                        join_url,
                        recovery_code,
                        ca_fingerprint: fingerprint(&tls.ca_pem)?,
                        sdn,
                    })
                }
                None => None,
            };
            // API 리스너는 관리자 인증서(`[api] tls_cert`)나 노드 인증서로 시작한다. 노드 인증서면 API
            // 이름(클러스터 설정 `api_names`)이 있을 때 아래 `ApiCertAgent`가 열기 전에 바꿔 끼운다.
            let api_cert = match config.api.read_tls()? {
                Some((cert_pem, key_pem)) => ApiCert::new(&cert_pem, &key_pem)
                    .map_err(|e| anyhow::anyhow!("api.tls_cert/api.tls_key: {e}"))?,
                None => ApiCert::new(&tls.cert_pem, &tls.key_pem)?,
            };
            let api_tls = api_server_config_with(api_cert.clone())?;
            if init {
                tls.save(&pki_dir(config))?;
            }
            anyhow::Ok((state, created, api_cert, api_tls))
        };
        let (mut state, created, api_cert, api_tls) = match prepared.await {
            Ok(prepared) => prepared,
            Err(e) => {
                let _ = peer.stop.send(());
                let _ = peer.task.await;
                let _ = cluster.shutdown().await;
                return Err(e);
            }
        };

        // 다시 시작한 노드는 과반수가 없어도 VM을 계속 다스려야 하므로, Node 리소스는 뒤에서 기록한다.
        let promotion = on(&rt.core, || {
            spawn_promotion(first_time, false, &cluster, &peers)
        });
        // 전환은 Raft를 다시 띄우므로 core에서 돈다.
        let roles = on(&rt.core, || {
            RoleKeeper::spawn(cluster.clone(), RoleKeeperConfig::default())
        });
        let bridge = on(&rt.core, || LeaderBridge::spawn(&cluster));
        let raft_watch = on(&rt.core, || watch_raft(&cluster, exited_tx.clone()));
        // 풀 마운터가 QEMU의 rbd 블록 드라이버를 확인한다.
        let qemu_binary = host.profile.qemu_binary.clone();
        // 받은 UEFI 변수 파일의 크기를 이 노드의 템플릿과 견준다.
        let uefi_vars_template = host.profile.uefi_vars_template.clone();
        let secure_boot_vars = host
            .profile
            .secure_boot
            .as_ref()
            .map(|p| p.vars_template.clone());
        // 흐름 수집기(계획 89-3·89-4): 방화벽 규칙 글이 기록 줄을 두는 노드에서만. SDN NIC 기록(OVN)도 같은 수집기가 읽는다.
        #[cfg(target_os = "linux")]
        let flows = on(&rt.work, || {
            firewall.as_ref().and_then(|_| {
                crate::flows::FlowAgent::spawn(
                    cluster.clone(),
                    config,
                    tag.clone(),
                    ovn.clone(),
                    flow_node.clone(),
                )
            })
        });
        // 장치를 만들거나 지우면 곧바로 브리지 목록을 기록한다(아래 주기 갱신을 기다리지 않는다).
        let overlay = on(&rt.work, || {
            OverlayAgent::spawn(cluster.clone(), config, &host, tag.clone())
        });
        let mirrors = on(&rt.work, || {
            MirrorAgent::spawn(cluster.clone(), config, &host, tag.clone(), mirror_totals)
        });
        let router_bgp = on(&rt.work, || {
            BgpAgent::spawn(cluster.clone(), config, tag.clone())
        });
        let wire = on(&rt.work, || {
            WireAgent::spawn(cluster.clone(), peers.clone(), wire_keys, config, tag)
        });
        let firewall = on(&rt.work, || firewall.map(FirewallAgent::spawn));
        // 내장 DHCP(계획 107 §5.3): AF_PACKET이 있는 Linux에서만. reconciler가 VM을 켠 뒤 깨운다.
        let dhcp_wake = Arc::new(tokio::sync::Notify::new());
        let dhcp = cfg!(target_os = "linux").then(|| {
            on(&rt.work, || {
                crate::dhcp::DhcpAgent::spawn(cluster.clone(), dhcp_wake.clone())
            })
        });
        let mut reconciler_config = ReconcilerConfig::new(node, &mount_root, storage.clone());
        // 받는 쪽(ReplicaConfig)과 같은 디렉터리다.
        reconciler_config.replica_dir = config.data_dir.join(REPLICAS_DIR);
        reconciler_config.keys = Some(key_ring.clone());
        reconciler_config.acpi_timeout = config.reconciler.acpi_timeout();
        reconciler_config.firmware_sync_interval = config.firmware_sync_interval();
        // 다른 노드에 있는 UEFI 변수 파일을 노드 사이 RPC로 받아 온다(시작, 스냅샷, 복제).
        let firmware: Arc<dyn FirmwareFetcher> = Arc::new(
            UefiVarsFetcher::new(
                cluster.clone(),
                peers.clone(),
                config.data_dir.clone(),
                uefi_vars_template,
            )
            .with_secure_boot_template(secure_boot_vars),
        );
        reconciler_config.firmware = Some(firmware.clone());
        // TPM 상태 파일의 해시를 셈한다(드라이버의 state_dir). 게스트 정보는 노드 메모리 캐시에 둔다.
        reconciler_config.state_dir = Some(config.data_dir.clone());
        reconciler_config.guest_info = Some(guest.clone() as Arc<dyn GuestInfoSink>);
        // 펜싱이 켜져 있으면 지금부터 리스를 갱신한다(지금이 stale을 세는 기준점이다).
        let ha = config
            .ha
            .guard_config()
            .map(|ha| on(&rt.core, || HaGuard::spawn(cluster.clone(), ha)));
        // 리스 값을 키웠으면(`safe`로 바꿈 등) 리더는 등록 전까지 옛 `recover_after`로 복구한다. 새 값을 기록하기
        // 전에는 HA VM을 켜거나 붙이지 않는다(기록을 읽지 못하면 키운 것으로 본다). 기록은 전체 등록을 기다리지 않고
        // `status.ha`만 먼저 쓴다.
        let held = match &ha {
            Some(guard) if !first_time => {
                let stored = cluster.get::<NodeSpec>(node).ok().flatten();
                let raised = bootstrap::ha_raised(
                    stored.and_then(|n| n.status.ha).as_ref(),
                    config.node_ha().as_ref(),
                );
                if raised {
                    tracing::info!("HA timings grew; HA VMs wait until this node records them");
                    guard.hold_until_recorded();
                }
                raised.then(|| guard.clone())
            }
            _ => None,
        };
        let register = {
            let (cluster, config, hv) = (cluster.clone(), config.clone(), hv.clone());
            rt.work.spawn(async move {
                if !first_time {
                    if let Some(guard) = held {
                        bootstrap::record_raised_ha(&cluster, &config, &guard).await;
                    }
                    while let Err(e) = bootstrap::register_node(&cluster, &config, &host).await {
                        tracing::warn!(error = %e, "cannot register this node; will retry");
                        tokio::time::sleep(REGISTER_RETRY).await;
                    }
                }
                // 구성 요소 판(계획 143-5): 켤 때와 하루마다 다시 잰다(쓰지 못하면 다음 회차에 다시).
                let tools = crate::components::Tools::new(host.swtpm.swtpm.clone());
                let mut components_at: Option<tokio::time::Instant> = None;
                loop {
                    if components_at.is_none_or(|at| at.elapsed() >= crate::components::REFRESH) {
                        let found =
                            crate::components::collect(hv.qemu_version().await.ok(), &tools).await;
                        match crate::components::record(&cluster, &found).await {
                            Ok(true) => components_at = Some(tokio::time::Instant::now()),
                            Ok(false) => {}
                            Err(e) => {
                                tracing::warn!(error = %e, "cannot record component versions")
                            }
                        }
                    }
                    tokio::time::sleep(BRIDGE_REFRESH).await;
                    if let Err(e) = bootstrap::register_node_if_lost(&cluster, &config, &host).await
                    {
                        tracing::warn!(error = %e, "cannot register this node; will retry");
                    }
                    if let Err(e) = bootstrap::refresh_bridges(&cluster, &host).await {
                        tracing::warn!(error = %e, "cannot record bridges");
                    }
                    if let Err(e) = bootstrap::refresh_features(&cluster, &config).await {
                        tracing::warn!(error = %e, "cannot record features");
                    }
                }
            })
        };
        // 펜싱이 꺼져 있어도 리더가 생존을 리스로 보도록 갱신만 한다.
        let liveness = ha
            .is_none()
            .then(|| on(&rt.core, || renew_liveness(cluster.clone(), LIVENESS_RENEW)));
        reconciler_config.ha = ha.clone();
        reconciler_config.final_read = Some(meter.clone());
        state.ha = ha.clone();
        reconciler_config.firewall = gate.clone();
        reconciler_config.ft = ft.clone().map(|ft| ft as Arc<dyn FtGuard>);
        let ft_tasks = ft.clone();
        // 작업이 밀려도 상대를 잃은 것으로 보이지 않게 클러스터 통신과 같은 실행기에서 돈다.
        let ft = ft.map(|ft| {
            let link = Arc::new(PeerLink {
                cluster: cluster.clone(),
                peers: peers.clone(),
            });
            let (runs, keeps) = (
                ft.clone().run(link.clone()),
                ft.clone().keep_on(link.clone()),
            );
            // 목록을 다 읽는 일이 박동을 늦추지 않게 다른 실행기에서 돌고, `run`을 멈추면 함께 멈춘다.
            let work = rt.work.clone();
            let run = rt.core.spawn(async move {
                let mut beside = tokio::task::JoinSet::new();
                beside.spawn_on(keeps, &work);
                runs.await;
            });
            (ft, link, run)
        });
        reconciler_config.dhcp_wake = dhcp.as_ref().map(|_| dhcp_wake.clone());
        reconciler_config.boot_id = crate::host::boot_id();
        reconciler_config.host_alloc = host_alloc.clone();
        reconciler_config.gpu_alloc = gpu_alloc.clone();
        reconciler_config.guest_tools = crate::guest_tools::find(&config.guest_tools_dir());
        reconciler_config.free_page_reporting = config.hypervisor.free_page_reporting;
        // TPM으로 봉인한 키(계획 172)를 비밀을 쓰는 일(풀 마운트·BMC 읽기)보다 먼저 푼다. 이 노드에 없는 키는 아래에서 받는다.
        if tokio::time::timeout(SECRET_KEYS_WAIT, key_ring.unseal())
            .await
            .is_err()
        {
            tracing::warn!("the TPM is slow to open the key files; trying again later");
        }
        let reconciler = on(&rt.work, || {
            Reconciler::spawn(cluster.clone(), hv.clone(), reconciler_config)
        });
        // 풀 용량은 지표 기록에도 넘긴다.
        let pool_levels = Arc::new(PoolLevels::default());
        let pools = on(&rt.work, || {
            PoolMounter::spawn(
                cluster.clone(),
                mount_root.clone(),
                qemu_binary,
                config.pools.refresh(),
                pool_levels.clone(),
                accepts,
            )
        });
        let stores = on(&rt.work, || {
            StoreWatch::spawn(
                cluster.clone(),
                node,
                mount_root.clone(),
                crate::store_watch::CHECK_EVERY,
            )
        });
        let volume_usage = on(&rt.work, || {
            VolumeUsage::spawn(cluster.clone(), storage.clone(), node)
        });
        // 노드 GPU 루프와 GPU 지표가 같은 NVML(2초 제한 스레드 하나)을 쓴다(계획 94-6).
        let gpu_config = config.gpu_config();
        let gpu_reader = gpu_config.as_ref().map(|c| {
            Arc::new(crate::metrics::gpu::GpuReader::new(
                c.nvml.clone(),
                c.root.clone(),
                cluster.clone(),
                Some(guest.clone()),
            ))
        });
        let balloons = Arc::new(crate::reclaim::Balloons::default());
        // 지표는 메모리 1시간과 노드 로컬 기록 파일에 둔다(Raft에 쓰지 않는다).
        let metrics = on(&rt.work, || {
            MetricsSampler::spawn(
                hv.clone(),
                host_probe.clone(),
                cluster.clone(),
                config.data_dir.clone(),
                metrics_store,
                hardware_shared.clone(),
                Some(meter_collector.clone()),
                gpu_reader,
                Some(balloons.clone()),
            )
        });
        let lb_metrics = on(&rt.work, || {
            tokio::spawn(crate::metrics::lb::run(cluster.clone(), history.clone()))
        });
        let lb_proxy_metrics = on(&rt.work, || {
            tokio::spawn(crate::metrics::lb_proxy::run(history.clone()))
        });
        let lb_proxy = proxy_driver.map(|driver| {
            on(&rt.work, || {
                tokio::spawn(crate::lb_proxy::run(
                    cluster.clone(),
                    driver,
                    history.clone(),
                ))
            })
        });
        let metering = on(&rt.work, || {
            crate::metering::MeteringLoop::spawn(meter_collector.clone(), cluster.clone())
        });
        // 리스가 오래되면(클러스터와 끊김) BMC를 읽지 않는다(계획 82 리뷰 1 B5).
        let lease_stale = ha
            .clone()
            .map(|guard| Arc::new(move || guard.stale()) as crate::hardware::LeaseStale);
        // 유휴 W는 전력 기록으로 배운다(계획 93-2).
        if let Some(shared) = &hardware_shared {
            let shared = shared.clone();
            history.learn_idle_into(Arc::new(move |mins: &[f64], avgs: &[f64]| {
                shared.learn_power_idle(mins, avgs)
            }));
        }
        let hardware = hardware_config.zip(hardware_shared).map(|(c, shared)| {
            on(&rt.work, || {
                crate::hardware::HardwareWatch::spawn(cluster.clone(), c, shared, lease_stale)
            })
        });
        // 노드 GPU 찾기·묶기·MIG(계획 94-2, Linux만 — GPU가 없으면 노드 상태에 쓰지 않는다)
        let gpu = gpu_config.map(|mut c| {
            c.alloc = Some(gpu_alloc.clone());
            c.audit = Some(state.audit.clone());
            on(&rt.work, || {
                crate::gpu::GpuKeeper::spawn(cluster.clone(), c)
            })
        });
        // 꽂힌 USB 장치 찾기(계획 187, Linux만)
        let usb = cfg!(target_os = "linux").then(|| {
            on(&rt.work, || {
                crate::usb::UsbKeeper::spawn(cluster.clone(), "/".into(), usb_agent.clone())
            })
        });
        // 메모리 회수(계획 188, Linux만)
        let reclaim = cfg!(target_os = "linux").then(|| {
            on(&rt.work, || {
                crate::reclaim::Reclaimer::spawn(
                    cluster.clone(),
                    hv.clone(),
                    guest.clone(),
                    balloons.clone(),
                )
            })
        });
        let history = history.enabled().then(|| {
            let pusher = Arc::new(PeerPusher {
                cluster: cluster.clone(),
                peers: peers.clone(),
            });
            on(&rt.work, || {
                HistoryWriter::spawn(
                    history,
                    cluster.clone(),
                    pool_levels,
                    pusher,
                    config.history_writer_config(),
                )
            })
        });
        // Task 실행기는 시작할 때 이 노드가 남긴 고아를 지운다. 그것이 끝난 뒤에 API를 연다.
        let mut runner_config = TaskRunnerConfig::new(node);
        runner_config.upload_dir = Some(config.data_dir.join("uploads"));
        // QEMU 드라이버의 state_dir과 같다(host.rs).
        runner_config.state_dir = Some(config.data_dir.clone());
        runner_config.mount_root = mount_root.clone();
        // 마이그레이션을 보낼 때 대상 노드를 부른다.
        runner_config.peers = Some(peers.clone());
        runner_config.ft = ft_tasks;
        runner_config.usb = usb_agent.clone();
        runner_config.firmware = Some(firmware);
        runner_config.final_read = Some(meter.clone());
        runner_config.migration_bandwidth =
            (config.migration.bandwidth_mib > 0).then_some(config.migration.bandwidth_mib << 20);
        runner_config.migration_timeout = config.migration.timeout;
        runner_config.migration_disk_timeout = config.migration.disk_timeout;
        // 클러스터 사이 옮기기(계획 90-7)
        runner_config.fleet_bandwidth =
            (config.fleet.bandwidth_mib > 0).then_some(config.fleet.bandwidth_mib << 20);
        runner_config.fleet_commit_timeout = config.fleet.commit_timeout;
        // 받는 쪽(IncomingConfig)과 같은 디렉터리다.
        runner_config.migration_disks = Some(config.data_dir.join(MIGRATION_DISKS_DIR));
        // 핫플러그 Task가 보안 그룹을 건 NIC를 붙이기 전에 규칙을 넣는다(reconciler와 같은 문).
        runner_config.firewall = gate;
        runner_config.hotplug_timeout = config.hotplug_timeout();
        runner_config.vmware_sync_every = config.vmware_sync_every();
        // 복제 Task: 받는 쪽(ReplicaConfig)·reconciler와 같은 기록 디렉터리
        runner_config.replica_dir = Some(config.data_dir.join(REPLICAS_DIR));
        runner_config.replication_bandwidth = config.replication.bandwidth();
        runner_config.download_allow_private = config.download.allow_private;
        // 저장소 백업(계획 68): 꺼진 VM·옛 백업 읽기, NBD 소켓, fleecing 공간 지킴이, 복원 캐시
        runner_config.qemu_nbd = config.qemu_nbd();
        runner_config.guest_tools =
            crate::guest_tools::find(&config.guest_tools_dir()).map(|t| t.path);
        runner_config.backup_run_dir = config.data_dir.join(BACKUP_RUN_DIR);
        runner_config.fleece_reserve_min = config.backup.fleece_reserve_min_mib << 20;
        runner_config.fleece_min_free = config.backup.fleece_min_free_mib << 20;
        runner_config.serve_cache_mib = config.backup.serve_cache_mib;
        // 라이브 복원(계획 68 §11): 오버레이는 qemu-img로, 저장소 백업은 이 실행 파일의 `backup-serve` 헬퍼가 내보낸다(Linux는
        // systemd scope로 opld가 다시 떠도 산다).
        runner_config.qemu_img = config.qemu_img.clone();
        runner_config.backup_serve_exe = std::env::current_exe().ok();
        runner_config.backup_serve_scope = config.hypervisor.systemd_scope;
        // DPM(계획 93-5): 대기에 들어갈 때 WoL 켜고 `systemctl poweroff`, 다른 노드를 깨우는 매직 패킷(UDP 9)
        runner_config.host_power = Some(Arc::new(config.host_power()));
        runner_config.wake = Some(Arc::new(config.wake_sender()));
        // 클러스터 업그레이드(계획 118): 다시 켜기는 systemd-run으로 잠시 뒤 `systemctl restart orbivisord`(또는 reboot)
        if cfg!(target_os = "linux") {
            runner_config.restart = Some(orbivisor_api::RestartMethod::Systemd {
                systemd_run: config.updates.systemd_run.clone(),
                systemctl: config.updates.systemctl.clone(),
                unit: "orbivisord.service".into(),
            });
        }
        if config.fake_upgrade() {
            tracing::warn!("test hook: faking the package step and exiting on restart");
            runner_config.fake_upgrade = Some(config.data_dir.join("fail-upgrade"));
            runner_config.restart = Some(orbivisor_api::RestartMethod::Exit);
        }
        // ESXi 가져오기의 자격 증명은 API가 받아 두고 가져오기 Task가 쓴다.
        runner_config.import_credentials = state.import_credentials.clone();
        runner_config.ceph = Some(ceph.clone());
        runner_config.s3 = Some(s3.clone());
        runner_config.sdn = Some(ovn.clone());
        state.ceph = Some(ceph.clone());
        state.san = san_source.clone();
        state.vmware = config.vmware();
        // ACME(계획 73): 노드마다 인증서의 키 자리, DNS-01 확인 서버, 만료 경보가 볼 인증서
        state.acme = orbivisor_api::acme::AcmeNodeConfig {
            key_dir: Some(pki_dir(config).join("acme")),
            dns_resolver: config.acme.dns_resolver,
            api_cert: Some(api_cert.clone()),
            node_cert_pem: Some(tls.cert_pem.clone()),
            // 배치를 맞추지 않은(못한) 노드에서는 옛 자리(`layout::existing`)
            hook_root: crate::layout::existing(Path::new(orbivisor_types::acme::HOOK_DIR)),
            ..Default::default()
        };
        // 네트워크 주소 목록이 논리 포트 상태를 OvnSync와 같은 TLS로 읽는다(계획 65).
        state.ovn = Some(ovn_sync_config.clone());
        state.ceph_status_ttl = config.ceph.status_cache();
        // 노드 비우기 Task가 이 노드의 API와 같은 확인으로 마이그레이션 Task를 만든다.
        let state = Arc::new(state);
        // 저장된 비밀(계획 172)의 키 가운데 이 노드에 없는 것을 받는다. 받지 못해도 노드와 VM은 막지 않는다(키 맞추기가 이어 간다).
        // 앞서 띄운 일은 키가 올 때까지 비밀이 빈 로그인을 하지 않는다.
        let secret_keys = orbivisor_api::key_ring::sync_secret_keys(&state);
        if tokio::time::timeout(SECRET_KEYS_WAIT, secret_keys).await != Ok(true) {
            tracing::warn!(
                "this node cannot open the stored secrets yet; it keeps asking the other nodes for the key"
            );
        }
        runner_config.api = Some(state.clone());
        // 업데이트 확인은 주기 에이전트와 다시 확인 Task가 함께 쓴다(한 번에 하나만 돈다).
        let updates = config
            .updates
            .updates_config()
            .map(|c| Arc::new(Updates::new(c)));
        runner_config.updates = updates.clone();
        // 업데이트 묶음(계획 152): 업데이트를 확인하지 않는 RPM 노드도 같은 일시 유닛으로 깐다.
        let bundle_sweep = rt.work.spawn(update_bundles.clone().sweep_every());
        runner_config.guest_patches = Some(guest_patches.clone());
        let mut os_patches = None;
        if cfg!(target_os = "linux") {
            let tools = bundle_tools(config, update_bundles.root(), updates.clone())?;
            // OS 보안 패치(계획 199)도 같은 일시 유닛을 쓴다: 두 설치가 겹치지 않는다.
            os_patches = (config.updates.os_patch_config())
                .map(|c| {
                    let files = patch_files("os-patch");
                    let patches = OsPatches::new(c, tools.units.clone());
                    Arc::new(patches.with_files(files).with_last(last_os_patches))
                })
                .filter(|p| p.manager().is_some());
            runner_config.os_patches = os_patches.clone();
            runner_config.bundles = Some(Arc::new(orbivisor_api::BundleInstaller {
                tools,
                files: update_bundles,
                peers: Some(peers.clone()),
            }));
        }
        // 관리자 CPU 다시 읽기(Task `node-cpu-probe`)는 검사 루프의 탐침에 맡긴다(계획 63).
        runner_config.cpu = Some(Arc::new(cpu_watch.refresher(cluster.clone(), &config.name)));
        // Task 실행기의 고아 정리는 쓰기마다 10초까지 기다리므로 정족수 없이 다시 켤 때 systemd의 시작
        // 제한(90초)을 넘길 수 있다. 정리는 API보다 먼저 끝나야 하므로(API가 막 받는 업로드 파일을
        // 고아로 지우지 않게) 뒤로 미루지 않고 READY=1을 그 전에 보낸다(API가 뜬 뒤 다시 보낸다).
        Notifier::from_env().notify("READY=1");
        let runner = run_on(
            &rt.work,
            TaskRunner::spawn(
                cluster.clone(),
                storage.clone(),
                hv.clone(),
                reconciler.handle(),
                runner_config,
            ),
        )
        .await;
        let replica_sweep = rt.work.spawn(replicas.sweep_every());
        let file_restore = on(&rt.work, || {
            crate::file_restore::spawn(
                cluster.clone(),
                file_restore,
                config.name.clone(),
                crate::file_restore::CHECK_EVERY,
            )
        });
        let fence_watch = on(&rt.work, || {
            FenceWatch::spawn(cluster.clone(), peers.clone(), node)
        });
        // 잠금 모드 맞추기와 보안 사실 수집(계획 104), TPM quote(계획 105)는 Linux만
        let lockdown =
            cfg!(target_os = "linux").then(|| crate::lockdown::LockdownEnv::new(&config.data_dir));
        let attest = lockdown
            .as_ref()
            .map(|_| crate::attest::AttestEnv::new(&config.attest.tcti, &config.data_dir));
        let health = on(&rt.work, || {
            HealthChecker::spawn(
                cluster.clone(),
                config.name.clone(),
                CheckerConfig {
                    ping: config.ha.ping.clone(),
                    net: config.checker_net(),
                    mount_root: mount_root.clone(),
                    hosts: config
                        .cluster_hosts()
                        .into_iter()
                        .map(String::from)
                        .collect(),
                    hotplug: Some(hotplug),
                    firmware_caps: Some(firmware_caps),
                    confidential,
                    containers,
                    shares: cfg!(target_os = "linux"),
                    qos: Some(host_qos),
                    qemu_isolation: host_isolation,
                    sdn: Some(sdn_report.clone()),
                    security: lockdown.as_ref().map(|l| {
                        crate::security::SecurityEnv::new(&config.checker_net(), l, attest.clone())
                    }),
                    exec_watch: lockdown.is_some().then(|| {
                        let net = config.checker_net();
                        crate::exec_watch::ExecEnv::new(&net.sys, &net.proc, &config.data_dir)
                    }),
                    lockdown,
                    attest,
                },
                state.audit.clone(),
                Some(cpu_watch),
                topology_watch,
                Some(hv),
            )
        });
        let keeper_peers = peers.clone();
        let monitor = on(&rt.core, || {
            NodeMonitor::spawn(cluster.clone(), peers, NodeMonitorConfig::default())
        });
        let voter_keeper = on(&rt.core, || {
            VoterKeeper::spawn(cluster.clone(), VoterKeeperConfig::default())
        });
        let updates = on(&rt.work, || {
            updates.map(|u| UpdateAgent::spawn(cluster.clone(), node, u))
        });
        let os_patches = on(&rt.work, || {
            os_patches.map(|p| OsPatchAgent::spawn(cluster.clone(), node, p))
        });
        let guest_patches = on(&rt.work, || {
            orbivisor_api::GuestPatchAgent::spawn(guest_patches)
        });
        let ceph = on(&rt.work, || CephAgent::spawn(cluster.clone(), node, ceph));
        let s3_health = s3.health().clone();
        let bucket_gateway = s3.clone();
        let s3 = on(&rt.core, || S3Agent::spawn(s3));
        let sdn = on(&rt.work, || {
            SdnAgent::spawn(cluster.clone(), ovn, sdn_report, config.sdn.refresh())
        });

        let api_renewed = Arc::new(tokio::sync::Notify::new());
        let api_cert = config.api.tls_cert.is_none().then(|| {
            on(&rt.work, || {
                ApiCertAgent::spawn_with(
                    cluster.clone(),
                    tls.clone(),
                    api_cert,
                    Some(pki_dir(config).join("acme")),
                    Some((pki_dir(config), api_renewed.clone())),
                )
            })
        });
        let certs = {
            let restart_tx = exited_tx.clone();
            let keeper = CertKeeper {
                cluster: cluster.clone(),
                peers: keeper_peers,
                desk: Some(cert_desk),
                pki: pki_dir(config),
                tls: tls.clone(),
                names: config.cert_names(),
                api: config.api.tls_cert.is_none().then_some(api_renewed),
                restart: Box::new(move |why| {
                    let _ = restart_tx.try_send(why);
                }),
            };
            rt.work.spawn(keeper.run())
        };
        // ACME: 리더가 인증서를 주문하고(Task `acme-order`), 포트 80이 도전에 답한다(계획 73 §11.2·§11.3).
        let acme = on(&rt.work, || {
            orbivisor_api::acme::AcmeRenewer::spawn(state.clone(), Default::default())
        });
        // 적용 묶음 드리프트: 리더가 선언과 실제를 견준다(계획 73 §12.5).
        let drift = on(&rt.work, || {
            orbivisor_api::DriftChecker::spawn(state.clone(), Default::default())
        });
        // SDN 자동 관리: 리더가 첫 중앙·chassis·중앙 늘리기·바꾸기 Task를 만든다(계획 92).
        let sdn_auto = on(&rt.work, || {
            orbivisor_api::SdnAutoKeeper::spawn(state.clone(), Default::default())
        });
        // 네트워크 영역: 리더가 이미 있는 네트워크의 영역을 만든다(계획 107 §2.3).
        let zones = on(&rt.work, || {
            orbivisor_api::ZoneKeeper::spawn(state.clone(), orbivisor_api::ZONE_KEEPER_INTERVAL)
        });
        // 공유 폴더: 리더가 일정대로 스냅샷을 만들고, 풀마다 한 노드가 쓰는 크기를 읽는다(계획 194 2부).
        let shares = on(&rt.work, || {
            orbivisor_api::ShareKeeper::spawn(
                state.clone(),
                storage.clone(),
                orbivisor_api::SHARE_KEEPER_INTERVAL,
            )
        });
        // S3 버킷: 게이트웨이 한 곳이 쓰는 크기를 읽고 손으로 바꾼 것을 스펙대로 되돌린다(계획 195 2부).
        let buckets = on(&rt.work, || {
            orbivisor_api::BucketKeeper::spawn(
                state.clone(),
                bucket_gateway,
                orbivisor_api::BUCKET_KEEPER_INTERVAL,
            )
        });
        // 노드 간 암호화: 모든 노드가 단계를 마치면 리더가 다음 단계로 옮긴다(계획 182 §4).
        let wire_keeper = on(&rt.work, || {
            orbivisor_api::WireKeeper::spawn(cluster.clone(), orbivisor_api::WIRE_KEEPER_INTERVAL)
        });
        // 주소 전환: 리더가 게스트가 새 주소를 쓰거나 VM을 다시 켜거나 시한이 지나면 옛 주소를 놓는다(계획 128).
        let ip_transitions = on(&rt.work, || {
            orbivisor_api::IpTransitionKeeper::spawn(
                state.clone(),
                orbivisor_api::IP_TRANSITION_INTERVAL,
            )
        });
        // GPU 상태: 리더가 노드 그룹 멤버·GPU 풀 상태를 바뀔 때만 쓴다(계획 94-3).
        let gpu_status = on(&rt.work, || {
            orbivisor_api::GpuStatusKeeper::spawn(state.clone(), Default::default())
        });
        // 호스트 신뢰: 리더가 challenge를 내고 quote를 판정한다(계획 105-3).
        let host_trust = on(&rt.work, || {
            orbivisor_api::HostTrustKeeper::spawn(state.clone(), Default::default())
        });
        // 키 고리: 키 공급자의 KEK가 이 노드에 없으면 다른 노드에게 받는다(계획 103).
        let keys = on(&rt.work, || {
            orbivisor_api::KeyRingKeeper::spawn(state.clone(), Default::default())
        });
        // 감사 사슬 닻: 사슬 머리를 노드 상태에 쓰고 켤 때와 1시간마다 자기 로그를 확인한다(계획 127-1).
        let audit_anchor = on(&rt.work, || {
            orbivisor_api::AuditAnchorKeeper::spawn(state.clone(), Default::default())
        });
        // 전원 관리(DPM): 리더가 대기·깨우기 차례를 밀고 끄기·깨우기를 정한다(계획 93-6).
        let power = on(&rt.work, || {
            orbivisor_api::PowerManager::spawn(state.clone(), config.power_manager_config())
        });
        // 스마트 PDU: 리더가 PDU를 읽어 노드에 전력을 보낸다(계획 123 §6).
        let pdu = on(&rt.work, || {
            orbivisor_api::pdu::poller::PduPoller::spawn(state.clone(), config.pdu_tick())
        });
        // 부하 분산 자동 확장·축소(계획 156)
        let autoscale = on(&rt.work, || {
            orbivisor_api::AutoscaleKeeper::spawn(state.clone(), orbivisor_api::AUTOSCALE_INTERVAL)
        });
        let http01 = match http01_listener {
            Some(l) => Some(on(&rt.api, || {
                orbivisor_api::acme::http01::Http01Server::spawn(
                    l,
                    cluster.clone(),
                    config.listen.port(),
                )
            })?),
            None => None,
        };
        // TLS 핸드셰이크 작업이 `api`에 생긴다.
        let listener = on(&rt.api, || TlsListener::new(api_listener, api_tls))?;
        tracing::info!(
            node = %node,
            api = %config.listen,
            cluster = %config.cluster_listen,
            "orbivisord is ready"
        );
        #[allow(unused_mut)]
        let mut janitor_config = config.janitor.janitor_config();
        // 시험 빌드: 끝난 Task를 지우기 전 유예(기본 10분)를 줄여 장시간 측정이 Task 수가 고르게 된 뒤를 짧은 창에서 본다.
        #[cfg(feature = "soak-it")]
        if let Some(secs) = config.test.task_finished_grace_secs {
            janitor_config.finished_grace = Duration::from_secs(secs);
        }
        let (stop, rx) = oneshot::channel::<()>();
        let (schedule, janitor, balancer, backups, replication, telemetry, remotes, alerts) =
            on(&rt.work, || {
                (
                    SnapshotScheduler::spawn(state.clone(), config.schedule.scheduler_config()),
                    ClusterJanitor::spawn(state.clone(), janitor_config),
                    Balancer::spawn(state.clone(), config.balancer_config()),
                    BackupJobScheduler::spawn(state.clone(), config.backup.scheduler_config()),
                    ReplicationScheduler::spawn(
                        state.clone(),
                        config.replication.scheduler_config(),
                    ),
                    TelemetryReporter::spawn(state.clone(), telemetry_config),
                    RemotePoller::spawn(state.clone(), config.remote_poller_config()),
                    AlertEngine::spawn(state.clone(), config.alert_engine_config()),
                )
            });
        let storage_balancer = on(&rt.work, || {
            StorageBalancer::spawn(state.clone(), StorageBalancerConfig::default())
        });
        let vmware = on(&rt.work, || {
            VmwareScheduler::spawn(state.clone(), config.vmware_scheduler_config())
        });
        let dr_protection = on(&rt.work, || {
            orbivisor_api::DrProtection::spawn(state.clone(), Default::default())
        });
        // 연속 복제: 리더가 계획대로 복제를 두고 맡을 노드를 고른다(계획 196).
        let dr_replicas = on(&rt.work, || {
            orbivisor_api::ReplicaKeeper::spawn(state.clone(), Default::default())
        });
        let dr_replica_agent = on(&rt.work, || {
            orbivisor_api::ReplicaAgent::spawn(
                state.clone(),
                storage.clone(),
                orbivisor_api::ReplicaAgentConfig::new(
                    config.qemu_nbd(),
                    config.data_dir.join(BACKUP_RUN_DIR),
                ),
            )
        });
        let dr_scheduler = on(&rt.work, || {
            orbivisor_api::DrScheduler::spawn(state.clone(), Default::default())
        });
        // 복구 시험(계획 108 — 리더가 5초마다)
        let recovery_checks = on(&rt.work, || {
            orbivisor_api::RecoveryCheckScheduler::spawn(state.clone(), Default::default())
        });
        // 복구 증명(계획 202 — 리더가 10초마다)
        let recovery_proofs = on(&rt.work, || {
            orbivisor_api::RecoveryProofScheduler::spawn(state.clone(), Default::default())
        });
        let ransomware = on(&rt.work, || {
            orbivisor_api::RansomwareWatch::spawn(
                state.clone(),
                write_watch.clone(),
                Default::default(),
            )
        });
        // 랜섬웨어 사건의 대응(계획 203 — 리더가 3초마다)
        let ransomware_responder = on(&rt.work, || {
            orbivisor_api::RansomwareResponder::spawn(state.clone(), Default::default())
        });
        // 승인형 AI 운영(계획 204 — 리더가 30초마다, 맡은 조사는 5초마다)
        let remediations = on(&rt.work, || {
            orbivisor_api::RemediationRunner::spawn(state.clone(), Default::default())
        });
        // 클러스터 업그레이드(계획 118 — 리더가 2초마다)
        let upgrades = on(&rt.work, || {
            orbivisor_api::UpgradeManager::spawn(state.clone(), Default::default())
        });
        // 리더가 Raft의 SDN 네트워크를 OVN NB에 맞춘다(계획 65 — `Sdn`이 준비되기 전에는 쉰다).
        let ovn_sync = on(&rt.work, || {
            OvnSync::spawn(cluster.clone(), ovn_sync_config)
        });
        let recovery = on(&rt.core, || {
            HaManager::spawn(state.clone(), HaManagerConfig::default())
        });
        // VIP 리스 갱신과 떼기는 HA 리스처럼 core에서 돈다(api·work가 바빠도 제때 뗀다).
        let vip_manager = on(&rt.core, || {
            VipManager::spawn(cluster.clone(), VipManagerConfig::default())
        });
        // `[vip]`이 없는 노드도 게이트웨이를 돌리면 S3 주소를 맡는다(계획 195).
        let none = || VipAgentConfig::new("", Vec::new());
        let mut vip = config.vip.agent_config().unwrap_or_else(none);
        // 붙인 VIP를 적어 두면 이 프로세스가 죽어도 다음 시작과 `--release-vips`가 뗀다.
        vip.record = Some(VipRecord::in_dir(&config.data_dir));
        vip.s3 = Some(s3_health);
        let vip = on(&rt.core, || {
            VipAgent::spawn(state.clone(), Arc::new(IpVip::default()), vip)
        });
        let audit = state.audit.clone();
        let services_state = state.clone();
        let failover = state.failover.clone().map(|f| on(&rt.core, || f.spawn()));
        let app = orbivisor_api::router(state);
        // 내장 UI를 끄면 API만 연다(UI는 따로 둔 포털이 준다).
        let app = if config.web.enabled {
            app.merge(crate::web::router())
        } else {
            app
        };
        // 계획 100-1: API는 h2도 받는다(ALPN). h2 요청의 `Host`·WebSocket 확장 CONNECT를 손질한다.
        let app = orbivisor_api::h2_compatible(app);
        let task = rt.api.spawn(async move {
            // 연결 주소(클라이언트 IP)를 시도 제한에 넘긴다. axum은 `TapIo`로 감싼 리스너에
            // `ConnectInfo<SocketAddr>`를 만들어 주므로 아무 일도 하지 않는 tap을 붙인다.
            let listener = listener.tap_io(|_| {});
            let r = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
            let _ = exited_tx.send(format!("API server stopped: {r:?}")).await;
            r
        });
        let member = Member {
            config: config.clone(),
            cluster,
            peer,
            services: Some(Services {
                api: Server { stop, task },
                api_cert,
                reconciler,
                runner,
                replica_sweep,
                ft,
                bundle_sweep,
                file_restore,
                monitor,
                voter_keeper,
                schedule,
                janitor,
                balancer,
                storage_balancer,
                backups,
                replication,
                vmware,
                dr_protection,
                dr_replicas,
                dr_replica_agent,
                dr_scheduler,
                recovery_checks,
                recovery_proofs,
                ransomware,
                ransomware_responder,
                remediations,
                upgrades,
                acme,
                drift,
                sdn_auto,
                zones,
                shares,
                buckets,
                wire_keeper,
                ip_transitions,
                gpu_status,
                host_trust,
                keys,
                audit_anchor,
                power,
                pdu,
                autoscale,
                http01,
                ovn_sync,
                telemetry,
                alerts,
                remotes,
                audit,
                recovery,
                fence_watch,
                health,
                vip_manager,
                vip,
                pools,
                stores,
                volume_usage,
                metrics,
                lb_metrics,
                lb_proxy_metrics,
                lb_proxy,
                metering,
                hardware,
                gpu,
                usb,
                reclaim,
                history,
                overlay,
                wire,
                mirrors,
                router_bgp,
                firewall,
                dhcp,
                #[cfg(target_os = "linux")]
                flows,
                ha,
                updates,
                os_patches,
                guest_patches,
                ceph,
                s3,
                sdn,
                state: services_state,
                stop_ha_vms: None,
                restarts: false,
            }),
            register,
            promotion,
            roles,
            bridge,
            liveness,
            raft_watch,
            certs,
            exited,
            failover,
        };
        Ok((member, created))
    }

    /// 위트니스로 시작한다. 노드 간 서버(하이퍼바이저 없음)와 승격, Node 등록만 띄우고 QEMU를 찾지
    /// 않는다. 위트니스는 클러스터를 만들 수 없다(`Init`은 main이 먼저 거부한다).
    async fn start_witness(
        config: &Config,
        cluster: Arc<Cluster>,
        peers: Arc<Peers>,
        tls: NodeTls,
        bootstrap: Bootstrap,
        rt: &Handles,
    ) -> anyhow::Result<Self> {
        let peer_listener = match TcpListener::bind(config.cluster_listen)
            .await
            .with_context(|| format!("cannot listen on {}", config.cluster_listen))
        {
            Ok(listener) => listener,
            Err(e) => {
                let _ = cluster.shutdown().await;
                return Err(e);
            }
        };
        let (exited_tx, exited) = mpsc::channel(3);
        // 마이그레이션과 UEFI 변수는 받지 않는다. 리더가 되면 다른 노드의 API에 리스로 받은 노드 부하를 보인다.
        let placement = Arc::new(PlacementStatusSource::new(
            cluster.clone(),
            Arc::new(PlacementBoard::default()),
        ));
        let service = PeerService::new(cluster.clone(), None).with_placement(placement);
        let peer = on(&rt.core, || {
            serve_peer(peer_listener, &tls, service, exited_tx.clone())
        });
        let first_time = !matches!(bootstrap, Bootstrap::Restart);
        let prepared = async {
            match bootstrap {
                Bootstrap::Restart => {}
                Bootstrap::Init { .. } => anyhow::bail!(WITNESS_CANNOT_INIT),
                Bootstrap::Join { via, issued, .. } => {
                    save_joined(config, &tls, issued.as_ref())?;
                    promote(&cluster, &peers, Some(&via)).await?;
                    bootstrap::register_witness(&cluster, config).await?;
                }
            }
            anyhow::Ok(())
        };
        if let Err(e) = prepared.await {
            let _ = peer.stop.send(());
            let _ = peer.task.await;
            let _ = cluster.shutdown().await;
            return Err(e);
        }
        let promotion = on(&rt.core, || {
            spawn_promotion(first_time, true, &cluster, &peers)
        });
        let roles = on(&rt.core, || {
            RoleKeeper::spawn(cluster.clone(), RoleKeeperConfig::default())
        });
        let bridge = on(&rt.core, || LeaderBridge::spawn(&cluster));
        let certs = {
            let restart_tx = exited_tx.clone();
            let keeper = CertKeeper {
                cluster: cluster.clone(),
                peers: peers.clone(),
                desk: None,
                pki: pki_dir(config),
                tls: tls.clone(),
                names: config.cert_names(),
                api: None,
                restart: Box::new(move |why| {
                    let _ = restart_tx.try_send(why);
                }),
            };
            rt.work.spawn(keeper.run())
        };
        let raft_watch = on(&rt.core, || watch_raft(&cluster, exited_tx));
        // 위트니스는 HA 펜싱이 없으므로 생존 표시로만 리스를 갱신한다.
        let liveness = on(&rt.core, || renew_liveness(cluster.clone(), LIVENESS_RENEW));
        let register = {
            let (cluster, config) = (cluster.clone(), config.clone());
            rt.work.spawn(async move {
                if !first_time {
                    while let Err(e) = bootstrap::register_witness(&cluster, &config).await {
                        tracing::warn!(error = %e, "cannot register this node; will retry");
                        tokio::time::sleep(REGISTER_RETRY).await;
                    }
                }
                // 위트니스도 Linux면 잠금 모드를 따른다(계획 104 §2.2 — 원격 셸은 위트니스에도 있다).
                let lockdown = cfg!(target_os = "linux")
                    .then(|| crate::lockdown::LockdownEnv::new(&config.data_dir));
                loop {
                    if let Some(env) = &lockdown {
                        crate::lockdown::witness_pass(&cluster, env).await;
                    }
                    tokio::time::sleep(BRIDGE_REFRESH).await;
                    if let Err(e) = bootstrap::refresh_features(&cluster, &config).await {
                        tracing::warn!(error = %e, "cannot record features");
                    }
                }
            })
        };
        tracing::info!(
            node = %cluster.id(),
            cluster = %config.cluster_listen,
            "orbivisord is ready as a witness"
        );
        Ok(Member {
            config: config.clone(),
            cluster,
            peer,
            services: None,
            register,
            promotion,
            roles,
            bridge,
            liveness: Some(liveness),
            raft_watch,
            certs,
            exited,
            failover: None,
        })
    }

    pub fn cluster(&self) -> &Cluster {
        &self.cluster
    }

    /// 시험 고리가 쥐는 클러스터 저장소(약한 참조라 닫힌 저장소를 붙잡지 않는다)
    #[cfg(feature = "starve-it")]
    pub fn cluster_weak(&self) -> std::sync::Weak<Cluster> {
        Arc::downgrade(&self.cluster)
    }

    /// API 서버나 노드 간 서버가 스스로 멈추거나 Raft가 멈추면 끝난다.
    pub async fn failed(&mut self) -> anyhow::Error {
        match self.exited.recv().await {
            Some(why) => anyhow::anyhow!(why),
            None => std::future::pending().await,
        }
    }

    /// 클러스터에서 빠진다. 이 노드가 learner 하나와 짝인 단독 투표 노드면(계획 142-3) 그 learner가 따라잡기를 기다려
    /// 투표 자리를 넘기며 빠진다. 이 노드에 배정된 VM이 있거나, 남는 투표 멤버가 없거나 모두 위트니스거나, OVN 중앙이거나
    /// 이 SDN의 OVN DB를 가졌으면([`check_sdn_leave`], 409 `sdn_central_on_node`) 거부한다.
    /// 성공하면 `close(true)`로 닫는다.
    pub async fn leave(&self) -> anyhow::Result<()> {
        let me = self.cluster.id();
        let (_, nodes) = self.cluster.list::<NodeSpec>()?;
        let members = self.cluster.members();
        let heir = check_leave(me, &members.voters, &members.learners, &nodes)?;
        let sdn = self
            .cluster
            .get_by_name::<orbivisor_types::sdn::SdnSpec>(orbivisor_types::sdn::SDN_NAME)?;
        check_sdn_leave(me, sdn.as_ref(), &nodes)?;
        let (_, vms) = self.cluster.list::<VmSpec>()?;
        if let Some(vm) = vms
            .iter()
            .find(|vm| vm.spec.node == Some(me.0) || vm.status.node == Some(me.0))
        {
            anyhow::bail!(
                "VM {:?} is still assigned to this node; delete it or move it to another node first",
                vm.name
            );
        }
        // 넘겨받을 learner가 따라잡지 못하면(꺼졌거나 느리면) 아무것도 지우기 전에 멈춘다.
        if let Some(heir) = heir {
            self.cluster.wait_caught_up(heir).await.map_err(|e| {
                anyhow::anyhow!(
                    "this node is the only voting member and the standby node does not catch up ({e}); \
                     start it or remove it first"
                )
            })?;
        }
        // 멤버십에서 빠지면 다른 노드가 이 노드의 요청을 받지 않으므로 Node 리소스부터 지운다.
        match self.cluster.delete::<NodeSpec>(me.0, None).await {
            Ok(_) | Err(ClusterError::Rejected(_)) => {}
            Err(e) => return Err(e.into()),
        }
        match heir {
            Some(heir) => self.cluster.hand_over_voter(heir).await?,
            None => {
                self.cluster
                    .request(LeaderRequest::Remove { id: me })
                    .await?;
            }
        }
        Ok(())
    }

    /// 종료 신호를 받았을 때 `close` 전에 부른다. 호스트가 꺼지는 중(재부팅·전원 끄기)이면 클러스터 설정의
    /// 종료 정책대로 표시(`NodeStatus.shutdown`)를 쓰고, `migrate`면 비우기 Task가 끝나거나
    /// [`SHUTDOWN_MIGRATE_LIMIT`]이 될 때까지 기다린다(API와 실행기가 도는 동안). 그 뒤 `close`가 reconciler를
    /// 멈추고 이 노드의 HA VM을 끈다. 표시를 쓰지 못하면(과반수 없음) 경고하고 `failover`처럼 끈다. 호스트 종료가
    /// 아니거나(`systemctl stop`, 업그레이드 재시작) 위트니스면 아무것도 하지 않는다.
    pub async fn prepare_shutdown(&mut self) {
        let Some(services) = self.services.as_mut() else {
            return;
        };
        // 과반수 없이 시작해 등록을 다시 하던 작업이 아래 표시를 쓴 뒤 성공하면 표시를 지우고 유지보수도 끈다.
        // 표시를 쓰기 전에 멈추고 끝날 때까지 기다린다(`close`가 다시 abort해도 된다).
        self.register.abort();
        let _ = (&mut self.register).await;
        #[cfg(any(feature = "starve-it", feature = "ha-it"))]
        let faked = self.config.test.host_shutdown;
        #[cfg(not(any(feature = "starve-it", feature = "ha-it")))]
        let faked = None;
        let host = match faked {
            Some(host) => host,
            None => shutdown::detect().await,
        };
        let policy = self
            .cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .ok()
            .flatten()
            .map(|s| s.spec.shutdown_policy())
            .unwrap_or_default();
        let Some(action) = shutdown::action(policy, host) else {
            tracing::info!("shutting down; running VMs keep running");
            services.restarts = host == shutdown::HostShutdown::None;
            return;
        };
        tracing::warn!(
            ?host,
            policy = policy.as_str(),
            ?action,
            "the host is shutting down"
        );
        services.stop_ha_vms = Some(self.config.reconciler.acpi_timeout());
        let me = self.cluster.id().0;
        let maintenance = action == ShutdownAction::Migrate
            && self
                .cluster
                .get::<NodeSpec>(me)
                .ok()
                .flatten()
                .is_some_and(|n| !n.spec.maintenance);
        let mark = NodeShutdown {
            action,
            maintenance,
            at: unix_now(),
        };
        if let Err(e) = bootstrap::mark_shutdown(&self.cluster, mark).await {
            tracing::warn!(error = %e, "cannot record the host shutdown; stopping the HA VMs for failover");
            return;
        }
        if action == ShutdownAction::Migrate {
            migrate_away(&services.state, me).await;
        }
    }

    /// 모든 것을 멈춘다. `left`면 클러스터에서 빠진 것이므로 클러스터 저장소와 노드 인증서를 지운다.
    /// 아니면 오프라인으로 기록한다. 실행 중인 VM은 그대로 둔다.
    pub async fn close(mut self, left: bool) -> anyhow::Result<()> {
        // 아래에서 저장소를 닫아 Raft가 멈춰도 실패로 알리지 않는다.
        self.raft_watch.abort();
        self.certs.abort();
        if let Some(f) = &self.failover {
            f.abort();
        }
        // 역할 전환을 먼저 멈춘다(진행 중인 전환은 끝까지 간다).
        self.roles.shutdown().await;
        self.bridge.shutdown().await;
        if let Some(services) = self.services.take() {
            services.shutdown(left).await;
        }
        self.register.abort();
        self.promotion.abort();
        // 오프라인으로 기록한 뒤의 갱신이 다시 온라인으로 만들지 않게 먼저 멈춘다.
        if let Some(liveness) = &self.liveness {
            liveness.abort();
        }
        if !left {
            bootstrap::mark_offline(&self.cluster).await;
        }
        let _ = self.peer.stop.send(());
        // 오래 가는 콘솔 중계 스트림이 있으면 서버가 끝나지 않으므로 기다리는 시간을 제한한다.
        if tokio::time::timeout(DRAIN_TIMEOUT, &mut self.peer.task)
            .await
            .is_err()
        {
            self.peer.task.abort();
        }
        let shutdown = self.cluster.shutdown().await;
        if left {
            // 이미 클러스터에서 빠졌으므로 저장소를 닫지 못했어도 지운다. 남기면 빠진 멤버로 다시 뜬다.
            if let Err(e) = &shutdown {
                tracing::warn!(error = %e, "cannot shut down the cluster store; removing it anyway");
            }
            match std::fs::remove_dir_all(pki_dir(&self.config)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                other => other?,
            }
            remove_cluster_data(&self.config)?;
        }
        shutdown?;
        Ok(())
    }
}

/// 호스트 종료 정책 `migrate`가 비우기 Task를 기다리는 시간. 넘으면 남은 HA VM은 `failover`처럼 끈다.
pub const SHUTDOWN_MIGRATE_LIMIT: Duration = Duration::from_secs(600);
/// 비우기 Task를 다시 읽는 간격
const SHUTDOWN_MIGRATE_POLL: Duration = Duration::from_secs(1);

fn container_config(config: &Config, host: &Host, tag: &str) -> ContainerConfig {
    let fs = config.checker_net();
    let env = orbivisor_driver::container::ProbeEnv::new(&fs.sys, &fs.proc);
    ContainerConfig {
        run_dir: config.run_dir.clone(),
        state_dir: config.data_dir.clone(),
        net: host.net.clone(),
        cluster_tag: Some(tag.to_string()),
        sys: env.sys,
        proc: env.proc,
        crun: env.crun,
        lxcfs: env.lxcfs,
    }
}

/// 경보 장부를 연다. 열지 못하면(권한, 이름 바꾸기 실패 …) 경고하고 메모리 장부로 시작한다: 경보는 돌지만 다시
/// 시작하면 상태와 보낸 기록을 잊는다(기록 파일을 열지 못하면 기록만 끄는 것처럼 opld 시작을 막지 않는다).
async fn open_alert_book(dir: PathBuf, name: String) -> AlertBook {
    let (d, n) = (dir.clone(), name.clone());
    let error = match tokio::task::spawn_blocking(move || AlertBook::open(d, n)).await {
        Ok(Ok(book)) => return book,
        Ok(Err(e)) => e.to_string(),
        Err(e) => e.to_string(),
    };
    tracing::warn!(dir = %dir.display(), error = %error, "cannot open the alert state; keeping alerts in memory only");
    AlertBook::memory(name)
}

/// 지금 시각(유닉스 초)
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 이 노드를 비운다(유지보수로 바꾸고 비우기 Task). Task가 끝나거나 [`SHUTDOWN_MIGRATE_LIMIT`]이 될 때까지
/// 기다린다. 실패하면 경고만 한다.
async fn migrate_away(state: &AppState, me: Uuid) {
    let task = match orbivisor_api::start_drain(state, &me.to_string(), true).await {
        Ok(task) => task,
        Err(e) => {
            tracing::warn!(error = %e.message, "cannot drain this node before the host shutdown");
            return;
        }
    };
    tracing::info!(task = %task.id, "draining this node before the host shutdown");
    let deadline = tokio::time::Instant::now() + SHUTDOWN_MIGRATE_LIMIT;
    loop {
        match state.cluster.get::<TaskSpec>(task.id) {
            Ok(Some(t)) if t.status.state.is_finished() => {
                match t.status.error {
                    Some(error) => {
                        tracing::warn!(error, "the drain before the host shutdown failed")
                    }
                    None => tracing::info!("drained this node before the host shutdown"),
                }
                return;
            }
            Ok(None) => return,
            _ => {}
        }
        if tokio::time::Instant::now() >= deadline {
            tracing::warn!("the drain before the host shutdown did not finish in time");
            return;
        }
        tokio::time::sleep(SHUTDOWN_MIGRATE_POLL).await;
    }
}

/// 이 노드에서 도는 활성 HA VM을 끈다(호스트 종료 정책). 모두에게 ACPI 종료를 보내고 `acpi_timeout` 안에
/// 꺼지지 않으면 강제로 끈다. spec은 그대로라(`freeze`면 돌아와 다시 켜고, 아니면 리더가 옮긴다) 도는 HA VM
/// 목록에서만 뺀다(watchdog를 magic close로 닫게).
async fn stop_ha_vms(state: &AppState, ha: Option<&HaGuard>, acpi_timeout: Duration) {
    let vms = match state.cluster.list::<VmSpec>() {
        Ok((_, vms)) => vms,
        Err(e) => {
            tracing::warn!(error = %e, "cannot list VMs to stop the HA VMs");
            return;
        }
    };
    let mut running = Vec::new();
    for vm in vms
        .iter()
        .filter(|vm| vm.spec.node == Some(state.node) && vm.spec.ha_active())
        // 상대에게 넘긴 VM(계획 177)이다. 못 넘겼어도 막혀 있다.
        .filter(|vm| !vm.status.ft_decides())
    {
        if matches!(state.hv.inspect(vm.id).await, Ok(Some(_))) {
            running.push(vm);
        }
    }
    if running.is_empty() {
        return;
    }
    let names: Vec<&str> = running.iter().map(|vm| vm.name.as_str()).collect();
    tracing::warn!(vms = ?names, "stopping the HA VMs for the host shutdown");
    for vm in &running {
        if let Err(e) = state.hv.stop(vm.id, StopMode::Acpi).await {
            tracing::warn!(vm = %vm.name, error = %e, "cannot send the ACPI shutdown");
        }
    }
    let deadline = tokio::time::Instant::now() + acpi_timeout;
    loop {
        let mut left = false;
        for vm in &running {
            left |= !matches!(state.hv.inspect(vm.id).await, Ok(None));
        }
        if !left || tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    for vm in &running {
        if !matches!(state.hv.inspect(vm.id).await, Ok(None)) {
            tracing::warn!(vm = %vm.name, "the HA VM did not shut down in time; force stopping it");
            if let Err(e) = state.hv.stop(vm.id, StopMode::Force).await {
                tracing::warn!(vm = %vm.name, error = %e, "cannot force stop the HA VM");
                continue;
            }
        }
        if let Some(ha) = ha {
            ha.set_running(vm.id, false);
        }
    }
}

/// 이 노드가 빠진 뒤에도 리더가 될 수 있는 투표 멤버가 남는지 본다. 위트니스는 후보가 되지 않으므로
/// 위트니스만 남으면 클러스터에 리더가 영영 생기지 않는다. Node 리소스가 없는 투표 멤버는 일반 노드로
/// 본다(`get_cluster`처럼). 이 노드가 단독 투표 노드이고 learner가 꼭 하나면(노드 2대, 계획 142-3) 투표 자리를
/// 넘겨받을 그 learner를 돌려준다.
fn check_leave(
    me: NodeId,
    voters: &BTreeMap<NodeId, String>,
    learners: &BTreeMap<NodeId, String>,
    nodes: &[Typed<NodeSpec>],
) -> anyhow::Result<Option<NodeId>> {
    let mut rest = voters.keys().filter(|&&id| id != me).peekable();
    if rest.peek().is_none() {
        if voters.contains_key(&me) && learners.len() == 1 {
            return Ok(learners.keys().next().copied());
        }
        anyhow::bail!(
            "this node is the only voting member; stop orbivisord and remove its data directory instead"
        );
    }
    let witness = |id: &NodeId| nodes.iter().any(|n| n.id == id.0 && n.spec.witness);
    if rest.all(witness) {
        anyhow::bail!(
            "the remaining voting members are all witnesses, which cannot lead; add another \
             non-witness node first"
        );
    }
    Ok(None)
}

/// 지금 상태에서 받을 수 없는 떠나기(제어 API가 409와 `code`로 돌려준다)
#[derive(Debug)]
pub struct LeaveConflict {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for LeaveConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LeaveConflict {}

/// OVN 중앙(목록)이거나 목록 밖에서 이 SDN의 OVN DB를 가졌다고 알린 노드는 떠나지 않는다(리뷰 2 N-1): 떠나면 Node
/// 리소스가 사라져 `sdn central remove`로 부를 수 없고, 그 노드의 NB·SB 서버는 클러스터 밖에서 Raft 멤버로 남는다.
fn check_sdn_leave(
    me: NodeId,
    sdn: Option<&orbivisor_types::sdn::Sdn>,
    nodes: &[Typed<NodeSpec>],
) -> Result<(), LeaveConflict> {
    let Some(sdn) = sdn else {
        return Ok(());
    };
    let node = nodes.iter().find(|n| n.id == me.0);
    let name = node.map_or_else(|| me.0.to_string(), |n| n.name.clone());
    let refuse = |what: &str| LeaveConflict {
        code: "sdn_central_on_node",
        message: format!(
            "this node {what}; remove it first with `orbivisorctl sdn central remove {name}`, then leave"
        ),
    };
    if sdn.status.centrals.iter().any(|c| c.node == me.0) {
        return Err(refuse("is an OVN central"));
    }
    if node
        .and_then(|n| n.status.sdn.as_ref())
        .is_some_and(|s| s.central.is_some())
    {
        return Err(refuse(
            "holds databases of the OVN central cluster (a central add that did not finish)",
        ));
    }
    Ok(())
}

/// 노드 간 서버를 띄운다. 서버가 스스로 멈추면 `exited`로 알린다.
fn serve_peer(
    listener: TcpListener,
    tls: &NodeTls,
    service: PeerService,
    exited: mpsc::Sender<String>,
) -> Server<orbivisor_peer::ServeError> {
    let (stop, rx) = oneshot::channel::<()>();
    let tls = tls.clone();
    let task = tokio::spawn(async move {
        let r = orbivisor_peer::serve(listener, &tls, service, async {
            let _ = rx.await;
        })
        .await;
        let _ = exited.send(format!("cluster server stopped: {r:?}")).await;
        r
    });
    Server { stop, task }
}

/// 넘겨받기 시간(시험 빌드는 `[test] takeover_after_secs`로 줄인다)
fn failover_timing(_config: &Config) -> orbivisor_api::failover::FailoverTiming {
    #[allow(unused_mut)]
    let mut timing = orbivisor_api::failover::FailoverTiming::default();
    #[cfg(feature = "chaos-it")]
    if let Some(secs) = _config.test.takeover_after_secs {
        timing.margin = Duration::ZERO;
        timing.min_takeover = Duration::from_secs(secs);
    }
    timing
}

/// Raft가 멈추면(저장소 쓰기 실패나 저장소 스레드 멈춤으로 openraft가 멈춘 경우) 그 이유를 `exited`로
/// 보낸다. 주 루프가 0이 아닌 코드로 끝나고 systemd(`Restart=on-failure`)가 다시 띄운다. 그러지 않으면
/// HA VM이 없는 노드는 API만 답하는 채로 남는다.
fn watch_raft(cluster: &Cluster, exited: mpsc::Sender<String>) -> JoinHandle<()> {
    let stopped = cluster.stopped();
    tokio::spawn(async move {
        let why = stopped.await;
        let _ = exited.send(format!("Raft stopped: {why}")).await;
    })
}

/// 다시 시작한 노드는 투표 멤버가 될 때까지 승격을 다시 요청한다(리더가 투표 멤버를 고르면 위트니스만).
/// 처음 멤버가 된 노드는 이미 했다.
fn spawn_promotion(
    first_time: bool,
    witness: bool,
    cluster: &Arc<Cluster>,
    peers: &Arc<Peers>,
) -> JoinHandle<()> {
    if first_time {
        return tokio::spawn(async {});
    }
    let (cluster, peers) = (cluster.clone(), peers.clone());
    tokio::spawn(async move { promote_until_voter(&cluster, &peers, witness).await })
}

/// 리더의 `VoterKeeper`가 투표 멤버를 고르는지(이 노드의 저장소로 본다). 그러면 위트니스가 아닌 노드는 승격을
/// 요청하지 않고 learner로 기다린다. 옛 노드가 남았으면 지금처럼 스스로 승격을 요청한다(옛 리더에는
/// `VoterKeeper`가 없다).
fn leader_picks_voters(cluster: &Cluster) -> bool {
    let Ok((_, nodes)) = cluster.list::<NodeSpec>() else {
        return false;
    };
    picks_voters(cluster.id(), &cluster.members(), nodes)
}

/// 이 노드(`me`) 말고 다른 멤버가 있고, 키퍼와 같은 규칙([`leader_manages_voters`])으로 막는 멤버가 없다. 노드는
/// 리더의 리스 표를 모르므로 이 임기에 갱신한 멤버가 없다고 본다: 키퍼보다 덜 막지 않아, 키퍼가 움직이는데 이
/// 노드가 스스로 승격하는 일(승격·강등 반복)은 없다.
fn picks_voters(me: NodeId, members: &Members, nodes: Vec<Typed<NodeSpec>>) -> bool {
    let voters: BTreeSet<NodeId> = members.voters.keys().copied().collect();
    let others: Vec<NodeId> = members
        .voters
        .keys()
        .chain(members.learners.keys())
        .copied()
        .filter(|id| *id != me)
        .collect();
    let nodes = nodes.into_iter().map(|n| (NodeId(n.id), n)).collect();
    !others.is_empty() && leader_manages_voters(others, &voters, &nodes, &BTreeMap::new())
}

/// 합류한 노드가 승격을 요청하지 않아도 되는지. 이 노드를 더한 멤버십까지 저장소에 적용되기를(앞서 합류한
/// 노드들의 Node 리소스가 보이기를) 잠시 기다린 뒤 [`leader_picks_voters`]로 본다. 기다리다 말면 지금처럼
/// 요청한다(상한을 넘으면 리더가 다시 내린다).
async fn leader_picks_voters_after_join(cluster: &Cluster) -> bool {
    let id = cluster.id();
    // 관찰 노드는 리더의 키퍼만 올린다(스스로 요청하지 않는다).
    let Some(raft) = cluster.raft() else {
        tracing::info!("this node is an observer; the leader picks the voting members");
        return true;
    };
    let applied = raft
        .wait(Some(Duration::from_secs(10)))
        .metrics(
            |m| membership_applied(m, id),
            "this node's membership applied",
        )
        .await
        .is_ok();
    let picks = applied && leader_picks_voters(cluster);
    if picks {
        tracing::info!(
            "the leader picks the voting members; staying a learner until it promotes this node"
        );
    }
    picks
}

/// 멤버십에 `id`가 있고 그 멤버십까지 저장소에 적용했다(그 전에 더한 노드들의 Node 리소스가 보인다).
fn membership_applied(m: &openraft::RaftMetrics<NodeId, OrbNode>, id: NodeId) -> bool {
    m.membership_config
        .membership()
        .nodes()
        .any(|(n, _)| *n == id)
        && m.last_applied.map(|l| l.index) >= m.membership_config.log_id().map(|l| l.index)
}

/// 클러스터 저장소(Raft 로그와 상태)를 지운다. 없으면 그대로 성공한다.
pub fn remove_cluster_data(config: &Config) -> std::io::Result<()> {
    let dir = cluster_dir(config);
    match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// 합류하다 투표 멤버가 되기 전에 멈춘 노드는 learner로 남아 있다. 다시 시작하면 투표 멤버가 될
/// 때까지, 또는 클러스터에서 빠진 것을 알 때까지 승격을 다시 요청한다. 리더가 투표 멤버를 고르면
/// ([`leader_picks_voters`]) 위트니스가 아닌 노드는 요청하지 않고 learner로 남는다.
async fn promote_until_voter(cluster: &Cluster, peers: &Peers, witness: bool) {
    let id = cluster.id();
    // 저장한 멤버십이 지표에 반영되고 저장소에 적용되기를 기다린다. 합류 직후 죽었으면 리더가 보내 줄 때까지
    // 모른다(적용해야 다른 노드의 Node 리소스로 리더가 투표 멤버를 고르는지 안다). 그 사이 관찰 노드로 바뀌면
    // Raft가 바뀌므로 매번 다시 읽는다.
    loop {
        // 관찰 노드(Raft 구성원이 아님)는 리더의 키퍼가 learner로, 그 뒤 투표 멤버로 올린다.
        let Some(raft) = cluster.raft() else {
            tracing::info!("this node is an observer; the leader picks the voting members");
            return;
        };
        match raft
            .wait(Some(Duration::from_secs(10)))
            .metrics(
                |m| membership_applied(m, id),
                "this node's membership applied",
            )
            .await
        {
            Ok(_) => break,
            // 전환으로 꺼진 Raft다. 새 백엔드를 다시 읽는다.
            Err(openraft::metrics::WaitError::ShuttingDown) => {
                tokio::time::sleep(PROMOTE_RETRY_MIN).await;
            }
            Err(openraft::metrics::WaitError::Timeout(..)) => {
                tracing::info!(
                    "this node is not in the cluster membership it knows yet; still waiting"
                );
            }
        }
    }
    let mut retry = PROMOTE_RETRY_MIN;
    let mut asked = false;
    loop {
        let members = cluster.members();
        if members.voters.contains_key(&id) {
            if asked {
                tracing::info!("this node became a voting member");
            } else {
                tracing::info!("this node is a voting member");
            }
            return;
        }
        if !members.learners.contains_key(&id) {
            tracing::info!("this node was removed from the cluster; not asking to be promoted");
            return;
        }
        // 위트니스는 늘 투표 멤버라 스스로 요청한다.
        if !witness && leader_picks_voters(cluster) {
            tracing::info!(
                "the leader picks the voting members; staying a learner until it promotes this node"
            );
            return;
        }
        tracing::info!("this node is not a voting member yet; asking to be promoted");
        asked = true;
        match promote(cluster, peers, None).await {
            Ok(()) => {}
            Err(e) if matches!(e.downcast_ref(), Some(ClusterError::Rejected(_))) => {
                tracing::info!(
                    error = format!("{e:#}"),
                    "this node was removed from the cluster; not asking to be promoted"
                );
                return;
            }
            Err(e) => {
                tracing::warn!(
                    error = format!("{e:#}"),
                    "cannot become a voting member; will retry"
                );
                tokio::time::sleep(retry).await;
                retry = (retry * 2).min(PROMOTE_RETRY_MAX);
            }
        }
    }
}

/// 합류한 노드가 로그를 따라잡으면 투표 멤버로 올려 달라고 리더에게 요청하고, 이 노드도 그것을
/// 적용할 때까지 기다린다. 요청을 받은 노드가 리더가 아니면 알려 준 리더로 다시 보낸다. `via`가
/// 없으면(다시 시작한 노드) 이 노드가 아는 리더나 투표 멤버에게 보낸다.
async fn promote(cluster: &Cluster, peers: &Peers, via: Option<&str>) -> anyhow::Result<()> {
    let id = cluster.id();
    let deadline = tokio::time::Instant::now() + CATCH_UP_TIMEOUT + Duration::from_secs(30);
    let mut redirect: Option<String> = None;
    loop {
        // 다시 시작한 직후에는 리더를 아직 모를 수 있다. 알 때까지 기다린다.
        let Some(addr) = redirect
            .take()
            .or_else(|| via.map(str::to_string))
            .or_else(|| voter_addr(cluster))
        else {
            if tokio::time::Instant::now() >= deadline {
                anyhow::bail!("cannot become a voting member: no voting member is known");
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        };
        match peers
            .leader_request(&addr, LeaderRequest::AddVoter { id })
            .await
        {
            Ok(_) => break,
            Err(ClusterError::NotLeader {
                leader_addr: Some(leader),
                ..
            }) => redirect = Some(leader),
            // 리더의 멤버십에 learner로 없다(클러스터에서 빠졌다). 다시 시도해도 소용없다.
            Err(e @ ClusterError::Rejected(_)) => {
                return Err(e).context("this node is not in the cluster membership");
            }
            Err(e) if tokio::time::Instant::now() < deadline => {
                tracing::info!(error = %e, "waiting to become a voting member");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(e) => return Err(e).context("cannot become a voting member"),
        }
    }
    cluster
        .raft()
        .context("this node is not a Raft member")?
        .wait(Some(Duration::from_secs(30)))
        .metrics(
            |m| {
                m.membership_config
                    .membership()
                    .voter_ids()
                    .any(|v| v == id)
            },
            "this node is a voter",
        )
        .await?;
    Ok(())
}

/// 이 노드가 아는 리더의 주소, 모르면 아무 투표 멤버의 주소
fn voter_addr(cluster: &Cluster) -> Option<String> {
    let members = cluster.members();
    members
        .leader
        .and_then(|leader| members.voters.get(&leader))
        .or_else(|| members.voters.values().next())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Runtimes;
    use orbivisor_types::resource::Resource;

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    /// `dir` 아래에 데이터를 두는 단일 노드 멤버의 설정
    fn member_config(dir: &std::path::Path) -> Config {
        let mut config: Config = toml::from_str(&format!(
            "name = \"n1\"\naddress = \"127.0.0.1\"\nlisten = \"127.0.0.1:{}\"\n\
             cluster_listen = \"127.0.0.1:{}\"\n[hypervisor]\naccel = \"tcg\"\n\
             systemd_scope = false\n[ha]\nfencing = \"process\"\n[updates]\nenabled = false",
            free_port(),
            free_port()
        ))
        .unwrap();
        config.data_dir = dir.join("data");
        config.run_dir = dir.join("run");
        config
    }

    /// 새 클러스터를 만든 멤버의 서비스가 실행기 셋에 나뉘어 돈다. 부른 쪽의 실행기에는 아무 작업도
    /// 남지 않고(고르지 않고 띄운 서비스가 없다), 닫으면 세 실행기의 작업이 모두 끝난다.
    #[test]
    fn services_run_on_the_three_runtimes() {
        let dir = tempfile::tempdir().unwrap();
        let config = member_config(dir.path());
        let runtimes = Runtimes::new(2, 2).unwrap();
        let rt = runtimes.handles();
        let alive = |h: &tokio::runtime::Handle| h.metrics().num_alive_tasks();
        // 주 루프 대신 부르는 쪽
        let caller = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        caller.block_on(async {
            let node = Uuid::now_v7();
            let (ca, tls) = crate::new_cluster_tls(&config, node, "c").unwrap();
            let bootstrap = Bootstrap::Init {
                name: "c".into(),
                ca,
                sdn: None,
                lock_ca: false,
            };
            let (member, created) =
                Box::pin(Member::start(&config, node, tls, bootstrap, &rt, None))
                    .await
                    .unwrap();
            assert!(created.is_some());
            let here = tokio::runtime::Handle::current();
            assert_eq!(alive(&here), 0, "tasks left on the caller's runtime");
            for (name, h) in [("core", &rt.core), ("api", &rt.api), ("work", &rt.work)] {
                assert!(alive(h) > 0, "no task on {name}");
            }
            // 빠진 것처럼 닫아 root로 도는 Linux CI에서 만든 방화벽 테이블도 지운다.
            member.close(true).await.unwrap();
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while [&rt.core, &rt.api, &rt.work].iter().any(|h| alive(h) > 0) {
            assert!(
                std::time::Instant::now() < deadline,
                "tasks left after close: core {} api {} work {}",
                alive(&rt.core),
                alive(&rt.api),
                alive(&rt.work)
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Raft가 멈추면 API와 노드 간 서버가 돌아도 `failed`가 그 이유와 함께 끝난다(여기서는 저장소를
    /// 바깥에서 닫는다. 저장소 쓰기가 panic해 openraft가 멈추는 경우는 orbivisor-cluster 시험이 본다).
    #[test]
    fn failed_ends_when_raft_stops() {
        let dir = tempfile::tempdir().unwrap();
        let config = member_config(dir.path());
        let runtimes = Runtimes::new(2, 2).unwrap();
        let rt = runtimes.handles();
        let caller = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        caller.block_on(async {
            let node = Uuid::now_v7();
            let (ca, tls) = crate::new_cluster_tls(&config, node, "c").unwrap();
            let bootstrap = Bootstrap::Init {
                name: "c".into(),
                ca,
                sdn: None,
                lock_ca: false,
            };
            let (mut member, _) = Box::pin(Member::start(&config, node, tls, bootstrap, &rt, None))
                .await
                .unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(300), member.failed())
                    .await
                    .is_err()
            );
            member.cluster().shutdown().await.unwrap();
            let e = tokio::time::timeout(Duration::from_secs(10), member.failed())
                .await
                .unwrap();
            assert!(e.to_string().starts_with("Raft stopped: "), "{e}");
            let _ = member.close(true).await;
        });
    }

    /// 링크를 더해 다시 시작하면 노드 인증서를 같은 키로 다시 서명해(옛 이름에 새 링크의 호스트를 더해) 저장하고,
    /// 그 뒤의 시작은 다시 서명하지 않는다.
    #[test]
    fn a_restart_with_new_links_signs_the_node_cert_again() {
        let dir = tempfile::tempdir().unwrap();
        let config = member_config(dir.path());
        let runtimes = Runtimes::new(2, 2).unwrap();
        let rt = runtimes.handles();
        let caller = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // 다시 시작 세 번(인증서 다시 서명 포함)의 디버그 빌드 poll 틀은 2 MiB 시험 스레드 스택의 끝에 닿는다(계획 65
        // 스테이지 6에서 넘쳤다). 큰 스택의 스레드에서 돌린다.
        std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || {
                caller.block_on(async {
                    let node = Uuid::now_v7();
                    let (ca, tls) = crate::new_cluster_tls(&config, node, "c").unwrap();
                    let old = tls.cert_pem.clone();
                    let key_pem = tls.key_pem.clone();
                    let bootstrap = Bootstrap::Init {
                        name: "c".into(),
                        ca,
                        sdn: None,
                        lock_ca: false,
                    };
                    let (member, _) =
                        Box::pin(Member::start(&config, node, tls, bootstrap, &rt, None))
                            .await
                            .unwrap();
                    member.close(false).await.unwrap();
                    assert_eq!(cert_names(&old).unwrap(), ["127.0.0.1", "localhost", "::1"]);

                    let config = Config {
                        cluster_addresses: vec!["127.0.0.2".into(), "127.0.0.1".into()],
                        ..config
                    };
                    let restart = |config: Config| {
                        let rt = rt.clone();
                        async move {
                            let member = restart_member(&config, node, &rt).await;
                            member.close(false).await.unwrap();
                            NodeTls::load(&pki_dir(&config)).unwrap().unwrap()
                        }
                    };
                    let saved = Box::pin(restart(config.clone())).await;
                    assert_eq!(
                        cert_names(&saved.cert_pem).unwrap(),
                        ["127.0.0.1", "localhost", "::1", "127.0.0.2"]
                    );
                    let der = orbivisor_peer::pki::first_cert(&saved.cert_pem).unwrap();
                    assert_eq!(orbivisor_peer::pki::node_id_of(&der), Some(node));
                    // 같은 키다(공개키가 같은 것은 orbivisor-peer `pki` 시험이 본다).
                    assert_eq!(saved.key_pem, key_pem);
                    // 이름이 다 있으면 다시 서명하지 않는다.
                    let again = Box::pin(restart(config.clone())).await;
                    assert_eq!(again.cert_pem, saved.cert_pem);
                    // 빠진 것처럼 닫아 root로 도는 Linux CI에서 만든 방화벽 테이블도 지운다.
                    let member = restart_member(&config, node, &rt).await;
                    member.close(true).await.unwrap();
                });
            })
            .unwrap()
            .join()
            .unwrap();
    }

    /// CA 키를 잠근 클러스터(계획 171): 링크를 더한 노드는 옛 인증서로 뜬 채 서명을 요청하고, 관리자가 서명하면 새 키와 인증서를
    /// 끼우고 다시 시작을 부탁한다. 다시 뜨면 요청을 치운다.
    #[test]
    fn a_locked_cluster_node_asks_for_its_new_names() {
        use orbivisor_peer::pki::{lock, request};
        use orbivisor_types::ca::{CaRequestSpec, CaRequestStatus};
        let dir = tempfile::tempdir().unwrap();
        let config = member_config(dir.path());
        let runtimes = Runtimes::new(2, 2).unwrap();
        let rt = runtimes.handles();
        let caller = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        async fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
            for _ in 0..600 {
                if let Some(found) = check() {
                    return found;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("{what}: too late");
        }
        std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || {
                caller.block_on(async {
                    let node = Uuid::now_v7();
                    let (ca, tls) = crate::new_cluster_tls(&config, node, "c").unwrap();
                    let old = tls.clone();
                    let signer = ClusterCa {
                        cert_pem: ca.cert_pem.clone(),
                        key_pem: ca.key_pem.clone(),
                    };
                    let bootstrap = Bootstrap::Init {
                        name: "c".into(),
                        ca,
                        sdn: None,
                        lock_ca: false,
                    };
                    let (member, _) =
                        Box::pin(Member::start(&config, node, tls, bootstrap, &rt, None))
                            .await
                            .unwrap();
                    let info = member.cluster().list::<ClusterSpec>().unwrap().1.remove(0);
                    let code = lock::RecoveryCode::generate();
                    let spec = ClusterSpec {
                        ca_key_pem: String::new(),
                        ca_key_locked: Some(lock::lock(&signer, &code, info.id).unwrap()),
                        ..info.spec
                    };
                    member
                        .cluster()
                        .update_spec(info.id, None, info.labels, &spec)
                        .await
                        .unwrap();
                    member.close(false).await.unwrap();

                    let config = Config {
                        cluster_addresses: vec!["127.0.0.2".into(), "127.0.0.1".into()],
                        ..config
                    };
                    let mut member = restart_member(&config, node, &rt).await;
                    let requests = |m: &Member| m.cluster().list::<CaRequestSpec>().unwrap().1;
                    let asked = until("the request", || requests(&member).pop()).await;
                    let wanted = &asked.spec.request;
                    assert_eq!(wanted.names, config.cert_names());
                    request::check(wanted, &signer.cert_pem).unwrap();
                    let kept = NodeTls::load(&pki_dir(&config)).unwrap().unwrap();
                    assert_eq!(kept.cert_pem, old.cert_pem, "still the old certificate");

                    let cert = request::issue(&signer, wanted).unwrap();
                    let status = CaRequestStatus {
                        cert_pem: Some(cert.clone()),
                    };
                    member
                        .cluster()
                        .update_status::<CaRequestSpec>(asked.id, &status)
                        .await
                        .unwrap();
                    let why = tokio::time::timeout(Duration::from_secs(30), member.failed())
                        .await
                        .unwrap();
                    assert!(why.to_string().contains("new node certificate"), "{why}");
                    member.close(false).await.unwrap();
                    let new = NodeTls::load(&pki_dir(&config)).unwrap().unwrap();
                    assert_eq!(new.cert_pem, cert);
                    assert_ne!(new.key_pem, old.key_pem);

                    let member = restart_member(&config, node, &rt).await;
                    until("the request to go", || {
                        requests(&member).is_empty().then_some(())
                    })
                    .await;
                    member.close(true).await.unwrap();
                });
            })
            .unwrap()
            .join()
            .unwrap();
    }

    /// CA 교체(계획 171 §6)를 노드 하나가 끝까지 겪는다: 새 CA를 함께 믿고, 새 CA의 인증서로 바꾸고(바깥 API는 옛 것), 끝나면 새 CA만
    /// 믿는다. 디스크를 바꿀 때마다 다시 시작을 부탁한다.
    #[test]
    fn a_node_follows_a_ca_rotation() {
        use orbivisor_peer::pki::{ApiTls, lock, request, rotation, signed_node_cert};
        use orbivisor_types::ca::{
            CaRequestSpec, CaRequestStatus, CaRotation, CaStep, LockedCaKey, NodeCa,
        };
        let dir = tempfile::tempdir().unwrap();
        let config = member_config(dir.path());
        let runtimes = Runtimes::new(2, 2).unwrap();
        let rt = runtimes.handles();
        let caller = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        async fn edit(m: &Member, change: impl FnOnce(&mut ClusterSpec)) {
            let info = m.cluster().list::<ClusterSpec>().unwrap().1.remove(0);
            let mut spec = info.spec;
            change(&mut spec);
            m.cluster()
                .update_spec(info.id, None, info.labels, &spec)
                .await
                .unwrap();
        }
        async fn restarted(mut m: Member, config: &Config, node: Uuid, rt: &Handles) -> Member {
            let why = tokio::time::timeout(Duration::from_secs(30), m.failed())
                .await
                .unwrap();
            assert!(why.to_string().contains("restarting"), "{why}");
            m.close(false).await.unwrap();
            restart_member(config, node, rt).await
        }
        async fn reports(m: &Member, node: Uuid, want: impl Fn(&NodeCa) -> bool) {
            let mut last = None;
            for _ in 0..600 {
                last = m
                    .cluster()
                    .get::<NodeSpec>(node)
                    .unwrap()
                    .unwrap()
                    .status
                    .ca;
                if last.as_ref().is_some_and(&want) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("too late: {last:?}");
        }
        std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || {
                caller.block_on(async {
                    let node = Uuid::now_v7();
                    let (ca, tls) = crate::new_cluster_tls(&config, node, "c").unwrap();
                    let old = ClusterCa {
                        cert_pem: ca.cert_pem.clone(),
                        key_pem: ca.key_pem.clone(),
                    };
                    let old_tls = tls.clone();
                    let bootstrap = Bootstrap::Init {
                        name: "c".into(),
                        ca,
                        sdn: None,
                        lock_ca: false,
                    };
                    let (member, _) =
                        Box::pin(Member::start(&config, node, tls, bootstrap, &rt, None))
                            .await
                            .unwrap();
                    let new = ClusterCa::generate("c").unwrap();
                    let (old_fp, new_fp) = (
                        fingerprint(&old.cert_pem).unwrap(),
                        fingerprint(&new.cert_pem).unwrap(),
                    );
                    let rotation = CaRotation {
                        step: CaStep::Trust,
                        new_ca_pem: new.cert_pem.clone(),
                        signature: None,
                        new_key: LockedCaKey {
                            nonce: String::new(),
                            sealed: String::new(),
                        },
                        started_at: 1,
                        node_keys: vec![],
                    };
                    // 서명도 확인도 없으면 믿지 않고 할 일을 알린다.
                    edit(&member, |s| s.ca_rotation = Some(rotation.clone())).await;
                    reports(&member, node, |ca| {
                        let error = ca.error.as_deref().unwrap_or_default();
                        ca.trusted == [old_fp.clone()] && error.contains("trust-ca")
                    })
                    .await;
                    let signed = CaRotation {
                        signature: Some(rotation::cross_sign(&old, &new.cert_pem).unwrap()),
                        ..rotation
                    };
                    edit(&member, |s| s.ca_rotation = Some(signed)).await;
                    let member = restarted(member, &config, node, &rt).await;
                    reports(&member, node, |ca| ca.done == Some(CaStep::Trust)).await;

                    edit(&member, |s| {
                        s.ca_rotation.as_mut().unwrap().step = CaStep::Reissue
                    })
                    .await;
                    let mut asked = None;
                    for _ in 0..600 {
                        asked = member.cluster().list::<CaRequestSpec>().unwrap().1.pop();
                        if asked.is_some() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    let asked = asked.expect("no request");
                    let status = CaRequestStatus {
                        cert_pem: Some(request::issue(&new, &asked.spec.request).unwrap()),
                    };
                    member
                        .cluster()
                        .update_status::<CaRequestSpec>(asked.id, &status)
                        .await
                        .unwrap();
                    let member = restarted(member, &config, node, &rt).await;
                    reports(&member, node, |ca| ca.done == Some(CaStep::Reissue)).await;
                    let pki = pki_dir(&config);
                    let now = NodeTls::load(&pki).unwrap().unwrap();
                    assert!(signed_node_cert(&new.cert_pem, &now.cert_pem, node));
                    let outside = ApiTls::load(&pki).unwrap().unwrap();
                    assert_eq!(outside.cert_pem.trim(), old_tls.cert_pem.trim());

                    // 끝내기
                    let locked = lock::lock(&new, &lock::RecoveryCode::generate(), node).unwrap();
                    let tag = orbivisor_peer::pki::ca_tag(&old.cert_pem).unwrap();
                    edit(&member, |s| {
                        s.tag = Some(tag.clone());
                        s.ca_cert_pem = new.cert_pem.clone();
                        s.ca_key_pem.clear();
                        s.ca_key_locked = Some(locked);
                        s.ca_rotation = None;
                    })
                    .await;
                    let member = restarted(member, &config, node, &rt).await;
                    reports(&member, node, |ca| ca.trusted == [new_fp.clone()]).await;
                    assert!(ApiTls::load(&pki).unwrap().is_none());
                    // 저장소를 비우고 다시 합류해도 자기 장치를 알아보게 옛 CA에서 뽑은 태그를 디스크에 둔다.
                    assert_eq!(orbivisor_peer::pki::load_tag(&pki).unwrap(), Some(tag));
                    member.close(true).await.unwrap();
                });
            })
            .unwrap()
            .join()
            .unwrap();
    }

    /// 닫은 멤버를 다시 시작한다. openraft의 `shutdown`은 상태 머신 태스크가 끝나기를 기다리지 않아 그 태스크가
    /// 아직 redb 파일을 쥐고 있으면 `Database already open`이 나므로 잠시 뒤 다시 연다(orbivisor-cluster 시험과 같음).
    async fn restart_member(config: &Config, node: Uuid, rt: &Handles) -> Member {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let tls = NodeTls::load(&pki_dir(config)).unwrap().unwrap();
            match Box::pin(Member::start(
                config,
                node,
                tls,
                Bootstrap::Restart,
                rt,
                None,
            ))
            .await
            {
                Err(e)
                    if format!("{e:#}").contains("Database already open")
                        && std::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                other => break other.unwrap().0,
            }
        }
    }

    /// 가입·재시작한 노드가 스스로 승격을 요청할지는 키퍼와 같은 규칙이다: 합류하자마자 죽어 등록하지 못한
    /// learner(기능·버전 없는 Node 기록이나 Node 기록 없음)가 있어도 리더가 고른다고 본다(키퍼가 움직이는데 이
    /// 노드가 스스로 올라가면 키퍼가 다시 내려 반복한다). 기능을 모르는 투표 멤버·옛 노드가 있으면 스스로 요청한다.
    #[test]
    fn a_joining_node_follows_the_keepers_rule() {
        let id = |n: u128| NodeId(Uuid::from_u128(n));
        let node = |n: u128, features: &[&str], version: Option<&str>| {
            let mut node: Typed<NodeSpec> = Resource::new(
                format!("n{n}"),
                NodeSpec {
                    folder: None,
                    sdn: None,
                    host_resources: None,
                    address: format!("h{n}:8006"),
                    maintenance: false,
                    witness: false,
                    roles: None,
                    gpu: None,
                },
            );
            node.id = id(n).0;
            node.status.features = features.iter().map(|f| f.to_string()).collect();
            node.status.version = version.map(str::to_string);
            node
        };
        let members = |voters: &[u128], learners: &[u128]| Members {
            leader: Some(id(1)),
            voters: voters.iter().map(|n| (id(*n), String::new())).collect(),
            learners: learners.iter().map(|n| (id(*n), String::new())).collect(),
            observers: Default::default(),
            links: Default::default(),
        };
        let limit = orbivisor_cluster::VOTER_LIMIT;
        let ok = || node(1, &[limit], Some("0.3.0"));
        // 나(4)와 등록 못 한 learner(5: 기능·버전 없음, 6: Node 기록 없음)
        let nodes = vec![ok(), node(2, &[limit], None), node(5, &[], None)];
        assert!(picks_voters(
            id(4),
            &members(&[1, 2], &[4, 5, 6]),
            nodes.clone()
        ));
        // 옛 learner(버전이 있다)는 막는다.
        let old = vec![ok(), node(2, &[limit], None), node(5, &[], Some("0.2.0"))];
        assert!(!picks_voters(id(4), &members(&[1, 2], &[4, 5]), old));
        // 기능을 모르는 투표 멤버는 등록하지 않았어도 막는다.
        assert!(!picks_voters(id(4), &members(&[1, 2, 5], &[4]), nodes));
        // 혼자면 스스로 요청한다.
        assert!(!picks_voters(id(4), &members(&[], &[4]), vec![]));
    }

    #[test]
    fn a_witness_does_not_stand_for_election() {
        assert!(raft_config(false).enable_elect);
        assert!(!raft_config(true).enable_elect);
    }

    /// 남는 투표 멤버가 없거나 모두 위트니스면(리더가 될 수 없다) 빠지지 않는다.
    #[test]
    fn leaving_keeps_a_voter_that_can_lead() {
        let node = |witness: bool| {
            let mut node = Resource::new(
                "n",
                NodeSpec {
                    folder: None,
                    sdn: None,
                    host_resources: None,
                    address: "h:8006".into(),
                    maintenance: false,
                    witness,
                    roles: None,
                    gpu: None,
                },
            );
            node.id = Uuid::now_v7();
            node
        };
        let (a, b, w) = (node(false), node(false), node(true));
        let id = |n: &Typed<NodeSpec>| NodeId(n.id);
        let voters = |nodes: &[&Typed<NodeSpec>]| {
            nodes
                .iter()
                .map(|n| (id(n), String::new()))
                .collect::<BTreeMap<_, _>>()
        };
        let nodes = [a.clone(), b.clone(), w.clone()];

        let none = BTreeMap::new();
        // 혼자 남은 투표 멤버
        let only = check_leave(id(&a), &voters(&[&a]), &none, &nodes).unwrap_err();
        assert!(only.to_string().contains("only voting member"), "{only}");
        // 노드 2대(계획 142-3): learner 하나에게 투표 자리를 넘긴다. learner가 둘이면 누구에게 줄지 모른다.
        assert_eq!(
            check_leave(id(&a), &voters(&[&a]), &voters(&[&b]), &nodes).unwrap(),
            Some(id(&b))
        );
        check_leave(id(&a), &voters(&[&a]), &voters(&[&b, &w]), &nodes).unwrap_err();
        // 위트니스만 남는다.
        let err = check_leave(id(&a), &voters(&[&a, &w]), &none, &nodes).unwrap_err();
        assert!(err.to_string().contains("all witnesses"), "{err}");
        // 일반 노드가 남으면 누구든 빠질 수 있다. 위트니스도.
        check_leave(id(&a), &voters(&[&a, &b, &w]), &none, &nodes).unwrap();
        check_leave(id(&w), &voters(&[&a, &b, &w]), &none, &nodes).unwrap();
        check_leave(id(&w), &voters(&[&a, &w]), &none, &nodes).unwrap();
        // Node 리소스가 없는 투표 멤버는 일반 노드로 본다(get_cluster처럼).
        check_leave(
            id(&a),
            &voters(&[&a, &b, &w]),
            &none,
            &[a.clone(), w.clone()],
        )
        .unwrap();
    }

    /// 리뷰 2 N-1: OVN 중앙이거나 이 SDN의 DB를 알린 노드는 `cluster leave`로 빠지지 않는다(409 `sdn_central_on_node`).
    #[test]
    fn ovn_centrals_do_not_leave() {
        let mut node: Typed<NodeSpec> = Resource::new(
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
        let me = NodeId(node.id);
        let mut sdn: orbivisor_types::sdn::Sdn = Resource::new(
            orbivisor_types::sdn::SDN_NAME,
            orbivisor_types::sdn::SdnSpec::default(),
        );
        check_sdn_leave(me, None, std::slice::from_ref(&node)).unwrap();
        check_sdn_leave(me, Some(&sdn), std::slice::from_ref(&node)).unwrap();
        sdn.status.centrals = vec![orbivisor_types::sdn::SdnCentral {
            node: node.id,
            address: "10.0.0.1".parse().unwrap(),
        }];
        let e = check_sdn_leave(me, Some(&sdn), std::slice::from_ref(&node)).unwrap_err();
        assert_eq!(e.code, "sdn_central_on_node");
        assert!(e.message.contains("sdn central remove n1"), "{e}");
        sdn.status.centrals.clear();
        node.status.sdn = Some(orbivisor_types::sdn::NodeSdn {
            central: Some(orbivisor_types::sdn::CentralHealth {
                nb: orbivisor_types::sdn::RaftRole::Follower,
                sb: orbivisor_types::sdn::RaftRole::Follower,
                northd_active: false,
            }),
            ..Default::default()
        });
        let e = check_sdn_leave(me, Some(&sdn), std::slice::from_ref(&node)).unwrap_err();
        assert!(e.message.contains("did not finish"), "{e}");
    }

    /// 경보 장부를 열지 못해도 opld는 메모리 장부로 시작한다(리뷰 1 #12).
    #[tokio::test]
    async fn an_unusable_alert_dir_falls_back_to_memory() {
        let dir = tempfile::tempdir().unwrap();
        // 디렉터리 자리에 파일이 있어 만들지 못한다.
        let blocked = dir.path().join("alerts");
        std::fs::write(&blocked, b"not a directory").unwrap();
        let book = open_alert_book(blocked.clone(), "n1".into()).await;
        assert_eq!(book.node(), "n1");
        assert!(book.active().is_empty());
        assert!(blocked.is_file());
    }
}
