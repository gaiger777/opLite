use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_driver::Hypervisor;
use orbivisor_driver::ceph::CephHost;
use orbivisor_peer::{GuestAgentSource, MetricsSource, Peers};
use orbivisor_reconciler::HaGuard;
use orbivisor_types::security_group::Cidr;
use uuid::Uuid;

use crate::audit::AuditLog;
use crate::auth::{Authorizer, RoleAuthorizer, Sessions};
use crate::health::RuntimeProbe;
use crate::limit::AttemptLimiter;
use crate::oidc::OidcCache;
use crate::placement_board::PlacementBoard;
use crate::power_fence::{Fencer, PowerFence};
use crate::vm_imports::ImportCredentials;

/// 모든 핸들러가 공유하는 노드의 상태.
pub struct AppState {
    pub cluster: Arc<Cluster>,
    /// 이 노드의 id
    pub node: Uuid,
    pub hv: Arc<dyn Hypervisor>,
    pub authorizer: Arc<dyn Authorizer>,
    /// 폴더·객체 권한의 평가 색인(계획 62). 스테이지 3 전까지는 경로가 부르지 않는다.
    pub authz: Arc<crate::authz::Authz>,
    /// 인벤토리 표(계획 83 — 폴더별 개수·내용·찾기가 읽는 변경 구독으로 고친 메모리 표)
    pub inventory: Arc<crate::inventory::Inventory>,
    /// 올린 이미지를 가져오기 전에 잠시 두는 디렉터리. 볼륨 풀과 같은 파일시스템이면 좋다.
    pub upload_dir: PathBuf,
    /// NFS 풀을 마운트하는 디렉터리(opld의 `{data_dir}/pools`). 다른 클러스터가 보내는 백업 파일을 받을
    /// 때 백업 풀의 경로를 정한다(`TaskRunnerConfig::mount_root`와 같다).
    pub mount_root: PathBuf,
    /// 다른 노드에서 도는 VM의 콘솔을 중계할 때 쓴다. 없으면 이 노드의 VM 콘솔만 연다.
    pub peers: Option<Arc<Peers>>,
    /// 세션 쿠키에 `Secure`를 붙인다(HTTPS로 서비스할 때).
    pub secure_cookies: bool,
    /// 믿는 프록시(opld `[api] trusted_proxies`). 이 주소에서 온 요청만 `X-Forwarded-For`·`-Host`·
    /// `-Proto`를 믿는다.
    pub trusted_proxies: Vec<Cidr>,
    pub(crate) sessions: Sessions,
    /// 로그인과 현재 비밀번호 확인의 실패 기록(노드마다 따로)
    pub(crate) attempts: AttemptLimiter,
    /// 이 노드에서 VM spec의 검증과 쓰기를 한 번에 하나씩 한다(MAC·볼륨 중복 확인이 경합하지 않게).
    /// 여러 노드에 걸친 경합은 나중에 클러스터 수준의 확인이 필요하다.
    pub(crate) vm_lock: tokio::sync::Mutex<()>,
    /// 이 노드가 받은 ESXi 가져오기의 자격 증명(메모리에만). 같은 노드의 Task 실행기와 나눠 쓴다.
    pub import_credentials: Arc<ImportCredentials>,
    /// 이 노드의 감사 로그. 기본은 꺼져 있다(opld가 연다).
    pub audit: Arc<AuditLog>,
    /// 이 노드의 키로 하는 서명(사용량 보고서 형식 2). 노드 키를 쓸 수 없으면 없다.
    pub node_signer: Option<Arc<orbivisor_types::audit_sign::LineSigner>>,
    /// 이 노드가 노드 사이 통신에서 지금 믿는 CA(PEM, 교체하는 동안은 둘)
    pub trusted_ca_pem: Option<String>,
    /// 이 노드의 지표(opld의 측정기 저장소). 없으면 지표 API가 이 노드를 `unsupported`로 보인다.
    pub metrics: Option<Arc<dyn MetricsSource>>,
    /// 이 노드 계량기의 열린 칸(계획 87-3 `ReadOpenUsage`와 같은 것 — 87-4 질의의 "지금 시간"). 없으면 이 노드의 열린 칸은 빠진다.
    pub open_usage: Option<Arc<dyn orbivisor_peer::OpenUsageSource>>,
    /// 이 노드의 흐름 보관과 분 칸(계획 89-5 `ReadFlows`와 같은 것 — 흐름 질의·경보 `flow_denied`). 없으면 이 노드의 흐름은 빠지고
    /// (`incomplete_nodes`) `flow_denied`는 값을 모른다.
    pub flows: Option<Arc<dyn orbivisor_peer::FlowSource>>,
    /// 이 노드의 경보 장부(계획 60, opld의 `{data_dir}/alerts`). 경보 엔진이 쓰고 API와 다른 노드(`ReadAlerts`)가 읽는다.
    /// 없으면(위트니스) 경보 API가 이 노드를 `unsupported`로 보인다.
    pub alerts: Option<crate::alerts::AlertBook>,
    /// 이 노드에서 도는 VM의 게스트 에이전트(opld의 게스트 정보 캐시, 계획 59). 없으면 게스트 정보 API가 이 노드의 VM을
    /// `unsupported`로 보인다.
    pub guest: Option<Arc<dyn GuestAgentSource>>,
    /// 이 노드 토폴로지의 지금 값(opld의 `/sys` 읽기, 계획 64 `ReadTopology`와 같은 것). 없으면(macOS·위트니스) 노드
    /// 토폴로지 응답의 `live`가 없다.
    pub topology: Option<Arc<dyn orbivisor_peer::TopologySource>>,
    /// 이 노드 하드웨어의 지금 값(opld 하드웨어 수집기의 캐시, 계획 82 `ReadHardware`와 같은 것). 없으면(macOS·위트니스)
    /// 노드 하드웨어 응답이 `live_missing: unsupported`다.
    pub hardware: Option<Arc<dyn orbivisor_peer::HardwareSource>>,
    /// 이 노드가 VM들의 쓰기를 보고 배운 것(계획 203 `ReadWriteWatch`와 같은 것)
    pub write_watch: Option<Arc<crate::WriteWatchBook>>,
    /// 이 노드의 실행 기록 읽기(계획 170-2 `ReadExecLog`와 같은 것). 없으면 리더가 이 노드의 기록을 확인하지 못한다.
    pub exec_log: Option<Arc<dyn orbivisor_peer::ExecLogSource>>,
    /// 이 노드의 journald 읽기(계획 138-1 `ReadLogs`와 같은 것). 없으면(macOS) 노드 로그가 409 `logs_unavailable`이다.
    pub node_logs: Option<Arc<dyn orbivisor_peer::NodeLogsSource>>,
    /// 이 노드에 설치된 OS 패키지의 이름(계획 199). dnf도 apt도 없는 노드에는 없다.
    pub os_packages: Option<Arc<dyn orbivisor_peer::OsPackagesSource>>,
    /// 로그 읽기의 사용자별 속도 제한(계획 138 — 노드·VM 로그가 함께)
    pub(crate) log_reads: crate::log_reads::LogReadLimiter,
    /// 화면 설정 쓰기의 사용자별 한도(계획 161)
    pub(crate) pref_writes: crate::log_reads::LogReadLimiter,
    /// 기록된 흐름을 읽는 출처(흐름 제안 셈 — 계획 89-6). opld가 [`crate::RecordedFlows`](노드 `flows.redb`·`ReadFlows`, 계획 89-5)를 넣는다. 없으면 제안
    /// 셈 Task가 실패한다(`flow_source_missing`).
    pub flow_source: Option<Arc<dyn crate::flow_suggestions::SuggestSource>>,
    /// 이 노드가 받은 흐름 제안 적용(계획 89-7 — 제안 id → 요청한 주체·고른 것, 적용 Task가 가져간다)
    pub(crate) flow_applies: crate::flow_apply::ApplyJobs,
    /// 시험 자리: 흐름 제안 적용 Task가 VM NIC를 쓰기 바로 앞(그 VM을 읽은 뒤)에 VM id로 부른다 — 시험이 그 사이 쓰기를 끼워
    /// `If-Match` 실패와 되돌림을 본다. 운영에서는 없다.
    pub flow_apply_hook: Option<crate::flow_apply::FlowApplyHook>,
    /// OIDC 영역의 discovery·JWKS(노드 메모리)
    pub(crate) oidc: OidcCache,
    /// 이 노드가 지금 받고 있는 백업 사본 파일(백업 id, 파일 이름). 같은 파일을 두 요청이 함께 쓰지 않게 한다.
    pub(crate) receiving_files: std::sync::Mutex<std::collections::HashSet<(Uuid, String)>>,
    /// 받는 백업 사본 파일의 본문 조각을 기다리는 시간(기본 60초). 넘으면 그 업로드를 끊는다.
    pub receive_idle_timeout: Duration,
    /// 이 노드의 HA 리스(펜싱이 꺼졌으면 없다). 헬스 체크가 본다.
    pub ha: Option<Arc<HaGuard>>,
    /// 실행기 확인(opld의 `Liveness`). 없으면 헬스 체크가 실행기를 보지 않는다.
    pub runtimes: Option<Arc<dyn RuntimeProbe>>,
    /// 노드 전원 끄기 펜싱의 실행기(`fence-test`, 리더의 끄기). 기본은 PATH의 `ipmitool`을 쓰는 [`Fencer`]다.
    pub fence: Arc<dyn PowerFence>,
    /// 전원 관리자(계획 93-6)가 노드 부하 기록을 읽는 길. 없으면 노드 사이 기록 읽기(`metrics_history::read_history`)다 —
    /// 시험이 가짜 기록을 넣는다.
    pub dpm_history: Option<crate::power_manager::DpmHistory>,
    /// DPM 설정의 "분" 하나(초, 기본 60). 여러 데몬 시험(`orbivisord` `[test] dpm_minute_secs`)이 끄기 사이·깨운 뒤 다시 끄기까지·자리
    /// 모자람 기억(5분)·부하 다시 읽기(5분)를 줄인다.
    pub dpm_minute_secs: u64,
    /// 전원 관리자의 부하 캐시와 추천 적용 잠금(리더 메모리)
    pub(crate) dpm: crate::power_manager::DpmMemory,
    /// 균형 조정기의 마지막 결과(리더일 때). 노드 사이 RPC(`ReadPlacement`)의 답과 같은 것을 쓴다.
    pub placement: Arc<PlacementBoard>,
    /// 리더에 점수용 부하를 묻지 못했을 때 다시 묻지 않는 끝(`score::scorer`)
    pub(crate) placement_backoff: std::sync::Mutex<Option<tokio::time::Instant>>,
    /// 추천 적용을 하나씩(다시 보기와 마이그레이션 만들기 사이에 다른 적용이 끼지 않게)
    pub(crate) placement_apply: tokio::sync::Mutex<()>,
    /// 이 노드에서 Ceph를 세우는 단계들(opld `[ceph]`, Task 실행기와 같은 것). 노드의 디스크 목록과 Ceph 상태
    /// 읽기가 쓴다. 없으면(위트니스) 이 노드에서 읽지 않는다.
    pub ceph: Option<Arc<CephHost>>,
    /// 이 노드에서 배열에 붙어 LUN을 읽는 일(계획 181, 노드 사이 RPC와 같은 것). 없으면(위트니스·시험) 훑어보지 않는다.
    pub san: Option<Arc<dyn orbivisor_peer::SanSource>>,
    /// Ceph 상태(`GET /ceph/status`)를 다시 읽지 않고 돌려주는 시간(opld `[ceph] status_cache_secs`)
    pub ceph_status_ttl: Duration,
    /// 마지막으로 읽은 Ceph 상태
    pub(crate) ceph_status: crate::ceph::CephStatusCache,
    /// OVN에 붙는 방법(리더 OvnSync와 같은 것, 계획 65). 네트워크 주소 목록의 논리 포트 상태를 읽는다. 없으면(위트니스·
    /// 시험) 읽지 않는다.
    pub ovn: Option<crate::ovn_sync::OvnSyncConfig>,
    /// 지표를 watch 연결에 싣는 구독 합치기(계획 100-3)
    pub(crate) metrics_router: Arc<crate::metrics_stream::MetricsRouter>,
    /// 클러스터 지표 모으기(`GET /metrics/cluster`)의 10초 캐시. 조건마다 모으기는 한 번만 돈다.
    pub(crate) digest_cache: std::sync::Mutex<crate::metrics_history::DigestCache>,
    /// 흐름 질의(`GET /flows`, 계획 89-5)의 10초 캐시
    pub(crate) flows_cache: crate::flows::FlowsCache,
    /// 용량 예측(`GET /forecast`, 계획 81)의 15분 캐시. 조건마다 계산은 한 번만 돈다.
    pub(crate) forecast_cache: std::sync::Mutex<crate::forecast::ForecastCache>,
    /// Prometheus 끝점(`GET /metrics`)의 5초 캐시
    pub(crate) prometheus_cache: crate::prometheus::PrometheusCache,
    /// 이 노드의 파일 복원 세션(계획 69 — 세션 Task·API·노드 사이 RPC가 함께 쓴다). 기본은 세션을 돌리지 않는 노드다.
    pub file_restore: Arc<crate::file_restore::FileRestoreSessions>,
    /// 이 노드의 공개 백업 API 세션(계획 113 — 세션 Task와 데이터 평면이 함께 쓴다)
    pub backup_api: Arc<crate::backup_api::BackupApiSessions>,
    /// 노드 설정 `[vmware]`(계획 72 — 선택 VDDK 길의 nbdkit·라이브러리 자리)
    pub vmware: crate::vmware::VmwareNodeConfig,
    /// 원본별 vSphere 세션(5분)·인벤토리(60초) 캐시(계획 72 §7.1·§8.2 — 이 노드의 API가 쓴다)
    pub vmware_cache: Arc<crate::vmware_sources::VsphereCache>,
    /// 이 노드가 세운 선언형 적용 계획(계획 73 §8.3 — 30분, 적용 Task가 가져간다)
    pub(crate) plans: crate::declarative::Plans,
    /// 묶음 만들기 계획(계획 124 — Task가 가져감)
    pub(crate) vm_batches: crate::vm_batches::Batches,
    /// 이 노드의 ACME 설정(계획 73 — 키 디렉터리·DNS 확인 서버·만료 경보가 볼 인증서)
    pub acme: crate::acme::AcmeNodeConfig,
    /// 운영자 대시보드 두 읽기(`/topology/physical`·`/capacity`, 계획 75)의 마지막 결과
    pub(crate) dashboard: crate::dashboard::DashboardCache,
    /// 이 API 노드에서 동시에 도는 `POST /simulate`의 자리(계획 81)
    pub(crate) simulations: Arc<tokio::sync::Semaphore>,
    /// 오버커밋 미리 보기(`POST /overcommit/preview`, 계획 86 리뷰 I3)의 짧은 캐시와 주체별 하나씩
    pub(crate) overcommit_previews: crate::overcommit_api::PreviewCache,
    /// 이 노드의 조각 업로드(계획 77-8 — 쓰는 중인 업로드와 버려진 업로드 정리)
    pub(crate) uploads: crate::uploads::Uploads,
    /// AI 운영 도우미(계획 84 — 도구가 부를 라우터, 이 노드가 집인 대화·사용량 파일 `{data_dir}/ai`). 기본 자리는 올린
    /// 이미지 디렉터리 옆의 `ai`(opld의 `{data_dir}/uploads` → `{data_dir}/ai`)다. 노드 사이 서버와 같은 것을 써야 한다.
    pub ai: Arc<crate::ai::service::AiService>,
    /// fleet 캐시(계획 90-2 — 리더면 원격들의 요약·인벤토리, 리더가 아니면 `ReadFleet` 답 5초 캐시). 노드 사이 서버의
    /// `FleetCacheSource`와 같은 것을 써야 한다.
    pub fleet: Arc<crate::fleet_collector::FleetCache>,
    /// 클러스터 사이 옮기기 통로의 받는 끝(계획 90-6 — 받는 소켓 `{run_dir}/fleet-in/…`·예약마다 연결 상한). 노드 사이 서버의
    /// `FleetTunnel`과 같은 것을 써야 한다. 기본 자리는 올린 이미지 디렉터리 옆의 `run`(opld는 드라이버의 `run_dir`을 넣는다).
    pub fleet_tunnels: Arc<crate::fleet_tunnel::FleetTunnels>,
    /// 이 노드의 마이그레이션 받기(계획 90-7 — opld의 `IncomingMigrations`, 노드 사이 서버와 같은 것). 클러스터 사이 예약의
    /// 대상 노드가 이 노드면 받는 쪽 API가 노드 사이 RPC 대신 바로 부른다. 없으면 `peers`로 부른다.
    pub fleet_receiver: Option<Arc<dyn orbivisor_peer::MigrationReceiver>>,
    /// 이 노드의 디스크 암호화 KEK(계획 103 — opld의 `{state_dir}/keys`, 노드 사이 서버의 `KekFetch`와 같은 것). 기본 자리는
    /// 올린 이미지 디렉터리 옆의 `keys`다.
    pub keys: Arc<crate::key_ring::KeyRing>,
    /// 스마트 PDU(계획 123): PDU별 자물쇠·시험 속도 제한·리더의 마지막 읽기
    pub pdu: Arc<crate::pdu::PduMemory>,
    /// 이 노드의 포트 미러링이 보낸 양(계획 183 — 지표)
    pub mirrors: Arc<crate::port_mirrors::MirrorTotals>,
    /// 노드 2대 자동 넘겨받기(계획 142 — opld가 띄운다). 없으면 `GET /cluster/failover`는 `off`다.
    pub failover: Option<Arc<crate::failover::Failover>>,
    /// 권고 파일 서명 확인 키(계획 143-5b): 기본은 빌드에 박은 릴리스 키, opld는 `[security] advisory_public_key`가 있으면 그것.
    /// 없으면 `POST /advisories`가 409다.
    pub advisory_key: Option<[u8; 32]>,
    /// 이 노드가 가진 업데이트 묶음 파일(계획 152 — 올린 이미지 디렉터리 옆의 `updates`). Task·노드 사이 서버와 같은 것을 쓴다.
    pub update_bundles: Arc<crate::update_bundles::BundleFiles>,
}

