//! 실제 gRPC(mTLS)로 이은 두 노드: 한 노드의 API로 다른 노드에 VM을 띄우고 콘솔을 중계한다.
//! 라이브 마이그레이션(Mock 하이퍼바이저): 성공, 확정 전 실패의 되돌리기(HA VM 포함), 공유 디스크의 잠금 바꾸기,
//! 로컬 디스크 복사(대상에 만들기, 볼륨 기록 옮기기, 원본 지우기, 실패 때 대상 사본 지우기, 되돌아오는 VM).
//! 노드 비우기: VM을 다른 노드로 옮기고(들어오던 VM도, 로컬 디스크 VM은 디스크를 복사해) 스냅샷이 있는 로컬
//! 디스크 VM은 남기며, 유지보수가 끝나면 멈춘다.
//! 감사 로그: 한 노드의 `GET /audit`가 두 노드의 항목을 합치고, 닿지 않는 노드를 알린다.
//! 지표: 한 노드의 지표 API가 다른 노드의 지표를 읽고, 지표를 모르는 노드와 닿지 않는 노드를 알린다.
//! OIDC: 한 노드에서 시작한 로그인을 다른 노드가 끝낸다(상태 쿠키의 키는 클러스터 CA 키에서).
//! 최적 배치: 리더가 아닌 노드의 API가 리더의 노드 부하를 노드 사이 RPC로 읽어 보이고 VM을 놓는다.
//! fleet(계획 90-2): 리더가 아닌 노드의 `GET /fleet`·찾기가 리더의 fleet 캐시를 `ReadFleet`으로 읽는다.
//! 클러스터 사이 옮기기 통로(계획 90-6): 대상 노드가 아닌 API 노드가 받은 통로를 `FleetTunnel`로 대상 노드의 받는 소켓에 넘긴다.
//! 게스트 에이전트: 한 노드의 API가 다른 노드에서 도는 VM의 게스트 정보를 읽고 비밀번호를 설정한다.
//! 파일 복원(계획 69): 한 노드의 API가 다른 노드의 세션을 열고 보고 내려받고(흐름을 끊으면 에이전트 흐름이 취소됨) 닫는다.
//! AI 도우미(계획 84): 집이 아닌 노드로 대화·흐름·승인, egress 노드로 넘기기 — 세 노드(받은 노드·집·셋째)도 하나(계획 84-9).
//! 세션: 한 노드에서 만든 로그인 세션을 다른 노드가 받고, 로그아웃이 두 노드에 반영된다. 정족수가 없으면
//! 로그인 세션을 그 노드 메모리에 둔다.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use orbivisor_api::{
    AppState, AuditConfig, AuditLog, Balancer, BalancerConfig, CephPeerSource, IncomingConfig,
    IncomingMigrations, PlacementBoard, PlacementStatusSource, TaskRunner, UefiVarsFetcher,
    hash_password,
};
use orbivisor_cluster::types::{LeaderRequest, NodeId, OrbNode};
use orbivisor_cluster::{Cluster, ClusterConfig};
use orbivisor_driver::ceph::{CephHost, CephOptions, CephPaths, CmdOutput, FakeRunner};
use orbivisor_driver::mock::MOCK_MIRROR_BYTES;
use orbivisor_driver::{
    DriverError, Hypervisor, MigrateTarget, MirrorTarget, MockHypervisor, RuntimeStatus, Storage,
    uefi_vars_path,
};
use orbivisor_peer::pki::{ClusterCa, NodeTls, node_key_and_csr};
use orbivisor_peer::{GrpcNetwork, HistoryError, MetricsReply, MetricsSource, PeerService, Peers};
use orbivisor_reconciler::ha::LeaseRenewer;
use orbivisor_reconciler::{FirmwareFetcher, HaConfig, HaGuard, Reconciler};
use orbivisor_types::auth::{Role, SessionSpec, UserSpec};
use orbivisor_types::disk_key::Kek;
use orbivisor_types::metrics::{
    Cf as HistoryCf, HistoryQuery, HistoryReply, HistoryScope, MetricsQuery, MetricsScope,
    NodeSample, NodeSeries, Tier, TopVm, VmSample, VmSeries,
};
use orbivisor_types::node::{
    FEATURES, Fencing, NodeHa, NodeHotplug, NodeSpec, NodeStatus, PoolState,
};
use orbivisor_types::placement::{LoadSummary, PlacementRule, PlacementRuleSpec, RuleKind, VmLoad};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{
    PoolBackend, StoragePool, StoragePoolSpec, Volume, VolumePhase, VolumeSpec,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{Arch, DiskMove, PowerState, VmPhase, VmSpec};
use reqwest::StatusCode;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use uuid::Uuid;

use common::{
    ADMIN_PASSWORD, FakeStorage, MOUNT_ROOT, WAIT, login_at, mark_pool_ready, reconciler_config,
    runner_config, vm_request,
};

/// 받는 노드가 마이그레이션을 받는 포트 범위. Mock 하이퍼바이저는 첫 포트를 연다.
const MIGRATION_PORTS: std::ops::RangeInclusive<u16> = 61000..=61009;

struct Node {
    id: Uuid,
    /// Node 리소스와 감사 로그의 노드 이름
    name: String,
    addr: String,
    cluster: Arc<Cluster>,
    peers: Arc<Peers>,
    hv: Arc<MockHypervisor>,
    /// 볼륨 호출을 적는 저장소(reconciler, Task 실행기, 마이그레이션 받기가 함께 쓴다)
    storage: Arc<FakeStorage>,
    tls: NodeTls,
    listener: Option<TcpListener>,
    /// 감사 로그를 끈 노드(opld의 `[audit] enabled = false`)
    audit_off: bool,
    /// 지표 소스가 없는 노드(지표를 모르는 옛 노드처럼)
    metrics_off: bool,
    /// 최적 배치 상태 소스가 없는 노드(`ReadPlacement`를 모르는 옛 노드처럼)
    placement_off: bool,
    /// 이 노드의 최적 배치 상태 소스가 받은 물음 수
    placement_calls: Arc<std::sync::atomic::AtomicUsize>,
    /// 참이면 이 노드의 최적 배치 상태 소스가 실패한다(답하지 못하는 리더).
    placement_fail: Arc<std::sync::atomic::AtomicBool>,
    /// 노드 간 서버를 멈춘다.
    peer_stop: Option<tokio::sync::oneshot::Sender<()>>,
    peer_server: Option<tokio::task::JoinHandle<()>>,
    base: String,
    /// reconciler의 HA guard. None이면 펜싱이 꺼진 노드다.
    ha: Option<Arc<HaGuard>>,
    reconciler: Option<Reconciler>,
    runner: Option<TaskRunner>,
    /// Task 실행기를 다시 띄울 때 쓰는 설정
    runner_config: Option<orbivisor_api::TaskRunnerConfig>,
    /// API 서버의 상태(반복 작업을 띄울 때 쓴다)
    state: Option<Arc<AppState>>,
    /// 이 노드의 Ceph 단계가 부르는 명령을 받는 가짜 실행기(API와 노드 간 서버가 같은 단계를 쓴다)
    ceph: Arc<FakeRunner>,
    /// 이 노드의 게스트 에이전트 소스(API와 노드 간 서버가 같은 것을 쓴다)
    guest: Arc<NodeGuest>,
    /// 이 노드의 파일 복원 세션 등록부(도우미 이미지가 있는 노드 — API·노드 간 서버·Task 실행기가 함께 쓴다)
    file_sessions: Arc<orbivisor_api::FileRestoreSessions>,
    /// 이 노드의 AI 도우미(계획 84 — API와 노드 간 서버가 함께 쓴다)
    ai: Arc<orbivisor_api::ai::service::AiService>,
    /// Task 실행기가 부른 계량기의 마지막 읽기(계획 87-3)
    meter: Arc<MeterReads>,
    /// 이 노드 계량기의 열린 칸(계획 87-4 — API와 노드 간 서버가 같은 것을 읽는다)
    open_usage: Arc<FakeOpenUsage>,
    /// 이 노드의 흐름 보관(계획 89-5 — API와 노드 간 서버가 같은 것을 읽는다)
    flows: Arc<common::flows::FakeFlows>,
    /// 클러스터 사이 옮기기 통로의 받는 끝(계획 90-6 — API와 노드 간 서버가 함께 쓴다). 받는 소켓은 짧은 `_tunnel_dir`에.
    tunnels: Arc<orbivisor_api::FleetTunnels>,
    _tunnel_dir: TempDir,
    /// 이 노드에 꽂힌 가짜 USB 장치(계획 187)
    usb_device: Arc<common::usb::FakeUsbHost>,
    usb: Option<Arc<orbivisor_api::usb_agent::UsbAgent>>,
    /// 업데이트 묶음을 까는 가짜 rpm·systemd(계획 152)
    apt: common::fake_apt::FakeApt,
}

/// 계량기의 열린 칸(아직 장부에 넣지 않은 시간 칸)
#[derive(Default)]
struct FakeOpenUsage(std::sync::Mutex<Vec<orbivisor_types::metering::UsageSlot>>);

impl orbivisor_peer::OpenUsageSource for FakeOpenUsage {
    fn open_usage(&self, vms: &[Uuid]) -> Vec<orbivisor_types::metering::UsageSlot> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|s| vms.is_empty() || vms.contains(&s.vm))
            .cloned()
            .collect()
    }
}

/// 계량기의 마지막 읽기를 부른 VM과 그때의 QEMU 상태(계획 87-3)
struct MeterReads {
    hv: Arc<MockHypervisor>,
    seen: std::sync::Mutex<Vec<(Uuid, Option<RuntimeStatus>)>>,
}

#[async_trait::async_trait]
impl orbivisor_driver::FinalRead for MeterReads {
    async fn final_read(&self, id: Uuid) {
        let status = self.hv.inspect(id).await.ok().flatten().map(|s| s.status);
        self.seen.lock().unwrap().push((id, status));
    }
}