impl AppState {
    pub fn new(
        cluster: Arc<Cluster>,
        node: Uuid,
        hv: Arc<dyn Hypervisor>,
        upload_dir: PathBuf,
    ) -> Self {
        let ai = Arc::new(crate::ai::service::AiService::new(
            upload_dir.with_file_name("ai"),
        ));
        let fleet_tunnels = Arc::new(crate::fleet_tunnel::FleetTunnels::new(
            cluster.clone(),
            node,
            upload_dir.with_file_name("run"),
        ));
        let keys = Arc::new(crate::key_ring::KeyRing::open(
            upload_dir.with_file_name("keys"),
        ));
        let update_bundles = Arc::new(crate::update_bundles::BundleFiles::new(
            cluster.clone(),
            upload_dir.with_file_name("updates"),
        ));
        Self {
            update_bundles,
            keys,
            pdu: Arc::default(),
            mirrors: Arc::default(),
            authz: Arc::new(crate::authz::Authz::new(cluster.clone())),
            inventory: Arc::new(crate::inventory::Inventory::new(cluster.clone())),
            cluster,
            node,
            hv,
            authorizer: Arc::new(RoleAuthorizer),
            upload_dir,
            mount_root: PathBuf::new(),
            peers: None,
            secure_cookies: false,
            trusted_proxies: Vec::new(),
            sessions: Sessions::default(),
            attempts: AttemptLimiter::default(),
            vm_lock: tokio::sync::Mutex::new(()),
            import_credentials: Arc::default(),
            audit: Arc::new(AuditLog::disabled()),
            node_signer: None,
            trusted_ca_pem: None,
            metrics: None,
            metrics_router: Arc::default(),
            open_usage: None,
            flows: None,
            alerts: None,
            guest: None,
            topology: None,
            hardware: None,
            write_watch: None,
            exec_log: None,
            node_logs: None,
            os_packages: None,
            log_reads: Default::default(),
            pref_writes: Default::default(),
            flow_source: None,
            oidc: OidcCache::default(),
            receiving_files: Default::default(),
            receive_idle_timeout: Duration::from_secs(60),
            ha: None,
            runtimes: None,
            fence: Arc::new(Fencer::default()),
            dpm_history: None,
            dpm_minute_secs: 60,
            dpm: Default::default(),
            placement: Arc::default(),
            placement_backoff: Default::default(),
            placement_apply: Default::default(),
            ceph: None,
            san: None,
            ceph_status_ttl: Duration::from_secs(5),
            ceph_status: Default::default(),
            ovn: None,
            digest_cache: Default::default(),
            flows_cache: Default::default(),
            forecast_cache: Default::default(),
            prometheus_cache: Default::default(),
            file_restore: Arc::default(),
            backup_api: Arc::default(),
            vmware: Default::default(),
            vmware_cache: Default::default(),
            plans: Default::default(),
            vm_batches: Default::default(),
            flow_applies: Default::default(),
            flow_apply_hook: None,
            acme: Default::default(),
            dashboard: Default::default(),
            simulations: Arc::new(tokio::sync::Semaphore::new(
                crate::simulate_api::CONCURRENCY,
            )),
            uploads: Default::default(),
            overcommit_previews: Default::default(),
            ai,
            fleet: Arc::default(),
            fleet_tunnels,
            fleet_receiver: None,
            failover: None,
            advisory_key: orbivisor_types::advisory::release_key(),
        }
    }
}