impl Node {
    async fn open(ca: &ClusterCa, root: &TempDir, name: &str) -> Node {
        let id = Uuid::now_v7();
        let (key_pem, csr) = node_key_and_csr().unwrap();
        let tls = NodeTls {
            ca_pem: ca.cert_pem.clone(),
            cert_pem: ca.sign_node(&csr, id, &["127.0.0.1".into()]).unwrap(),
            key_pem,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let peers = Arc::new(Peers::new(&tls));
        let mut config = ClusterConfig::new(NodeId(id), root.path().join(id.to_string()));
        // 테스트가 동시에 많이 돌면 첫 선거가 몇 초씩 걸린다.
        config.write_timeout = Duration::from_secs(30);
        config.raft = openraft::Config {
            heartbeat_interval: 50,
            election_timeout_min: 1000,
            election_timeout_max: 2000,
            ..Default::default()
        };
        let cluster = Arc::new(
            Cluster::open(config, GrpcNetwork::new(peers.clone()))
                .await
                .unwrap()
                .with_forwarder(peers.clone()),
        );
        let hv = Arc::new(MockHypervisor::default());
        // 유닉스 소켓 경로 길이 한도(macOS 104바이트) 안의 짧은 자리
        let tunnel_dir = tempfile::Builder::new()
            .prefix("oft")
            .tempdir_in("/tmp")
            .unwrap();
        let tunnels = Arc::new(orbivisor_api::FleetTunnels::new(
            cluster.clone(),
            id,
            tunnel_dir.path().to_path_buf(),
        ));
        Node {
            tunnels,
            _tunnel_dir: tunnel_dir,
            apt: common::fake_apt::FakeApt::new(),
            usb_device: Arc::new(common::usb::FakeUsbHost::new().await),
            usb: None,
            id,
            name: name.into(),
            addr,
            cluster,
            peers,
            hv: hv.clone(),
            storage: Arc::new(FakeStorage::default()),
            tls,
            listener: Some(listener),
            audit_off: false,
            metrics_off: false,
            placement_off: false,
            placement_calls: Arc::default(),
            placement_fail: Arc::default(),
            peer_stop: None,
            peer_server: None,
            base: String::new(),
            ha: None,
            reconciler: None,
            runner: None,
            runner_config: None,
            state: None,
            ceph: Arc::new(FakeRunner::new()),
            guest: Arc::new(NodeGuest {
                hostname: format!("{name}-guest"),
                passwords: Default::default(),
                hv: hv.clone(),
            }),
            ai: Arc::new(orbivisor_api::ai::service::AiService::new(
                root.path().join(format!("{id}-ai")),
            )),
            meter: Arc::new(MeterReads {
                hv: hv.clone(),
                seen: Default::default(),
            }),
            open_usage: Arc::default(),
            flows: Arc::default(),
            file_sessions: {
                let dir = root.path().join(format!("{id}-fr"));
                let state = common::file_restore::node_state(
                    &dir,
                    4,
                    Duration::from_secs(600),
                    Duration::from_secs(3600),
                );
                common::file_restore::sessions(&dir, Some(state))
            },
        }
    }

    /// 노드 간 서버(마이그레이션 받기 포함), reconciler, Task 실행기, API 서버(HTTP)를 띄운다.
    async fn serve(&mut self, root: &TempDir) {
        let hv: Arc<dyn Hypervisor> = self.hv.clone();
        let storage: Arc<dyn Storage> = self.storage.clone();
        let work = root.path().join(format!("{}-work", self.id));
        let usb = orbivisor_api::usb_agent::UsbAgent::new(
            self.cluster.clone(),
            hv.clone(),
            self.peers.clone(),
            self.usb_device.clone(),
        );
        self.usb = Some(usb.clone());
        let incoming = IncomingMigrations::new(
            self.cluster.clone(),
            hv.clone(),
            IncomingConfig {
                node: self.id,
                mount_root: MOUNT_ROOT.into(),
                storage: storage.clone(),
                listen_host: "127.0.0.1".into(),
                ports: MIGRATION_PORTS,
                // Task 실행기(`runner_config`)와 같다.
                migration_disks: work.join("migration-disks"),
                keys: None,
            },
        )
        // 다른 클러스터에서 옮겨 오는 VM의 받는 소켓(계획 90-7 — 통로와 같은 뿌리)
        .with_fleet_in(self._tunnel_dir.path().join("fleet-in"))
        .with_usb(usb.clone());
        // opld처럼 API와 노드 간 서버가 같은 감사 로그를 쓴다.
        let audit = Arc::new(if self.audit_off {
            AuditLog::disabled()
        } else {
            AuditLog::open(AuditConfig {
                dir: work.join("audit"),
                node: self.name.clone(),
                max_file_size: 1 << 20,
                max_files: 2,
            })
            .unwrap()
        });
        // opld처럼 API와 노드 간 서버가 같은 지표 저장소를 읽는다.
        let metrics: Option<Arc<dyn MetricsSource>> = (!self.metrics_off).then(|| {
            // 두 노드의 VM 점 시각이 엇갈려야 합친 뒤의 정렬이 보인다.
            let vm_times = if self.name == "node1" {
                vec![1_000, 3_000]
            } else {
                vec![2_000]
            };
            Arc::new(FakeMetrics {
                node: self.id,
                vm_times,
            }) as Arc<dyn MetricsSource>
        });
        // opld처럼 API와 노드 간 서버가 같은 Ceph 단계를 쓴다.
        let ceph = Arc::new(CephHost::new(
            self.ceph.clone(),
            CephPaths {
                etc_ceph: work.join("etc/ceph"),
                var_lib_ceph: work.join("var/lib/ceph"),
                client_dir: work.join("etc/orbivisor/ceph"),
                by_id: work.join("dev/disk/by-id"),
                yum_repos: work.join("etc/yum.repos.d"),
            },
            CephOptions::default(),
        ));
        // opld처럼 API·노드 간 서버·Task 실행기가 같은 업데이트 묶음 자리를 쓴다(계획 152).
        let bundles = Arc::new(orbivisor_api::BundleFiles::new(
            self.cluster.clone(),
            work.join("updates"),
        ));
        // opld처럼 API와 노드 간 서버가 같은 키 고리를 쓴다.
        let keys = Arc::new(orbivisor_api::key_ring::KeyRing::open(work.join("keys")));
        let mut service = PeerService::new(self.cluster.clone(), Some(hv.clone()))
            .with_keks(keys.clone())
            .with_migrations(Arc::new(incoming))
            .with_uefi_vars(work.join("state"))
            .with_audit(audit.clone())
            .with_guest_agent(self.guest.clone())
            .with_file_restore(self.file_sessions.clone())
            .with_ai(self.ai.clone())
            .with_exports(Arc::new(orbivisor_api::ExportFiles {
                cluster: self.cluster.clone(),
                mount_root: MOUNT_ROOT.into(),
            }))
            .with_state_backups(Arc::new(orbivisor_api::StateBackupFiles {
                cluster: self.cluster.clone(),
                mount_root: MOUNT_ROOT.into(),
            }))
            .with_update_bundles(bundles.clone())
            .with_ceph(Arc::new(CephPeerSource::new(
                self.cluster.clone(),
                self.id,
                ceph.clone(),
            )));
        if let Some(metrics) = &metrics {
            service = service.with_metrics(metrics.clone());
        }
        service = service.with_open_usage(self.open_usage.clone());
        service = service.with_flows(self.flows.clone());
        service = service.with_usb(usb.clone());
        service = service.with_fleet_tunnels(self.tunnels.clone());
        // opld처럼 API와 노드 간 서버가 같은 게시판을 읽는다.
        let board = Arc::new(PlacementBoard::default());
        if !self.placement_off {
            service = service.with_placement(Arc::new(CountingPlacement {
                inner: PlacementStatusSource::new(self.cluster.clone(), board.clone()),
                calls: self.placement_calls.clone(),
                fail: self.placement_fail.clone(),
            }));
        }
        // opld처럼 API와 노드 간 서버가 같은 fleet 캐시를 읽는다(계획 90-2).
        let fleet = Arc::new(orbivisor_api::FleetCache::default());
        service = service.with_fleet(Arc::new(orbivisor_api::FleetCacheSource::new(
            self.cluster.clone(),
            fleet.clone(),
        )));
        let listener = self.listener.take().unwrap();
        let tls = self.tls.clone();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        self.peer_stop = Some(stop);
        self.peer_server = Some(tokio::spawn(async move {
            orbivisor_peer::serve(listener, &tls, service, async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
        }));
        // UEFI 변수 파일을 가진 노드에서 받아 온다(opld처럼 reconciler와 Task 실행기가 함께 쓴다).
        // 시험의 변수 파일은 모두 템플릿과 같은 6바이트다.
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(template(root, self), b"vars 0").unwrap();
        let firmware: Arc<dyn FirmwareFetcher> = Arc::new(UefiVarsFetcher::new(
            self.cluster.clone(),
            self.peers.clone(),
            work.join("state"),
            template(root, self),
        ));
        let mut reconciler_config = reconciler_config(self.id);
        reconciler_config.storage = storage.clone();
        reconciler_config.firmware = Some(firmware.clone());
        reconciler_config.ha = self.ha.clone();
        let reconciler = Reconciler::spawn(self.cluster.clone(), hv.clone(), reconciler_config);
        let mut state = AppState::new(
            self.cluster.clone(),
            self.id,
            hv.clone(),
            work.join("uploads"),
        );
        // opld처럼 API와 노드 간 서버가 같은 AI 도우미를 쓴다(대화 파일은 `work/ai`).
        state.ai = self.ai.clone();
        state.peers = Some(self.peers.clone());
        state.keys = keys;
        state.audit = audit;
        state.metrics = metrics;
        state.open_usage = Some(self.open_usage.clone());
        state.flows = Some(self.flows.clone());
        state.guest = Some(self.guest.clone());
        state.file_restore = self.file_sessions.clone();
        state.placement = board;
        state.fleet = fleet;
        state.update_bundles = bundles.clone();
        state.advisory_key = Some(common::bundle::public());
        state.fleet_tunnels = self.tunnels.clone();
        state.ceph = Some(ceph);
        let state = Arc::new(state);
        self.state = Some(state.clone());
        let mut config = runner_config(self.id, &work);
        config.peers = Some(self.peers.clone());
        config.firmware = Some(firmware);
        // opld처럼 노드 비우기 Task가 API 상태를 쓴다.
        config.api = Some(state.clone());
        config.final_read = Some(self.meter.clone());
        config.usb = Some(usb);
        config.bundles = Some(common::bundle::installer(
            &self.apt,
            bundles,
            Some(self.peers.clone()),
        ));
        self.reconciler = Some(reconciler);
        self.runner_config = Some(config);
        self.start_runner().await;
        let api = TcpListener::bind("127.0.0.1:0").await.unwrap();
        self.base = format!("http://{}", api.local_addr().unwrap());
        let app = orbivisor_api::router(state);
        tokio::spawn(async move { axum::serve(api, app).await.unwrap() });
    }

    /// Task 실행기를 멈춘다(opld가 내려간 것처럼 실행 중인 Task도 멈춘다).
    async fn stop_runner(&mut self) {
        self.runner.take().unwrap().shutdown().await;
    }

    /// Task 실행기를 (다시) 띄운다. 시작할 때 남은 마이그레이션을 정리한다.
    async fn start_runner(&mut self) {
        self.runner = Some(
            TaskRunner::spawn(
                self.cluster.clone(),
                self.storage.clone(),
                self.hv.clone(),
                self.reconciler.as_ref().unwrap().handle(),
                self.runner_config.clone().unwrap(),
            )
            .await,
        );
    }
}

/// 두 노드를 띄워 클러스터를 만들고 Node 리소스와 관리자를 채운다. 노드 간 서버가 먼저 떠야
/// 선거가 끝나므로 서버부터 띄운다.
async fn two_nodes() -> (TempDir, Node, Node) {
    two_nodes_with(None, true, true, true).await
}

/// `ha`가 있으면 A의 reconciler에 넣고 두 노드를 HA 가능 노드(`process`)로 등록한다.
/// `b_audit`가 거짓이면 B는 감사 로그를 끈 노드, `b_metrics`가 거짓이면 지표 소스가 없는 노드다. `placement`가 거짓이면
/// 두 노드 모두 최적 배치 상태 소스가 없다.
async fn two_nodes_with(
    ha: Option<Arc<HaGuard>>,
    b_audit: bool,
    b_metrics: bool,
    placement: bool,
) -> (TempDir, Node, Node) {
    let ca = ClusterCa::generate("test").unwrap();
    let root = TempDir::new().unwrap();
    let mut a = Node::open(&ca, &root, "node1").await;
    let mut b = Node::open(&ca, &root, "node2").await;
    let node_ha = ha.as_ref().map(|_| NodeHa {
        fencing: Fencing::Process,
        recover_after_secs: 60,
        fence_after_secs: None,
    });
    a.ha = ha;
    b.audit_off = !b_audit;
    b.metrics_off = !b_metrics;
    a.placement_off = !placement;
    b.placement_off = !placement;
    a.serve(&root).await;
    b.serve(&root).await;
    let members = BTreeMap::from([
        (NodeId(a.id), OrbNode::single(&a.addr)),
        (NodeId(b.id), OrbNode::single(&b.addr)),
    ]);
    a.cluster.initialize(members).await.unwrap();
    for node in [&a, &b] {
        // 리더가 뽑힐 때까지 쓰기가 기다린다.
        a.cluster
            .create(&node_resource(node, node_ha))
            .await
            .unwrap();
    }
    let admin = Resource::new(
        "admin",
        UserSpec {
            password_hash: hash_password(ADMIN_PASSWORD.into()).await.unwrap(),
            role: Role::Admin,
            session_epoch: 0,
            realm: None,
            subject: None,
            external_groups: vec![],
            password: Default::default(),
            scim: None,
        },
    );
    a.cluster.create(&admin).await.unwrap();
    (root, a, b)
}

/// TPM을 잃어 풀지 못하는 봉인 파일은 지금 쓰는 곳이 없는 키라도 다른 노드에게 다시 받아 바꾼다(계획 172의 남은 것 — 실험실에서
/// 쓰지 않는 디스크 암호화 키가 죽은 `.cred`로 남았다).
#[tokio::test]
async fn a_sealed_key_nobody_uses_is_fetched_again() {
    let ca = ClusterCa::generate("test").unwrap();
    let root = TempDir::new().unwrap();
    let mut a = Node::open(&ca, &root, "node1").await;
    let mut b = Node::open(&ca, &root, "node2").await;
    let (kek, lost) = (Kek::generate(), Kek::generate().id());
    let keys = root.path().join(format!("{}-work", b.id)).join("keys");
    std::fs::create_dir_all(&keys).unwrap();
    for id in [&kek.id(), &lost] {
        std::fs::write(keys.join(format!("{id}.cred")), "sealed by a lost TPM").unwrap();
    }
    a.serve(&root).await;
    b.serve(&root).await;
    let members = [&a, &b].map(|n| (NodeId(n.id), OrbNode::single(&n.addr)));
    a.cluster.initialize(members.into()).await.unwrap();
    for node in [&a, &b] {
        a.cluster.create(&node_resource(node, None)).await.unwrap();
    }
    let id = a.state.as_ref().unwrap().keys.store(&kek).unwrap();
    let state = b.state.as_ref().unwrap();
    for _ in 0..50 {
        orbivisor_api::key_ring::sync_once(state).await;
        if state.keys.get(&id).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(keys.join(format!("{id}.key")).exists());
    assert!(!keys.join(format!("{id}.cred")).exists());
    // 아무도 갖지 않은 키의 파일은 지우지 않는다(그 TPM이 돌아올 수 있다).
    assert!(keys.join(format!("{lost}.cred")).exists());
}

/// 세 노드 클러스터(계획 84-9 — AI 도우미의 "받은 노드·집 노드·셋째 노드"가 모두 다른 경우). 두 노드와 같은 준비다.
async fn three_nodes() -> (TempDir, Node, Node, Node) {
    let ca = ClusterCa::generate("test").unwrap();
    let root = TempDir::new().unwrap();
    let mut nodes = Vec::new();
    for name in ["node1", "node2", "node3"] {
        let mut node = Node::open(&ca, &root, name).await;
        node.serve(&root).await;
        nodes.push(node);
    }
    let members = nodes
        .iter()
        .map(|n| (NodeId(n.id), OrbNode::single(&n.addr)))
        .collect::<BTreeMap<_, _>>();
    nodes[0].cluster.initialize(members).await.unwrap();
    for node in &nodes {
        nodes[0]
            .cluster
            .create(&node_resource(node, None))
            .await
            .unwrap();
    }
    let admin = Resource::new(
        "admin",
        UserSpec {
            password_hash: hash_password(ADMIN_PASSWORD.into()).await.unwrap(),
            role: Role::Admin,
            session_epoch: 0,
            realm: None,
            subject: None,
            external_groups: vec![],
            password: Default::default(),
            scim: None,
        },
    );
    nodes[0].cluster.create(&admin).await.unwrap();
    let c = nodes.pop().unwrap();
    let b = nodes.pop().unwrap();
    let a = nodes.pop().unwrap();
    (root, a, b, c)
}

/// 노드가 등록할 때처럼 적은 Node 리소스(온라인, 이 빌드의 기능)
fn node_resource(node: &Node, node_ha: Option<NodeHa>) -> Resource<NodeSpec, NodeStatus> {
    let mut r: Resource<NodeSpec, NodeStatus> = Resource::new(
        node.name.clone(),
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: node.base.clone(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    r.id = node.id;
    r.status = NodeStatus {
        ovn_pins: Vec::new(),
        os_patches: None,
        san: None,
        ha_profile: None,
        lease_losses: Vec::new(),
        unstable: None,
        crypto: None,
        lockdown: None,
        security: None,
        attestation: None,
        exec_watch: None,
        ca: None,
        confidential: None,
        containers: None,
        shares: None,
        ft: None,
        dhcp: None,
        sdn: None,
        qos: false,
        vhost_net: false,
        topology: None,
        cpu: None,
        online: true,
        cpus: 4,
        memory_mib: 8192,
        memory_installed_mib: None,
        memory_kdump_mib: None,
        ceph_key_gen: None,
        hypervisor: "mock".into(),
        bridges: vec![],
        // 테스트 VM은 virt(aarch64) 머신이다.
        arch: Some(Arch::Aarch64),
        pools: Default::default(),
        ha: node_ha,
        underlay: None,
        firewall: false,
        version: None,
        updates: None,
        // 노드가 등록할 때처럼 이 빌드의 기능을 적는다(노드 비우기).
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        cluster_addresses: vec![],
        shutdown: None,
        fence_check: None,
        interfaces: vec![],
        checks: vec![],
        hotplug: None,
        // Mock 하이퍼바이저의 기본 능력(swtpm·Secure Boot 펌웨어 있음)
        firmware_caps: Some(orbivisor_types::node::FirmwareCaps {
            tpm: true,
            secure_boot: true,
        }),
        backup_stores: Vec::new(),
        file_restore: None,
        hardware: None,
        known_ports: Default::default(),
        flows: None,
        power: None,
        gpus: None,
        guest_tools: None,
        qemu_isolation: None,
        started_at: None,
        data_format: None,
        audit: None,
        components: Default::default(),
        wire: None,
        mirrors: Vec::new(),
        bgp: Vec::new(),
        evpn: None,
        usb: Vec::new(),
        boot_id: None,
    };
    r
}

#[tokio::test]
async fn console_of_a_vm_on_another_node_is_relayed() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let tmp = tempfile::Builder::new()
        .prefix("opl")
        .tempdir_in("/tmp")
        .unwrap();
    b.hv.set_console_dir(tmp.path());

    // 노드 A의 API로 노드 B에 VM을 만들고 켠다. Task는 B의 실행기가 끝낸다.
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(b.id);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let vm = b
        .cluster
        .get_by_name::<orbivisor_types::vm::VmSpec>("web")
        .unwrap()
        .unwrap();
    assert!(b.hv.inspect(vm.id).await.unwrap().is_some());
    assert!(a.hv.inspect(vm.id).await.unwrap().is_none());

    let listener =
        tokio::net::UnixListener::bind(tmp.path().join(format!("{}.vnc", vm.id))).unwrap();
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        conn.write_all(b"RFB 003.008\n").await.unwrap();
        let mut buf = [0u8; 64];
        let n = conn.read(&mut buf).await.unwrap();
        conn.write_all(&buf[..n]).await.unwrap();
    });
    let url = format!("{}/api/v1/vms/web/console", a.base).replacen("http", "ws", 1);
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {}", admin.token.as_ref().unwrap())
            .parse()
            .unwrap(),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let greeting = tokio::time::timeout(WAIT, ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(greeting, Message::binary(b"RFB 003.008\n".to_vec()));
    ws.send(Message::binary(b"ping".to_vec())).await.unwrap();
    let echo = tokio::time::timeout(WAIT, ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(echo, Message::binary(b"ping".to_vec()));

    // A의 API로 만든 VM은 B에서도 곧 보인다(같은 저장소).
    let admin_b = login_at(&b.base, "admin", ADMIN_PASSWORD).await;
    let deadline = Instant::now() + WAIT;
    while admin_b.get("/vms/web").await.0 != StatusCode::OK {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 노드의 드라이버 `state_dir`(Task 실행기 설정과 노드 간 서버가 같은 곳을 쓴다)
fn state_dir(root: &TempDir, node: &Node) -> std::path::PathBuf {
    root.path().join(format!("{}-work", node.id)).join("state")
}

/// 노드의 UEFI 변수 템플릿(받은 변수 파일의 크기를 이와 견준다)
fn template(root: &TempDir, node: &Node) -> std::path::PathBuf {
    root.path()
        .join(format!("{}-work", node.id))
        .join("vars-template.fd")
}

#[tokio::test]
async fn uefi_vars_are_fetched_from_the_node_that_has_them() {
    let (root, a, b) = two_nodes().await;
    let vm = Uuid::now_v7();
    let src = uefi_vars_path(&state_dir(&root, &b), vm);
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, b"vars b").unwrap();
    let fetcher = UefiVarsFetcher::new(
        a.cluster.clone(),
        a.peers.clone(),
        state_dir(&root, &a),
        template(&root, &a),
    );
    let dest = uefi_vars_path(&state_dir(&root, &a), vm);

    fetcher.fetch(vm, b.id).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"vars b");

    // 크기가 이 노드의 템플릿과 다르면(다른 펌웨어 빌드) 받은 것을 버린다.
    std::fs::write(&src, b"other firmware").unwrap();
    let err = fetcher.fetch(vm, b.id).await.unwrap_err();
    assert!(err.0.contains("14 bytes"), "{err}");
    assert_eq!(std::fs::read(&dest).unwrap(), b"vars b");

    // 파일이 없거나 멤버가 아닌 노드면 실패하고 이 노드의 파일은 그대로다.
    let err = fetcher.fetch(Uuid::now_v7(), b.id).await.unwrap_err();
    assert!(err.0.contains("no UEFI variables"), "{err}");
    let err = fetcher.fetch(vm, Uuid::now_v7()).await.unwrap_err();
    assert!(err.0.contains("not a cluster member"), "{err}");

    // 오프라인으로 기록된 노드에서는 받지 않는다.
    std::fs::write(&src, b"newer").unwrap();
    let mut node = a.cluster.get::<NodeSpec>(b.id).unwrap().unwrap();
    node.status.online = false;
    a.cluster
        .update_status::<NodeSpec>(b.id, &node.status)
        .await
        .unwrap();
    let err = fetcher.fetch(vm, b.id).await.unwrap_err();
    assert_eq!(err.0, "node \"node2\" is offline");
    assert_eq!(std::fs::read(&dest).unwrap(), b"vars b");
}

/// TPM을 초기화한 뒤 변수만 받아 오면 이 노드의 낡은 TPM 상태를 지운다(리뷰 1 C2: 회차만 적으면 낡은 TPM이 지금
/// 것으로 보여 초기화가 되살아난다). 해시가 지금 것과 같은 TPM 상태는 남긴다.
#[tokio::test]
async fn fetching_vars_of_a_newer_epoch_drops_a_stale_tpm_state() {
    let (root, a, b) = two_nodes().await;
    let spec: VmSpec = serde_json::from_value(serde_json::json!({
        "cpu": { "cores": 1 }, "memory_mib": 256, "firmware": "uefi", "machine": "q35", "tpm": true
    }))
    .unwrap();
    let vm = Resource::new("win", spec);
    a.cluster.create(&vm).await.unwrap();
    let mut status = vm.status.clone();
    status.firmware_epoch = 1;
    a.cluster
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();
    write_vars(
        &root,
        &b,
        vm.id,
        &std::fs::read(template(&root, &a)).unwrap(),
    );
    let permall = orbivisor_driver::tpm_state_path(&state_dir(&root, &a), vm.id);
    std::fs::create_dir_all(permall.parent().unwrap()).unwrap();
    std::fs::write(&permall, b"old tpm").unwrap();
    let fetcher = UefiVarsFetcher::new(
        a.cluster.clone(),
        a.peers.clone(),
        state_dir(&root, &a),
        template(&root, &a),
    );
    // B의 변수도 초기화 전(회차 0)의 것이면 B가 주지 않는다(리뷰 2 #3). A의 파일은 그대로다.
    let err = fetcher.fetch(vm.id, b.id).await.unwrap_err();
    assert!(err.0.contains("from before a firmware reset"), "{err}");
    assert!(permall.exists());
    orbivisor_driver::write_firmware_epoch(&state_dir(&root, &b), vm.id, 1).unwrap();
    fetcher.fetch(vm.id, b.id).await.unwrap();
    assert!(!permall.exists());
    let dir = state_dir(&root, &a);
    assert_eq!(
        orbivisor_driver::read_firmware_epoch(&dir, vm.id).unwrap(),
        1
    );

    // 다음 회차(변수만 초기화)에도 해시가 지금 것인 TPM 상태는 남긴다.
    std::fs::create_dir_all(permall.parent().unwrap()).unwrap();
    std::fs::write(&permall, b"current tpm").unwrap();
    status.firmware_epoch = 2;
    status.tpm_sha256 = Some(orbivisor_peer::sha256_hex(b"current tpm"));
    orbivisor_driver::write_firmware_epoch(&state_dir(&root, &b), vm.id, 2).unwrap();
    a.cluster
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();
    // B는 자기 클러스터 상태의 회차와 견준다.
    wait_vm(&b, vm.id, "epoch 2 on B", |v| v.status.firmware_epoch == 2).await;
    fetcher.fetch(vm.id, b.id).await.unwrap();
    assert!(permall.exists());
    assert_eq!(
        orbivisor_driver::read_firmware_epoch(&dir, vm.id).unwrap(),
        2
    );
}

/// TPM 초기화는 다른 노드에 남은 초기화 전 TPM 상태(비밀)도 지운다(리뷰 1 I5).
#[tokio::test]
async fn a_tpm_reset_removes_old_tpm_states_on_other_nodes() {
    let (root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let mut req = vm_request("win");
    req["spec"]["tpm"] = serde_json::json!(true);
    req["spec"]["node"] = serde_json::json!(a.id);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let vm = a.cluster.get_by_name::<VmSpec>("win").unwrap().unwrap();
    let permall = orbivisor_driver::tpm_state_path(&state_dir(&root, &b), vm.id);
    std::fs::create_dir_all(permall.parent().unwrap()).unwrap();
    std::fs::write(&permall, b"old tpm").unwrap();
    let (status, task) = admin
        .post(
            "/vms/win/firmware/reset",
            serde_json::json!({ "tpm": true }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert!(!permall.exists());
}

/// 노드의 VM `vm` UEFI 변수 파일에 쓴다.
fn write_vars(root: &TempDir, node: &Node, vm: Uuid, data: &[u8]) {
    let path = uefi_vars_path(&state_dir(root, node), vm);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

fn read_vars(root: &TempDir, node: &Node, vm: Uuid) -> Vec<u8> {
    std::fs::read(uefi_vars_path(&state_dir(root, node), vm)).unwrap()
}

/// 멈춘 UEFI VM을 다른 노드로 옮기면, 그 노드의 스냅샷·복제·시작이 앞 노드의 변수를 받아 쓴다.
/// 되돌린 변수는 그 노드의 것이 된다(다시 받지 않는다).
#[tokio::test]
async fn variables_follow_a_stopped_vm_to_another_node() {
    let (root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let vm = running_vm(&a, &admin).await;
    wait_vm(&a, vm.id, "variables on A", |v| {
        v.status.firmware_node == Some(a.id)
    })
    .await;
    let task = admin.act("web", "stop").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    write_vars(&root, &a, vm.id, b"vars 1");

    // 멈춘 채 B로 옮긴다.
    let (_, current) = admin.get("/vms/web").await;
    let mut spec = current["spec"].clone();
    spec["node"] = serde_json::json!(b.id);
    let (status, body) = admin
        .put("/vms/web", serde_json::json!({ "spec": spec }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // 스냅샷은 B에서 찍고 A의 변수를 받아 담는다.
    let (status, task) = admin
        .post("/vms/web/snapshots", serde_json::json!({ "name": "s1" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(task["spec"]["node"], b.id.to_string());
    let s1 = b
        .cluster
        .list::<orbivisor_types::snapshot::SnapshotSpec>()
        .unwrap()
        .1
        .into_iter()
        .find(|s| s.spec.vm == vm.id)
        .unwrap();
    let copy = state_dir(&root, &b).join(format!("vm/{}/snapshots/{}.vars", vm.id, s1.id));
    assert_eq!(std::fs::read(copy).unwrap(), b"vars 1");

    // 복제도 B에서 A의 변수를 받아 복사하고, 새 VM의 변수는 B에 있다.
    write_vars(&root, &a, vm.id, b"vars 2");
    let (status, task) = admin
        .post("/vms/web/clone", serde_json::json!({ "name": "web-2" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let copy = b.cluster.get_by_name::<VmSpec>("web-2").unwrap().unwrap();
    assert_eq!(read_vars(&root, &b, copy.id), b"vars 2");
    assert_eq!(copy.status.firmware_node, Some(b.id));

    // 켜면 B의 reconciler가 A의 변수를 받아 켜고 B를 변수 노드로 남긴다.
    write_vars(&root, &a, vm.id, b"vars 3");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert!(b.hv.inspect(vm.id).await.unwrap().is_some());
    assert_eq!(read_vars(&root, &b, vm.id), b"vars 3");
    wait_vm(&b, vm.id, "variables on B", |v| {
        v.status.firmware_node == Some(b.id)
    })
    .await;
    let task = admin.act("web", "stop").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");

    // 되돌리기는 스냅샷 때의 변수를 B에 쓰고 B를 변수 노드로 삼는다. 다음 시작은 A에서 받지 않는다.
    let mut moved = b.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    moved.status.firmware_node = Some(a.id);
    b.cluster
        .update_status::<VmSpec>(vm.id, &moved.status)
        .await
        .unwrap();
    let (status, task) = admin
        .post("/vms/web/snapshots/s1/revert", serde_json::Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let reverted = b.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    assert_eq!(reverted.status.firmware_node, Some(b.id));
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(read_vars(&root, &b, vm.id), b"vars 1");
}

/// 멈춘 TPM VM을 다른 노드로 옮기면 그 노드의 스냅샷이 TPM 상태를 가진 노드(`tpm_node`)에서 받아(해시 확인) 담는다.
/// 그 노드가 오프라인이고 사본이 없으면 TPM 없이 담지 않고 실패한다(계획 59 §5).
#[tokio::test]
async fn tpm_state_follows_a_stopped_vm_into_snapshots() {
    let (root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let mut req = vm_request("win");
    req["spec"]["firmware"] = serde_json::json!("uefi");
    req["spec"]["tpm"] = serde_json::json!(true);
    req["spec"]["node"] = serde_json::json!(b.id);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let vm = a.cluster.get_by_name::<VmSpec>("win").unwrap().unwrap();
    // A가 TPM 상태를 가진 노드다(A에서 돌다가 멈췄다).
    write_vars(&root, &a, vm.id, b"vars 1");
    let tpm = orbivisor_driver::tpm_state_path(&state_dir(&root, &a), vm.id);
    std::fs::create_dir_all(tpm.parent().unwrap()).unwrap();
    std::fs::write(&tpm, b"tpm on a").unwrap();
    let mut status = vm.status.clone();
    status.firmware_node = Some(a.id);
    status.tpm_node = Some(a.id);
    status.tpm_sha256 = Some(orbivisor_peer::sha256_hex(b"tpm on a"));
    a.cluster
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();

    let (status, task) = admin
        .post("/vms/win/snapshots", serde_json::json!({ "name": "s1" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(task["spec"]["node"], b.id.to_string());
    let s1 = b
        .cluster
        .list::<orbivisor_types::snapshot::SnapshotSpec>()
        .unwrap()
        .1
        .into_iter()
        .find(|s| s.spec.vm == vm.id)
        .unwrap();
    assert_eq!(s1.status.tpm_node, Some(b.id));
    let copy = state_dir(&root, &b).join(format!("vm/{}/snapshots/{}.tpm", vm.id, s1.id));
    assert_eq!(std::fs::read(copy).unwrap(), b"tpm on a");

    // A가 오프라인이면 받을 곳이 없다.
    let mut node = a.cluster.get::<NodeSpec>(a.id).unwrap().unwrap();
    node.status.online = false;
    a.cluster
        .update_status::<NodeSpec>(a.id, &node.status)
        .await
        .unwrap();
    std::fs::remove_file(orbivisor_driver::tpm_state_path(
        &state_dir(&root, &b),
        vm.id,
    ))
    .unwrap();
    let (status, task) = admin
        .post("/vms/win/snapshots", serde_json::json!({ "name": "s2" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let error = task["status"]["error"].as_str().unwrap();
    assert!(error.contains("is on node \"node1\" (offline)"), "{error}");
}

/// A의 API가 B에서 도는 VM의 게스트 정보를 노드 사이 RPC로 읽고 비밀번호를 설정한다. 꺼진 노드의 VM은 `unreachable`이다.
#[tokio::test]
async fn the_guest_agent_of_a_vm_on_another_node_is_reached() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(b.id);
    req["spec"]["guest_agent"] = serde_json::json!({});
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");

    let (status, body) = admin.get("/vms/web/guest?refresh=true").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "answered", "{body}");
    assert_eq!(body["info"]["hostname"], "node2-guest");
    let (status, body) = admin
        .post(
            "/vms/web/guest/password",
            serde_json::json!({ "user": "root", "password": "pw-on-b" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        *b.guest.passwords.lock().unwrap(),
        [("root".to_string(), "pw-on-b".to_string())]
    );
    assert!(a.guest.passwords.lock().unwrap().is_empty());

    // B를 꺼진 것으로 적으면 묻지 않는다.
    let mut node = a.cluster.get::<NodeSpec>(b.id).unwrap().unwrap();
    node.status.online = false;
    a.cluster
        .update_status::<NodeSpec>(b.id, &node.status)
        .await
        .unwrap();
    let (status, body) = admin.get("/vms/web/guest").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, serde_json::json!({ "state": "unreachable" }));
    let (status, body) = admin
        .post(
            "/vms/web/guest/password",
            serde_json::json!({ "user": "root", "password": "pw-on-b" }),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "node_unreachable");
}

/// A에서 도는 VM `web`(디스크 없음)을 만든다.
async fn running_vm(a: &Node, admin: &common::Client) -> orbivisor_types::vm::Vm {
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(a.id);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    a.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap()
}

async fn migrate(admin: &common::Client, node: &str) -> serde_json::Value {
    let (status, task) = admin
        .post("/vms/web/migrate", serde_json::json!({ "node": node }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await
}

async fn runtime_status(node: &Node, id: Uuid) -> Option<RuntimeStatus> {
    node.hv.inspect(id).await.unwrap().map(|s| s.status)
}

/// 두 노드에서 VM이 원하는 대로 보일 때까지 기다린다.
async fn wait_vm(
    node: &Node,
    id: Uuid,
    what: &str,
    pred: impl Fn(&orbivisor_types::vm::Vm) -> bool,
) {
    let deadline = Instant::now() + WAIT;
    loop {
        let vm = node.cluster.get::<VmSpec>(id).unwrap().unwrap();
        if pred(&vm) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: {:?}", vm.status);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 확정 전에 실패한 마이그레이션 뒤: VM은 A에 남아 돌고, B에는 받는 QEMU가 없다.
async fn assert_still_on_a(a: &Node, b: &Node, id: Uuid) {
    let vm = a.cluster.get::<VmSpec>(id).unwrap().unwrap();
    assert_eq!(vm.spec.node, Some(a.id));
    assert_eq!(vm.status.phase, VmPhase::Running);
    assert_eq!(vm.status.node, Some(a.id));
    assert_eq!(vm.status.migration, None);
    assert_eq!(runtime_status(a, id).await, Some(RuntimeStatus::Running));
    assert_eq!(runtime_status(b, id).await, None);
    assert!(!b.hv.is_incoming(id));
}

#[tokio::test]
async fn running_vm_migrates_to_the_other_node() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let vm = running_vm(&a, &admin).await;
    wait_vm(&a, vm.id, "variables on A", |v| {
        v.status.firmware_node == Some(a.id)
    })
    .await;
    // B의 reconciler가 넘겨받으며 `firmware_node`를 쓰기 전에, 확정 뒤 기록이 B를 쓰는지 본다.
    let b_reconciler = b.reconciler.as_ref().unwrap().handle();
    b_reconciler.begin_migration(vm.id).await;
    // 펌웨어 사본 기록(계획 59)은 확정이 비운다. 대상의 작업자가 해시를 다시 적고 밀어 둔다.
    let mut current = a.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    current.status.firmware_copies = vec![Uuid::now_v7()];
    a.cluster
        .update_status::<VmSpec>(vm.id, &current.status)
        .await
        .unwrap();

    // B의 API로 요청해도 Task는 원본 노드 A에서 돈다.
    let admin_b = login_at(&b.base, "admin", ADMIN_PASSWORD).await;
    let task = migrate(&admin_b, "node2").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(task["spec"]["node"], a.id.to_string());

    // A의 QEMU는 B의 클러스터 주소의 호스트, B가 연 포트로 보냈다.
    assert_eq!(
        a.hv.migrations(),
        vec![(
            vm.id,
            MigrateTarget {
                host: "127.0.0.1".into(),
                port: *MIGRATION_PORTS.start(),
                tls_hostname: "127.0.0.1".into(),
            }
        )]
    );
    let vm_now = a.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    assert_eq!(vm_now.spec.node, Some(b.id));
    assert_eq!(vm_now.status.node, Some(b.id));
    assert_eq!(vm_now.status.migration, None);
    // QEMU가 변수를 B로 옮겼다.
    assert_eq!(vm_now.status.firmware_node, Some(b.id));
    assert!(vm_now.status.firmware_copies.is_empty());
    assert_eq!(runtime_status(&a, vm.id).await, None);
    // 계획 87-3: 원본은 멈춘(`postmigrate`) QEMU를 끄기 직전에 계량기를 마지막으로 읽었다.
    let reads = a.meter.seen.lock().unwrap().clone();
    assert_eq!(reads.len(), 1, "{reads:?}");
    assert_eq!(reads[0].0, vm.id);
    assert!(reads[0].1.is_some(), "{reads:?}");
    b_reconciler.end_migration(vm.id);
    // B의 reconciler가 받은 QEMU를 넘겨받아 이어서 실행한다(새로 띄우지 않는다).
    wait_vm(&b, vm.id, "running on B", |v| {
        v.status.phase == VmPhase::Running && v.status.node == Some(b.id) && v.status.pid.is_some()
    })
    .await;
    let deadline = Instant::now() + WAIT;
    while b.hv.is_incoming(vm.id) {
        assert!(Instant::now() < deadline, "B did not take over the VM");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        runtime_status(&b, vm.id).await,
        Some(RuntimeStatus::Running)
    );
    assert!(b.hv.launches().is_empty(), "{:?}", b.hv.launches());

    // 옮긴 VM은 B에서 다룬다: 끄면 B의 QEMU가 꺼진다.
    let task = admin.act("web", "stop").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(task["spec"]["node"], b.id.to_string());
    assert_eq!(runtime_status(&b, vm.id).await, None);
}

/// 대상은 원본 QEMU가 도는 모양(`status.hardware` — 켤 때의 cpu·메모리와 실행 중 바꾼 핫플러그 배치)으로 켠다.
/// 그 사이 바뀐 스펙(다음 재시작 때 적용)이 아니다. 확정 뒤에도 기록은 그대로다.
#[tokio::test]
async fn the_target_starts_with_the_running_hardware() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let vm = running_vm(&a, &admin).await;
    wait_vm(&a, vm.id, "running hardware on A", |v| {
        v.status.hardware.is_some()
    })
    .await;
    let boot = a.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    let boot_memory = boot.spec.memory_mib;
    assert!(boot.status.hardware.as_ref().unwrap().layout.is_some());

    // 실행 중에 스펙의 메모리가 바뀌었고(다음 재시작 때), 핫플러그 Task가 메모리를 꽂았다(시험이 대신 쓴다).
    let mut spec = boot.spec.clone();
    spec.memory_mib = boot_memory * 2;
    let revision = a
        .cluster
        .update_spec(vm.id, Some(boot.revision), boot.labels.clone(), &spec)
        .await
        .unwrap();
    let mut status = boot.status.clone();
    let hw = status.hardware.as_mut().unwrap();
    let layout = hw.layout.as_mut().unwrap();
    layout.max_memory_mib = boot_memory + 512;
    layout.plugged_mib = 256;
    let hardware = status.hardware.clone();
    a.cluster
        .update_status_checked::<VmSpec>(vm.id, revision, &status)
        .await
        .unwrap();
    // 대상은 virtio-mem 배치를 같은 장치로 켤 수 있어야 한다(없으면 409 `migration_unsupported`).
    let mut node = a.cluster.get::<NodeSpec>(b.id).unwrap().unwrap();
    node.status.hotplug = Some(NodeHotplug {
        cpu: false,
        memory: true,
        memory_prealloc: true,
    });
    a.cluster
        .update_status::<NodeSpec>(b.id, &node.status)
        .await
        .unwrap();

    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let incoming = b.hv.incoming_specs();
    let incoming = incoming.iter().rfind(|s| s.id == vm.id).unwrap();
    assert_eq!(incoming.memory_mib, boot_memory);
    assert_eq!(incoming.hotplug, hardware.as_ref().unwrap().layout);
    wait_vm(&b, vm.id, "running on B", |v| {
        v.status.phase == VmPhase::Running && v.status.node == Some(b.id) && v.status.pid.is_some()
    })
    .await;
    assert_eq!(
        b.cluster
            .get::<VmSpec>(vm.id)
            .unwrap()
            .unwrap()
            .status
            .hardware,
        hardware
    );
}

#[tokio::test]
async fn failed_send_keeps_the_vm_running_on_the_source() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let vm = running_vm(&a, &admin).await;

    a.hv.fail_next_migrate(DriverError::Migration(
        "Failed to connect to '127.0.0.1:61000': Connection refused".into(),
    ));
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let error = task["status"]["error"].as_str().unwrap();
    assert!(error.contains("Connection refused"), "{error}");
    assert_still_on_a(&a, &b, vm.id).await;
    // 다른 동작이 다시 된다.
    let task = admin.act("web", "reboot").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

/// 원본 QEMU의 장치가 기록과 다르면 받는 쪽을 켜기 전에(디스크 복사 전에) 멈춘다.
#[tokio::test]
async fn devices_are_checked_before_the_target_starts() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let vm = running_vm(&a, &admin).await;
    wait_vm(&a, vm.id, "running hardware on A", |v| {
        v.status.hardware.is_some()
    })
    .await;
    // 스펙과 기록에는 있지만 도는 QEMU에는 없는 NIC(시험이 대신 쓴다).
    loop {
        let now = a.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
        let mut spec = now.spec.clone();
        let mut nic = spec.nics[0].clone();
        nic.mac = Some("52:54:00:aa:bb:cc".parse().unwrap());
        spec.nics.push(nic);
        let Ok(revision) = a
            .cluster
            .update_spec(vm.id, Some(now.revision), now.labels.clone(), &spec)
            .await
        else {
            continue;
        };
        let mut status = now.status.clone();
        status.hardware.as_mut().unwrap().nics = spec.nics.clone();
        if a.cluster
            .update_status_checked::<VmSpec>(vm.id, revision, &status)
            .await
            .is_ok()
        {
            break;
        }
    }

    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let error = task["status"]["error"].as_str().unwrap();
    assert!(
        error.contains("the running QEMU devices do not match the VM's hardware record"),
        "{error}"
    );
    assert!(!b.hv.incoming_specs().iter().any(|s| s.id == vm.id));
    assert!(a.hv.migrations().is_empty());
    assert_still_on_a(&a, &b, vm.id).await;
}

/// 원본은 다 보냈지만(`postmigrate`) 대상이 받기에 실패했다: 확정하지 않고 원본을 이어서 실행한다.
#[tokio::test]
async fn failed_receive_resumes_the_source() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let vm = running_vm(&a, &admin).await;

    b.hv.fail_next_incoming_wait(DriverError::Migration("TLS handshake failed".into()));
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let error = task["status"]["error"].as_str().unwrap();
    assert!(error.contains("TLS handshake failed"), "{error}");
    assert_eq!(a.hv.migrations().len(), 1);
    assert_still_on_a(&a, &b, vm.id).await;
}

/// 정해 둔 대로 곧바로 갱신에 성공하거나 실패한다.
struct FakeRenewer(std::sync::Mutex<bool>);

#[async_trait::async_trait]
impl LeaseRenewer for FakeRenewer {
    async fn renew_lease(&self, _timeout: Duration) -> Result<(), orbivisor_cluster::ClusterError> {
        if *self.0.lock().unwrap() {
            Ok(())
        } else {
            Err(orbivisor_cluster::ClusterError::Timeout)
        }
    }
}

/// A에 가짜 리스의 HA guard(`process`, 리스는 `fence_after` 뒤에 끝난다)를 두고 HA VM `web`을 켠다.
async fn ha_vm_on_a(
    fence_after: Duration,
) -> (
    TempDir,
    Node,
    Node,
    Arc<FakeRenewer>,
    orbivisor_types::vm::Vm,
) {
    let renewer = Arc::new(FakeRenewer(std::sync::Mutex::new(true)));
    let guard = HaGuard::spawn(
        renewer.clone(),
        HaConfig {
            fence_after,
            renew_interval: Duration::from_millis(20),
            watchdog: None,
        },
    );
    let (root, a, b) = two_nodes_with(Some(guard), true, true, true).await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(a.id);
    req["spec"]["ha"] = serde_json::json!(true);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let vm = a.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    wait_vm(&a, vm.id, "running", |v| v.status.phase == VmPhase::Running).await;
    (root, a, b, renewer, vm)
}

/// 되돌린 HA VM의 원본은 reconciler가 리스를 확인한 뒤 이어서 실행한다.
#[tokio::test]
async fn failed_receive_of_an_ha_vm_resumes_the_source_with_the_lease() {
    let (_root, a, b, _renewer, vm) = ha_vm_on_a(Duration::from_secs(60)).await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    b.hv.fail_next_incoming_wait(DriverError::Migration("TLS handshake failed".into()));
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let deadline = Instant::now() + WAIT;
    while runtime_status(&a, vm.id).await != Some(RuntimeStatus::Running) {
        assert!(Instant::now() < deadline, "source not resumed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_still_on_a(&a, &b, vm.id).await;
    assert_eq!(a.hv.launches().len(), 1);
}

/// 마이그레이션하는 동안 리스가 끝났으면 되돌려도 원본을 이어서 실행하지 않고 끈다. 리스가 돌아오면
/// 다시 켠다.
#[tokio::test]
async fn failed_receive_of_an_ha_vm_without_the_lease_stops_the_source() {
    let (_root, a, b, renewer, vm) = ha_vm_on_a(Duration::from_millis(500)).await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    a.hv.delay_migrations(Duration::from_millis(1500));
    b.hv.fail_next_incoming_wait(DriverError::Migration("TLS handshake failed".into()));
    let (status, task) = admin
        .post("/vms/web/migrate", serde_json::json!({ "node": "node2" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    *renewer.0.lock().unwrap() = false;
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    wait_vm(&a, vm.id, "fenced", |v| {
        v.status.last_error.as_deref() == Some("fenced: lost the cluster majority")
    })
    .await;
    assert_eq!(runtime_status(&a, vm.id).await, None);
    assert!(
        !a.hv.pause_calls(vm.id).contains(&"resume"),
        "{:?}",
        a.hv.pause_calls(vm.id)
    );

    *renewer.0.lock().unwrap() = true;
    wait_vm(&a, vm.id, "running again", |v| {
        v.status.phase == VmPhase::Running && v.status.last_error.is_none()
    })
    .await;
    assert_eq!(a.hv.launches().len(), 2);
    assert_eq!(runtime_status(&b, vm.id).await, None);
}

/// 원본 QEMU가 보내는 중인데 기다리기가 실패했다: 되돌리며 그 마이그레이션을 취소한다. 나중에 끝나
/// 원본을 멈추지 않는다.
#[tokio::test]
async fn unfinished_send_is_cancelled_by_the_rollback() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let vm = running_vm(&a, &admin).await;

    a.hv.fail_next_migrate_unfinished(DriverError::Timeout("QMP query-migrate"));
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert!(!a.hv.is_outgoing(vm.id));
    a.hv.complete_outgoing(vm.id);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_still_on_a(&a, &b, vm.id).await;
}

/// API 검사를 거치지 않고 Task를 만든다(검사와 마이그레이션 기록 사이에 들어온 요청).
async fn put_task(node: &Node, op: TaskOp, target: Uuid, on: Uuid) -> Uuid {
    let mut task: Task = Resource::new(
        "",
        TaskSpec {
            op,
            target,
            node: on,
        },
    );
    task.name = task.id.to_string();
    node.cluster.create(&task).await.unwrap();
    task.id
}

/// Task가 끝날 때까지 기다린다.
async fn finished_task(node: &Node, id: Uuid) -> Task {
    let deadline = Instant::now() + WAIT;
    loop {
        let task = node.cluster.get::<TaskSpec>(id).unwrap().unwrap();
        if task.status.state.is_finished() {
            return task;
        }
        assert!(Instant::now() < deadline, "task {id}: {:?}", task.status);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// API가 마이그레이션을 받은 뒤 같은 VM의 스냅샷·디스크 크기 Task가 들어왔다: 원본 Task가 기록한 뒤
/// 다시 보고 되돌린다.
#[tokio::test]
async fn task_started_alongside_stops_the_migration() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (vm, volume) = running_vm_with_disk(&a, &admin).await;
    // 실행하는 노드가 없어 끝나지 않는다.
    let elsewhere = Uuid::now_v7();
    let others = [
        (
            TaskOp::SnapshotCreate {
                snapshot: Uuid::now_v7(),
            },
            vm.id,
            "snapshotted",
        ),
        (
            TaskOp::VolumeResize {
                size_bytes: 2 << 20,
            },
            volume,
            "resized",
        ),
    ];
    for (op, target, what) in others {
        let other = put_task(&a, op, target, elsewhere).await;
        let migrate = put_task(
            &a,
            TaskOp::VmMigrate {
                pools: Default::default(),
                node: b.id,
                pool: None,
            },
            vm.id,
            a.id,
        )
        .await;
        let task = finished_task(&a, migrate).await;
        assert_eq!(task.status.state, TaskState::Failed, "{:?}", task.status);
        let error = task.status.error.unwrap();
        assert!(error.contains(what), "{error}");
        assert!(a.hv.migrations().is_empty());
        assert_still_on_a(&a, &b, vm.id).await;
        a.cluster.delete::<TaskSpec>(other, None).await.unwrap();
    }
}

/// 보내는 동안 VM을 껐다(검사와 기록 사이에 들어온 정지): 확정하지 않는다.
#[tokio::test]
async fn vm_stopped_during_the_migration_is_not_committed() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let vm = running_vm(&a, &admin).await;

    a.hv.delay_migrations(Duration::from_millis(500));
    let (status, task) = admin
        .post("/vms/web/migrate", serde_json::json!({ "node": "node2" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    wait_vm(&a, vm.id, "migrating", |v| {
        v.status.phase == VmPhase::Migrating
    })
    .await;
    let current = a.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    let mut spec = current.spec.clone();
    spec.power = PowerState::Stopped;
    a.cluster
        .update_spec(vm.id, None, current.labels, &spec)
        .await
        .unwrap();

    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let error = task["status"]["error"].as_str().unwrap();
    assert!(error.contains("stopped"), "{error}");
    let got = a.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    assert_eq!(got.spec.node, Some(a.id));
    assert_eq!(runtime_status(&b, vm.id).await, None);
    // A의 reconciler가 원하는 대로 끈다.
    wait_vm(&a, vm.id, "stopped", |v| v.status.phase == VmPhase::Stopped).await;
}

#[tokio::test]
async fn different_qemu_versions_do_not_migrate() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let vm = running_vm(&a, &admin).await;

    b.hv.set_qemu_version("9.0.0");
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let error = task["status"]["error"].as_str().unwrap();
    assert!(error.contains("QEMU 9.0.0"), "{error}");
    assert!(a.hv.migrations().is_empty());
    assert_still_on_a(&a, &b, vm.id).await;
}

/// A에서 도는 VM `web`. 디스크는 공유 dir 풀 `nas`의 볼륨 `root`다. 볼륨 id를 함께 돌려준다.
async fn running_vm_with_disk(a: &Node, admin: &common::Client) -> (orbivisor_types::vm::Vm, Uuid) {
    let pool: StoragePool = Resource::new(
        "nas",
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: "/nonexistent/opl-nas".into(),
            },
            nodes: vec![],
            shared: true,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    a.cluster.create(&pool).await.unwrap();
    let mut volume: Volume = Resource::new(
        "root",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "nas".into(),
            size_bytes: 1 << 20,
            format: ImageFormat::Raw,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    volume.status.node = Some(a.id);
    volume.status.phase = VolumePhase::Ready;
    a.cluster.create(&volume).await.unwrap();
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(a.id);
    req["spec"]["disks"] = serde_json::json!([{ "volume": "root", "bus": "virtio-blk" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let vm = a.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    (vm, volume.id)
}

/// 공유 폴더(계획 194 2부): 대상은 원본 QEMU가 쓰는 폴더 그대로(스펙에서 떼었어도) 켜서 받는다. 받기가 실패하면 원본이 이어서 쓴다.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn shared_folders_move_with_the_vm() {
    use orbivisor_types::share::{ShareSpec, SharedFolder};
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let backend = serde_json::json!({ "kind": "nfs", "server": "nas.lan", "export": "/srv" });
    let pool = serde_json::from_value(serde_json::json!({ "backend": backend })).unwrap();
    let pool: StoragePool = Resource::new("nas", pool);
    a.cluster.create(&pool).await.unwrap();
    for node in [a.id, b.id] {
        common::mark_pool_ready(&a.cluster, node, "nas").await;
        let mut n = a.cluster.get::<NodeSpec>(node).unwrap().unwrap();
        n.status.shares = Some(Ok(()).into());
        a.cluster
            .update_status::<NodeSpec>(node, &n.status)
            .await
            .unwrap();
    }
    let spec: ShareSpec = serde_json::from_value(serde_json::json!({ "pool": "nas" })).unwrap();
    let mut share: SharedFolder = Resource::new("data", spec);
    share.status.ready = true;
    a.cluster.create(&share).await.unwrap();
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(a.id);
    req["spec"]["shares"] = serde_json::json!([{ "share": "data", "tag": "files" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let id = a.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap().id;
    wait_vm(&a, id, "running hardware on A", |v| {
        v.status.hardware.is_some()
    })
    .await;
    // 켜진 채 떼면 다음에 켤 때까지 그대로 쓴다.
    let (_, mut vm) = admin.get("/vms/web").await;
    vm["spec"]["shares"] = serde_json::json!([]);
    let body = serde_json::json!({ "labels": {}, "spec": vm["spec"] });
    let (status, body) = admin.put("/vms/web", body, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // 그 변경의 핫플러그 Task가 도는 동안에는 옮기지 못한다(409 `vm_busy`).
    let deadline = Instant::now() + WAIT;
    while a.cluster.list::<TaskSpec>().unwrap().1.iter().any(|t| {
        t.spec.target == id && t.spec.op == TaskOp::VmHotplug && !t.status.state.is_finished()
    }) {
        assert!(Instant::now() < deadline, "the hardware change never ended");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    a.hv.fail_next_migrate(DriverError::Migration("Connection refused".into()));
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert_still_on_a(&a, &b, id).await;
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let received = b.hv.incoming_specs();
    assert_eq!(received.len(), 2);
    for spec in received {
        assert_eq!(spec.shares.len(), 1, "{:?}", spec.shares);
        assert_eq!(spec.shares[0].tag, "files");
        let end = format!("shares/{}", share.id);
        assert!(spec.shares[0].dir.ends_with(end), "{:?}", spec.shares);
    }
    let vm = b.cluster.get::<VmSpec>(id).unwrap().unwrap();
    assert_eq!(orbivisor_types::share::in_use(&vm).count(), 1);
}

/// 노드의 볼륨 `id`에 대한 공유·배타·끄기 호출(차례대로)
fn lock_calls(node: &Node, id: Uuid) -> Vec<&'static str> {
    node.storage
        .calls()
        .into_iter()
        .filter(|(op, v)| *v == id && ["share", "exclusive", "deactivate"].contains(op))
        .map(|(op, _)| op)
        .collect()
}

/// 공유 디스크(공유 LVM이면 LV 잠금): 원본은 보내기 전에 공유로 바꾸고 확정 뒤 끈다. 대상은 공유로
/// 켜서 받고, 넘겨받은 뒤 원본이 끌 때까지(일시 오류) 다시 시도해 배타로 바꾼다.
#[tokio::test]
async fn shared_disks_are_shared_during_the_migration() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (vm, volume) = running_vm_with_disk(&a, &admin).await;
    assert!(lock_calls(&a, volume).is_empty());

    b.storage.hold_exclusives(1);
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(lock_calls(&a, volume), ["share", "deactivate"]);
    let deadline = Instant::now() + WAIT;
    while lock_calls(&b, volume).len() < 3 {
        assert!(
            Instant::now() < deadline,
            "B did not make the disk exclusive: {:?}",
            lock_calls(&b, volume)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(lock_calls(&b, volume), ["share", "exclusive", "exclusive"]);
    assert_eq!(
        runtime_status(&b, vm.id).await,
        Some(RuntimeStatus::Running)
    );
    // 한 번 배타로 바꾼 뒤에는 다시 하지 않는다.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(lock_calls(&b, volume).len(), 3);
}

/// 확정 전 실패: 대상은 받으려고 켠 디스크를 끄고, 원본은(보류가 풀린 reconciler가) 다시 배타로
/// 바꾼다.
#[tokio::test]
async fn failed_migration_makes_shared_disks_exclusive_again() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (vm, volume) = running_vm_with_disk(&a, &admin).await;

    a.hv.fail_next_migrate(DriverError::Migration("Connection refused".into()));
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert_still_on_a(&a, &b, vm.id).await;
    let deadline = Instant::now() + WAIT;
    while lock_calls(&a, volume).len() < 2 {
        assert!(Instant::now() < deadline, "{:?}", lock_calls(&a, volume));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(lock_calls(&a, volume), ["share", "exclusive"]);
    assert_eq!(lock_calls(&b, volume), ["share", "deactivate"]);
}

/// 노드마다 따로인 로컬 디스크의 크기
const LOCAL_SIZE: u64 = 1 << 20;

/// A에서 도는 VM `web`. 디스크는 로컬 디렉터리 풀 `local`(노드마다 따로 있는 같은 이름의 풀)의 볼륨
/// `root`(qcow2)이고 그 파일은 A에 있다. 볼륨 id를 함께 돌려준다.
async fn running_vm_with_local_disk(
    a: &Node,
    admin: &common::Client,
) -> (orbivisor_types::vm::Vm, Uuid) {
    dir_pool(a, "local", false).await;
    let mut volume: Volume = Resource::new(
        "root",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "local".into(),
            size_bytes: LOCAL_SIZE,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    volume.status.node = Some(a.id);
    volume.status.phase = VolumePhase::Ready;
    a.cluster.create(&volume).await.unwrap();
    a.storage.place(volume.id, LOCAL_SIZE);
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(a.id);
    req["spec"]["disks"] = serde_json::json!([{ "volume": "root", "bus": "virtio-blk" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let vm = a.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    (vm, volume.id)
}

/// 노드의 마이그레이션 디스크 기록 파일(`runner_config`의 디렉터리)
fn disk_record(root: &TempDir, node: &Node, task: &serde_json::Value) -> std::path::PathBuf {
    root.path()
        .join(format!("{}-work", node.id))
        .join("migration-disks")
        .join(format!("{}.json", task["id"].as_str().unwrap()))
}

fn volume_of(a: &Node, id: Uuid) -> Volume {
    a.cluster.get::<VolumeSpec>(id).unwrap().unwrap()
}

/// 로컬 디스크는 B에 같은 id로 새로 만들어 미러로 복사하고(NBD 포트, 내보내기 `disk0`), 스위치오버에서
/// 미러를 끝낸다. 확정 뒤 볼륨 기록이 B로 옮겨지고 A의 원본 파일과 기록이 지워진다. 메모리 단계에
/// 들어가면 Task에 진행률이 보이고 끝나면 지운다.
#[tokio::test]
async fn local_disks_are_copied_to_the_other_node() {
    let (root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (vm, volume) = running_vm_with_local_disk(&a, &admin).await;

    a.hv.delay_migrations(Duration::from_millis(500));
    let (status, task) = admin
        .post("/vms/web/migrate", serde_json::json!({ "node": "node2" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let id: Uuid = task["id"].as_str().unwrap().parse().unwrap();
    let deadline = Instant::now() + WAIT;
    let progress = loop {
        let t = a.cluster.get::<TaskSpec>(id).unwrap().unwrap();
        if let Some(p) = t
            .status
            .progress
            .clone()
            .filter(|p| p.stage == "migrating-memory")
        {
            break p;
        }
        assert!(Instant::now() < deadline, "no progress: {:?}", t.status);
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(progress.done_bytes, MOCK_MIRROR_BYTES);
    assert_eq!(progress.total_bytes, MOCK_MIRROR_BYTES);
    // 복사하는 동안 VM 기록에 계획이 있다.
    let migration = a
        .cluster
        .get::<VmSpec>(vm.id)
        .unwrap()
        .unwrap()
        .status
        .migration
        .unwrap();
    assert_eq!(
        migration.disks,
        [DiskMove {
            volume,
            pool: "local".into(),
            format: ImageFormat::Qcow2,
            existing: false,
        }]
    );
    assert!(disk_record(&root, &a, &task).exists());
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert!(task["status"].get("progress").is_none(), "{task}");

    assert_eq!(
        a.hv.mirrors(),
        [(
            vm.id,
            vec![MirrorTarget {
                disk: 0,
                host: "127.0.0.1".into(),
                port: MIGRATION_PORTS.start() + 1,
                export: "disk0".into(),
                tls_hostname: "127.0.0.1".into(),
                format: ImageFormat::Qcow2,
            }]
        )]
    );
    assert_eq!(a.hv.switchovers(), [vm.id]);
    let moved = volume_of(&a, volume);
    assert_eq!(moved.status.node, Some(b.id));
    assert_eq!(moved.spec.pool, "local");
    assert_eq!(moved.spec.format, ImageFormat::Qcow2);
    assert!(b.storage.has_file(volume));
    assert!(b.storage.deleted().is_empty());
    assert!(!a.storage.has_file(volume));
    assert_eq!(a.storage.deleted(), [volume]);
    assert!(!disk_record(&root, &a, &task).exists());
    // B의 reconciler가 넘겨받아(NBD 내보내기를 멈추고) 이어서 실행한다.
    let deadline = Instant::now() + WAIT;
    while b.hv.is_incoming(vm.id) {
        assert!(Instant::now() < deadline, "B did not take over the VM");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(b.hv.exports(vm.id).is_empty());
    assert_eq!(
        runtime_status(&b, vm.id).await,
        Some(RuntimeStatus::Running)
    );
}

/// `pool`을 주면 로컬 디스크를 B의 그 풀에 만든다. 디스크를 끌 때는 그 노드가 실제로 가진 풀을 쓴다:
/// B는 계획의 풀, 확정 뒤 A는 원래 풀(볼륨 기록은 이미 B의 풀이다).
#[tokio::test]
async fn local_disks_go_to_the_given_pool() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (vm, volume) = running_vm_with_local_disk(&a, &admin).await;
    dir_pool(&a, "fast", false).await;
    let pool_of = |node: &Node| -> Vec<String> {
        let calls = node.storage.deactivations().into_iter();
        calls
            .filter(|(_, id)| *id == volume)
            .map(|(p, _)| p)
            .collect()
    };

    // 받기 확인이 실패하면 B는 받으려고 켠 사본을 계획의 풀에서 끈다.
    b.hv.fail_next_incoming_wait(DriverError::Migration("load of migration failed".into()));
    let (status, task) = admin
        .post(
            "/vms/web/migrate",
            serde_json::json!({ "node": "node2", "pool": "fast" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert!(!pool_of(&b).is_empty());
    assert!(pool_of(&b).iter().all(|p| p == "fast"), "{:?}", pool_of(&b));
    assert!(pool_of(&a).is_empty());

    let (status, task) = admin
        .post(
            "/vms/web/migrate",
            serde_json::json!({ "node": "node2", "pool": "fast" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["op"]["pool"], "fast");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let moved = volume_of(&a, volume);
    assert_eq!(moved.spec.pool, "fast");
    assert_eq!(moved.status.node, Some(b.id));
    assert!(b.storage.has_file(volume));
    assert_eq!(a.storage.deleted(), [volume]);
    assert!(!pool_of(&a).is_empty());
    assert!(
        pool_of(&a).iter().all(|p| p == "local"),
        "{:?}",
        pool_of(&a)
    );
    wait_vm(&b, vm.id, "running on B", |v| {
        v.status.phase == VmPhase::Running && v.status.node == Some(b.id)
    })
    .await;
}

/// 다음 마이그레이션 하나를 실패하게 한다.
type Inject<'a> = Box<dyn Fn() + 'a>;

/// 복사하는 마이그레이션이 단계마다 실패한다: VM은 A에서 계속 돌고, 볼륨 기록은 그대로이며, B에
/// 만든 디스크는 지워진다(B에 이미 있던 같은 볼륨은 지우지 않는다). A의 기록 파일도 지워진다.
#[tokio::test]
async fn failed_disk_copies_are_deleted_on_the_target() {
    let (root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (vm, volume) = running_vm_with_local_disk(&a, &admin).await;
    let local = a
        .cluster
        .get_by_name::<StoragePoolSpec>("local")
        .unwrap()
        .unwrap();
    let set_space = |available: Option<u64>| {
        let cluster = a.cluster.clone();
        let (b_id, local_id) = (b.id, local.id);
        async move {
            let mut node = cluster.get::<NodeSpec>(b_id).unwrap().unwrap();
            match available {
                Some(available_bytes) => node.status.pools.insert(
                    "local".into(),
                    PoolState {
                        pool_id: local_id,
                        ready: true,
                        error: None,
                        total_bytes: 1 << 40,
                        available_bytes,
                        ..Default::default()
                    },
                ),
                None => node.status.pools.remove("local"),
            };
            cluster
                .update_status::<NodeSpec>(b_id, &node.status)
                .await
                .unwrap();
        }
    };

    // 공간: B가 알린 남은 공간보다 할당량이 크다. B를 부르지 않는다.
    a.storage.set_allocated(volume, LOCAL_SIZE);
    set_space(Some(1000)).await;
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert_eq!(
        task["status"]["error"],
        "not enough space in storage pool \"local\" on node \"node2\": need 1048576, available 1000"
    );
    // 원인 코드와 사람에게 보일 값(계획 77-2)
    assert_eq!(
        task["status"]["failure"],
        serde_json::json!({
            "code": "pool_full",
            "params": { "pool": "local", "node": "node2", "need_bytes": "1048576", "free_bytes": "1000" }
        })
    );
    assert!(b.storage.deleted().is_empty());
    assert!(!disk_record(&root, &a, &task).exists());
    set_space(None).await;

    let failures: [(&str, Inject); 4] = [
        (
            "would change size on pool \"local\" (1048576 → 4194304 bytes)",
            Box::new(|| b.storage.round_creates(4 << 20)),
        ),
        (
            "NBD server closed the connection",
            Box::new(|| {
                a.hv.fail_next_mirror(DriverError::Migration(
                    "disk mirror opl-mirror-0 failed: NBD server closed the connection".into(),
                ))
            }),
        ),
        (
            "disk mirror opl-mirror-0 failed: Input/output error",
            Box::new(|| a.hv.fail_next_switchover("Input/output error")),
        ),
        (
            "load of migration failed",
            Box::new(|| {
                b.hv.fail_next_incoming_wait(DriverError::Migration(
                    "load of migration failed".into(),
                ))
            }),
        ),
    ];
    for (n, (why, inject)) in failures.iter().enumerate() {
        inject();
        let task = migrate(&admin, "node2").await;
        b.storage.round_creates(0);
        assert_eq!(task["status"]["state"], "failed", "{task}");
        let error = task["status"]["error"].as_str().unwrap();
        assert!(error.contains(why), "{error}");
        assert_still_on_a(&a, &b, vm.id).await;
        assert!(!b.storage.has_file(volume), "{why}");
        assert_eq!(b.storage.deleted().len(), n + 1, "{why}");
        assert!(a.storage.has_file(volume));
        assert!(a.storage.deleted().is_empty());
        assert!(!disk_record(&root, &a, &task).exists(), "{why}");
        assert!(!disk_record(&root, &b, &task).exists(), "{why}");
        let current = volume_of(&a, volume);
        assert_eq!(current.status.node, Some(a.id));
        assert_eq!(current.spec.pool, "local");
        assert!(a.hv.mirroring(vm.id).is_empty());
    }

    // B에 같은 볼륨이 이미 있다(공유인 풀을 로컬로 설정했다): 그 파일은 지우지 않는다.
    b.storage.place(volume, LOCAL_SIZE);
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let error = task["status"]["error"].as_str().unwrap();
    assert!(
        error.contains(
            "volume \"root\" already exists on node \"node2\" in pool \"local\"; is the pool really node-local?"
        ),
        "{error}"
    );
    assert!(b.storage.has_file(volume));
    assert_eq!(b.storage.deleted().len(), failures.len());
    assert_still_on_a(&a, &b, vm.id).await;
    // 다시 하면 된다.
    let task = admin.act("web", "reboot").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

/// A → B로 옮긴 뒤 A의 원본을 지우지 못했다(남은 사본과 기록). VM이 A로 되돌아오면 A가 받기 전에
/// 기록대로 남은 사본을 지우고 새로 만든다. B는 자기 사본을 지운다.
#[tokio::test]
async fn a_vm_coming_back_replaces_the_copy_left_on_its_old_node() {
    let (root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (vm, volume) = running_vm_with_local_disk(&a, &admin).await;

    a.storage.fail_deletes_unmounted(1);
    let first = migrate(&admin, "node2").await;
    assert_eq!(first["status"]["state"], "succeeded", "{first}");
    assert!(a.storage.has_file(volume));
    assert!(disk_record(&root, &a, &first).exists());
    assert_eq!(volume_of(&a, volume).status.node, Some(b.id));
    wait_vm(&b, vm.id, "running on B", |v| {
        v.status.phase == VmPhase::Running && v.status.node == Some(b.id)
    })
    .await;
    // A가 status를 Running(B)으로 쓴 뒤에도 B의 reconciler가 받은 QEMU를 이어서 실행하기 전에는
    // 멈춰 있다. 그 사이에 되돌리면 B의 Task가 실행 중이 아닌 VM으로 거절한다.
    let deadline = Instant::now() + WAIT;
    while runtime_status(&b, vm.id).await != Some(RuntimeStatus::Running) {
        assert!(Instant::now() < deadline, "B did not continue the VM");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let back = migrate(&admin, "node1").await;
    assert_eq!(back["status"]["state"], "succeeded", "{back}");
    assert_eq!(back["spec"]["node"], b.id.to_string());
    assert_eq!(a.storage.deleted(), [volume]);
    assert!(a.storage.has_file(volume));
    assert!(!disk_record(&root, &a, &first).exists());
    assert!(!b.storage.has_file(volume));
    assert!(b.storage.deleted().contains(&volume));
    assert_eq!(volume_of(&a, volume).status.node, Some(a.id));
    wait_vm(&a, vm.id, "running on A", |v| {
        v.status.phase == VmPhase::Running && v.status.node == Some(a.id)
    })
    .await;
}

/// 원본이 확정한 뒤 마무리 전에 A의 실행기가 멈췄다(opld가 내려감): B의 reconciler가 넘겨받으며
/// 볼륨 기록을 B로 고치고 표시를 지운다. A의 실행기가 다시 뜨면 정리가 남은 원본 QEMU를 끄고 기록
/// 파일대로 원본 볼륨을 지운다. B의 사본은 그대로다.
#[tokio::test]
async fn source_stopping_after_the_commit_is_finished_by_both_nodes() {
    let (root, mut a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (vm, volume) = running_vm_with_local_disk(&a, &admin).await;

    b.hv.hold_next_incoming_wait();
    let (status, task) = admin
        .post("/vms/web/migrate", serde_json::json!({ "node": "node2" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    b.hv.incoming_wait_held().await;
    // 받기를 확인한 원본 Task의 확정 쓰기(`commit`)와 같다. 그 직후 마무리 전에 실행기가 멈춘다.
    let current = a.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    let mut spec = current.spec.clone();
    spec.node = Some(b.id);
    a.cluster
        .update_spec(vm.id, Some(current.revision), current.labels.clone(), &spec)
        .await
        .unwrap();
    a.stop_runner().await;
    b.hv.release_incoming_wait();

    wait_vm(&b, vm.id, "taken over by B", |v| {
        v.status.migration.is_none()
            && v.status.phase == VmPhase::Running
            && v.status.node == Some(b.id)
    })
    .await;
    let moved = volume_of(&a, volume);
    assert_eq!(moved.status.node, Some(b.id));
    assert_eq!(moved.spec.pool, "local");
    // A는 아직 원본을 지우지 않았다.
    assert!(a.storage.has_file(volume));
    assert!(disk_record(&root, &a, &task).exists());

    a.start_runner().await;
    until("source volume deleted", || !a.storage.has_file(volume)).await;
    assert_eq!(a.storage.deleted(), [volume]);
    assert!(!disk_record(&root, &a, &task).exists());
    assert_eq!(runtime_status(&a, vm.id).await, None);
    assert!(b.storage.has_file(volume));
    assert!(b.storage.deleted().is_empty());
    assert_eq!(
        runtime_status(&b, vm.id).await,
        Some(RuntimeStatus::Running)
    );
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let error = task["status"]["error"].as_str().unwrap();
    assert!(error.starts_with("interrupted"), "{error}");
}

/// 디스크를 복사하는 중에 A의 실행기가 다시 시작했다: Task는 끝나지 않은 것으로 실패하고, A의
/// reconciler가 남은 미러를 치우고 표시를 지우며 원본은 계속 돈다. B의 정리(시작할 때와 30분마다)가
/// 받는 QEMU를 끄고 기록 파일대로 만든 사본을 지운다. A의 원본 파일은 그대로다.
#[tokio::test]
async fn restarting_the_source_while_copying_rolls_the_migration_back() {
    let (root, mut a, mut b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (vm, volume) = running_vm_with_local_disk(&a, &admin).await;

    a.hv.hold_next_mirror();
    let (status, task) = admin
        .post("/vms/web/migrate", serde_json::json!({ "node": "node2" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    a.hv.mirror_held().await;
    assert_eq!(a.hv.mirroring(vm.id), [0]);
    assert!(b.storage.has_file(volume));
    assert!(b.hv.is_incoming(vm.id));

    a.stop_runner().await;
    a.start_runner().await;
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let error = task["status"]["error"].as_str().unwrap();
    assert!(error.starts_with("interrupted"), "{error}");
    wait_vm(&a, vm.id, "rolled back on A", |v| {
        v.status.migration.is_none() && v.status.phase == VmPhase::Running
    })
    .await;
    until("mirror cleared", || a.hv.mirroring(vm.id).is_empty()).await;
    assert_eq!(
        runtime_status(&a, vm.id).await,
        Some(RuntimeStatus::Running)
    );
    let current = volume_of(&a, volume);
    assert_eq!(current.status.node, Some(a.id));
    assert!(a.storage.has_file(volume));
    assert!(a.storage.deleted().is_empty());

    // B의 정리는 B의 복제본을 읽는다: 되돌림이 B에 복제된 뒤 다시 시작한다(아니면 다음 정리는 30분 뒤).
    wait_vm(&b, vm.id, "rolled back on B", |v| {
        v.status.migration.is_none()
    })
    .await;
    b.stop_runner().await;
    b.start_runner().await;
    until("copy deleted on B", || !b.storage.has_file(volume)).await;
    assert_eq!(b.storage.deleted(), [volume]);
    assert!(!disk_record(&root, &b, &task).exists());
    assert!(!b.hv.is_incoming(vm.id));
    assert_eq!(runtime_status(&b, vm.id).await, None);
    assert!(a.storage.has_file(volume));
}

/// 복사하는 동안 다른 쪽이 Task를 끝냈으면(실패로 기록) 진행률 쓰기가 Task를 `running`으로 되살리지
/// 않는다.
#[tokio::test]
async fn progress_does_not_revive_a_finished_task() {
    let (_root, a, _b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    running_vm_with_local_disk(&a, &admin).await;

    a.hv.hold_next_mirror();
    a.hv.delay_migrations(Duration::from_millis(500));
    let (status, task) = admin
        .post("/vms/web/migrate", serde_json::json!({ "node": "node2" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let id: Uuid = task["id"].as_str().unwrap().parse().unwrap();
    a.hv.mirror_held().await;
    until("copy progress", || {
        let t = a.cluster.get::<TaskSpec>(id).unwrap().unwrap();
        t.status
            .progress
            .is_some_and(|p| p.stage == "copying-disks")
    })
    .await;
    let failed = TaskStatus {
        state: TaskState::Failed,
        error: Some("ended elsewhere".into()),
        progress: None,
        ..Default::default()
    };
    a.cluster
        .update_status::<TaskSpec>(id, &failed)
        .await
        .unwrap();
    a.hv.release_mirror();
    // 복사가 끝나 메모리 단계에 들어가도(보내기는 500ms 걸린다) 쓰지 않는다.
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(400) {
        let t = a.cluster.get::<TaskSpec>(id).unwrap().unwrap();
        assert_eq!(t.status, failed);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// 디렉터리 풀 `pool`을 만든다. `shared`면 두 노드가 함께 쓰는 풀이다.
async fn dir_pool(a: &Node, pool: &str, shared: bool) {
    let pool: StoragePool = Resource::new(
        pool,
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: format!("/nonexistent/opl-{pool}").into(),
            },
            nodes: vec![],
            shared,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    a.cluster.create(&pool).await.unwrap();
}

/// 노드 `on`에서 도는 VM `name`. 디스크는 풀 `pool`의 볼륨 `{name}-root`다.
async fn running_vm_on_pool(
    a: &Node,
    admin: &common::Client,
    name: &str,
    pool: &str,
    on: Uuid,
) -> orbivisor_types::vm::Vm {
    let mut volume: Volume = Resource::new(
        format!("{name}-root"),
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: pool.into(),
            size_bytes: 1 << 20,
            format: ImageFormat::Raw,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    volume.status.node = Some(on);
    volume.status.phase = VolumePhase::Ready;
    a.cluster.create(&volume).await.unwrap();
    let mut req = vm_request(name);
    req["spec"]["node"] = serde_json::json!(on);
    req["spec"]["disks"] = serde_json::json!([{ "volume": volume.name, "bus": "virtio-blk" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act(name, "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    a.cluster.get_by_name::<VmSpec>(name).unwrap().unwrap()
}

/// 노드 `node`를 비우는 Task를 만든다.
async fn drain(admin: &common::Client, node: &str) -> serde_json::Value {
    let (status, task) = admin
        .post(&format!("/nodes/{node}/drain"), serde_json::Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    task
}

fn node_of(a: &Node, id: Uuid) -> Option<Uuid> {
    a.cluster.get::<VmSpec>(id).unwrap().unwrap().spec.node
}

#[tokio::test]
async fn drain_moves_running_vms_to_the_other_node() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    dir_pool(&a, "nas", true).await;
    let app1 = running_vm_on_pool(&a, &admin, "app1", "nas", a.id).await;
    let app2 = running_vm_on_pool(&a, &admin, "app2", "nas", a.id).await;

    // B의 API로 요청해도 비우기 Task는 비울 노드 A에서 돈다.
    let admin_b = login_at(&b.base, "admin", ADMIN_PASSWORD).await;
    let task = drain(&admin_b, "node1").await;
    assert_eq!(task["spec"]["node"], a.id.to_string());
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(node_of(&a, app1.id), Some(b.id));
    assert_eq!(node_of(&a, app2.id), Some(b.id));
    // 둘 다 옮겼다(노드당 보내기 수만큼 함께 — 계획 118, 끝나는 차례는 정해지지 않음).
    let mut moved: Vec<Uuid> = a.hv.migrations().into_iter().map(|(id, _)| id).collect();
    moved.sort();
    let mut want = vec![app1.id, app2.id];
    want.sort();
    assert_eq!(moved, want);
    for vm in [&app1, &app2] {
        wait_vm(&b, vm.id, "running on B", |v| {
            v.status.phase == VmPhase::Running && v.status.node == Some(b.id)
        })
        .await;
    }
    let node = a.cluster.get::<NodeSpec>(a.id).unwrap().unwrap();
    assert!(node.spec.maintenance);
}

/// 계획 175: 컨테이너는 꺼서 옮기고 다시 켠다. 함께 있는 VM은 그대로 라이브로 옮겨진다.
#[tokio::test]
async fn drain_restarts_containers_and_migrates_the_vms() {
    let (_root, a, b) = two_nodes().await;
    for node in [&a, &b] {
        let mut status = a.cluster.get::<NodeSpec>(node.id).unwrap().unwrap().status;
        status.containers = Some(orbivisor_types::container::NodeContainers {
            ready: true,
            reason: None,
            lxcfs: false,
            no_selinux: false,
            isolation: None,
        });
        a.cluster
            .update_status::<NodeSpec>(node.id, &status)
            .await
            .unwrap();
    }
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    dir_pool(&a, "nas", true).await;
    let app = running_vm_on_pool(&a, &admin, "app", "nas", a.id).await;
    let mut root: Volume = Resource::new(
        "web-root",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "nas".into(),
            size_bytes: 1 << 20,
            format: ImageFormat::Raw,
            content: orbivisor_types::storage::VolumeContent::Rootfs,
            base: None,
            replica_of: None,
        },
    );
    root.status.phase = VolumePhase::Ready;
    a.cluster.create(&root).await.unwrap();
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(a.id);
    req["spec"]["container"] = serde_json::json!({});
    req["spec"]["disks"] = serde_json::json!([{ "volume": "web-root", "bus": "virtio-blk" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let web = a.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();

    let task = admin.wait_task(&drain(&admin, "node1").await).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let live: Vec<Uuid> = a.hv.migrations().into_iter().map(|(id, _)| id).collect();
    assert_eq!(live, [app.id]);
    for vm in [&app, &web] {
        assert_eq!(node_of(&a, vm.id), Some(b.id));
        wait_vm(&b, vm.id, "running on B", |v| {
            v.status.phase == VmPhase::Running && v.status.node == Some(b.id)
        })
        .await;
    }
}

/// 로컬 디스크 VM도 B의 같은 이름 풀로 디스크를 복사해 옮긴다(볼륨 기록이 B로 가고 A의 원본이
/// 지워진다). 스냅샷이 있는 로컬 디스크 VM은 이유와 함께 남아 A에서 계속 돈다.
#[tokio::test]
async fn drain_moves_vms_with_local_disks() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    dir_pool(&a, "nas", true).await;
    dir_pool(&a, "local", false).await;
    let app = running_vm_on_pool(&a, &admin, "app", "nas", a.id).await;
    let db = running_vm_on_pool(&a, &admin, "db", "local", a.id).await;
    let snap = running_vm_on_pool(&a, &admin, "snap", "local", a.id).await;
    let mut volumes = Vec::new();
    for name in ["db-root", "snap-root"] {
        let volume = a.cluster.get_by_name::<VolumeSpec>(name).unwrap().unwrap();
        a.storage.place(volume.id, 1 << 20);
        volumes.push(volume.id);
    }
    let mut snapshot: orbivisor_types::snapshot::Snapshot = Resource::new(
        "",
        orbivisor_types::snapshot::SnapshotSpec {
            vm: snap.id,
            name: "s1".into(),
            parent: None,
            memory: false,
            description: String::new(),
            scheduled: false,
            vm_spec: snap.spec.clone(),
            hardware: None,
        },
    );
    snapshot.name = snapshot.id.to_string();
    a.cluster.create(&snapshot).await.unwrap();

    let task = admin.wait_task(&drain(&admin, "node1").await).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert_eq!(
        task["status"]["error"],
        "1 VM(s) were not moved: snap (disks on a local pool and snapshots)"
    );
    assert_eq!(node_of(&a, app.id), Some(b.id));
    assert_eq!(node_of(&a, db.id), Some(b.id));
    // 같은 이름의 풀로 옮겼다(`pool` 없음).
    let (_, tasks) = a.cluster.list::<TaskSpec>().unwrap();
    assert!(tasks.iter().any(|t| t.spec.target == db.id
        && t.spec.op
            == TaskOp::VmMigrate {
                pools: Default::default(),
                node: b.id,
                pool: None
            }));
    let moved = volume_of(&a, volumes[0]);
    assert_eq!(moved.status.node, Some(b.id));
    assert_eq!(moved.spec.pool, "local");
    assert!(b.storage.has_file(volumes[0]));
    // 원본은 VM이 넘어간 뒤에 지운다(드레인은 그때까지 기다리지 않는다).
    let deadline = Instant::now() + WAIT;
    while a.storage.deleted().is_empty() {
        assert!(Instant::now() < deadline, "the source disk is still on A");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(a.storage.deleted(), [volumes[0]]);
    wait_vm(&b, db.id, "running on B", |v| {
        v.status.phase == VmPhase::Running && v.status.node == Some(b.id)
    })
    .await;
    // 옮기지 못한 VM은 A에서 계속 돈다.
    let snap = a.cluster.get::<VmSpec>(snap.id).unwrap().unwrap();
    assert_eq!(snap.spec.node, Some(a.id));
    assert_eq!(snap.status.phase, VmPhase::Running);
    assert_eq!(
        runtime_status(&a, snap.id).await,
        Some(RuntimeStatus::Running)
    );
    assert!(a.storage.has_file(volumes[1]));
}

/// 비우기를 시작할 때 이 노드로 들어오던 VM도 들어온 뒤 옮긴다. 성공하면 노드가 비어 있다.
#[tokio::test]
async fn drain_also_moves_a_vm_that_was_coming_in() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    dir_pool(&a, "nas", true).await;
    let app = running_vm_on_pool(&a, &admin, "app", "nas", b.id).await;

    b.hv.delay_migrations(Duration::from_millis(500));
    let (status, migrate) = admin
        .post("/vms/app/migrate", serde_json::json!({ "node": "node1" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{migrate}");
    let task = drain(&admin, "node1").await;
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let migrate = admin.wait_task(&migrate).await;
    assert_eq!(migrate["status"]["state"], "succeeded", "{migrate}");
    // B → A로 들어온 뒤 비우기가 다시 B로 옮겼다.
    let moved: Vec<Uuid> = a.hv.migrations().into_iter().map(|(id, _)| id).collect();
    assert_eq!(moved, [app.id]);
    assert_eq!(node_of(&a, app.id), Some(b.id));
}

/// hard affinity 묶음의 앞 구성원이 옮겨진 뒤 짝의 마이그레이션이 실패하면 짝은 남고 묶음은 갈라진 채다
/// (앞 구성원을 되돌리지 않는다).
#[tokio::test]
async fn a_partner_whose_migration_fails_stays_behind() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    dir_pool(&a, "nas", true).await;
    let db = running_vm_on_pool(&a, &admin, "db", "nas", a.id).await;
    let web = running_vm_on_pool(&a, &admin, "web", "nas", a.id).await;
    let rule: PlacementRule = Resource::new(
        "together",
        PlacementRuleSpec {
            kind: RuleKind::Affinity,
            vms: vec!["db".into(), "web".into()],
            vm_tag: None,
            nodes: vec![],
            node_tag: None,
            weight: None,
            enabled: true,
            ha_may_violate: false,
            node_group: None,
        },
    );
    a.cluster.create(&rule).await.unwrap();

    // 보내기를 늦춰, 앞 구성원(db)이 옮겨진 뒤 짝(web)의 보내기가 실패하게 한다.
    a.hv.delay_migrations(Duration::from_millis(300));
    let task = drain(&admin, "node1").await;
    until("db moved", || node_of(&a, db.id) == Some(b.id)).await;
    a.hv.fail_next_migrate(DriverError::Migration("connection reset".into()));
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let error = task["status"]["error"].as_str().unwrap();
    assert!(
        error.starts_with("1 VM(s) were not moved: web (") && error.contains("connection reset"),
        "{error}"
    );
    assert_eq!(node_of(&a, db.id), Some(b.id));
    assert_eq!(node_of(&a, web.id), Some(a.id));
}

/// 옮기는 동안 유지보수를 끝내면 도는 마이그레이션이 끝난 뒤 멈춘다. 비우기는 노드당 보내기 수(기본 2, 계획 118)만큼 함께
/// 옮기므로 셋째 VM은 남는다.
#[tokio::test]
async fn ending_maintenance_stops_the_drain() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    dir_pool(&a, "nas", true).await;
    let app1 = running_vm_on_pool(&a, &admin, "app1", "nas", a.id).await;
    let _app2 = running_vm_on_pool(&a, &admin, "app2", "nas", a.id).await;
    let app3 = running_vm_on_pool(&a, &admin, "app3", "nas", a.id).await;

    // 앞 둘의 보내기가 끝나기 전에 유지보수를 끝내도록 넉넉히 늦춘다(부하 큰 기계에서도).
    a.hv.delay_migrations(Duration::from_secs(3));
    let task = drain(&admin, "node1").await;
    wait_vm(&a, app1.id, "migrating", |v| {
        v.status.phase == VmPhase::Migrating
    })
    .await;
    let (status, node) = admin.get("/nodes/node1").await;
    assert_eq!(status, StatusCode::OK, "{node}");
    let mut spec = node["spec"].clone();
    spec["maintenance"] = serde_json::json!(false);
    let (status, body) = admin
        .put(
            "/nodes/node1",
            serde_json::json!({ "spec": spec }),
            node["revision"].as_u64(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert_eq!(task["status"]["error"], "drain stopped: maintenance ended");
    assert_eq!(node_of(&a, app1.id), Some(b.id));
    assert_eq!(node_of(&a, app3.id), Some(a.id));
}

/// `found`가 참이 될 때까지 `GET /audit?{query}`를 다시 부른다(쓰기 스레드와 복제를 기다린다).
async fn audit_until(
    admin: &common::Client,
    query: &str,
    found: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let start = Instant::now();
    loop {
        let (status, body) = admin.get(&format!("/audit?{query}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if found(&body) {
            return body;
        }
        assert!(start.elapsed() < WAIT, "audit: {body:#}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 응답 항목의 노드 이름
fn audit_nodes(body: &serde_json::Value) -> Vec<&str> {
    body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["node"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn audit_entries_of_both_nodes_are_merged() {
    let (_root, a, mut b) = two_nodes().await;
    // 로그인(세션과 토큰 만들기)이 각 노드의 감사 로그에 적힌다.
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    login_at(&b.base, "admin", ADMIN_PASSWORD).await;
    let both = |body: &serde_json::Value| {
        let nodes = audit_nodes(body);
        nodes.contains(&"node1") && nodes.contains(&"node2")
    };
    let body = audit_until(&admin, "action=/tokens", both).await;
    assert_eq!(body["unreachable"], serde_json::json!([]));
    assert_eq!(body["disabled"], serde_json::json!([]));
    assert_eq!(body["truncated"], false);
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{body:#}");
    // 두 노드의 항목을 합쳐 새 것부터
    let times: Vec<u64> = entries
        .iter()
        .map(|e| e["time"].as_u64().unwrap())
        .collect();
    assert!(times[0] >= times[1], "{body:#}");
    // 노드로 거르면 그 노드만 묻는다. 한 노드가 limit을 넘기면 잘렸다고 알린다.
    let body = audit_until(&admin, "node=node2", |_| true).await;
    assert!(
        !audit_nodes(&body).is_empty() && audit_nodes(&body).iter().all(|n| *n == "node2"),
        "{body:#}"
    );
    let body = audit_until(&admin, "node=node2&limit=1", |_| true).await;
    assert_eq!(audit_nodes(&body), ["node2"]);
    assert_eq!(body["truncated"], true);

    // 위트니스는 API가 없어 묻지 않는다(닿지 않는 노드에도 넣지 않는다).
    let node = a.cluster.get::<NodeSpec>(b.id).unwrap().unwrap();
    let witness = NodeSpec {
        witness: true,
        ..node.spec.clone()
    };
    a.cluster
        .update_spec(b.id, None, node.labels.clone(), &witness)
        .await
        .unwrap();
    let body = audit_until(&admin, "", |body| !audit_nodes(body).contains(&"node2")).await;
    assert_eq!(body["unreachable"], serde_json::json!([]));
    a.cluster
        .update_spec(b.id, None, node.labels.clone(), &node.spec)
        .await
        .unwrap();
    audit_until(&admin, "", |body| audit_nodes(body).contains(&"node2")).await;

    // B의 노드 간 서버를 멈추면 B는 닿지 않는 노드다. A의 항목은 그대로 온다.
    let _ = b.peer_stop.take().unwrap().send(());
    b.peer_server.take().unwrap().await.unwrap();
    let body = audit_until(&admin, "", |body| {
        body["unreachable"] != serde_json::json!([])
    })
    .await;
    assert_eq!(body["unreachable"], serde_json::json!(["node2"]));
    let nodes = audit_nodes(&body);
    assert!(
        !nodes.is_empty() && nodes.iter().all(|n| *n == "node1"),
        "{body:#}"
    );
}

#[tokio::test]
async fn a_node_with_the_audit_log_off_is_disabled_not_unreachable() {
    let (_root, a, _b) = two_nodes_with(None, false, true, true).await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let body = audit_until(&admin, "", |body| {
        audit_nodes(body).contains(&"node1") && body["disabled"] != serde_json::json!([])
    })
    .await;
    assert_eq!(body["disabled"], serde_json::json!(["node2"]));
    assert_eq!(body["unreachable"], serde_json::json!([]));
    assert!(audit_nodes(&body).iter().all(|n| *n == "node1"), "{body:#}");
}

/// 노드 점은 `t` 1000·2000(CPU는 노드 id의 첫 바이트), VM 점은 어떤 VM이든 `vm_times`.
/// 시험용 게스트 에이전트 소스: 정보의 호스트 이름은 `{노드 이름}-guest`이고, 비밀번호 설정을 (사용자, 비밀번호)로 적는다.
struct NodeGuest {
    hostname: String,
    passwords: std::sync::Mutex<Vec<(String, String)>>,
    /// 파일 일(계획 69)은 이 노드의 가짜 하이퍼바이저로
    hv: Arc<MockHypervisor>,
}

#[async_trait::async_trait]
impl orbivisor_peer::GuestAgentSource for NodeGuest {
    async fn info(&self, _vm: Uuid, _refresh: bool) -> orbivisor_types::guest::GuestInfoResponse {
        orbivisor_types::guest::GuestInfoResponse {
            state: orbivisor_types::guest::GuestInfoState::Answered,
            info: Some(orbivisor_types::guest::GuestInfo {
                hostname: Some(self.hostname.clone()),
                ..Default::default()
            }),
        }
    }

    async fn set_password(
        &self,
        _vm: Uuid,
        user: &str,
        password: &str,
    ) -> Result<(), orbivisor_peer::GuestAgentError> {
        self.passwords
            .lock()
            .unwrap()
            .push((user.into(), password.into()));
        Ok(())
    }

    async fn file(
        &self,
        vm: Uuid,
        op: orbivisor_types::file_restore::GuestFileOp,
    ) -> Result<orbivisor_types::file_restore::GuestFileAnswer, orbivisor_peer::GuestAgentError>
    {
        use orbivisor_driver::Hypervisor;
        self.hv
            .guest_file(vm, &op)
            .await
            .map_err(|e| orbivisor_peer::GuestAgentError::Unavailable(e.to_string()))
    }
}

struct FakeMetrics {
    node: Uuid,
    vm_times: Vec<i64>,
}

impl MetricsSource for FakeMetrics {
    /// 기록: CPU 열은 노드 id 첫 바이트, `mem_used` 열은 VM·풀이면 1, 노드면 2다. `Digest`의 상위 VM은 이 노드가 주인인
    /// VM이 없으므로 그 질의의 `top`을 CPU로 쓴 가짜 VM 하나다(Raft에 없어 API가 뺀다).
    fn history(&self, q: &HistoryQuery) -> Result<HistoryReply, HistoryError> {
        let digest = matches!(q.scope, HistoryScope::Digest { .. });
        let mem = match q.scope {
            HistoryScope::Node
            | HistoryScope::Digest { .. }
            | HistoryScope::Demand
            | HistoryScope::Power => 2.0,
            HistoryScope::Vm { .. }
            | HistoryScope::Pool { .. }
            | HistoryScope::Gpu { .. }
            | HistoryScope::VmGpu { .. }
            | HistoryScope::Lb { .. }
            | HistoryScope::LbScale { .. }
            | HistoryScope::LbList
            | HistoryScope::LbProxies => 1.0,
        };
        let cf = |v: f32| HistoryCf {
            avg: vec![Some(v)],
            ..HistoryCf::default()
        };
        Ok(HistoryReply {
            tier: Tier::Raw5s,
            step_ms: 5_000,
            start: q.from.div_euclid(5_000) * 5_000,
            columns: BTreeMap::from([
                ("cpu".into(), cf(f32::from(self.node.as_bytes()[0]))),
                ("mem_used".into(), cf(mem)),
            ]),
            stats: BTreeMap::new(),
            pct: BTreeMap::new(),
            covered_from: None,
            top: if digest {
                vec![TopVm {
                    vm: Uuid::from_u128(u128::from(self.node.as_bytes()[0])),
                    cpu: Some(1.0),
                    mem_rss: None,
                }]
            } else {
                vec![]
            },
            host_mem_mib: None,
            lb_members: vec![],
            lb_proxies: vec![],
        })
    }

    fn read(&self, q: &MetricsQuery) -> MetricsReply {
        let after = |t: &i64| q.since.is_none_or(|since| *t > since);
        match q.scope {
            MetricsScope::Nodes => MetricsReply {
                node: Some(NodeSeries {
                    node: self.node,
                    samples: [1_000, 2_000]
                        .into_iter()
                        .filter(after)
                        .map(|t| NodeSample {
                            t,
                            cpu: Some(f64::from(self.node.as_bytes()[0])),
                            mem_used_mib: None,
                            mem_total_mib: None,
                            disk_read_bps: None,
                            disk_write_bps: None,
                            net_rx_bps: None,
                            net_tx_bps: None,
                            fs_used_mib: None,
                            fs_total_mib: None,
                            interfaces: Vec::new(),
                            temp_max_c: None,
                            net_errors: None,
                            power_w: None,
                            power_source: None,
                            power_age_s: None,
                            power_estimated: false,
                            co2_rate: None,
                            gpus: Vec::new(),
                            power_gpu_w: None,
                            cpu_steal: None,
                            cpu_iowait: None,
                            disk_latency_ms: None,
                        })
                        .collect(),
                }),
                vms: vec![],
            },
            MetricsScope::Vm { id } => MetricsReply {
                node: None,
                vms: vec![VmSeries {
                    vm: id,
                    node: self.node,
                    samples: (self.vm_times.iter().copied())
                        .filter(after)
                        .map(|t| VmSample {
                            t,
                            cpu: None,
                            mem_rss_mib: None,
                            disk_read_bps: None,
                            disk_write_bps: None,
                            disk_read_iops: None,
                            disk_write_iops: None,
                            net_rx_bps: None,
                            net_tx_bps: None,
                            power_w: None,
                            gpus: Vec::new(),
                            cpu_wait: None,
                            memory: None,
                            disk_latency_ms: None,
                        })
                        .collect(),
                }],
            },
            MetricsScope::Vms { ref ids, last } => MetricsReply {
                node: None,
                vms: ids
                    .iter()
                    .map(|id| {
                        let mut times: Vec<i64> =
                            self.vm_times.iter().copied().filter(after).collect();
                        times.drain(..times.len().saturating_sub(last as usize));
                        VmSeries {
                            vm: *id,
                            node: self.node,
                            samples: times
                                .into_iter()
                                .map(|t| VmSample {
                                    t,
                                    cpu: Some(f64::from(self.node.as_bytes()[0])),
                                    mem_rss_mib: Some(100),
                                    disk_read_bps: None,
                                    disk_write_bps: None,
                                    disk_read_iops: None,
                                    disk_write_iops: None,
                                    net_rx_bps: None,
                                    net_tx_bps: None,
                                    power_w: None,
                                    gpus: Vec::new(),
                                    cpu_wait: None,
                                    memory: None,
                                    disk_latency_ms: None,
                                })
                                .collect(),
                        }
                    })
                    .collect(),
            },
        }
    }
}

/// 응답 노드 시리즈의 노드 id
fn metrics_nodes(body: &serde_json::Value) -> Vec<Uuid> {
    body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| serde_json::from_value(n["node"].clone()).unwrap())
        .collect()
}

#[tokio::test]
async fn metrics_of_the_other_node_are_read_over_rpc() {
    let (_root, a, mut b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (status, body) = admin.get("/metrics/nodes?since=1000").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 노드 이름 순
    assert_eq!(metrics_nodes(&body), [a.id, b.id], "{body:#}");
    assert_eq!(body["nodes"][1]["samples"][0]["t"], 2_000);
    assert_eq!(
        body["nodes"][1]["samples"][0]["cpu"],
        f64::from(b.id.as_bytes()[0])
    );
    assert_eq!(body["unreachable"], serde_json::json!([]));
    assert_eq!(body["unsupported"], serde_json::json!([]));

    let (status, body) = admin.get("/nodes/node2/metrics").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["node"], serde_json::json!(b.id));
    assert_eq!(body["samples"].as_array().unwrap().len(), 2);

    // VM 지표는 두 노드의 점(A 1000·3000, B 2000)을 시각 순으로 합친다.
    let (status, vm) = admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let (status, body) = admin.get("/vms/web/metrics").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["vm"], vm["id"]);
    let times: Vec<_> = body["samples"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["t"].as_i64().unwrap())
        .collect();
    assert_eq!(times, [1_000, 2_000, 3_000]);
    let (_, body) = admin.get("/vms/web/metrics?since=3000").await;
    assert_eq!(body["samples"], serde_json::json!([]));

    // B의 노드 간 서버를 멈추면 B는 닿지 않는 노드다. A의 점은 그대로 온다.
    let _ = b.peer_stop.take().unwrap().send(());
    b.peer_server.take().unwrap().await.unwrap();
    let (status, body) = admin.get("/metrics/nodes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(metrics_nodes(&body), [a.id]);
    assert_eq!(body["unreachable"], serde_json::json!(["node2"]));
    assert_eq!(body["unsupported"], serde_json::json!([]));
    let (status, body) = admin.get("/vms/web/metrics").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["samples"].as_array().unwrap().len(), 2);
    assert_eq!(body["unreachable"], serde_json::json!(["node2"]));
    let (status, body) = admin.get("/nodes/node2/metrics").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "node_unreachable");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .starts_with("node \"node2\" did not answer: "),
        "{body}"
    );
}

/// VM 사용 목록에서 이름이 `name`인 줄
fn usage_row<'a>(body: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    body["vms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == name)
        .unwrap_or_else(|| panic!("{name}: {body:#}"))
}

/// 계획 80-4: VM 사용 목록은 VM이 도는 노드(B)에 노드 사이 RPC로 VM 여럿을 한 번에 묻는다. 꺼진 VM은 묻지 않고 `stopped`,
/// B가 기능 `vm-metrics-list`를 알리지 않으면(옛 노드) 묻지 않고 `unsupported`, B가 닿지 않으면 `unavailable`이다.
#[tokio::test]
async fn vm_usage_is_read_from_the_node_running_the_vm() {
    let (_root, a, mut b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(b.id);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (status, body) = admin.post("/vms", vm_request("off")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let deadline = Instant::now() + WAIT;
    loop {
        let (_, vm) = admin.get("/vms/web").await;
        if vm["status"]["phase"] == "running" {
            break;
        }
        assert!(Instant::now() < deadline, "{vm}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let (status, body) = admin.get("/metrics/vms").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 2);
    assert_eq!(body["unreachable"], serde_json::json!([]));
    assert_eq!(body["unsupported"], serde_json::json!([]));
    let web = usage_row(&body, "web");
    assert_eq!(web["usage"], "ok", "{body:#}");
    assert_eq!(web["node"], serde_json::json!(b.id));
    assert_eq!(web["alloc"]["vcpus"], 1);
    assert_eq!(web["alloc"]["memory_mib"], 256);
    // B의 점(2000)만 — A는 묻지 않는다.
    assert_eq!(web["samples"].as_array().unwrap().len(), 1, "{body:#}");
    assert_eq!(web["samples"][0]["t"], 2_000);
    let off = usage_row(&body, "off");
    assert_eq!(off["usage"], "stopped");
    assert_eq!(off["samples"], serde_json::json!([]));
    let (_, body) = admin.get("/metrics/vms?since=2000").await;
    assert_eq!(usage_row(&body, "web")["samples"], serde_json::json!([]));

    // B가 기능을 알리지 않는다(옛 노드): 묻지 않는다.
    let node = a.cluster.get::<NodeSpec>(b.id).unwrap().unwrap();
    let mut old = node.status.clone();
    old.features
        .retain(|f| f != orbivisor_types::node::VM_METRICS_LIST);
    a.cluster
        .update_status::<NodeSpec>(b.id, &old)
        .await
        .unwrap();
    let (status, body) = admin.get("/metrics/vms").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(usage_row(&body, "web")["usage"], "unsupported");
    assert_eq!(usage_row(&body, "web")["samples"], serde_json::json!([]));
    assert_eq!(body["unsupported"], serde_json::json!(["node2"]));
    a.cluster
        .update_status::<NodeSpec>(b.id, &node.status)
        .await
        .unwrap();

    // B의 노드 간 서버를 멈추면 B의 VM은 `unavailable`이다.
    let _ = b.peer_stop.take().unwrap().send(());
    b.peer_server.take().unwrap().await.unwrap();
    let (status, body) = admin.get("/metrics/vms?sort=cpu").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(usage_row(&body, "web")["usage"], "unavailable");
    assert_eq!(usage_row(&body, "off")["usage"], "stopped");
    assert_eq!(body["unreachable"], serde_json::json!(["node2"]));
    assert_eq!(body["unsupported"], serde_json::json!([]));
}

/// 기록 조회(계획 60): 노드 기록은 그 노드에, VM 기록은 주인 노드에만 노드 사이 RPC로 묻고, 클러스터 모으기는 두 노드의
/// 열을 합친다. 닿지 않는 노드는 503·`unreachable`이다.
#[tokio::test]
async fn metrics_history_is_read_from_the_node_that_keeps_it() {
    let (_root, a, mut b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let cpu = |n: &Node| f64::from(n.id.as_bytes()[0]);

    let (status, body) = admin.get("/nodes/node2/metrics/history?range=day").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["columns"]["cpu"]["avg"], serde_json::json!([cpu(&b)]));
    assert_eq!(body["columns"]["mem_used"]["avg"], serde_json::json!([2.0]));

    // B에 놓인 VM의 기록은 B가 답한다.
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(b.id);
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let (status, body) = admin.get("/vms/web/metrics/history").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["columns"]["cpu"]["avg"], serde_json::json!([cpu(&b)]));
    assert_eq!(body["columns"]["mem_used"]["avg"], serde_json::json!([1.0]));

    // 클러스터 모으기: 코어 수(둘 다 4)로 가중한 CPU, 나머지는 합. 가짜 VM은 Raft에 없어 빠진다.
    let (status, body) = admin.get("/metrics/cluster").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["node_count"], 2, "{body:#}");
    let mean = ((cpu(&a) + cpu(&b)) / 2.0) as f32;
    assert_eq!(
        body["columns"]["cpu"]["avg"],
        serde_json::json!([f64::from(mean)])
    );
    assert_eq!(body["columns"]["mem_used"]["avg"], serde_json::json!([4.0]));
    assert_eq!(body["top"], serde_json::json!([]));
    assert_eq!(body["unreachable"], serde_json::json!([]));

    // B의 노드 간 서버를 멈추면 B는 닿지 않는다(캐시를 피해 다른 범위로 묻는다).
    let _ = b.peer_stop.take().unwrap().send(());
    b.peer_server.take().unwrap().await.unwrap();
    let (status, body) = admin.get("/nodes/node2/metrics/history").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "node_unreachable");
    let (status, body) = admin.get("/vms/web/metrics/history").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let (status, body) = admin.get("/metrics/cluster?range=week").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["node_count"], 1);
    assert_eq!(body["unreachable"], serde_json::json!(["node2"]));
}

/// 지표 소스가 없는 노드(옛 노드처럼 RPC가 `unimplemented`)의 기록은 409, 모으기에서는 `unsupported`다.
#[tokio::test]
async fn a_node_without_metrics_history_is_upgrading() {
    let (_root, a, _b) = two_nodes_with(None, true, false, true).await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (status, body) = admin.get("/nodes/node2/metrics/history").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    let (status, body) = admin.get("/metrics/cluster").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["unsupported"], serde_json::json!(["node2"]));
    assert_eq!(body["node_count"], 1);
}

/// B의 Node 리소스를 `name`으로 다시 만든다(이름을 바꾸는 명령이 없다). A가 볼 때까지 기다린다.
async fn rename_node(a: &Node, id: Uuid, name: &str) {
    let mut node = a.cluster.get::<NodeSpec>(id).unwrap().unwrap();
    a.cluster.delete::<NodeSpec>(id, None).await.unwrap();
    node.name = name.into();
    a.cluster.create(&node).await.unwrap();
    until("renamed node", || {
        a.cluster
            .get::<NodeSpec>(id)
            .unwrap()
            .is_some_and(|n| n.name == name)
    })
    .await;
}

/// 노드 목록은 id가 아니라 이름 순이고, 위트니스로 표시한 구성원은 어디에도 넣지 않는다.
#[tokio::test]
async fn node_metrics_are_sorted_by_name_and_witnesses_are_left_out() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    // 나중에 만든 B(id가 더 큼)의 이름이 앞으로 오게 한다.
    assert!(a.id < b.id);
    rename_node(&a, b.id, "node0").await;
    let (status, body) = admin.get("/metrics/nodes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(metrics_nodes(&body), [b.id, a.id], "{body:#}");

    // 위트니스는 VM을 돌리지 않아 묻지 않는다(Raft 구성원이어도 `nodes`·목록 어디에도 없다).
    let node = a.cluster.get::<NodeSpec>(b.id).unwrap().unwrap();
    let witness = NodeSpec {
        witness: true,
        ..node.spec.clone()
    };
    a.cluster
        .update_spec(b.id, None, node.labels.clone(), &witness)
        .await
        .unwrap();
    until("witness", || {
        a.cluster
            .get::<NodeSpec>(b.id)
            .unwrap()
            .is_some_and(|n| n.spec.witness)
    })
    .await;
    let (status, body) = admin.get("/metrics/nodes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(metrics_nodes(&body), [a.id], "{body:#}");
    assert_eq!(body["unreachable"], serde_json::json!([]));
    assert_eq!(body["unsupported"], serde_json::json!([]));
    admin.post("/vms", vm_request("web")).await;
    let (_, body) = admin.get("/vms/web/metrics").await;
    assert_eq!(body["samples"].as_array().unwrap().len(), 2, "{body:#}");
    assert_eq!(body["unreachable"], serde_json::json!([]));
    assert_eq!(body["unsupported"], serde_json::json!([]));
}

/// 꺼진 것으로 기록된 노드는 묻지 않고(연결 제한을 기다리지 않게) 닿지 않는 노드다. B의 서버는 떠 있으므로
/// 물었다면 B의 점이 왔을 것이다.
#[tokio::test]
async fn an_offline_node_is_unreachable_without_being_asked() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let mut node = a.cluster.get::<NodeSpec>(b.id).unwrap().unwrap();
    node.status.online = false;
    a.cluster
        .update_status::<NodeSpec>(b.id, &node.status)
        .await
        .unwrap();
    until("offline", || {
        a.cluster
            .get::<NodeSpec>(b.id)
            .unwrap()
            .is_some_and(|n| !n.status.online)
    })
    .await;
    let (status, body) = admin.get("/metrics/nodes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(metrics_nodes(&body), [a.id], "{body:#}");
    assert_eq!(body["unreachable"], serde_json::json!(["node2"]));
    assert_eq!(body["unsupported"], serde_json::json!([]));
    admin.post("/vms", vm_request("web")).await;
    let (_, body) = admin.get("/vms/web/metrics").await;
    assert_eq!(body["samples"].as_array().unwrap().len(), 2, "{body:#}");
    assert_eq!(body["unreachable"], serde_json::json!(["node2"]));
    let (status, body) = admin.get("/nodes/node2/metrics").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "node_unreachable");
    assert_eq!(body["message"], "node \"node2\" is offline");
}

#[tokio::test]
async fn a_node_without_metrics_is_unsupported_not_unreachable() {
    let (_root, a, _b) = two_nodes_with(None, true, false, true).await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (status, body) = admin.get("/metrics/nodes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(metrics_nodes(&body), [a.id]);
    assert_eq!(body["unsupported"], serde_json::json!(["node2"]));
    assert_eq!(body["unreachable"], serde_json::json!([]));
    let (status, body) = admin.get("/nodes/node2/metrics").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    assert_eq!(
        body["message"],
        "node \"node2\" does not report metrics yet"
    );
}

/// `found`가 참이 될 때까지 기다린다(복제를 기다린다).
async fn until(what: &str, found: impl Fn() -> bool) {
    let start = Instant::now();
    while !found() {
        assert!(start.elapsed() < WAIT, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// opld가 클러스터를 만들 때처럼 클러스터 정보(CA 키)를 두고, 외부 사용자를 쓰도록 두 노드가 이 빌드를 돈다.
async fn allow_external_users(a: &Node, b: &Node) {
    common::seed_cluster_info(&a.cluster).await;
    for node in [a, b] {
        let mut status = a.cluster.get::<NodeSpec>(node.id).unwrap().unwrap().status;
        status.version = Some(orbivisor_types::version::BUILD.into());
        a.cluster
            .update_status::<NodeSpec>(node.id, &status)
            .await
            .unwrap();
    }
}

/// 한 노드에서 시작한 OIDC 로그인의 콜백이 다른 노드로 와도(같은 주소 뒤의 다른 노드) 끝난다.
#[tokio::test]
async fn an_oidc_login_started_on_one_node_finishes_on_the_other() {
    use orbivisor_types::realm::RealmSpec;
    let (_root, a, b) = two_nodes().await;
    allow_external_users(&a, &b).await;
    let idp = common::idp::Idp::start().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (status, body) = admin
        .post(
            "/realms",
            serde_json::json!({
                "name": "okta",
                "backend": idp.backend(),
                "roles": { "groups": [{ "group": "opl-admins", "role": "admin" }] }
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    until("B has the realm", || {
        b.cluster
            .get_by_name::<RealmSpec>("okta")
            .unwrap()
            .is_some()
    })
    .await;

    let browser = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let started = browser
        .get(format!("{}/api/v1/auth/oidc/okta/start", a.base))
        .send()
        .await
        .unwrap();
    assert_eq!(started.status(), StatusCode::FOUND);
    let location = started.headers()["location"].to_str().unwrap().to_string();
    let cookie = started.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let callback = idp.follow(&location).await;
    assert!(callback.starts_with(&a.base), "{callback}");
    // A에서 시작했지만 B가 받는다. 토큰 교환에는 상태 쿠키의 리디렉트 URI(A의 주소)를 쓴다.
    let resp = browser
        .get(callback.replacen(&a.base, &b.base, 1))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FOUND);
    assert_eq!(resp.headers()["location"], "/");
    let session = resp
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap())
        .find(|c| c.starts_with("orbivisor_session="))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    until("B has the user", || {
        b.cluster
            .get_by_name::<UserSpec>("alice@okta")
            .unwrap()
            .is_some()
    })
    .await;
    let me: serde_json::Value = browser
        .get(format!("{}/api/v1/auth/whoami", b.base))
        .header("cookie", &session)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me["name"], "alice@okta", "{me}");
    assert_eq!(me["role"], "admin", "{me}");
}

/// `base`에서 쿠키 `cookie`로 whoami를 부른 상태
async fn whoami_status(base: &str, cookie: &str) -> StatusCode {
    reqwest::Client::new()
        .get(format!("{base}/api/v1/auth/whoami"))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap()
        .status()
}

/// 세션은 Raft에 있어 한 노드에서 로그인하면 다른 노드에서도 되고, 로그아웃도 모든 노드에 반영된다.
#[tokio::test]
async fn a_session_made_on_one_node_works_on_the_other() {
    let (_root, a, b) = two_nodes().await;
    let http = reqwest::Client::new();
    let resp = http
        .post(format!("{}/api/v1/auth/login", a.base))
        .json(&serde_json::json!({ "username": "admin", "password": ADMIN_PASSWORD }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = resp.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    // B에는 곧 적용된다.
    let deadline = Instant::now() + WAIT;
    while whoami_status(&b.base, &cookie).await != StatusCode::OK {
        assert!(Instant::now() < deadline, "session not usable on B");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let resp = http
        .post(format!("{}/api/v1/auth/logout", b.base))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let deadline = Instant::now() + WAIT;
    while whoami_status(&a.base, &cookie).await != StatusCode::UNAUTHORIZED {
        assert!(Instant::now() < deadline, "session still usable on A");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 로그인해 (상태, 본문, 쿠키)
async fn login_cookie(base: &str) -> (serde_json::Value, String) {
    let resp = reqwest::Client::new()
        .post(format!("{base}/api/v1/auth/login"))
        .json(&serde_json::json!({ "username": "admin", "password": ADMIN_PASSWORD }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = resp.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    (resp.json().await.unwrap(), cookie)
}

/// `base`에 쿠키 `cookie`로 JSON을 POST한 (상태, 본문)
async fn post_cookie(
    base: &str,
    cookie: &str,
    path: &str,
    body: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    let resp = reqwest::Client::new()
        .post(format!("{base}/api/v1{path}"))
        .header("cookie", cookie)
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    (status, resp.json().await.unwrap_or_default())
}

/// 계획 62: 두 노드에 같은 TOTP 코드를 동시에 내도 하나만 통과한다(`last_totp_step`의 revision CAS).
#[tokio::test]
async fn the_same_totp_code_on_two_nodes_passes_once() {
    use orbivisor_types::two_factor::{decode_secret, totp, totp_step};
    let (_root, a, b) = two_nodes().await;
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    let (_, cookie) = login_cookie(&a.base).await;
    let (status, enrol) =
        post_cookie(&a.base, &cookie, "/auth/2fa/totp", serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "{enrol}");
    let secret = decode_secret(enrol["secret"].as_str().unwrap()).unwrap();
    let code = |offset: u64| format!("{:06}", totp(&secret, totp_step(now()) + offset, 6));
    let (status, body) = post_cookie(
        &a.base,
        &cookie,
        "/auth/2fa/totp/confirm",
        serde_json::json!({ "code": code(0) }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // B에도 적용되면 B의 로그인도 둘째 단계를 묻는다.
    let deadline = Instant::now() + WAIT;
    let cookie_b = loop {
        let (body, cookie) = login_cookie(&b.base).await;
        if body.get("second_factor").is_some() {
            break cookie;
        }
        assert!(Instant::now() < deadline, "two-factor not applied on B");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let (body, cookie_a) = login_cookie(&a.base).await;
    assert!(body.get("second_factor").is_some(), "{body}");
    let same = serde_json::json!({ "totp": code(1) });
    let (on_a, on_b) = tokio::join!(
        post_cookie(
            &a.base,
            &cookie_a,
            "/auth/login/second-factor",
            same.clone()
        ),
        post_cookie(&b.base, &cookie_b, "/auth/login/second-factor", same),
    );
    let mut statuses = [on_a.0, on_b.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::UNAUTHORIZED],
        "{on_a:?} {on_b:?}"
    );
}

/// 정족수가 없으면 로그인 세션을 그 노드 메모리에 둔다. 장애 때도 관리자가 들어와 상태를 읽는다.
#[tokio::test]
async fn login_works_without_quorum_on_the_node_left() {
    let (_root, mut a, mut b) = two_nodes().await;
    // 리더를 내리면 남은 노드는 리더를 잃는다.
    let (down, left) = if a.cluster.health().leader == Some(NodeId(a.id)) {
        (&mut a, &mut b)
    } else {
        (&mut b, &mut a)
    };
    let _ = down.peer_stop.take().unwrap().send(());
    down.cluster.shutdown().await.unwrap();
    until("quorum lost", || !left.cluster.health().quorum).await;

    let started = Instant::now();
    let resp = reqwest::Client::new()
        .post(format!("{}/api/v1/auth/login", left.base))
        .json(&serde_json::json!({ "username": "admin", "password": ADMIN_PASSWORD }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    // 쓰기 제한 시간(30초)을 기다리지 않는다.
    assert!(started.elapsed() < Duration::from_secs(10));
    let cookie = resp.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    assert_eq!(whoami_status(&left.base, &cookie).await, StatusCode::OK);
    let resp = reqwest::Client::new()
        .get(format!("{}/api/v1/vms", left.base))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    // 세션은 클러스터에 없다(그 노드에서만 된다).
    assert!(left.cluster.list::<SessionSpec>().unwrap().1.is_empty());
}

/// 두 노드 가운데 (리더, 다른 노드). 두 노드가 관리자를 받을 때까지 기다린다(로그인할 수 있게).
async fn leader_first<'a>(a: &'a Node, b: &'a Node) -> (&'a Node, &'a Node) {
    for node in [a, b] {
        until("the admin user reaches both nodes", || {
            node.cluster
                .get_by_name::<UserSpec>("admin")
                .unwrap()
                .is_some()
        })
        .await;
    }
    if a.cluster.members().leader == Some(NodeId(a.id)) {
        (a, b)
    } else {
        (b, a)
    }
}

/// 리더에 노드 `node`의 부하 요약(CPU `permille`‰)을 넣는다(노드의 리스 갱신처럼).
async fn renew_load(leader: &Node, node: Uuid, permille: u16) {
    leader
        .cluster
        .execute_as_leader(LeaderRequest::RenewLease {
            node: NodeId(node),
            checks: vec![],
            load: Some(LoadSummary {
                cpu1: Some(permille),
                cpu5: Some(permille),
                mem: Some(1024),
                vms: vec![],
            }),
        })
        .await
        .unwrap();
}

/// 계획 90-2: 리더가 아닌 노드의 `GET /fleet`·`/fleet/search`·`/fleet/clusters/{c}`는 리더의 fleet 캐시를 피어 RPC `ReadFleet`으로
/// 읽는다(허브 자신의 칸은 그 노드가 로컬로).
#[tokio::test]
async fn a_follower_reads_the_fleet_from_the_leader() {
    let (_root, a, b) = two_nodes().await;
    let (leader, follower) = leader_first(&a, &b).await;
    // 허브 자신의 칸에 클러스터 이름이 든다. 수집기는 모든 노드가 이 빌드일 때만 돈다(opld가 적는 판).
    common::seed_cluster_info(&leader.cluster).await;
    for node in [leader, follower] {
        let mut status = leader
            .cluster
            .get::<NodeSpec>(node.id)
            .unwrap()
            .unwrap()
            .status;
        status.version = Some(orbivisor_types::version::BUILD.to_string());
        leader
            .cluster
            .update_status::<NodeSpec>(node.id, &status)
            .await
            .unwrap();
    }
    let sim =
        common::fleet_sim::FleetSim::start(common::fleet_sim::SimOptions::new("far", 2, 4)).await;
    sim.register(&leader.cluster, "far").await;
    let poller = orbivisor_api::RemotePoller::spawn(
        leader.state.clone().unwrap(),
        orbivisor_api::RemotePollerConfig {
            tick: Duration::from_millis(50),
            summary_interval: Duration::from_millis(300),
            ..Default::default()
        },
    );
    let admin = login_at(&follower.base, "admin", ADMIN_PASSWORD).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    let overview = loop {
        let (status, o) = admin.get("/fleet").await;
        if status == StatusCode::OK && o["clusters"][1]["state"] == "fresh" {
            break o;
        }
        assert!(Instant::now() < deadline, "{o}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(
        overview["clusters"].as_array().unwrap().len(),
        2,
        "{overview}"
    );
    assert_eq!(overview["clusters"][0]["state"], "fresh");
    assert_eq!(overview["clusters"][1]["remote"], "far");
    assert_eq!(overview["clusters"][1]["inventory_rows"], 6);
    let (status, r) = admin.get("/fleet/search?q=far-vm-0000").await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["items"].as_array().unwrap().len(), 4, "{r}");
    let (status, page) = admin.get("/fleet/clusters/far?kind=node").await;
    assert_eq!(
        (status, page["total"].as_u64()),
        (StatusCode::OK, Some(2)),
        "{page}"
    );
    poller.shutdown().await;
}

/// 리더가 아닌 노드의 `GET /placement`는 리더에 노드 사이 RPC로 물어 리더의 노드 부하를 보이고, 그 노드의 VM 시작도
/// 그 부하로 덜 바쁜 노드를 고른다.
#[tokio::test]
async fn a_follower_reads_placement_and_places_with_the_leader_loads() {
    let (_root, a, b) = two_nodes().await;
    let (leader, follower) = leader_first(&a, &b).await;
    // 리더 노드가 바쁘다(CPU 90%), 다른 노드는 한가하다(10%).
    renew_load(leader, leader.id, 900).await;
    renew_load(leader, follower.id, 100).await;
    let admin = login_at(&follower.base, "admin", ADMIN_PASSWORD).await;
    let (status, got) = admin.get("/placement").await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["leader"], leader.id.to_string());
    assert_eq!(got["settings"], serde_json::json!({}));
    assert_eq!(got["recommendations"], serde_json::json!([]));
    let nodes = got["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2, "{got}");
    for (node, cpu) in [(leader, 900), (follower, 100)] {
        let view = nodes
            .iter()
            .find(|n| n["node"] == node.id.to_string())
            .unwrap();
        assert_eq!(view["name"], node.name);
        assert_eq!(view["cpu5_pct"], cpu, "{view}");
        assert_eq!(view["cpu_use_pct"], cpu, "{view}");
        assert_eq!(view["mem_used_mib"], 1024, "{view}");
        // 호스트 예약(계획 147, 8 GiB 노드는 자동 1,433 MiB)을 뺀 VM 자리
        assert_eq!(view["mem_total_mib"], 8192 - 1433, "{view}");
        assert!(view["age_secs"].as_u64().unwrap() < 30, "{view}");
    }

    // 그 노드에 VM 하나를 두면 할당 메모리로는 리더 노드가 낫다. 부하로는 그래도 한가한 그 노드다.
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(follower.id);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (status, body) = admin.post("/vms", vm_request("db")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("db", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let vm = follower
        .cluster
        .get_by_name::<VmSpec>("db")
        .unwrap()
        .unwrap();
    assert_eq!(vm.spec.node, Some(follower.id));
}

/// 최적 배치 상태 소스를 감싸 물음을 세고, `fail`이면 실패한다(답하지 못하는 리더).
struct CountingPlacement {
    inner: PlacementStatusSource,
    calls: Arc<std::sync::atomic::AtomicUsize>,
    fail: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait::async_trait]
impl orbivisor_peer::PlacementSource for CountingPlacement {
    async fn status(&self) -> Result<orbivisor_types::placement::PlacementStatus, String> {
        use std::sync::atomic::Ordering;
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err("busy".into());
        }
        self.inner.status().await
    }
}

/// 리더가 아닌 노드는 노드를 고를 때만 리더에 부하를 묻는다: 노드를 준 VM의 만들기·시작과 꺼진 채 만들기는 묻지 않는다.
/// 리더가 답하지 못하면 부하 없이 놓고 5초 동안 다시 묻지 않는다.
#[tokio::test]
async fn a_follower_asks_the_leader_only_when_it_picks_a_node() {
    use std::sync::atomic::Ordering;
    let (_root, a, b) = two_nodes().await;
    let (leader, follower) = leader_first(&a, &b).await;
    let calls = || leader.placement_calls.load(Ordering::SeqCst);
    let admin = login_at(&follower.base, "admin", ADMIN_PASSWORD).await;
    let mut req = vm_request("fixed");
    req["spec"]["node"] = serde_json::json!(follower.id);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("fixed", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (status, body) = admin.post("/vms", vm_request("free")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(calls(), 0);
    let task = admin.act("free", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(calls(), 1);

    // 리더가 답하지 못한다: 켜진 채 만들기는 부하 없이 놓고, 바로 뒤의 것은 묻지 않는다.
    leader.placement_fail.store(true, Ordering::SeqCst);
    let started = Instant::now();
    for name in ["late-1", "late-2"] {
        let mut req = vm_request(name);
        req["spec"]["power"] = serde_json::json!("running");
        let (status, body) = admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert!(body["spec"]["node"].is_string(), "{body}");
    }
    if started.elapsed() < Duration::from_secs(4) {
        assert_eq!(calls(), 2);
    }
}

/// 리더가 `ReadPlacement`를 모르면(옛 노드) 리더가 아닌 노드의 `GET /placement`는 503 `placement_unavailable`이고, VM은
/// 부하 없이(할당 메모리로) 놓는다.
#[tokio::test]
async fn placement_is_unavailable_when_the_leader_does_not_serve_it() {
    let (_root, a, b) = two_nodes_with(None, true, true, false).await;
    let (leader, follower) = leader_first(&a, &b).await;
    let admin = login_at(&follower.base, "admin", ADMIN_PASSWORD).await;
    let (status, got) = admin.get("/placement").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{got}");
    assert_eq!(got["code"], "placement_unavailable");
    assert!(
        got["message"]
            .as_str()
            .unwrap()
            .contains("does not support placement"),
        "{got}"
    );
    // 리더는 직접 만든다.
    let leader_admin = login_at(&leader.base, "admin", ADMIN_PASSWORD).await;
    let (status, got) = leader_admin.get("/placement").await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["leader"], leader.id.to_string());
    let (status, body) = admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

/// 리더가 바뀌면 새 리더의 균형 조정기가 추천을 다시 만든다(노드 부하는 새 리더가 리스로 다시 받는다).
#[tokio::test]
async fn a_new_leader_recommends_again() {
    let (_root, a, b) = two_nodes().await;
    let (leader, follower) = leader_first(&a, &b).await;
    let admin = login_at(&leader.base, "admin", ADMIN_PASSWORD).await;
    let web = running_vm(&a, &admin).await;
    let config = BalancerConfig {
        tick: Duration::from_millis(100),
        interval: Duration::from_millis(500),
        settle: Duration::ZERO,
    };
    let balancers = [&a, &b].map(|n| Balancer::spawn(n.state.clone().unwrap(), config.clone()));
    // 그때의 리더에 부하를 넣는다: A가 바쁘고(VM web이 vCPU를 다 씀) B는 한가하다.
    let clusters = [a.cluster.clone(), b.cluster.clone()];
    let (a_id, b_id) = (a.id, b.id);
    let loader = tokio::spawn(async move {
        loop {
            for c in &clusters {
                if c.members().leader != Some(c.id()) {
                    continue;
                }
                for (node, permille, vms) in [(a_id, 900, vec![web.id]), (b_id, 100, vec![])] {
                    let load = LoadSummary {
                        cpu1: Some(permille),
                        cpu5: Some(permille),
                        mem: Some(1024),
                        vms: vms
                            .into_iter()
                            .map(|id| VmLoad {
                                id,
                                cpu: Some(1000),
                                mem: Some(256),
                            })
                            .collect(),
                    };
                    let _ = c
                        .execute_as_leader(LeaderRequest::RenewLease {
                            node: NodeId(node),
                            checks: vec![],
                            load: Some(load),
                        })
                        .await;
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });
    let read = |node: &Node| {
        let base = node.base.clone();
        async move {
            let admin = login_at(&base, "admin", ADMIN_PASSWORD).await;
            let (status, got) = admin.get("/placement").await;
            assert_eq!(status, StatusCode::OK, "{got}");
            got
        }
    };
    let deadline = Instant::now() + WAIT;
    let first = loop {
        let got = read(leader).await;
        if let Some(rec) = got["recommendations"].as_array().and_then(|r| r.first()) {
            break rec.clone();
        }
        assert!(Instant::now() < deadline, "no recommendation: {got}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(first["vm_name"], "web");
    assert_eq!(first["to"], b.id.to_string());
    // 추천은 리더 노드에서만 적용한다(리더 메모리의 HA 검사·균형 조정기 상태로 다시 본다).
    let follower_admin = login_at(&follower.base, "admin", ADMIN_PASSWORD).await;
    let path = format!(
        "/placement/recommendations/{}/apply",
        first["id"].as_str().unwrap()
    );
    let (status, body) = follower_admin.post(&path, serde_json::Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "recommendation_stale", "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("applied on the leader node"),
        "{body}"
    );

    // 리더를 투표 멤버에서 빼 다른 노드가 리더가 되게 한다.
    leader
        .cluster
        .change_membership([NodeId(follower.id)].into())
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT * 3;
    loop {
        let got = read(follower).await;
        let recs = got["recommendations"].as_array().unwrap();
        if got["leader"] == follower.id.to_string() && !recs.is_empty() {
            assert_eq!(recs[0]["vm_name"], "web");
            assert_ne!(recs[0]["id"], first["id"], "{got}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the new leader did not recommend: {got}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    loader.abort();
    for b in balancers {
        b.shutdown().await;
    }
}

/// Ceph: mon이 아닌 노드의 API가 Ceph 상태를 mon 노드에 노드 사이 RPC로 읽고, 다른 노드의 디스크 목록도 그 노드의
/// 실행기로 읽는다(OSD 더하기의 미리 확인도 같다).
#[tokio::test]
async fn ceph_status_and_disks_are_read_from_the_other_node() {
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    for (prefix, out) in [
        (
            "status",
            &include_bytes!("../../orbivisor-driver/src/ceph/fixtures/status-ok.json")[..],
        ),
        (
            "quorum_status",
            include_bytes!("../../orbivisor-driver/src/ceph/fixtures/quorum-status.json"),
        ),
        (
            "mgr dump",
            include_bytes!("../../orbivisor-driver/src/ceph/fixtures/mgr-dump.json"),
        ),
        (
            "osd tree",
            include_bytes!("../../orbivisor-driver/src/ceph/fixtures/osd-tree.json"),
        ),
        (
            "osd df",
            include_bytes!("../../orbivisor-driver/src/ceph/fixtures/osd-df.json"),
        ),
        (
            "df",
            include_bytes!("../../orbivisor-driver/src/ceph/fixtures/df.json"),
        ),
        (
            "osd metadata",
            include_bytes!("../../orbivisor-driver/src/ceph/fixtures/osd-metadata.json"),
        ),
        (
            "osd pool ls detail",
            include_bytes!("../../orbivisor-driver/src/ceph/fixtures/pool-ls-detail.json"),
        ),
    ] {
        b.ceph.reply(
            &format!("ceph --connect-timeout 10 {prefix} --format json"),
            CmdOutput::ok(out),
        );
    }
    b.ceph.reply(
        "lsblk",
        CmdOutput::ok(
            &include_bytes!("../../orbivisor-driver/src/ceph/fixtures/lsblk-root.json")[..],
        ),
    );
    b.ceph.reply(
        "pvs",
        CmdOutput::ok(&include_bytes!("../../orbivisor-driver/src/ceph/fixtures/pvs.json")[..]),
    );
    b.ceph
        .reply("lvs", CmdOutput::ok(r#"{"report":[{"lv":[]}]}"#));
    b.ceph
        .reply("ceph-volume lvm list --format json", CmdOutput::ok("{}"));
    // mon·mgr은 B에만 있다.
    let mut ceph = Resource::new(
        orbivisor_types::ceph::CEPH_NAME,
        orbivisor_types::ceph::CephSpec {
            fsid: Uuid::new_v4(),
            public_network: "127.0.0.0/8".parse().unwrap(),
            cluster_network: None,
            keys: orbivisor_types::ceph::CephKeys {
                mon: "AQmon".into(),
                admin: "AQadmin".into(),
                bootstrap_osd: "AQosd".into(),
                client: "AQclient".into(),
                ..Default::default()
            },
            s3: None,
        },
    );
    ceph.status = orbivisor_types::ceph::CephStatus {
        phase: orbivisor_types::ceph::CephPhase::Ready,
        mons: vec![orbivisor_types::ceph::CephMon {
            node: b.id,
            name: b.name.clone(),
            addr: "127.0.0.1".parse().unwrap(),
        }],
        mgrs: vec![b.id],
        ..Default::default()
    };
    a.cluster.create(&ceph).await.unwrap();
    // A가 그 리소스를 볼 때까지 기다린다.
    let deadline = Instant::now() + WAIT;
    while a
        .cluster
        .get_by_name::<orbivisor_types::ceph::CephSpec>(orbivisor_types::ceph::CEPH_NAME)
        .unwrap()
        .is_none()
    {
        assert!(
            Instant::now() < deadline,
            "the Ceph resource never reached A"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let (status, report) = admin.get("/ceph/status").await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["health"]["status"], "HEALTH_OK");
    assert_eq!(report["via"], b.id.to_string());
    assert_eq!(b.ceph.calls().len(), 10);
    assert!(a.ceph.calls().is_empty(), "{:?}", a.ceph.calls());

    let (status, disks) = admin.get(&format!("/nodes/{}/disks", b.name)).await;
    assert_eq!(status, StatusCode::OK, "{disks}");
    assert!(
        disks
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["path"] == "/dev/sdb" && d["state"] == "available"),
        "{disks}"
    );
    assert!(b.ceph.calls().iter().any(|c| c.starts_with("lsblk")));
    // OSD 더하기의 미리 확인도 B의 디스크 목록으로 한다.
    let (status, body) = admin
        .post(
            "/ceph/osds",
            serde_json::json!({ "node": b.name, "device": "/dev/sda" }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "disk_in_use");
    assert!(a.ceph.calls().is_empty(), "{:?}", a.ceph.calls());
}

/// 한 번에 하나인 Ceph Task(mon·mgr)의 자리는 Raft에 잡는다: 두 노드의 API에 함께 온 mgr 더하기 가운데 하나만
/// 지나가고 다른 하나는 409 `ceph_busy`다.
#[tokio::test]
async fn ceph_daemon_tasks_take_turns_across_nodes() {
    let (_root, mut a, mut b) = two_nodes().await;
    // Task가 끝나 자리를 놓지 않게 실행기를 멈춘다.
    a.stop_runner().await;
    b.stop_runner().await;
    let admin_a = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let admin_b = login_at(&b.base, "admin", ADMIN_PASSWORD).await;
    let mut ceph = Resource::new(
        orbivisor_types::ceph::CEPH_NAME,
        orbivisor_types::ceph::CephSpec {
            fsid: Uuid::new_v4(),
            public_network: "127.0.0.0/8".parse().unwrap(),
            cluster_network: None,
            keys: orbivisor_types::ceph::CephKeys {
                mon: "AQmon".into(),
                admin: "AQadmin".into(),
                bootstrap_osd: "AQosd".into(),
                client: "AQclient".into(),
                ..Default::default()
            },
            s3: None,
        },
    );
    ceph.status = orbivisor_types::ceph::CephStatus {
        phase: orbivisor_types::ceph::CephPhase::Ready,
        mons: vec![orbivisor_types::ceph::CephMon {
            node: a.id,
            name: a.name.clone(),
            addr: "127.0.0.1".parse().unwrap(),
        }],
        ..Default::default()
    };
    a.cluster.create(&ceph).await.unwrap();
    let deadline = Instant::now() + WAIT;
    while b
        .cluster
        .get_by_name::<orbivisor_types::ceph::CephSpec>(orbivisor_types::ceph::CEPH_NAME)
        .unwrap()
        .is_none()
    {
        assert!(
            Instant::now() < deadline,
            "the Ceph resource never reached B"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let ((sa, ba), (sb, bb)) = tokio::join!(
        admin_a.post("/ceph/mgrs", serde_json::json!({ "node": a.name })),
        admin_b.post("/ceph/mgrs", serde_json::json!({ "node": b.name })),
    );
    let mut codes = [sa, sb];
    codes.sort();
    assert_eq!(
        codes,
        [StatusCode::ACCEPTED, StatusCode::CONFLICT],
        "{ba} {bb}"
    );
    let refused = if sa == StatusCode::CONFLICT { &ba } else { &bb };
    assert_eq!(refused["code"], "ceph_busy", "{refused}");
    // 두 쓰기가 A에도 적용된 뒤에 센다.
    a.cluster
        .wait_revision(a.cluster.revision().max(b.cluster.revision()), WAIT)
        .await
        .unwrap();
    let (_, tasks) = a.cluster.list::<TaskSpec>().unwrap();
    assert_eq!(
        tasks
            .iter()
            .filter(|t| t.spec.op == TaskOp::CephMgrAdd)
            .count(),
        1
    );
}

/// 파일 복원(계획 69 §10.4): 백업을 읽는 노드(B)에만 이미지가 있으면 A의 API가 B에 세션을 열고, 나열·내려받기·닫기를 노드
/// 사이 RPC로 넘긴다. 내려받기를 중간에 끊으면 B의 에이전트 흐름이 취소된다(끊은 내려받기가 동시 흐름 4개를 쥐고 남지 않음).
#[tokio::test]
async fn file_restore_sessions_on_another_node_are_reached_through_any_api() {
    use common::file_restore::{backup_pool, pool_backup, report, reported};
    use serde_json::{Value, json};
    let (root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    report(&a.cluster, b.id, Some(reported(0, 4))).await;
    backup_pool(&a.cluster, root.path(), "bk", vec![b.id]).await;
    mark_pool_ready(&a.cluster, b.id, "bk").await;
    pool_backup(&a.cluster, root.path(), "bk", "web-1", Some(b.id)).await;

    let (status, body) = admin.post("/backups/web-1/file-restore", Value::Null).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["session"]["node"], b.id.to_string());
    let id = body["session"]["id"].as_str().unwrap().to_string();
    let deadline = Instant::now() + WAIT;
    let session = loop {
        let (status, s) = admin.get(&format!("/file-restore/sessions/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{s}");
        if s["phase"] == "ready" {
            break s;
        }
        assert!(Instant::now() < deadline, "{s}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(session["volumes"].as_array().unwrap().len(), 4, "{session}");
    assert_eq!(b.file_sessions.len(), 1);
    assert!(a.file_sessions.is_empty());

    let (status, page) = admin
        .get(&format!(
            "/file-restore/sessions/{id}/volumes/disk0p1/entries?path=/etc"
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["entries"].as_array().unwrap().len(), 3, "{page}");
    let (status, body) = admin
        .get(&format!(
            "/file-restore/sessions/{id}/volumes/disk0p1/entries?path=/nope"
        ))
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::NOT_FOUND, Some("entry_not_found"))
    );

    let link = |paths: Value, format: &'static str| {
        let admin = admin.clone();
        let id = id.clone();
        async move {
            let (status, l) = admin
                .post(
                    &format!("/file-restore/sessions/{id}/download-link"),
                    json!({ "volume": "disk0p1", "paths": paths, "format": format }),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{l}");
            l["url"].as_str().unwrap().to_string()
        }
    };
    let get = |url: String| {
        let admin = admin.clone();
        async move {
            admin
                .http
                .get(format!("{}/api/v1{url}", admin.base))
                .bearer_auth(admin.token.as_deref().unwrap())
                .send()
                .await
                .unwrap()
        }
    };
    // 파일 하나는 길이와 함께, 3 MiB도 그대로(노드 사이 흐름)
    let resp = get(link(json!(["/var/log/app.log"]), "raw").await).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["content-length"], (3u64 << 20).to_string());
    let body = resp.bytes().await.unwrap();
    assert_eq!(body.len(), 3 << 20);
    let resp = get(link(json!(["/etc"]), "zip").await).await;
    assert_eq!(resp.headers()["content-type"], "application/zip");
    let zip = resp.bytes().await.unwrap();
    assert_eq!(&zip[..4], b"PK\x03\x04");
    // 남의 토큰·쓴 토큰
    let url = link(json!(["/etc/hostname"]), "auto").await;
    assert_eq!(get(url.clone()).await.status(), StatusCode::OK);
    assert_eq!(get(url).await.status(), StatusCode::GONE);

    // 끊은 내려받기 다섯(동시 흐름 상한 4보다 많이) 뒤에도 세션이 답한다 — 끊을 때마다 에이전트 흐름이 취소됐다.
    for _ in 0..5 {
        let mut resp = get(link(json!(["/var/log/app.log"]), "raw").await).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let first = resp.chunk().await.unwrap().unwrap();
        assert!(!first.is_empty());
        drop(resp);
    }
    let deadline = Instant::now() + WAIT;
    loop {
        let resp = get(link(json!(["/var/log/app.log"]), "raw").await).await;
        if resp.status() == StatusCode::OK && resp.bytes().await.is_ok_and(|b| b.len() == 3 << 20) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the cut downloads still hold the session"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let (status, _) = admin.delete(&format!("/file-restore/sessions/{id}")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let deadline = Instant::now() + WAIT;
    loop {
        let (_, s) = admin.get(&format!("/file-restore/sessions/{id}")).await;
        if s["phase"] == "closed" && b.file_sessions.is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "{s}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(b.hv.restore_launches().len(), 1);
    assert!(a.hv.restore_launches().is_empty());
}

/// 게스트로 되돌려 쓰기(계획 69 §12.2 4): 세션은 B(이미지가 있는 노드)에, VM은 A에서 돈다 — B의 Task가 파일 일마다
/// 노드 사이 RPC `GuestAgent`의 `File` 갈래로 A의 에이전트에 쓴다.
#[tokio::test]
async fn files_are_restored_into_a_guest_on_another_node() {
    use common::file_restore::{backup_pool, pool_backup, report, reported};
    use serde_json::{Value, json};
    let (root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    report(&a.cluster, b.id, Some(reported(0, 4))).await;
    backup_pool(&a.cluster, root.path(), "bk", vec![b.id]).await;
    mark_pool_ready(&a.cluster, b.id, "bk").await;
    pool_backup(&a.cluster, root.path(), "bk", "web-1", Some(b.id)).await;
    let mut req = vm_request("web");
    req["spec"]["node"] = json!(a.id);
    req["spec"]["guest_agent"] = json!({});
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let vm: Uuid = body["id"].as_str().unwrap().parse().unwrap();
    a.hv.set_guest_agent(vm, orbivisor_driver::GuestAnswer::Ok);
    a.hv.set_guest_fs(vm, orbivisor_driver::MockGuestFs::linux(&["/srv"]));
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");

    let (status, body) = admin.post("/backups/web-1/file-restore", Value::Null).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let id = body["session"]["id"].as_str().unwrap().to_string();
    let deadline = Instant::now() + WAIT;
    loop {
        let (_, s) = admin.get(&format!("/file-restore/sessions/{id}")).await;
        if s["phase"] == "ready" {
            break;
        }
        assert!(Instant::now() < deadline, "{s}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (status, caps) = admin.get("/vms/web/guest/restore-caps").await;
    assert_eq!(status, StatusCode::OK, "{caps}");
    assert_eq!(caps["exec"], true, "{caps}");
    let (status, task) = admin
        .post(
            &format!("/file-restore/sessions/{id}/restore-to-vm"),
            json!({ "volume": "disk0p1", "paths": ["/etc", "/var/log/app.log"], "vm": "web",
                "target_dir": "/srv/r" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["node"], b.id.to_string());
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let g = a.hv.guest_fs(vm).unwrap();
    assert_eq!(g.files["/srv/r/etc/hostname"], b"web-01\n");
    assert_eq!(g.files["/srv/r/app.log"].len(), 3 << 20);
    assert!(b.hv.guest_fs(vm).is_none());
}

/// VM 내보내기(계획 72 §12.3): 파일이 B의 로컬 dir 풀에만 있으면 A의 API가 링크를 서명하고(어느 노드든 같은 키), 내려받기를
/// 노드 사이 흐름 `ExportDownload`로 B에서 받아 넘긴다 — OVA 크기·차례·본문이 그대로다. 파일 하나도 같다.
#[tokio::test]
async fn vm_exports_on_another_node_are_relayed() {
    use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
    use orbivisor_types::vm_export::{VmExport, VmExportFile, VmExportPhase, VmExportSpec};
    use sha2::Digest as _;
    let (root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    // 링크 키는 클러스터 CA 키에서 뽑는다.
    common::seed_cluster_info(&a.cluster).await;
    let dir = root.path().join("exp-b");
    std::fs::create_dir_all(&dir).unwrap();
    let pool = Resource::new(
        "exp",
        StoragePoolSpec {
            backend: PoolBackend::Dir { path: dir.clone() },
            nodes: vec![b.id],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    a.cluster.create(&pool).await.unwrap();
    let mut export: VmExport = Resource::new(
        "web-out",
        VmExportSpec {
            vm: Uuid::now_v7(),
            pool: "exp".into(),
            guest_os: None,
            hw_version: 14,
            keep_macs: false,
            node: b.id,
        },
    );
    let files_dir = dir.join(VmExportSpec::dir(export.id));
    std::fs::create_dir_all(&files_dir).unwrap();
    let contents: [(&str, Vec<u8>); 3] = [
        ("web.ovf", b"<Envelope/>".to_vec()),
        ("web.mf", b"SHA256(web.ovf)= 00\n".to_vec()),
        ("web-disk0.vmdk", vec![7u8; 3000]),
    ];
    let mut files = Vec::new();
    for (name, data) in &contents {
        std::fs::write(files_dir.join(name), data).unwrap();
        files.push(VmExportFile {
            name: name.to_string(),
            size: data.len() as u64,
            sha256: hex::encode(sha2::Sha256::digest(data)),
        });
    }
    export.status.phase = VmExportPhase::Ready;
    export.status.files = files;
    a.cluster.create(&export).await.unwrap();
    a.cluster
        .update_status::<VmExportSpec>(export.id, &export.status)
        .await
        .unwrap();

    let (status, link) = admin
        .post("/vm-exports/web-out/download-link", serde_json::json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{link}");
    let get = |query: &'static str| {
        let url = format!("{}/api/v1{}{query}", a.base, link["url"].as_str().unwrap());
        let (http, token) = (admin.http.clone(), admin.token.clone().unwrap());
        async move {
            let resp = http.get(url).bearer_auth(token).send().await.unwrap();
            let status = resp.status();
            let len = resp.content_length();
            (status, len, resp.bytes().await.unwrap().to_vec())
        }
    };
    let (status, len, ova) = get("").await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&ova));
    assert_eq!(len, Some(ova.len() as u64));
    // 머리 512 + 본문(512로 채움)마다, 끝 0 블록 둘
    assert_eq!(ova.len(), 512 + 512 + 512 + 512 + 512 + 3072 + 1024);
    assert_eq!(&ova[..7], b"web.ovf");
    assert_eq!(&ova[512..523], b"<Envelope/>");
    assert_eq!(&ova[2560..2560 + 3000], &[7u8; 3000][..]);
    let (status, _, disk) = get("?format=ovf&file=web-disk0.vmdk").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(disk, vec![7u8; 3000]);
}

/// 상태 백업(계획 143-2): 저장소가 B의 로컬(공유가 아닌) 백업 풀에만 있으면 A의 API가 파일 목록과 내려받기를 노드 사이 RPC
/// (`StateBackupFiles`·`StateBackupDownload`)로 B에서 받아 넘긴다 — 409 `store_not_on_node`가 아니다. 없는 파일은 404, 다른 꼴의
/// 이름은 400이고, B가 내려가면 503 `node_unreachable`(노드 이름)이다.
#[tokio::test]
async fn state_backup_files_on_another_node_are_relayed() {
    use orbivisor_store::Backend as _;
    use orbivisor_store::backend::local::LocalBackend;
    use orbivisor_store::crypto::MasterKey;
    use orbivisor_store::state_file::{self, StateFileHeader};
    use orbivisor_types::backup_store::{BackupStore, BackupStoreSpec, StorePhase};
    use orbivisor_types::state_backup::{STATE_BACKUP_NAME, StateBackupSpec};
    let (root, a, mut b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    common::seed_cluster_info(&a.cluster).await;
    let cluster_id = a
        .cluster
        .list::<orbivisor_types::cluster::ClusterSpec>()
        .unwrap()
        .1[0]
        .id;
    let dir = root.path().join("bk-b");
    std::fs::create_dir_all(&dir).unwrap();
    let pool = Resource::new(
        "bk",
        StoragePoolSpec {
            backend: PoolBackend::Dir { path: dir.clone() },
            nodes: vec![b.id],
            shared: false,
            backups: true,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    a.cluster.create(&pool).await.unwrap();
    let spec: BackupStoreSpec =
        serde_json::from_value(serde_json::json!({ "backend": { "pool": "bk" } })).unwrap();
    let mut store: BackupStore = Resource::new("lab-store", spec);
    store.status.phase = StorePhase::Ready;
    store.status.store_id = Some(store.id);
    store.status.node = Some(b.id);
    a.cluster.create(&store).await.unwrap();
    let sb = Resource::new(
        STATE_BACKUP_NAME,
        StateBackupSpec {
            store: Some("lab-store".into()),
            ..Default::default()
        },
    );
    a.cluster.create(&sb).await.unwrap();
    // B의 저장소 디렉터리에 파일 둘(새것은 로그 위치가 크다)
    let backend = LocalBackend::new(dir.join("store").join(store.id.to_string()));
    let key = MasterKey::generate();
    let mut want = Vec::new();
    for (name, index) in [("20261222T023000Z.osb", 5), ("20261223T023000Z.osb", 9)] {
        let header = StateFileHeader {
            format: state_file::FORMAT,
            cluster_id,
            cluster_name: "test".into(),
            created_at: 1_000 + index,
            last_log_index: index,
            last_log_term: 1,
            schema_version: 1,
            orbivisord_version: "9.9.9".into(),
            sha256: String::new(),
            key_fingerprint: String::new(),
        };
        let bytes = state_file::encode(&header, &vec![index as u8; 3000], &key);
        backend
            .put(&format!("state/{cluster_id}/{name}"), bytes.clone())
            .await
            .unwrap();
        want.push(bytes);
    }
    // 다른 접두사(다른 클러스터)의 파일은 보이지 않는다.
    backend
        .put(
            &format!("state/{}/20261224T023000Z.osb", Uuid::now_v7()),
            want[0].clone(),
        )
        .await
        .unwrap();
    // B가 설정을 볼 때까지 기다린다(B는 자기 Raft를 읽는다).
    let deadline = Instant::now() + WAIT;
    while b
        .cluster
        .get_by_name::<orbivisor_types::state_backup::StateBackupSpec>(STATE_BACKUP_NAME)
        .unwrap()
        .is_none()
    {
        assert!(Instant::now() < deadline, "B did not see the state backup");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let (status, files) = admin.get("/cluster/state-backup/files").await;
    assert_eq!(status, StatusCode::OK, "{files}");
    let names: Vec<_> = files
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["20261223T023000Z.osb", "20261222T023000Z.osb"],
        "{files}"
    );
    assert_eq!(files[0]["last_log_index"], 9);
    assert_eq!(files[0]["size"], want[1].len());
    assert_eq!(files[0]["orbivisord_version"], "9.9.9");

    let get = |path: String| {
        let url = format!("{}/api/v1{path}", a.base);
        let (http, token) = (admin.http.clone(), admin.token.clone().unwrap());
        async move {
            let resp = http.get(url).bearer_auth(token).send().await.unwrap();
            (resp.status(), resp.bytes().await.unwrap().to_vec())
        }
    };
    let (status, body) = get("/cluster/state-backup/files/20261223T023000Z.osb".into()).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    assert_eq!(body, want[1]);
    let (status, body) = get("/cluster/state-backup/files/20261201T000000Z.osb".into()).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let (status, _) = get("/cluster/state-backup/files/..%2Fstore.json".into()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // B의 노드 간 서버를 멈추면 닿지 않는 노드다(이름으로 알린다).
    let _ = b.peer_stop.take().unwrap().send(());
    b.peer_server.take().unwrap().await.unwrap();
    let (status, err) = admin.get("/cluster/state-backup/files").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{err}");
    assert_eq!(err["code"], "node_unreachable", "{err}");
    assert_eq!(err["details"]["node"], "node2", "{err}");
    assert!(
        err["message"].as_str().unwrap().contains("\"node2\""),
        "{err}"
    );
    let (status, _) = get("/cluster/state-backup/files/20261223T023000Z.osb".into()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

// ---- AI 운영 도우미(계획 84-4) ----

/// `client`의 토큰으로 다른 노드(`base`)를 부르는 클라이언트(그 노드가 토큰을 볼 때까지 기다린다).
async fn ai_same_token_at(client: &common::Client, base: &str) -> common::Client {
    let other = common::Client {
        base: base.to_string(),
        http: reqwest::Client::new(),
        token: client.token.clone(),
    };
    let start = Instant::now();
    while other.get("/auth/whoami").await.0 != StatusCode::OK {
        assert!(
            start.elapsed() < WAIT,
            "the other node did not see the token"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    other
}

/// `admin`의 노드에 설정을 두고, `other` 노드가 그 리비전을 볼 때까지 기다린다(읽기는 노드 로컬이다).
async fn ai_configure(
    admin: &common::Client,
    other: &common::Client,
    fake: &common::anthropic::FakeAnthropic,
    more: serde_json::Value,
) {
    let mut body = serde_json::json!({
        "enabled": true, "api_key": "sk-ant-api03-T0P-s3cret",
        "base_url": fake.base_url, "ca_pem": fake.ca_pem,
    });
    for (key, value) in more.as_object().unwrap() {
        body[key] = value.clone();
    }
    let (status, view) = admin.put("/ai/settings", body, None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let start = Instant::now();
    loop {
        let (_, seen) = other.get("/ai/settings").await;
        if seen["revision"] == view["revision"] {
            return;
        }
        assert!(start.elapsed() < WAIT, "the other node did not see {view}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 차례가 끝날 때까지 기다려 화면 기록을 돌려준다.
async fn ai_finished(client: &common::Client, id: &str) -> serde_json::Value {
    let start = Instant::now();
    loop {
        let (status, view) = client.get(&format!("/ai/conversations/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        if view["running"] == false {
            return view;
        }
        assert!(start.elapsed() < WAIT, "the turn did not finish: {view}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// SSE를 `turn_end`를 `ends`번 볼 때까지 읽는다: (id, 이벤트 이름)
async fn ai_stream(
    client: &common::Client,
    path: &str,
    last_event_id: Option<u64>,
    ends: usize,
) -> Vec<(u64, String)> {
    let mut request = client
        .http
        .get(format!("{}/api/v1{path}", client.base))
        .bearer_auth(client.token.as_ref().unwrap());
    if let Some(id) = last_event_id {
        request = request.header("last-event-id", id.to_string());
    }
    let response = request.send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut out = Vec::new();
    let read = async {
        while let Some(chunk) = stream.next().await {
            buffer.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
            while let Some(end) = buffer.find("\n\n") {
                let block: String = buffer.drain(..end + 2).collect();
                let field = |name: &str| {
                    block
                        .lines()
                        .find_map(|l| l.strip_prefix(name))
                        .map(|v| v.trim().to_string())
                };
                if let (Some(id), Some(event)) = (field("id:"), field("event:")) {
                    out.push((id.parse().unwrap(), event));
                }
                if out.iter().filter(|e| e.1 == "turn_end").count() >= ends {
                    return;
                }
            }
        }
    };
    tokio::time::timeout(WAIT, read)
        .await
        .expect("the stream did not reach turn_end");
    out
}

/// 대화는 질문을 받은 노드(집)의 로컬 파일이다. 집이 아닌 노드의 API로도 목록·보기·`sent`·흐름(다시 잇기)·이어 묻기·취소·
/// 지우기가 된다(노드 사이 `AiCall`·`AiStream`). 남의 대화는 다른 노드를 거쳐도 404, 사용량은 두 노드의 합이다.
#[tokio::test]
async fn ai_conversations_are_reached_through_any_node() {
    use common::anthropic::{FakeAnthropic, Message};
    let (root, a, b) = two_nodes().await;
    let admin_a = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    // 같은 토큰으로 다른 노드를 부른다(토큰은 그 토큰이 만든 대화만 본다 — 계획 84 리뷰 1).
    let admin_b = ai_same_token_at(&admin_a, &b.base).await;
    let fake = FakeAnthropic::start().await;
    ai_configure(&admin_a, &admin_b, &fake, serde_json::json!({})).await;

    // A에서 묻는다: 집은 node1, 파일은 A의 디렉터리에만 있다.
    fake.push(Message::default().tool_use("t1", "cluster_overview", serde_json::json!({})));
    fake.push(Message::text("Two nodes are up [e1]."));
    let (status, got) = admin_a
        .post(
            "/ai/conversations",
            serde_json::json!({ "question": "how are we?" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    let id = got["id"].as_str().unwrap().to_string();
    let path = format!("/ai/conversations/{id}");

    // B의 API로 본다.
    let view = ai_finished(&admin_b, &id).await;
    assert_eq!(view["meta"]["home_node"], "node1", "{view}");
    assert_eq!(view["meta"]["tool_calls"], 1);
    let last = view["events"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["event"]["stop_reason"], "end_turn", "{view}");
    assert_eq!(view, ai_finished(&admin_a, &id).await);
    let files = |node: &Node| {
        let dir = root
            .path()
            .join(format!("{}-ai", node.id))
            .join("conversations");
        std::fs::read_dir(dir).map_or(0, |d| d.count())
    };
    assert_eq!((files(&a), files(&b)), (1, 0));
    for client in [&admin_a, &admin_b] {
        let (status, list) = client.get("/ai/conversations").await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["conversations"].as_array().unwrap().len(), 1, "{list}");
        assert_eq!(list["conversations"][0]["home_node"], "node1");
        assert!(list.get("unreachable").is_none(), "{list}");
    }
    let (status, sent) = admin_b.get(&format!("{path}/sent")).await;
    assert_eq!(status, StatusCode::OK, "{sent}");
    assert_eq!(sent["requests"].as_array().unwrap().len(), 2);
    assert_eq!(sent["requests"][1], fake.requests()[1].body);

    // 흐름: B를 거쳐 처음부터, 그리고 `Last-Event-ID`로 이어서
    let all = ai_stream(&admin_b, &format!("{path}/stream"), None, 1).await;
    assert_eq!(all[0].1, "turn_start");
    assert_eq!(all.last().unwrap().1, "turn_end");
    assert_eq!(all.len(), view["events"].as_array().unwrap().len());
    // B로 이어 묻는다: 차례는 집(A)에서 돈다. 실시간 흐름도 B를 거쳐 온다.
    fake.push(Message::text("Still fine.").delay(Duration::from_millis(300)));
    let (status, got) = admin_b
        .post(
            &format!("{path}/messages"),
            serde_json::json!({ "text": "and now?" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    assert_eq!(got["turn"], 2);
    let seen = all.last().unwrap().0;
    let resumed = ai_stream(&admin_b, &format!("{path}/stream"), Some(seen), 1).await;
    assert_eq!(resumed[0].1, "turn_start", "{resumed:?}");
    assert!(resumed.iter().all(|e| e.0 > seen));
    assert!(resumed.iter().any(|e| e.1 == "text"));
    ai_finished(&admin_b, &id).await;
    assert_eq!((files(&a), files(&b)), (1, 0));
    assert_eq!(
        fake.requests()[2].body["messages"]
            .as_array()
            .unwrap()
            .len(),
        5
    );

    // 남의 대화는 다른 노드를 거쳐도 404, admin이 아닌 사용자의 목록에는 없다.
    let (status, body) = admin_a
        .post(
            "/users",
            serde_json::json!({ "name": "bob", "password": "password-1", "role": "operator" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let start = Instant::now();
    while b.cluster.get_by_name::<UserSpec>("bob").unwrap().is_none() {
        assert!(start.elapsed() < WAIT, "node2 did not see the new user");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let bob_b = login_at(&b.base, "bob", "password-1").await;
    for got in [
        bob_b.get(&path).await,
        bob_b.get(&format!("{path}/sent")).await,
        bob_b.get(&format!("{path}/stream")).await,
        bob_b.delete(&path).await,
        bob_b
            .post(&format!("{path}/cancel"), serde_json::json!({}))
            .await,
    ] {
        assert_eq!(got.0, StatusCode::NOT_FOUND, "{}", got.1);
    }
    let (_, list) = bob_b.get("/ai/conversations").await;
    assert_eq!(list["conversations"], serde_json::json!([]));

    // 사용량: A가 쓴 것을 B에서도 본다(노드별 표).
    let (status, usage) = admin_b.get("/ai/usage").await;
    assert_eq!(status, StatusCode::OK, "{usage}");
    assert_eq!(usage["tokens"], 360, "{usage}");
    assert_eq!(usage["users"][0]["nodes"]["node1"], 360, "{usage}");

    // B로 취소·지우기
    fake.push(Message::text("late").delay(Duration::from_secs(30)));
    let (status, _) = admin_b
        .post(
            &format!("{path}/messages"),
            serde_json::json!({ "text": "slow one" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let (status, got) = admin_b
        .post(&format!("{path}/cancel"), serde_json::json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["cancelled"], true);
    let view = ai_finished(&admin_b, &id).await;
    let last = view["events"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["event"]["stop_reason"], "cancelled");
    let (status, _) = admin_b.delete(&path).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(files(&a), 1, "the user directory stays until the sweep");
    assert_eq!(admin_a.get(&path).await.0, StatusCode::NOT_FOUND);
    assert_eq!(admin_b.get(&path).await.0, StatusCode::NOT_FOUND);
}

/// 제안은 집 노드의 대화 파일에 있다(계획 84-5). 집이 아닌 노드의 API로도 읽고·승인하고·거절한다: 승인은 요청을 받은
/// 노드가 승인한 사람의 주체로 미리 보기를 다시 돌리고 보통 API에 보낸 뒤 결과를 집 노드에 적는다. 남의 제안은 다른
/// 노드를 거쳐도 404다.
#[tokio::test]
async fn ai_proposals_are_approved_through_any_node() {
    use common::anthropic::{FakeAnthropic, Message};
    use serde_json::json;
    let (_root, a, b) = two_nodes().await;
    let admin_a = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    // 같은 토큰으로 다른 노드를 부른다(토큰은 그 토큰이 만든 대화만 본다 — 계획 84 리뷰 1).
    let admin_b = ai_same_token_at(&admin_a, &b.base).await;
    let fake = FakeAnthropic::start().await;
    ai_configure(&admin_a, &admin_b, &fake, json!({})).await;
    let (status, body) = admin_a
        .post(
            "/users",
            json!({ "name": "bob", "password": "password-1", "role": "operator" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let start = Instant::now();
    while b.cluster.get_by_name::<UserSpec>("bob").unwrap().is_none() {
        assert!(start.elapsed() < WAIT, "node2 did not see the new user");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let bob_b = login_at(&b.base, "bob", "password-1").await;

    // A에서 묻는다(집은 node1): 폴더 둘을 만드는 제안 둘.
    let doc = |name: &str| {
        json!({ "apiVersion": "orbivisor.io/v1", "kind": "Folder", "metadata": { "name": name },
            "spec": { "kind": "vm" } })
        .to_string()
    };
    fake.push(
        Message::default()
            .tool_use(
                "p0",
                "propose_change",
                json!({ "kind": "apply", "manifest": doc("from-ai") }),
            )
            .tool_use(
                "p1",
                "propose_change",
                json!({ "kind": "apply", "manifest": doc("not-wanted") }),
            ),
    );
    fake.push(Message::text("Two proposals are ready."));
    let (status, got) = admin_a
        .post("/ai/conversations", json!({ "question": "make folders" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    let conversation = got["id"].as_str().unwrap().to_string();
    let view = ai_finished(&admin_a, &conversation).await;
    assert_eq!(view["meta"]["home_node"], "node1", "{view}");
    let cards: Vec<serde_json::Value> = view["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"]["type"] == "proposal")
        .map(|e| e["event"]["proposal"].clone())
        .collect();
    assert_eq!(cards.len(), 2, "{view}");
    let (wanted, unwanted) = (
        cards[0]["id"].as_str().unwrap(),
        cards[1]["id"].as_str().unwrap(),
    );

    // B의 API로 읽는다. 남의 제안은 B를 거쳐도 404다.
    let (status, seen) = admin_b.get(&format!("/ai/proposals/{wanted}")).await;
    assert_eq!(status, StatusCode::OK, "{seen}");
    assert_eq!(seen, cards[0]);
    for got in [
        bob_b.get(&format!("/ai/proposals/{wanted}")).await,
        bob_b
            .post(
                &format!("/ai/proposals/{wanted}/approve"),
                json!({ "preview_hash": cards[0]["preview_hash"] }),
            )
            .await,
        bob_b
            .post(&format!("/ai/proposals/{unwanted}/reject"), json!({}))
            .await,
    ] {
        assert_eq!(got.0, StatusCode::NOT_FOUND, "{}", got.1);
        assert_eq!(got.1["message"], "proposal not found");
    }

    // B로 승인한다: 적용은 B의 API가, 기록은 집(A)이.
    let (status, done) = admin_b
        .post(
            &format!("/ai/proposals/{wanted}/approve"),
            json!({ "preview_hash": cards[0]["preview_hash"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["state"], "applied", "{done}");
    assert_eq!(done["result"]["status"], 202, "{done}");
    let task = done["result"]["task"].as_str().expect("a task id");
    let start = Instant::now();
    let task = loop {
        let (status, task) = admin_a.get(&format!("/tasks/{task}")).await;
        if status == StatusCode::OK {
            break task;
        }
        assert!(start.elapsed() < WAIT, "node1 did not see the task: {task}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(task["spec"]["op"]["kind"], "apply", "{task}");
    assert_eq!(task["labels"]["requested-by-name"], "admin", "{task}");
    // 집 노드의 대화에 결과가 흐른다(`proposal_update`), 어느 노드로 읽어도 같다.
    for client in [&admin_a, &admin_b] {
        let (status, seen) = client.get(&format!("/ai/proposals/{wanted}")).await;
        assert_eq!(status, StatusCode::OK, "{seen}");
        assert_eq!(seen, done);
    }
    let view = ai_finished(&admin_b, &conversation).await;
    let last = view["events"].as_array().unwrap().last().unwrap();
    assert_eq!(last["event"]["type"], "proposal_update", "{view}");
    assert_eq!(last["event"]["proposal"], done);
    let again = admin_a
        .post(
            &format!("/ai/proposals/{wanted}/approve"),
            json!({ "preview_hash": cards[0]["preview_hash"] }),
        )
        .await;
    assert_eq!(again.0, StatusCode::CONFLICT, "{}", again.1);
    assert_eq!(again.1["code"], "proposal_resolved", "{}", again.1);

    // B로 거절한다.
    let (status, rejected) = admin_b
        .post(&format!("/ai/proposals/{unwanted}/reject"), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{rejected}");
    assert_eq!(rejected["state"], "rejected");
    let view = ai_finished(&admin_a, &conversation).await;
    assert_eq!(
        view["meta"]["proposals"],
        json!({ "pending": 0, "applied": 1, "failed": 0, "rejected": 1, "expired": 0 }),
        "{view}"
    );
}

/// `egress_nodes`가 있으면 그 노드만 공급자에 연결한다: 다른 노드가 받은 새 질문과 연결 시험은 egress 노드로 넘어가고,
/// 대화는 거기 산다. 예산은 두 노드의 사용량을 합쳐 본다.
#[tokio::test]
async fn ai_questions_are_handed_to_an_egress_node() {
    use common::anthropic::{FakeAnthropic, Message};
    let (root, a, b) = two_nodes().await;
    let admin_a = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    // 같은 토큰으로 다른 노드를 부른다(토큰은 그 토큰이 만든 대화만 본다 — 계획 84 리뷰 1).
    let admin_b = ai_same_token_at(&admin_a, &b.base).await;
    let fake = FakeAnthropic::start().await;
    let files = |node: &Node| {
        let dir = root
            .path()
            .join(format!("{}-ai", node.id))
            .join("conversations");
        std::fs::read_dir(dir)
            .ok()
            .and_then(|mut d| d.next())
            .and_then(|user| std::fs::read_dir(user.unwrap().path()).ok())
            .map_or(0, |d| d.count())
    };

    // egress 노드를 두기 전: A에서 한 번 묻는다(A가 120 토큰을 쓴다).
    ai_configure(&admin_a, &admin_b, &fake, serde_json::json!({})).await;
    fake.push(Message::text("on node1"));
    let (status, got) = admin_a
        .post("/ai/conversations", serde_json::json!({ "question": "q0" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    let old = got["id"].as_str().unwrap().to_string();
    ai_finished(&admin_a, &old).await;
    assert_eq!((files(&a), files(&b)), (1, 0));

    // 이제 node2만 바깥에 연결한다.
    ai_configure(
        &admin_a,
        &admin_b,
        &fake,
        serde_json::json!({ "egress_nodes": ["node2"] }),
    )
    .await;
    // 연결 시험: A가 받아 B로 넘긴다.
    fake.push(Message::text("pong"));
    let (status, got) = admin_a
        .post("/ai/settings/test", serde_json::json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(fake.requests().len(), 2);

    // A가 받은 새 질문: 집은 node2
    fake.push(Message::default().tool_use("t1", "cluster_overview", serde_json::json!({})));
    fake.push(Message::text("Answered from node2 [e1]."));
    let (status, got) = admin_a
        .post("/ai/conversations", serde_json::json!({ "question": "q1" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    let id = got["id"].as_str().unwrap().to_string();
    let view = ai_finished(&admin_a, &id).await;
    assert_eq!(view["meta"]["home_node"], "node2", "{view}");
    assert_eq!(view["meta"]["owner"], "admin");
    assert_eq!(view["meta"]["tool_calls"], 1, "{view}");
    assert_eq!((files(&a), files(&b)), (1, 1));
    // 도구는 집 노드의 라우터로, 물은 사람의 권한으로 돌았다.
    let results: Vec<&serde_json::Value> = view["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"]["type"] == "tool_result")
        .collect();
    assert_eq!(results[0]["event"]["status"], "ok", "{view}");

    // egress가 아닌 노드에 사는 옛 대화에는 더 묻지 못한다(그 노드는 연결하지 않는다) — 읽기는 된다.
    let got = admin_b
        .post(
            &format!("/ai/conversations/{old}/messages"),
            serde_json::json!({ "text": "more" }),
        )
        .await;
    assert_eq!(got.0, StatusCode::CONFLICT, "{}", got.1);
    assert_eq!(got.1["code"], "ai_egress_node", "{}", got.1);
    assert_eq!(
        admin_b.get(&format!("/ai/conversations/{old}")).await.0,
        StatusCode::OK
    );
    let (_, list) = admin_a.get("/ai/conversations").await;
    assert_eq!(list["conversations"].as_array().unwrap().len(), 2, "{list}");

    // 예산은 두 노드의 합: node1 120 + node2 240 = 360
    let (_, usage) = admin_a.get("/ai/usage").await;
    assert_eq!(usage["tokens"], 360, "{usage}");
    assert_eq!(usage["users"][0]["nodes"]["node1"], 120, "{usage}");
    assert_eq!(usage["users"][0]["nodes"]["node2"], 240, "{usage}");
    ai_configure(
        &admin_a,
        &admin_b,
        &fake,
        serde_json::json!({ "egress_nodes": ["node2"], "limits": { "daily_tokens_per_user": 300 } }),
    )
    .await;
    let before = fake.requests().len();
    let got = admin_a
        .post("/ai/conversations", serde_json::json!({ "question": "q2" }))
        .await;
    assert_eq!(got.0, StatusCode::TOO_MANY_REQUESTS, "{}", got.1);
    assert_eq!(got.1["code"], "ai_budget", "{}", got.1);
    assert_eq!(fake.requests().len(), before);
}

/// 세 노드(계획 84-9): node1이 받은 질문이 egress 노드 node3으로 넘어가 거기 살고, 받지도 않았고 집도 아닌 node2의 API로
/// 목록·흐름 다시 잇기·이어 묻기·승인을 한다. 사용량은 세 노드의 합이고, egress 노드를 거친 예산 429의 다시 시도 시각은
/// 5초가 아니라 다음 UTC 자정까지다.
#[tokio::test]
async fn ai_works_across_three_nodes_with_an_egress_node() {
    use common::anthropic::{FakeAnthropic, Message};
    use serde_json::json;
    let (root, a, b, c) = three_nodes().await;
    let admin_a = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let admin_b = ai_same_token_at(&admin_a, &b.base).await;
    let admin_c = ai_same_token_at(&admin_a, &c.base).await;
    let fake = FakeAnthropic::start().await;
    ai_configure(
        &admin_a,
        &admin_b,
        &fake,
        json!({ "egress_nodes": ["node3"] }),
    )
    .await;
    ai_configure(
        &admin_a,
        &admin_c,
        &fake,
        json!({ "egress_nodes": ["node3"] }),
    )
    .await;
    let files = |node: &Node| {
        let dir = root
            .path()
            .join(format!("{}-ai", node.id))
            .join("conversations");
        std::fs::read_dir(dir)
            .ok()
            .and_then(|mut d| d.next())
            .and_then(|user| std::fs::read_dir(user.unwrap().path()).ok())
            .map_or(0, |d| d.count())
    };

    // node1이 받는다: 집은 egress 노드 node3. 제안 하나(폴더 만들기)와 근거 하나.
    let doc = json!({ "apiVersion": "orbivisor.io/v1", "kind": "Folder",
        "metadata": { "name": "from-three" }, "spec": { "kind": "vm" } })
    .to_string();
    fake.push(
        Message::default()
            .tool_use("t1", "cluster_overview", json!({}))
            .tool_use(
                "p1",
                "propose_change",
                json!({ "kind": "apply", "manifest": doc }),
            ),
    );
    fake.push(Message::text(
        "Three nodes are up [e1]; a folder is proposed.",
    ));
    let (status, got) = admin_a
        .post("/ai/conversations", json!({ "question": "how are we?" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    let id = got["id"].as_str().unwrap().to_string();
    let path = format!("/ai/conversations/{id}");

    // node2로 본다(받은 노드도 집도 아니다).
    let view = ai_finished(&admin_b, &id).await;
    assert_eq!(view["meta"]["home_node"], "node3", "{view}");
    assert_eq!((files(&a), files(&b), files(&c)), (0, 0, 1));
    assert_eq!(view, ai_finished(&admin_c, &id).await);
    let (status, list) = admin_b.get("/ai/conversations").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["conversations"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["conversations"][0]["home_node"], "node3");
    assert!(list.get("unreachable").is_none(), "{list}");
    let (status, sent) = admin_b.get(&format!("{path}/sent")).await;
    assert_eq!(status, StatusCode::OK, "{sent}");
    assert_eq!(sent["requests"][1], fake.requests()[1].body);

    // node2를 거친 흐름: 처음부터, 이어 묻고 `Last-Event-ID`로 다시 잇기
    let all = ai_stream(&admin_b, &format!("{path}/stream"), None, 1).await;
    assert_eq!(all.len(), view["events"].as_array().unwrap().len());
    fake.push(Message::text("Still three.").delay(Duration::from_millis(300)));
    let (status, got) = admin_b
        .post(&format!("{path}/messages"), json!({ "text": "and now?" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    let seen = all.last().unwrap().0;
    let resumed = ai_stream(&admin_b, &format!("{path}/stream"), Some(seen), 1).await;
    assert_eq!(resumed[0].1, "turn_start", "{resumed:?}");
    assert!(resumed.iter().all(|e| e.0 > seen));
    assert!(resumed.iter().any(|e| e.1 == "text"));
    let view = ai_finished(&admin_b, &id).await;
    assert_eq!((files(&a), files(&b), files(&c)), (0, 0, 1));

    // node2로 승인: 적용은 node2의 API, 기록은 집(node3)
    let card = view["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"]["type"] == "proposal")
        .map(|e| e["event"]["proposal"].clone())
        .expect("a proposal card");
    let proposal = card["id"].as_str().unwrap();
    let (status, done) = admin_b
        .post(
            &format!("/ai/proposals/{proposal}/approve"),
            json!({ "preview_hash": card["preview_hash"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["state"], "applied", "{done}");
    for client in [&admin_a, &admin_c] {
        let (status, seen) = client.get(&format!("/ai/proposals/{proposal}")).await;
        assert_eq!(status, StatusCode::OK, "{seen}");
        assert_eq!(seen, done);
    }
    let task = done["result"]["task"].as_str().expect("a task id");
    let start = Instant::now();
    let task = loop {
        let (status, task) = admin_c.get(&format!("/tasks/{task}")).await;
        if status == StatusCode::OK {
            break task;
        }
        assert!(start.elapsed() < WAIT, "node3 did not see the task: {task}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(task["spec"]["op"]["kind"], "apply", "{task}");
    assert_eq!(task["labels"]["requested-by-name"], "admin", "{task}");

    // 사용량은 세 노드의 합(쓴 것은 node3만)이고, egress 노드를 거친 예산 429는 다음 UTC 자정까지 기다리라고 한다.
    let (_, usage) = admin_a.get("/ai/usage").await;
    let used = usage["tokens"].as_u64().unwrap();
    assert!(used > 0, "{usage}");
    assert_eq!(usage["users"][0]["nodes"]["node3"], used, "{usage}");
    ai_configure(
        &admin_a,
        &admin_b,
        &fake,
        json!({ "egress_nodes": ["node3"], "limits": { "daily_tokens_per_user": used } }),
    )
    .await;
    ai_configure(
        &admin_a,
        &admin_c,
        &fake,
        json!({ "egress_nodes": ["node3"], "limits": { "daily_tokens_per_user": used } }),
    )
    .await;
    let before = fake.requests().len();
    let response = admin_b
        .http
        .post(format!("{}/api/v1/ai/conversations", admin_b.base))
        .bearer_auth(admin_b.token.as_ref().unwrap())
        .json(&json!({ "question": "one more" }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry: u64 = response.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["code"], "ai_budget", "{body}");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let midnight = 86_400 - now % 86_400;
    assert!(
        retry.abs_diff(midnight) <= 2,
        "retry-after {retry} s, next UTC midnight in {midnight} s"
    );
    assert_eq!(fake.requests().len(), before);
}

/// 닿지 않는 노드(계획 84 리뷰 1): 그 노드의 사용량은 마지막으로 읽은 값으로 세고(`unreachable`로 알린다 — 예산이 조용히
/// 풀리지 않는다), 모르는 대화 id는 그 노드가 집일 수 있으니 404가 아니라 503이다. 모든 노드가 답하면 404다.
#[tokio::test]
async fn ai_unreachable_nodes_keep_their_last_usage_and_may_hold_a_conversation() {
    use common::anthropic::{FakeAnthropic, Message};
    let (_root, a, mut b) = two_nodes().await;
    let admin_a = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let admin_b = ai_same_token_at(&admin_a, &b.base).await;
    let fake = FakeAnthropic::start().await;
    // 사용자 한도 100: B의 첫 질문(0에서 시작)은 되고 120을 쓴다.
    let limits = serde_json::json!({ "limits": { "daily_tokens_per_user": 100 } });
    ai_configure(&admin_a, &admin_b, &fake, limits).await;

    // B에서 120을 쓴다. A가 그것을 읽어 둔다.
    fake.push(Message::text("hello from node2"));
    let (status, got) = admin_b
        .post("/ai/conversations", serde_json::json!({ "question": "hi" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    ai_finished(&admin_b, got["id"].as_str().unwrap()).await;
    let (_, usage) = admin_a.get("/ai/usage").await;
    assert_eq!(usage["tokens"], 120, "{usage}");
    assert!(usage.get("unreachable").is_none(), "{usage}");
    // 모든 노드가 답하면 모르는 대화는 404다.
    let unknown = format!("/ai/conversations/{}", uuid::Uuid::now_v7());
    assert_eq!(admin_a.get(&unknown).await.0, StatusCode::NOT_FOUND);

    // B의 노드 간 서버를 멈춘다.
    let _ = b.peer_stop.take().unwrap().send(());
    b.peer_server.take().unwrap().await.unwrap();
    let (status, usage) = admin_a.get("/ai/usage").await;
    assert_eq!(status, StatusCode::OK, "{usage}");
    assert_eq!(
        usage["unreachable"],
        serde_json::json!(["node2"]),
        "{usage}"
    );
    assert_eq!(
        usage["tokens"], 120,
        "the last known value still counts: {usage}"
    );
    assert_eq!(usage["users"][0]["nodes"]["node2"], 120, "{usage}");
    // 예산도 그 값을 센다: B가 답하지 않아도 A에서 막힌다(조용히 풀리지 않는다).
    let over = admin_a
        .post(
            "/ai/conversations",
            serde_json::json!({ "question": "more" }),
        )
        .await;
    assert_eq!(over.0, StatusCode::TOO_MANY_REQUESTS, "{}", over.1);
    assert_eq!(over.1["code"], "ai_budget", "{}", over.1);
    // 모르는 대화: 답하지 않은 노드가 집일 수 있다 — 503.
    let got = admin_a.get(&unknown).await;
    assert_eq!(got.0, StatusCode::SERVICE_UNAVAILABLE, "{}", got.1);
    assert_eq!(got.1["code"], "node_unreachable", "{}", got.1);
}

/// 계량 질의(계획 87-4): 스냅샷으로 따라잡아 곁 장부에 빈 구간이 있는 구성원(learner B)의 API는 빈틈 없는 구성원(리더 A)의
/// 장부로 답하고, 지금 시간의 열린 칸은 두 노드의 계량기에서 모은다(`ReadOpenUsage`).
#[tokio::test]
async fn usage_reads_a_complete_ledger_and_gathers_open_hours() {
    use orbivisor_cluster::metering::{ActiveRange, MeteringPage, StoredSlot};
    use orbivisor_types::metering::{
        BillingShape, EventKind, MS_PER_DAY, MS_PER_HOUR, MeterEvent, Power, Quality, Shape,
        SubjectKind, UsageSlot,
    };
    let ca = ClusterCa::generate("test").unwrap();
    let root = TempDir::new().unwrap();
    let mut a = Node::open(&ca, &root, "node1").await;
    let mut b = Node::open(&ca, &root, "node2").await;
    a.serve(&root).await;
    b.serve(&root).await;
    a.cluster
        .initialize(BTreeMap::from([(NodeId(a.id), OrbNode::single(&a.addr))]))
        .await
        .unwrap();
    for node in [&a, &b] {
        // 설정 쓰기는 모든 노드가 지금 빌드를 돌릴 때만이다.
        let mut r = node_resource(node, None);
        r.status.version = Some(orbivisor_types::version::BUILD.into());
        a.cluster.create(&r).await.unwrap();
    }
    let admin = Resource::new(
        "admin",
        UserSpec {
            password_hash: hash_password(ADMIN_PASSWORD.into()).await.unwrap(),
            role: Role::Admin,
            session_epoch: 0,
            realm: None,
            subject: None,
            external_groups: vec![],
            password: Default::default(),
            scim: None,
        },
    );
    a.cluster.create(&admin).await.unwrap();
    // 계량 설정이 있어야 빈 구간을 적는다(끈 채로 — 켜진 구간은 아래에서 장부에 넣는다).
    let on_a = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (status, body) = on_a
        .patch(
            "/settings",
            serde_json::json!({ "metering": { "enabled": false } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 리더의 로그를 스냅샷으로 접고 지운 뒤 B를 붙인다 — B는 스냅샷을 받고 다음 엔트리에서 빈 구간을 안다.
    let raft = a.cluster.raft().unwrap();
    raft.trigger().snapshot().await.unwrap();
    raft.wait(Some(WAIT))
        .metrics(|m| m.snapshot.is_some(), "snapshot")
        .await
        .unwrap();
    let snap = raft.metrics().borrow().snapshot.unwrap().index;
    raft.trigger().purge_log(snap).await.unwrap();
    raft.wait(Some(WAIT))
        .metrics(|m| m.purged.is_some_and(|p| p.index >= snap), "purged")
        .await
        .unwrap();
    a.cluster
        .add_learner(NodeId(b.id), OrbNode::single(&b.addr))
        .await
        .unwrap();
    let (status, body) = on_a
        .patch(
            "/settings",
            serde_json::json!({ "metering": { "hourly_retention_days": 500 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    until("B knows its ledger misses a range", || {
        b.cluster.metering_state().is_ok_and(|s| !s.gaps.is_empty())
    })
    .await;

    // A의 장부에만 있는 VM(이웃에서 받은 것처럼): 3시간 전 만들어 2시간 전 칸 하나, 지금 시간은 두 노드의 열린 칸.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let this_hour = now / MS_PER_HOUR * MS_PER_HOUR;
    let vm = Uuid::from_u128(1);
    let slot = |node: Uuid, hour_ms: u64, packets: u64| UsageSlot {
        vm,
        hour: hour_ms / MS_PER_HOUR,
        node,
        instance: 1,
        rev: 0,
        cpu_ns: 0,
        disk_read_bytes: 0,
        disk_write_bytes: 0,
        disk_read_ops: 0,
        disk_write_ops: 0,
        net_rx_bytes: packets,
        net_tx_bytes: 0,
        net_rx_packets: packets,
        net_tx_packets: 0,
        measured_ms: MS_PER_HOUR,
        quality: Quality::default(),
        ..UsageSlot::default()
    };
    let past = slot(a.id, this_hour - 2 * MS_PER_HOUR, 100);
    a.cluster
        .metering_import(MeteringPage {
            active: vec![ActiveRange {
                from_index: 1,
                from_ms: now - MS_PER_DAY,
                until_index: None,
                until_ms: None,
            }],
            events: vec![MeterEvent {
                subject: vm,
                at_ms: this_hour - 3 * MS_PER_HOUR,
                raft_index: 3,
                kind: EventKind::Created,
                shape: Shape::Vm(BillingShape {
                    power: Power::Running,
                    vcpus: 1,
                    memory_mib: 1024,
                    configured_vcpus: None,
                    configured_memory_mib: None,
                    cpu_policy: Default::default(),
                    hugepages: None,
                    disks: vec![],
                    nics: 1,
                    nics_tap: 1,
                    folder: None,
                    name: "far".into(),
                    template: false,
                    node: Some(a.id),
                }),
                folder_path: None,
                changed_by: None,
                approx_time: false,
            }],
            usage: vec![(
                vm,
                (past.hour / 24) as u32,
                vec![StoredSlot {
                    slot: past,
                    raft_index: 3,
                }],
            )],
            next: None,
            missing: vec![],
        })
        .await
        .unwrap();
    a.open_usage
        .0
        .lock()
        .unwrap()
        .push(slot(a.id, this_hour, 7));
    b.open_usage
        .0
        .lock()
        .unwrap()
        .push(slot(b.id, this_hour, 5));
    assert!(
        b.cluster
            .metering_events(SubjectKind::Vm, vm)
            .unwrap()
            .is_empty()
    );

    let on_b = login_at(&b.base, "admin", ADMIN_PASSWORD).await;
    let (status, list) = on_b.get("/usage/vms?period=1d").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let row = &list["rows"][0];
    assert_eq!(row["vm"], serde_json::json!(vm), "{list}");
    assert_eq!(row["name"], "far");
    assert_eq!(row["net_rx_packets"], serde_json::json!(112), "{list}");
    assert_eq!(list["open"], serde_json::json!(true));
    // 내보내기 머리의 장부 위치는 답한 구성원(A)이 적용한 index
    let resp = on_b
        .http
        .get(format!("{}/api/v1/usage/export?period=1d", on_b.base))
        .bearer_auth(on_b.token.as_deref().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let index: u64 = resp.headers()["orbivisor-metering-index"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(index > snap, "{index}");
    assert!(resp.text().await.unwrap().contains(",far,"));
}

/// 계획 89-5: 흐름 질의는 두 노드의 기록을 피어 RPC `ReadFlows`로 모아 한 줄로 합친다(VM이 노드를 옮겨도 이어짐). 읽지 못하는
/// 노드는 빠지고 `incomplete_nodes`에 남는다. 규칙 맞은 수도 두 노드를 합친다.
#[tokio::test]
async fn flows_of_both_nodes_are_merged() {
    use orbivisor_types::flow::{FlowDir, FlowKey, FlowRecord, RuleRef, Verdict};
    let (_root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (status, vm) = admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let (status, g) = admin
        .post(
            "/security-groups",
            serde_json::json!({ "name": "g", "spec": { "rules": [
            { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" } ] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{g}");
    let vm: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
    let group: Uuid = g["id"].as_str().unwrap().parse().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let rec = |count, at: i64| FlowRecord {
        key: FlowKey {
            vm,
            nic: 0,
            dir: FlowDir::In,
            peer: Some("10.0.0.5/32".parse().unwrap()),
            proto: 6,
            port: 22,
            verdict: Verdict::Allow,
            rule: RuleRef::group(group, 0),
        },
        count,
        first_ms: at,
        last_ms: at,
        peer_ref: None,
        sampled: false,
        folded: false,
    };
    // 마이그레이션 전에는 A, 뒤에는 B가 기록했다.
    a.flows.push(rec(2, now - 2 * 3_600_000));
    b.flows.push(rec(3, now - 600_000));
    let (status, body) = admin.get("/flows").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rows"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["rows"][0]["count"], 5, "{body}");
    assert_eq!(body["rows"][0]["first_ms"], now - 2 * 3_600_000, "{body}");
    assert_eq!(body["incomplete_nodes"], serde_json::json!([]), "{body}");
    let (status, hits) = admin.get("/security-groups/g/hits").await;
    assert_eq!(status, StatusCode::OK, "{hits}");
    assert_eq!(hits["rules"][0]["allowed"], 5, "{hits}");

    b.flows
        .fail
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (_, body) = admin.get("/flows?group_by=peer").await;
    assert_eq!(body["rows"][0]["count"], 2, "{body}");
    assert_eq!(
        body["incomplete_nodes"],
        serde_json::json!(["node2"]),
        "{body}"
    );
}

/// 클러스터 사이 옮기기 통로(계획 90-6): 대상 노드(B)가 아닌 API 노드(A)가 HTTPS Upgrade를 받아 피어 RPC `FleetTunnel`로 B의
/// 받는 소켓에 넘긴다. 메아리와 16 MiB 왕복 해시가 같고, A 쪽 소켓에는 자리가 없다(B가 센다). 원본이 연결을 닫으면 B의 받는
/// 소켓이 EOF를 본다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tunnel_reaching_another_api_node_is_forwarded_to_the_target_node() {
    use axum::serve::ListenerExt;
    use common::tunnel::{Echo, echo_server, pattern, round_trip, sha256};
    let (_root, a, b) = two_nodes().await;
    common::seed_cluster_info(&a.cluster).await;
    let mut status = a.cluster.get::<NodeSpec>(b.id).unwrap().unwrap().status;
    status.cpu = Some(orbivisor_types::cpu::NodeCpu {
        catalog: String::new(),
        qemu: orbivisor_driver::mock::MOCK_QEMU_VERSION.into(),
        accel: "tcg".into(),
        vendor: None,
        model_id: None,
        probed_at: 1,
        error: None,
    });
    a.cluster
        .update_status::<NodeSpec>(b.id, &status)
        .await
        .unwrap();
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let (vm, task) = (Uuid::now_v7(), Uuid::now_v7());
    let mut spec = vm_request("mv-1")["spec"].clone();
    spec["power"] = serde_json::json!("running");
    let mut body = serde_json::json!({
        "protocol": 1,
        "from": {
            "cluster": "src", "cluster_id": Uuid::now_v7(), "ca_fingerprint": "sha256:00",
            "vm": vm, "task": task, "user": "admin"
        },
        "vm": { "id": vm, "name": "mv-1", "spec": spec, "labels": {} },
        "node": "node2",
        "cpu_resolved": { "model": "host" },
        "source_cpu": { "qemu": orbivisor_driver::mock::MOCK_QEMU_VERSION, "accel": "tcg", "catalog": "" },
    });
    common::add_running_hardware(&mut body);
    let (status, reserved) = admin.post("/fleet/incoming", body).await;
    assert_eq!(status, StatusCode::CREATED, "{reserved}");
    assert_eq!(reserved["target_node"], b.id.to_string());
    let (_echo, mut events) = echo_server(&b.tunnels.socket_path(vm, "migration"));

    // A의 API를 노드 인증서로 HTTPS 서비스한다(원격 URL 자리 — 앞단이 A로 보낸 것과 같다).
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}", tcp.local_addr().unwrap());
    let config = orbivisor_peer::tls::api_server_config(&a.tls).unwrap();
    let listener = orbivisor_peer::tls::TlsListener::new(tcp, config)
        .unwrap()
        .tap_io(|_| {});
    let app = orbivisor_api::router(a.state.clone().unwrap());
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let src = tempfile::Builder::new()
        .prefix("oft")
        .tempdir_in("/tmp")
        .unwrap();
    let client = orbivisor_api::remote_client::RemoteClient::new(
        &url,
        &a.tls.ca_pem,
        admin.token.as_deref().unwrap(),
    )
    .unwrap();
    let tunnel = orbivisor_api::Tunnel::open(
        src.path(),
        task,
        orbivisor_api::TunnelTarget {
            client,
            endpoints: vec![url.clone()],
            vm,
            ticket: reserved["ticket"].as_str().unwrap().into(),
            bandwidth: 0,
        },
    )
    .unwrap();
    let path = tunnel.channel("migration").unwrap();
    let (n, hash) = round_trip(
        tokio::net::UnixStream::connect(&path).await.unwrap(),
        b"hello",
    )
    .await;
    assert_eq!(
        (n, hash),
        (5, sha256(b"hello")),
        "{:?}",
        tunnel.last_error()
    );
    let data = pattern(16 << 20, 11);
    let (n, hash) = tokio::time::timeout(
        Duration::from_secs(120),
        round_trip(tokio::net::UnixStream::connect(&path).await.unwrap(), &data),
    )
    .await
    .unwrap();
    assert_eq!((n, hash), (data.len(), sha256(&data)));
    assert_eq!(tunnel.bytes()["migration"].0, 5 + (16 << 20));
    // 받는 소켓은 연결마다 EOF를 보았다(반쯤 닫힘이 피어 흐름을 건넜다).
    let mut eofs = Vec::new();
    while let Ok(Some(e)) = tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
        if let Echo::Eof(n) = e {
            eofs.push(n);
            if eofs.len() == 2 {
                break;
            }
        }
    }
    assert_eq!(eofs, [5, 16 << 20]);
    // 원본이 그냥 닫으면 B 쪽도 EOF를 본다.
    let mut c = tokio::net::UnixStream::connect(&path).await.unwrap();
    c.write_all(b"xyz").await.unwrap();
    let mut buf = [0u8; 3];
    c.read_exact(&mut buf).await.unwrap();
    drop(c);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match tokio::time::timeout(Duration::from_secs(10), events.recv()).await {
            Ok(Some(Echo::Eof(3))) => break,
            Ok(Some(_)) => {}
            other => panic!("{other:?}"),
        }
        assert!(Instant::now() < deadline);
    }
    server.abort();
}

/// 업데이트 묶음(계획 152): A가 받은 패키지를 B가 노드 사이 RPC로 가져와 확인한다. A의 파일이 바뀌었으면 B는 받지 않는다.
#[tokio::test]
async fn an_update_bundle_reaches_the_other_node_only_intact() {
    use common::bundle::{RPM, VERSION, bundle};
    let (root, a, b) = two_nodes().await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    // 한 조각(1 MiB)보다 큰 패키지
    let data: Vec<u8> = (0..2_500_000u32).map(|i| i as u8).collect();
    let node2 = async |state: &str| {
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            let (_, list) = admin.get("/update-bundles").await;
            let bundle = list["items"][0].clone();
            if bundle["nodes"][1]["state"] == state {
                return bundle;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "never {state}: {list}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let (status, body) = admin
        .upload("/update-bundles", bundle(VERSION, &data))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let ready = node2("ready").await;
    let id = ready["id"].as_str().unwrap();
    let path = |n: &Node| {
        root.path()
            .join(format!("{}-work/updates/{id}/{RPM}", n.id))
    };
    assert_eq!(std::fs::read(path(&b)).unwrap(), data);

    // A의 파일이 바뀌었다: B의 것을 지우고 다시 준비하면 B는 해시가 달라 받지 않는다.
    std::fs::remove_file(path(&b)).unwrap();
    std::fs::write(path(&a), vec![0; data.len()]).unwrap();
    let node = b.cluster.get::<NodeSpec>(b.id).unwrap().unwrap();
    let task: orbivisor_types::task::Task = Resource::new(
        "prepare-again",
        orbivisor_types::task::TaskSpec {
            op: TaskOp::NodeUpdatePrepare {
                bundle: id.parse().unwrap(),
            },
            target: node.id,
            node: node.id,
        },
    );
    a.cluster.create(&task).await.unwrap();
    let failed = node2("failed").await;
    let error = failed["nodes"][1]["error"].as_str().unwrap();
    assert!(
        error.contains("does not match the signed manifest"),
        "{error}"
    );
    assert!(!path(&b).exists());
}

/// 게스트처럼 QEMU의 USB 연결로 주고받는다.
fn guest_usb(node: &Node, vm: Uuid) -> tokio::net::UnixStream {
    let s = node.hv.usb_stream(vm, 0).expect("the slot is attached");
    s.set_nonblocking(true).unwrap();
    tokio::net::UnixStream::from_std(s).unwrap()
}

/// 장치가 보낸 것이 VM의 소켓까지 갈 틈
async fn settle() {
    tokio::time::sleep(Duration::from_millis(200)).await;
}

async fn expect_bytes(from: &mut (impl AsyncReadExt + Unpin), want: &[u8]) {
    let (mut got, mut buf) = (Vec::new(), [0; 256]);
    let read = async {
        while got.len() < want.len() {
            let room = buf.len().min(want.len() - got.len());
            let n = from.read(&mut buf[..room]).await.unwrap();
            assert_ne!(n, 0, "closed after {:?}", got.escape_ascii().to_string());
            got.extend_from_slice(&buf[..n]);
        }
    };
    let done = tokio::time::timeout(WAIT, read).await.is_ok();
    let (got, want) = (got.escape_ascii(), want.escape_ascii());
    assert_eq!(got.to_string(), want.to_string(), "all came: {done}");
}

/// 계획 187: node2에 꽂힌 USB 장치를 node1의 VM이 쓰고, VM이 옮겨 다녀도 장치 연결은 처음의 그 하나다. 실패한 이동 뒤에도 원본이 이어
/// 쓴다.
#[tokio::test]
async fn a_usb_device_follows_the_vm_between_nodes() {
    use orbivisor_driver::usb_filter::message::{data, hello};
    let (_root, a, b) = two_nodes().await;
    let device = common::usb::device("1-2", Some("A1"));
    common::usb::plug(&b.cluster, b.id, std::slice::from_ref(&device)).await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(a.id);
    req["spec"]["usb"] = serde_json::json!([{
        "node": b.id, "vendor_id": "0529", "product_id": "0001", "serial": "A1" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let id = a.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap().id;
    let (agent_a, agent_b) = (a.usb.clone().unwrap(), b.usb.clone().unwrap());
    // 장치의 노드가 VM 기록을 받을 때까지 거절될 수 있다.
    let deadline = Instant::now() + WAIT;
    loop {
        agent_a.tick().await;
        let vm = a.cluster.get::<VmSpec>(id).unwrap().unwrap();
        if vm.status.usb.first().is_some_and(|u| u.reason.is_none()) {
            break;
        }
        assert!(Instant::now() < deadline, "{:?}", vm.status.usb);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut dev = b.usb_device.opened().await;
    let mut guest = guest_usb(&a, id);
    expect_bytes(&mut guest, &hello(0)).await;
    guest.write_all(&hello(0)).await.unwrap();
    expect_bytes(&mut dev, &hello(0)).await;
    guest.write_all(&data(b"reply")).await.unwrap();
    expect_bytes(&mut dev, &data(b"reply")).await;

    // 실패한 이동: 멈춘 동안 읽지 않은 것까지 곧 다시 이어진다.
    dev.write_all(b"kept ").await.unwrap();
    settle().await;
    a.hv.fail_next_migrate(DriverError::Migration("boom".into()));
    let task = migrate(&admin, "node2").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    dev.write_all(b"again").await.unwrap();
    expect_bytes(&mut guest, b"kept again").await;
    // 시험이 쥔 사본이 남으면 원본이 닫히지 않는다.
    drop(guest);

    // 장치의 노드로 옮기고 되돌아온다: 원본이 마지막에 보낸 것도 장치에 닿고, 대상은 이어서 받는다.
    for (from, to) in [(&a, &b), (&b, &a)] {
        let mut old = guest_usb(from, id);
        old.write_all(&data(b"last!")).await.unwrap();
        drop(old);
        // 원본이 읽지 못한 채 멈춘다: 대상이 그것부터 받는다.
        dev.write_all(b"unread ").await.unwrap();
        settle().await;
        let task = migrate(&admin, &to.name).await;
        assert_eq!(task["status"]["state"], "succeeded", "{task}");
        expect_bytes(&mut dev, &data(b"last!")).await;
        let mut guest = guest_usb(to, id);
        dev.write_all(b"moved").await.unwrap();
        expect_bytes(&mut guest, b"unread moved").await;
        guest.write_all(&data(b"there")).await.unwrap();
        expect_bytes(&mut dev, &data(b"there")).await;
        wait_vm(to, id, "running after the move", |v| {
            v.status.phase == VmPhase::Running && v.status.migration.is_none()
        })
        .await;
        agent_a.tick().await;
        agent_b.tick().await;
    }
    assert_eq!(b.usb_device.opens(), 1, "the device was opened again");

    // 다른 노드가 남의 VM 이름으로 장치를 열지 못한다.
    use orbivisor_peer::usb::{UsbDesk, UsbOpen};
    for next in [false, true] {
        let open = UsbOpen {
            vm: id,
            slot: 0,
            next,
        };
        let refused = agent_b.open(b.id, &open).await.unwrap_err();
        assert_eq!(refused, "the VM is not on this node");
    }

    // 떼면 장치의 노드가 중계를 끈다.
    let (_, mut vm) = admin.get("/vms/web").await;
    vm["spec"].as_object_mut().unwrap().remove("usb");
    let body = serde_json::json!({ "spec": vm["spec"], "labels": vm["labels"] });
    let (status, body) = admin.put("/vms/web", body, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let deadline = Instant::now() + WAIT;
    while b.usb_device.opens() != 0 || a.hv.usb_stream(id, 0).is_some() {
        assert!(Instant::now() < deadline, "the relay kept running");
        agent_a.tick().await;
        agent_b.tick().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let vm = a.cluster.get::<VmSpec>(id).unwrap().unwrap();
    assert!(vm.status.usb.is_empty(), "{:?}", vm.status.usb);
}

/// USB 장치 둘(`1-2`는 꽂힘, `1-3`은 만든 뒤 뽑힘)을 쓰는 node1의 켜진 VM. 두 장치의 스펙과 함께 준다.
async fn vm_with_two_usb_devices(a: &Node) -> (common::Client, Uuid, [serde_json::Value; 2]) {
    let (x, y) = (
        common::usb::device("1-2", Some("X")),
        common::usb::device("1-3", Some("Y")),
    );
    common::usb::plug(&a.cluster, a.id, &[x.clone(), y]).await;
    let admin = login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let of = |serial: &str| {
        serde_json::json!({
            "node": a.id, "vendor_id": "0529", "product_id": "0001", "serial": serial })
    };
    let mut req = vm_request("web");
    req["spec"]["node"] = serde_json::json!(a.id);
    req["spec"]["usb"] = serde_json::json!([of("X"), of("Y")]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    common::usb::plug(&a.cluster, a.id, &[x]).await;
    let id = a.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap().id;
    (admin, id, [of("X"), of("Y")])
}

fn usb_states(node: &Node, vm: Uuid) -> Vec<orbivisor_types::usb::UsbState> {
    let vm = node.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    vm.status.usb.iter().map(|u| u.state).collect()
}

/// Q-1996: 첫 장치를 지워 뽑힌 둘째가 그 자리로 당겨져도, 지운 장치는 게스트에서 떨어지고 노드로 돌아간다.
#[tokio::test]
async fn a_removed_usb_device_leaves_the_guest_when_the_next_one_is_unplugged() {
    use orbivisor_types::usb::UsbState;
    let (_root, a, _b) = two_nodes().await;
    let (admin, id, [_, y]) = vm_with_two_usb_devices(&a).await;
    let agent = a.usb.clone().unwrap();
    agent.tick().await;
    assert_eq!(usb_states(&a, id), [UsbState::Connected, UsbState::Missing]);
    let _dev = a.usb_device.opened().await;

    let (_, mut vm) = admin.get("/vms/web").await;
    vm["spec"]["usb"] = serde_json::json!([y]);
    let body = serde_json::json!({ "spec": vm["spec"], "labels": vm["labels"] });
    let (status, body) = admin.put("/vms/web", body, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let deadline = Instant::now() + WAIT;
    while a.usb_device.opens() != 0 || a.hv.usb_stream(id, 0).is_some() {
        assert!(Instant::now() < deadline, "the guest kept the device");
        agent.tick().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(usb_states(&a, id), [UsbState::Missing]);
}

/// 장치를 여는 사이 VM에서 앞 장치 `removed`개를 지우는 노드
struct EditWhileOpening {
    host: Arc<common::usb::FakeUsbHost>,
    cluster: Arc<Cluster>,
    vm: Uuid,
    removed: usize,
}

#[async_trait::async_trait]
impl orbivisor_api::usb_agent::UsbHost for EditWhileOpening {
    async fn start(&self, want: &orbivisor_types::usb::VmUsb) -> Result<String, String> {
        let mut vm = self.cluster.get::<VmSpec>(self.vm).unwrap().unwrap();
        vm.spec.usb.drain(..self.removed);
        let write = (self.cluster).update_spec(vm.id, None, vm.labels.clone(), &vm.spec);
        write.await.unwrap();
        self.host.start(want).await
    }
    async fn stop(&self, port: &str) {
        self.host.stop(port).await;
    }
    fn relays(&self) -> Vec<String> {
        self.host.relays()
    }
    async fn ask(
        &self,
        port: &str,
        request: orbivisor_driver::usb_relay::Request,
        client: Option<std::os::fd::OwnedFd>,
    ) -> Result<orbivisor_driver::usb_relay::Reply, String> {
        self.host.ask(port, request, client).await
    }
}

/// `a`의 노드에서, 장치를 여는 사이 앞 장치 `removed`개가 지워지는 에이전트
fn agent_with_edits(a: &Node, vm: Uuid, removed: usize) -> Arc<orbivisor_api::usb_agent::UsbAgent> {
    let host = EditWhileOpening {
        host: a.usb_device.clone(),
        cluster: a.cluster.clone(),
        vm,
        removed,
    };
    orbivisor_api::usb_agent::UsbAgent::new(
        a.cluster.clone(),
        a.hv.clone(),
        a.peers.clone(),
        Arc::new(host),
    )
}

/// Q-1993: 잇는 동안 목록이 바뀌었으면 앞 목록으로 셈한 모습을 새 목록의 것으로 적지 않는다.
#[tokio::test]
async fn usb_states_are_not_written_for_a_list_that_changed_meanwhile() {
    use orbivisor_types::usb::UsbState;
    let (_root, a, _b) = two_nodes().await;
    let (_, id, _) = vm_with_two_usb_devices(&a).await;
    let agent = agent_with_edits(&a, id, 1);
    agent.tick().await;
    assert_eq!(usb_states(&a, id), []);
    agent.tick().await;
    assert_eq!(usb_states(&a, id), [UsbState::Missing]);
}

/// 잇는 동안 장치를 모두 지웠어도, 그때 이은 장치는 게스트에서 떨어진다.
#[tokio::test]
async fn a_usb_device_removed_while_it_connects_leaves_the_guest() {
    let (_root, a, _b) = two_nodes().await;
    let (_, id, _) = vm_with_two_usb_devices(&a).await;
    let agent = agent_with_edits(&a, id, 2);
    agent.tick().await;
    assert!(a.hv.usb_stream(id, 0).is_some());
    agent.tick().await;
    assert!(
        a.hv.usb_stream(id, 0).is_none(),
        "the guest kept the device"
    );
    assert_eq!(usb_states(&a, id), []);
}

/// 같은 일련번호의 장치를 하나 더 꽂아도 게스트가 쓰던 장치는 떼지 않는다(데몬이 다시 뜬 뒤에도).
#[tokio::test]
async fn a_twin_usb_device_does_not_pull_the_one_in_use() {
    let (_root, a, _b) = two_nodes().await;
    let (_, id, _) = vm_with_two_usb_devices(&a).await;
    let agent = a.usb.clone().unwrap();
    agent.tick().await;
    let _dev = a.usb_device.opened().await;
    let twins = ["1-2", "1-5"].map(|port| common::usb::device(port, Some("X")));
    common::usb::plug(&a.cluster, a.id, &twins).await;
    let restarted = agent_with_edits(&a, id, 0);
    for agent in [&agent, &agent, &restarted] {
        agent.tick().await;
        assert!(a.hv.usb_stream(id, 0).is_some(), "the device was pulled");
    }
}

/// 계획 193: 한 노드에서 SAML로 로그인한 사용자를 IdP가 다른 노드의 SCIM으로 끄면, 로그인한 노드에서도 세션과 API 토큰이 끊긴다. 켜면
/// API 토큰만 다시 통한다.
#[tokio::test]
async fn turning_a_scim_user_off_on_one_node_ends_access_on_the_other() {
    use common::saml::{SamlIdp, who};
    let (_root, a, b) = two_nodes().await;
    allow_external_users(&a, &b).await;
    let admin = common::login_at(&a.base, "admin", ADMIN_PASSWORD).await;
    let idp = SamlIdp::new();
    let (status, realm) = admin.post("/realms", idp.realm("corp")).await;
    assert_eq!(status, StatusCode::CREATED, "{realm}");
    let (status, made) = admin
        .post("/realms/corp/scim-tokens", serde_json::json!({}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let http = reqwest::Client::new();
    let scim = async |method: reqwest::Method, path: &str, body: serde_json::Value| {
        let resp = http
            .request(method, format!("{}/api/v1/scim/v2/corp{path}", a.base))
            .bearer_auth(made["secret"].as_str().unwrap())
            .header("content-type", "application/scim+json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        assert!(resp.status().is_success(), "{path}: {}", resp.status());
        resp.json::<serde_json::Value>().await.unwrap_or_default()
    };
    let user = scim(
        reqwest::Method::POST,
        "/Users",
        serde_json::json!({ "userName": "alice" }),
    )
    .await;
    let id = user["id"].as_str().unwrap().to_string();
    scim(
        reqwest::Method::POST,
        "/Groups",
        serde_json::json!({ "displayName": "opl-admins", "members": [{ "value": id }] }),
    )
    .await;
    // B가 따라올 때까지
    until("alice on node2", || {
        b.cluster
            .get_by_name::<UserSpec>("alice@corp")
            .unwrap()
            .is_some_and(|u| u.spec.role == Role::Admin)
    })
    .await;
    let audience = format!("urn:orbivisor:{}", realm["id"].as_str().unwrap());
    let hop = idp
        .sign_in_at(&b.base, &audience, "corp", &who("alice", &[]))
        .await;
    assert_eq!(hop.location, "/", "{hop:?}");
    let session = hop.pair("orbivisor_session").unwrap();
    let on_b = |r: reqwest::RequestBuilder| async { r.send().await.unwrap() };
    let created: serde_json::Value = on_b(
        http.post(format!("{}/api/v1/tokens", b.base))
            .header("cookie", &session)
            .json(&serde_json::json!({ "name": "alice" })),
    )
    .await
    .json()
    .await
    .unwrap();
    let secret = created["secret"].as_str().unwrap().to_string();
    let seen = async || {
        let url = format!("{}/api/v1/users", b.base);
        let cookie = on_b(http.get(&url).header("cookie", &session)).await;
        let token = on_b(http.get(&url).bearer_auth(&secret)).await;
        (cookie.status(), token.status())
    };
    assert_eq!(seen().await, (StatusCode::OK, StatusCode::OK));

    let turn = async |on: bool| {
        let ops = serde_json::json!([{ "op": "replace", "value": { "active": on } }]);
        let body = serde_json::json!({ "Operations": ops });
        scim(reqwest::Method::PATCH, &format!("/Users/{id}"), body).await;
        let active = || {
            let user = b.cluster.get_by_name::<UserSpec>("alice@corp").unwrap();
            user.unwrap().spec.active() == on
        };
        until("the change on node2", active).await;
    };
    turn(false).await;
    let off = StatusCode::UNAUTHORIZED;
    assert_eq!(seen().await, (off, off));
    turn(true).await;
    assert_eq!(seen().await, (off, StatusCode::OK));
}
