//! 실제 gRPC + mTLS로 잇는 노드들(한 프로세스 안, 127.0.0.1의 빈 포트).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use openraft::network::{RPCOption, RaftNetwork, RaftNetworkFactory};
use openraft::raft::VoteRequest;
use openraft::{ServerState, Vote};
use orbivisor_cluster::types::{LeaderRequest, NodeId, OrbNode};
use orbivisor_cluster::{Cluster, ClusterConfig, FollowClient, FollowFrame, Forwarder, NodeRole};
use orbivisor_driver::{
    Hypervisor, MockHypervisor, read_firmware_epoch, tpm_state_path, uefi_vars_path,
};
use orbivisor_peer::pki::{ClusterCa, NodeTls, api_cert, node_key_and_csr};
use orbivisor_peer::{
    AuditSource, CephSource, FenceSource, FtBeat, FtPrepared, FtProgressReply, FtRound, FtSource,
    GrpcNetwork, IncomingDisk, IncomingError, IncomingMigration, LEASE_LIVENESS, MetricsReply,
    MetricsSource, MigrateIncomingRequest, MigrateIncomingResponse, MigrationReceiver, NodeMonitor,
    NodeMonitorConfig, PeerService, Peers, PlacementSource, PrepareMode, PrepareVolume,
    ReplicaAbortRequest, ReplicaError, ReplicaFinishRequest, ReplicaPrepareRequest,
    ReplicaPrepareResponse, ReplicaReceiver, UefiVarsError, renew_liveness,
};
use orbivisor_peer::{
    GuestAgentError, GuestAgentOp, GuestAgentReply, GuestAgentRequest, GuestAgentSource,
    HistoryError, MAX_HISTORY_BYTES, MetricsTick, PushFirmwareRequest, StreamMetricsRequest,
    TpmStateError, UefiVarsChunk, VarsTemplates, sha256_hex,
};
use orbivisor_types::audit::{AuditAuth, AuditEntry, AuditQuery};
use orbivisor_types::ceph::{CephReport, DiskState, NodeDisk};
use orbivisor_types::cluster::{ClusterInfo, ClusterSpec, ClusterStatus};
use orbivisor_types::fence::{FenceKind, FenceMethodStatus, Power};
use orbivisor_types::ft::FtReason;
use orbivisor_types::metrics::{
    HistoryQuery, HistoryReply, HistoryScope, MetricsQuery, MetricsScope, NodeSample, NodeSeries,
    Tier,
};
use orbivisor_types::node::{NodeSpec, NodeStatus};
use orbivisor_types::placement::{NodeLoadView, PlacementStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::{ImageFormat, VmRuntimeSpec};
use orbivisor_types::settings::PlacementSettings;
use orbivisor_types::storage::{Volume, VolumeSpec};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use uuid::Uuid;

/// 테스트가 동시에 많이 돌아 CPU가 바쁘면 선거가 몇 초씩 걸린다(openraft는 리더 임기 동안 다른
/// 노드에 투표하지 않으므로 리더를 잃으면 보통 선거 제한 시간의 두 배쯤 걸린다).
const WAIT: Duration = Duration::from_secs(30);

fn tls_for(ca: &ClusterCa, id: NodeId) -> NodeTls {
    let (key_pem, csr) = node_key_and_csr().unwrap();
    NodeTls {
        ca_pem: ca.cert_pem.clone(),
        cert_pem: ca.sign_node(&csr, id.0, &["127.0.0.1".into()]).unwrap(),
        key_pem,
    }
}

fn volume(name: &str) -> Volume {
    Resource::new(
        name,
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "local".into(),
            size_bytes: 1 << 30,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    )
}

struct Node {
    addr: String,
    cluster: Arc<Cluster>,
    peers: Arc<Peers>,
    hv: Arc<MockHypervisor>,
    /// 이 노드의 드라이버 `state_dir`(UEFI 변수 파일을 보내는 곳)
    state_dir: PathBuf,
    stop: Option<oneshot::Sender<()>>,
    server: Option<tokio::task::JoinHandle<()>>,
}

impl Node {
    async fn start(ca: &ClusterCa, root: &TempDir) -> Node {
        Self::start_with(ca, root, None, None, None, None, None).await
    }

    /// `migrations`가 있으면 마이그레이션을 그것으로 받고, `audit`이 있으면 감사 로그를, `metrics`가
    /// 있으면 지표를 그것으로 읽는다. `work`가 있으면 Raft·리스가 아닌 처리를 그 실행기에서 돌린다. `fence`가 있으면
    /// 다른 노드의 전원을 그것으로 읽는다.
    async fn start_with(
        ca: &ClusterCa,
        root: &TempDir,
        migrations: Option<Arc<dyn MigrationReceiver>>,
        audit: Option<Arc<dyn AuditSource>>,
        metrics: Option<Arc<dyn MetricsSource>>,
        work: Option<tokio::runtime::Handle>,
        fence: Option<Arc<dyn FenceSource>>,
    ) -> Node {
        Self::start_serving(ca, root, |mut service| {
            if let Some(migrations) = migrations {
                service = service.with_migrations(migrations);
            }
            if let Some(audit) = audit {
                service = service.with_audit(audit);
            }
            if let Some(metrics) = metrics {
                service = service.with_metrics(metrics);
            }
            if let Some(work) = work {
                service = service.with_work(work);
            }
            if let Some(fence) = fence {
                service = service.with_fence(fence);
            }
            service
        })
        .await
    }

    /// 노드 간 서버를 `configure`로 고친 서비스로 띄운다.
    async fn start_serving(
        ca: &ClusterCa,
        root: &TempDir,
        configure: impl FnOnce(PeerService) -> PeerService,
    ) -> Node {
        let id = NodeId(Uuid::now_v7());
        let tls = tls_for(ca, id);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let peers = Arc::new(Peers::new(&tls));
        let mut config = ClusterConfig::new(id, root.path().join(id.to_string()));
        config.write_timeout = WAIT;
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
        let state_dir = root.path().join(format!("{id}-state"));
        let service = configure(
            PeerService::new(cluster.clone(), Some(hv.clone() as Arc<dyn Hypervisor>))
                .with_uefi_vars(&state_dir),
        );
        let (stop, rx) = oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            orbivisor_peer::serve(listener, &tls, service, async {
                let _ = rx.await;
            })
            .await
            .unwrap();
        });
        Node {
            addr,
            cluster,
            peers,
            hv,
            state_dir,
            stop: Some(stop),
            server: Some(server),
        }
    }

    fn id(&self) -> NodeId {
        self.cluster.id()
    }

    async fn stop(&mut self) {
        // opld처럼 노드 간 서버가 끝난 뒤 Raft를 멈춘다. 먼저 멈추면 서버가 아직 받는 전달 요청에
        // 다시 시도하지 않는 "raft stopped"로 답한다.
        let _ = self.stop.take().unwrap().send(());
        self.server.take().unwrap().await.unwrap();
        self.cluster.shutdown().await.unwrap();
    }
}

/// 받은 요청을 적고 정해 둔 결과를 돌려주는 받는 쪽
#[derive(Default)]
struct FakeReceiver {
    calls: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl MigrationReceiver for FakeReceiver {
    async fn incoming(
        &self,
        req: MigrateIncomingRequest,
    ) -> Result<MigrateIncomingResponse, IncomingError> {
        self.calls.lock().unwrap().push(format!(
            "incoming {} {} {} {:?}",
            req.vm, req.task, req.qemu_version, req.disks
        ));
        if req.qemu_version != "8.2.2" {
            return Err(IncomingError::Incompatible(format!(
                "QEMU {} differs from 8.2.2",
                req.qemu_version
            )));
        }
        // 복사할 디스크가 있으면 NBD 포트도 연다.
        Ok(MigrateIncomingResponse {
            port: 60007,
            nbd_port: (!req.disks.is_empty()).then_some(60008),
            refused: Vec::new(),
            host_placement: None,
        })
    }

    async fn wait(&self, req: IncomingMigration) -> Result<(), IncomingError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("wait {} {}", req.vm, req.task));
        Err(IncomingError::Failed("the receiving QEMU exited".into()))
    }

    async fn abort(&self, req: IncomingMigration) -> Result<(), IncomingError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("abort {} {}", req.vm, req.task));
        Ok(())
    }
}

/// 받은 복제 요청을 적는 받는 쪽. 증분 디스크는 거절하고, 끝내기는 `ok`가 아니면 실패한다.
#[derive(Default)]
struct FakeReplicas {
    calls: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl ReplicaReceiver for FakeReplicas {
    async fn prepare(
        &self,
        req: ReplicaPrepareRequest,
    ) -> Result<ReplicaPrepareResponse, ReplicaError> {
        self.calls.lock().unwrap().push(format!(
            "prepare {} {} {}",
            req.vm, req.run, req.dirty_bytes
        ));
        let refused: Vec<Uuid> = req
            .volumes
            .iter()
            .filter(|v| v.mode != PrepareMode::Full)
            .map(|v| v.id)
            .collect();
        if !refused.is_empty() {
            return Ok(ReplicaPrepareResponse {
                port: 0,
                exports: vec![],
                refused,
            });
        }
        Ok(ReplicaPrepareResponse {
            port: 60009,
            exports: req
                .volumes
                .iter()
                .map(|v| v.id.simple().to_string())
                .collect(),
            refused: vec![],
        })
    }

    async fn finish(&self, req: ReplicaFinishRequest) -> Result<(), ReplicaError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("finish {} {} {}", req.run, req.ok, req.synced_at));
        if !req.ok {
            return Err(ReplicaError::Failed("the replica receiver failed".into()));
        }
        Ok(())
    }

    async fn abort(&self, req: ReplicaAbortRequest) -> Result<(), ReplicaError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("abort {}", req.run));
        Ok(())
    }
}

/// 받은 조건을 적고 항목 하나를 돌려주는 감사 로그
#[derive(Default)]
struct FakeAudit {
    queries: std::sync::Mutex<Vec<AuditQuery>>,
}

#[async_trait::async_trait]
impl AuditSource for FakeAudit {
    async fn read(&self, query: AuditQuery) -> Result<Vec<AuditEntry>, String> {
        if query.user.as_deref() == Some("broken") {
            return Err("cannot read the audit log".into());
        }
        self.queries.lock().unwrap().push(query);
        Ok(vec![AuditEntry {
            id: Uuid::now_v7(),
            time: 1_000,
            node: "n2".into(),
            user: Some("alice".into()),
            user_id: None,
            role: None,
            auth: AuditAuth::Session,
            ip: "127.0.0.1".into(),
            method: "POST".into(),
            path: "/vms".into(),
            action: "POST /vms".into(),
            target: None,
            status: 201,
            duration_ms: 2,
            detail: None,
            outcome: None,
            task: None,
            folders: Vec::new(),
            seq: None,
            prev: None,
            hash: None,
        }])
    }

    /// 닻의 `seq`를 줄 수로 돌려준다(계획 127-1).
    async fn verify(
        &self,
        anchor: Option<orbivisor_types::audit_chain::AuditAnchor>,
        signatures: bool,
    ) -> Option<Result<orbivisor_types::audit_chain::ChainReport, String>> {
        Some(Ok(orbivisor_types::audit_chain::ChainReport {
            entries: anchor.map_or(0, |a| a.seq),
            unchained: signatures.into(),
            ..Default::default()
        }))
    }
}

/// 받은 조건을 적고 `since`보다 뒤의 점을 돌려주는 지표(노드 점은 `t` 1000·2000)
#[derive(Default)]
struct FakeMetrics {
    queries: std::sync::Mutex<Vec<MetricsQuery>>,
}

impl MetricsSource for FakeMetrics {
    fn read(&self, q: &MetricsQuery) -> MetricsReply {
        self.queries.lock().unwrap().push(q.clone());
        let samples = [1_000, 2_000]
            .into_iter()
            .filter(|t| q.since.is_none_or(|since| *t > since))
            .map(|t| NodeSample {
                t,
                cpu: Some(12.5),
                mem_used_mib: Some(100),
                mem_total_mib: Some(200),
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
            .collect();
        MetricsReply {
            node: Some(NodeSeries {
                node: Uuid::nil(),
                samples,
            }),
            vms: vec![],
        }
    }
}

/// 노드 `n`개를 띄우고 첫 노드에서 클러스터를 초기화한 뒤 모두가 같은 리더를 알 때까지 기다린다.
async fn start(n: usize) -> (ClusterCa, TempDir, Vec<Node>) {
    let ca = ClusterCa::generate("test").unwrap();
    let root = TempDir::new().unwrap();
    let mut nodes = Vec::new();
    for _ in 0..n {
        nodes.push(Node::start(&ca, &root).await);
    }
    let members: BTreeMap<_, _> = nodes
        .iter()
        .map(|n| (n.id(), OrbNode::single(&n.addr)))
        .collect();
    nodes[0].cluster.initialize(members).await.unwrap();
    wait_leader(&nodes).await;
    (ca, root, nodes)
}

async fn wait_leader(nodes: &[Node]) -> NodeId {
    let deadline = Instant::now() + WAIT;
    loop {
        let leaders: Vec<_> = nodes
            .iter()
            .map(|n| n.cluster.raft().unwrap().metrics().borrow().current_leader)
            .collect();
        if let Some(Some(leader)) = leaders.first()
            && leaders.iter().all(|l| *l == Some(*leader))
            && let Some(node) = nodes.iter().find(|n| n.id() == *leader)
            && node.cluster.raft().unwrap().metrics().borrow().state == ServerState::Leader
        {
            return *leader;
        }
        assert!(Instant::now() < deadline, "no leader");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn nodes_replicate_and_forward_over_mtls() {
    let (_ca, _root, mut nodes) = start(3).await;
    let leader = wait_leader(&nodes).await;
    let follower = nodes.iter().position(|n| n.id() != leader).unwrap();

    let v = volume("disk-a");
    nodes[follower].cluster.create(&v).await.unwrap();
    assert!(
        nodes[follower]
            .cluster
            .get::<VolumeSpec>(v.id)
            .unwrap()
            .is_some()
    );

    // 리더가 죽어도 남은 두 노드로 쓰기가 이어진다.
    let leader = nodes.iter().position(|n| n.id() == leader).unwrap();
    nodes[leader].stop().await;
    let rest: Vec<usize> = (0..3).filter(|i| *i != leader).collect();
    let v = volume("disk-b");
    nodes[rest[0]].cluster.create(&v).await.unwrap();
    assert!(
        nodes[rest[0]]
            .cluster
            .get::<VolumeSpec>(v.id)
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn strangers_and_non_members_are_refused() {
    let (ca, root, nodes) = start(1).await;
    // 다른 CA의 인증서로는 TLS 연결이 맺어지지 않는다.
    let other = ClusterCa::generate("other").unwrap();
    let stranger = Peers::new(&tls_for(&other, NodeId(Uuid::now_v7())));
    assert!(
        stranger
            .ping(nodes[0].id(), &nodes[0].addr, WAIT)
            .await
            .is_err()
    );
    // 같은 CA라도 멤버가 아니면 거부한다(제거된 노드).
    let outsider = Node::start(&ca, &root).await;
    let err = outsider
        .peers
        .ping(nodes[0].id(), &nodes[0].addr, WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::PermissionDenied, "{err}");
    let err = outsider
        .peers
        .leader_request(&nodes[0].addr, LeaderRequest::Remove { id: nodes[0].id() })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not a member"), "{err}");
    // 멤버는 된다.
    assert_eq!(
        nodes[0]
            .peers
            .ping(nodes[0].id(), &nodes[0].addr, WAIT)
            .await
            .unwrap(),
        nodes[0].id()
    );
    // 멤버의 API 인증서(서버 인증만, 노드 id 없음)로는 피어가 되지 못한다.
    let member = tls_for(&ca, nodes[0].id());
    let (api_pem, api_key) = api_cert(&ca, &member.cert_pem, &[]).unwrap();
    let api = Peers::new(&NodeTls {
        ca_pem: ca.cert_pem.clone(),
        cert_pem: api_pem,
        key_pem: api_key,
    });
    assert!(api.ping(nodes[0].id(), &nodes[0].addr, WAIT).await.is_err());
    // OVN 인증서(CN은 노드 id — RHEL에서 OVS 사용자가 읽는다)로는 피어가 되지 못한다: OVN CA가 낸 것은 클러스터 CA가 믿지
    // 않고(TLS에서 끊김), 옮기는 동안 클러스터 CA가 낸 것은 OU로 거절한다.
    let ovn_ca = orbivisor_peer::pki::ClusterCa::generate_ovn("test").unwrap();
    let (cert_pem, key_pem) =
        orbivisor_peer::pki::ovn_cert(&ovn_ca, &member.cert_pem, nodes[0].id().0).unwrap();
    let ovn = NodeTls {
        ca_pem: ca.cert_pem.clone(),
        cert_pem,
        key_pem,
    };
    assert!(
        Peers::new(&ovn)
            .ping(nodes[0].id(), &nodes[0].addr, WAIT)
            .await
            .is_err()
    );
    let (cert_pem, key_pem) =
        orbivisor_peer::pki::ovn_cert(&ca, &member.cert_pem, nodes[0].id().0).unwrap();
    let ovn = NodeTls {
        ca_pem: ca.cert_pem.clone(),
        cert_pem,
        key_pem,
    };
    let err = Peers::new(&ovn)
        .ping(nodes[0].id(), &nodes[0].addr, WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::Unauthenticated, "{err}");
}

/// 시험이 실패해도 따로 만든 실행기를 끝낸다(async 문맥에서 그냥 놓으면 panic한다).
struct Background(Option<tokio::runtime::Runtime>);

impl Background {
    fn new() -> Self {
        Self::of(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap(),
        )
    }

    fn of(rt: tokio::runtime::Runtime) -> Self {
        Self(Some(rt))
    }

    fn handle(&self) -> &tokio::runtime::Handle {
        self.0.as_ref().unwrap().handle()
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            rt.shutdown_background();
        }
    }
}

/// 실행기를 받은 `Peers`의 control 채널은 처음 연 실행기가 끝나도 된다(채널의 연결 작업이 받은
/// control 실행기에서 돈다). 실행기를 주지 않으면 처음 연 실행기와 함께 채널이 멈춘다.
#[tokio::test]
async fn control_channels_outlive_the_runtime_that_opened_them() {
    let (ca, _root, nodes) = start(1).await;
    let control = tokio::runtime::Handle::current();
    let bulk = Background::new();
    let peers = Arc::new(
        Peers::new(&tls_for(&ca, nodes[0].id())).with_runtimes(control, bulk.handle().clone()),
    );
    let addr = nodes[0].addr.clone();

    // 따로 만든 실행기(work·api에 해당)가 먼저 채널을 열고 끝난다.
    let first = Background::new();
    let opened = {
        let (peers, addr, id) = (peers.clone(), addr.clone(), nodes[0].id());
        first
            .handle()
            .spawn(async move { peers.ping(id, &addr, WAIT).await })
    };
    assert_eq!(opened.await.unwrap().unwrap(), nodes[0].id());
    drop(first);

    assert_eq!(
        peers.ping(nodes[0].id(), &addr, WAIT).await.unwrap(),
        nodes[0].id()
    );
}

#[tokio::test]
async fn a_new_node_joins_as_learner_then_voter() {
    let (ca, root, mut nodes) = start(1).await;
    let rev = nodes[0].cluster.create(&volume("before")).await.unwrap();

    let new = Node::start(&ca, &root).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: new.id(),
            addr: new.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    new.cluster
        .raft()
        .unwrap()
        .wait(Some(WAIT))
        .applied_index_at_least(Some(rev), "learner caught up")
        .await
        .unwrap();
    // 새 노드가 스스로 승격을 요청한다(리더로 전달된다).
    new.cluster
        .request(LeaderRequest::AddVoter { id: new.id() })
        .await
        .unwrap();
    let members = new.cluster.members();
    assert_eq!(members.voters.len(), 2);
    assert!(members.voters.contains_key(&new.id()));
    assert!(
        new.cluster
            .get_by_name::<VolumeSpec>("before")
            .unwrap()
            .is_some()
    );
    nodes.push(new);
    // 새 노드에서 한 쓰기도 커밋된다(이제 과반수는 2).
    nodes[1].cluster.create(&volume("after")).await.unwrap();
}

/// 멤버십이 아직 없는 새 노드는 합류할 때 받은 투표 멤버의 호출만 받는다: 같은 CA의 인증서라도 다른 노드(빠진 노드)는
/// 거절되고, 투표 멤버는 learner로 채운다.
#[tokio::test]
async fn a_node_without_membership_admits_only_the_voters_it_joined() {
    let (ca, root, nodes) = start(1).await;
    let rev = nodes[0].cluster.create(&volume("before")).await.unwrap();
    let new = Node::start(&ca, &root).await;
    orbivisor_cluster::join_peers::write(&root.path().join(new.id().to_string()), &[nodes[0].id()])
        .unwrap();
    let outsider = Node::start(&ca, &root).await;
    let err = outsider
        .peers
        .ping(new.id(), &new.addr, WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::PermissionDenied, "{err}");
    assert_eq!(
        nodes[0]
            .peers
            .ping(new.id(), &new.addr, WAIT)
            .await
            .unwrap(),
        new.id()
    );
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: new.id(),
            addr: new.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    new.cluster
        .raft()
        .unwrap()
        .wait(Some(WAIT))
        .applied_index_at_least(Some(rev), "learner caught up")
        .await
        .unwrap();
}

#[tokio::test]
async fn console_is_relayed_to_the_node_running_the_vm() {
    let (_ca, _root, nodes) = start(2).await;
    let tmp = tempfile::Builder::new()
        .prefix("opl")
        .tempdir_in("/tmp")
        .unwrap();
    let target = &nodes[1];
    target.hv.set_console_dir(tmp.path());
    let vm = Uuid::now_v7();
    let spec: VmRuntimeSpec = serde_json::from_value(serde_json::json!({
        "id": vm, "name": "web", "cpu": {"sockets": 1, "cores": 1}, "memory_mib": 256,
        "firmware": "uefi", "machine": "virt", "disks": [], "nics": []
    }))
    .unwrap();
    target.hv.start(&spec, None).await.unwrap();
    let listener = tokio::net::UnixListener::bind(tmp.path().join(format!("{vm}.vnc"))).unwrap();
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        conn.write_all(b"RFB 003.008\n").await.unwrap();
        let mut buf = [0u8; 64];
        let n = conn.read(&mut buf).await.unwrap();
        conn.write_all(&buf[..n]).await.unwrap();
    });

    let mut console = nodes[0].peers.console(&target.addr, vm).await.unwrap();
    assert_eq!(&console.recv().await.unwrap()[..], b"RFB 003.008\n");
    assert!(console.send(bytes::Bytes::from_static(b"ping")).await);
    assert_eq!(&console.recv().await.unwrap()[..], b"ping");

    // 그 노드에서 돌지 않는 VM은 거부한다.
    let err = nodes[0]
        .peers
        .console(&nodes[0].addr, vm)
        .await
        .err()
        .unwrap();
    assert!(
        matches!(err, orbivisor_peer::ConsoleError::NotRunning),
        "{err}"
    );
}

#[tokio::test]
async fn leader_records_when_nodes_go_offline_and_come_back() {
    let (_ca, _root, mut nodes) = start(3).await;
    let leader = wait_leader(&nodes).await;
    for (i, node) in nodes.iter().enumerate() {
        let mut r: Resource<NodeSpec, NodeStatus> = Resource::new(
            format!("node-{i}"),
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: node.addr.clone(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        r.id = node.id().0;
        // 하나는 오프라인으로 시작해, 응답하면 온라인이 되는지 본다.
        r.status.online = node.id() == leader;
        nodes[0].cluster.create(&r).await.unwrap();
    }
    let config = NodeMonitorConfig {
        interval: Duration::from_millis(300),
        offline_after: Duration::from_secs(3),
    };
    let monitors: Vec<NodeMonitor> = nodes
        .iter()
        .map(|n| NodeMonitor::spawn(n.cluster.clone(), n.peers.clone(), config.clone()))
        .collect();
    let leader_cluster = nodes
        .iter()
        .find(|n| n.id() == leader)
        .unwrap()
        .cluster
        .clone();
    let online = |id: NodeId| {
        leader_cluster
            .get::<NodeSpec>(id.0)
            .unwrap()
            .unwrap()
            .status
            .online
    };
    let wait_for = |want: bool, id: NodeId| {
        let online = &online;
        async move {
            let deadline = Instant::now() + WAIT;
            while online(id) != want {
                assert!(
                    Instant::now() < deadline,
                    "node {id} never became online={want}"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    let follower = nodes.iter().position(|n| n.id() != leader).unwrap();
    let follower_id = nodes[follower].id();
    wait_for(true, follower_id).await;
    nodes[follower].stop().await;
    wait_for(false, follower_id).await;
    assert!(online(leader));
    for m in monitors {
        m.shutdown().await;
    }
}

#[tokio::test]
async fn new_leader_does_not_revive_nodes_recorded_offline() {
    let (_ca, _root, mut nodes) = start(5).await;
    let leader = wait_leader(&nodes).await;
    for (i, node) in nodes.iter().enumerate() {
        let mut r: Resource<NodeSpec, NodeStatus> = Resource::new(
            format!("node-{i}"),
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: node.addr.clone(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        r.id = node.id().0;
        r.status.online = true;
        nodes[0].cluster.create(&r).await.unwrap();
    }
    let config = NodeMonitorConfig {
        interval: Duration::from_millis(300),
        offline_after: Duration::from_secs(3),
    };
    let monitors: Vec<NodeMonitor> = nodes
        .iter()
        .map(|n| NodeMonitor::spawn(n.cluster.clone(), n.peers.clone(), config.clone()))
        .collect();
    let online = |cluster: &Cluster, id: NodeId| {
        cluster
            .get::<NodeSpec>(id.0)
            .unwrap()
            .unwrap()
            .status
            .online
    };

    // 팔로워 하나를 멈추고 리더가 오프라인으로 기록할 때까지 기다린다.
    let follower = nodes.iter().position(|n| n.id() != leader).unwrap();
    let mut dead = nodes.remove(follower);
    let dead_id = dead.id();
    dead.stop().await;
    let old = nodes.iter().position(|n| n.id() == leader).unwrap();
    let deadline = Instant::now() + WAIT;
    while online(&nodes[old].cluster, dead_id) {
        assert!(
            Instant::now() < deadline,
            "dead follower never went offline"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // 리더도 멈추면 새 리더가 그 기록을 다시 온라인으로 바꾸지 않아야 한다.
    let mut old = nodes.remove(old);
    old.stop().await;
    let new_leader = wait_leader(&nodes).await;
    let new_leader = nodes.iter().find(|n| n.id() == new_leader).unwrap();
    // 새 리더가 이전 커밋을 모두 적용한 뒤부터 본다. openraft는 리더 확인 RPC를 하트비트 간격
    // (50ms)만 기다리고, 노드 둘이 죽어 남는 여유가 없어 CPU가 바쁘면 한 번에 실패할 수 있다.
    // 운영 코드(노드 감시, 예약 작업)처럼 다시 한다.
    let deadline = Instant::now() + WAIT;
    while let Err(e) = new_leader.cluster.read_barrier().await {
        assert!(
            Instant::now() < deadline,
            "read barrier never succeeded: {e}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // 감시 간격보다 길고 `offline_after`보다 짧게 지켜본다.
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        assert!(
            !online(&new_leader.cluster, dead_id),
            "new leader revived a node recorded offline"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for m in monitors {
        m.shutdown().await;
    }
}

/// 노드 리소스를 기록한다. `lease`면 그 노드가 [`LEASE_LIVENESS`]를 안다고 적는다.
async fn register_nodes(
    nodes: &[Node],
    online: impl Fn(NodeId) -> bool,
    lease: impl Fn(usize) -> bool,
) {
    for (i, node) in nodes.iter().enumerate() {
        let mut r: Resource<NodeSpec, NodeStatus> = Resource::new(
            format!("node-{i}"),
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: node.addr.clone(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        r.id = node.id().0;
        r.status.online = online(node.id());
        if lease(i) {
            r.status.features = vec![LEASE_LIVENESS.into()];
        }
        nodes[0].cluster.create(&r).await.unwrap();
    }
}

fn recorded_online(cluster: &Cluster, id: NodeId) -> bool {
    cluster
        .get::<NodeSpec>(id.0)
        .unwrap()
        .unwrap()
        .status
        .online
}

async fn wait_online(cluster: &Cluster, id: NodeId, want: bool) {
    let deadline = Instant::now() + WAIT;
    while recorded_online(cluster, id) != want {
        assert!(
            Instant::now() < deadline,
            "node {id} never became online={want}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

const LIVENESS_RENEW: Duration = Duration::from_millis(200);

/// 모든 노드가 리스로 생존을 알리면 리더는 ping이 아니라 리스를 본다: 핑에 답하는 노드도 갱신을 멈추면
/// 오프라인, 다시 갱신하면 온라인이다. 펜싱 없이 생존 표시로만 갱신하는 노드도 온라인으로 남는다.
#[tokio::test]
async fn with_lease_liveness_the_leader_follows_renewals_not_pings() {
    let (_ca, _root, nodes) = start(3).await;
    let leader = wait_leader(&nodes).await;
    // 팔로워 하나는 오프라인으로 시작해, 갱신하면 온라인이 되는지 본다.
    register_nodes(&nodes, |id| id == leader, |_| true).await;
    let config = NodeMonitorConfig {
        interval: Duration::from_millis(300),
        offline_after: Duration::from_secs(3),
    };
    let monitors: Vec<NodeMonitor> = nodes
        .iter()
        .map(|n| NodeMonitor::spawn(n.cluster.clone(), n.peers.clone(), config.clone()))
        .collect();
    let mut renewers: Vec<_> = nodes
        .iter()
        .map(|n| renew_liveness(n.cluster.clone(), LIVENESS_RENEW))
        .collect();
    let leader_cluster = nodes
        .iter()
        .find(|n| n.id() == leader)
        .unwrap()
        .cluster
        .clone();
    let follower = nodes.iter().position(|n| n.id() != leader).unwrap();
    let follower_id = nodes[follower].id();
    let other = nodes
        .iter()
        .position(|n| n.id() != leader && n.id() != follower_id)
        .unwrap();
    wait_online(&leader_cluster, follower_id, true).await;

    // 노드는 그대로 돌고(핑에 답한다) 갱신만 멈춘다.
    renewers[follower].abort();
    wait_online(&leader_cluster, follower_id, false).await;
    assert!(recorded_online(&leader_cluster, nodes[other].id()));
    renewers[follower] = renew_liveness(nodes[follower].cluster.clone(), LIVENESS_RENEW);
    wait_online(&leader_cluster, follower_id, true).await;

    // 정상 종료처럼 갱신을 멈추고 스스로 오프라인으로 기록하면, 리스가 아직 살아 있어도 다시 온라인이
    // 되지 않는다.
    renewers[follower].abort();
    let mut status = nodes[follower]
        .cluster
        .get::<NodeSpec>(follower_id.0)
        .unwrap()
        .unwrap()
        .status;
    status.online = false;
    nodes[follower]
        .cluster
        .update_status::<NodeSpec>(follower_id.0, &status)
        .await
        .unwrap();
    wait_online(&leader_cluster, follower_id, false).await;
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        assert!(
            !recorded_online(&leader_cluster, follower_id),
            "a node that marked itself offline came back on an old renewal"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    renewers[follower] = renew_liveness(nodes[follower].cluster.clone(), LIVENESS_RENEW);
    wait_online(&leader_cluster, follower_id, true).await;
    assert!(recorded_online(&leader_cluster, leader));

    for r in renewers {
        r.abort();
    }
    for m in monitors {
        m.shutdown().await;
    }
}

/// 리스 생존을 모르는 옛 노드가 남았으면 지금처럼 ping으로 본다: 아무도 갱신하지 않아도 핑에 답하는
/// 노드는 온라인으로 남고, 멈춘 노드는 오프라인이 된다.
#[tokio::test]
async fn a_cluster_with_an_old_node_keeps_pinging() {
    let (_ca, _root, mut nodes) = start(3).await;
    let leader = wait_leader(&nodes).await;
    let old = nodes.iter().position(|n| n.id() != leader).unwrap();
    register_nodes(&nodes, |_| true, |i| i != old).await;
    let config = NodeMonitorConfig {
        interval: Duration::from_millis(300),
        offline_after: Duration::from_secs(3),
    };
    let monitors: Vec<NodeMonitor> = nodes
        .iter()
        .map(|n| NodeMonitor::spawn(n.cluster.clone(), n.peers.clone(), config.clone()))
        .collect();
    let leader_cluster = nodes
        .iter()
        .find(|n| n.id() == leader)
        .unwrap()
        .cluster
        .clone();
    // `offline_after`보다 오래 지켜본다(리스로 보면 갱신이 없어 오프라인이 된다).
    let until = Instant::now() + Duration::from_secs(4);
    while Instant::now() < until {
        for n in &nodes {
            assert!(
                recorded_online(&leader_cluster, n.id()),
                "node {} went offline without a lease in a mixed cluster",
                n.id()
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let stopped = nodes.iter().position(|n| n.id() != leader).unwrap();
    let stopped_id = nodes[stopped].id();
    nodes[stopped].stop().await;
    wait_online(&leader_cluster, stopped_id, false).await;
    for m in monitors {
        m.shutdown().await;
    }
}

/// 멤버가 아닌 노드의 남은 기록(클러스터에서 빠진 옛 노드)은 리스 생존을 몰라도 리스 감시를 막지 않는다: 핑에
/// 답하는 노드도 갱신을 멈추면 오프라인이 된다.
#[tokio::test]
async fn a_leftover_record_of_a_removed_node_does_not_keep_pinging() {
    let (_ca, _root, nodes) = start(3).await;
    let leader = wait_leader(&nodes).await;
    register_nodes(&nodes, |_| true, |_| true).await;
    let gone: Resource<NodeSpec, NodeStatus> = Resource::new(
        "gone",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    nodes[0].cluster.create(&gone).await.unwrap();
    let config = NodeMonitorConfig {
        interval: Duration::from_millis(300),
        offline_after: Duration::from_secs(3),
    };
    let monitors: Vec<NodeMonitor> = nodes
        .iter()
        .map(|n| NodeMonitor::spawn(n.cluster.clone(), n.peers.clone(), config.clone()))
        .collect();
    let renewers: Vec<_> = nodes
        .iter()
        .map(|n| renew_liveness(n.cluster.clone(), LIVENESS_RENEW))
        .collect();
    let leader_cluster = nodes
        .iter()
        .find(|n| n.id() == leader)
        .unwrap()
        .cluster
        .clone();
    let follower = nodes.iter().position(|n| n.id() != leader).unwrap();
    // 노드는 그대로 돌고(핑에 답한다) 갱신만 멈춘다. ping으로 보면 온라인으로 남는다.
    renewers[follower].abort();
    wait_online(&leader_cluster, nodes[follower].id(), false).await;
    for r in renewers {
        r.abort();
    }
    for m in monitors {
        m.shutdown().await;
    }
}

#[tokio::test]
async fn migration_requests_reach_the_receiver_of_a_member() {
    let (ca, root, nodes) = start(1).await;
    let receiver = Arc::new(FakeReceiver::default());
    let target = Node::start_with(&ca, &root, Some(receiver.clone()), None, None, None, None).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    // 대상 노드가 멤버십을 받아 원본 노드를 멤버로 알 때까지 기다린다.
    let source = nodes[0].id();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(source) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let (vm, task) = (Uuid::now_v7(), Uuid::now_v7());
    let peers = &nodes[0].peers;
    let req = |version: &str| MigrateIncomingRequest {
        vm,
        task,
        qemu_version: version.into(),
        disks: vec![],
        transport: Default::default(),
        machine: None,
        usb: vec![],
    };
    assert_eq!(
        peers
            .migrate_incoming(&target.addr, req("8.2.2"))
            .await
            .unwrap(),
        MigrateIncomingResponse {
            port: 60007,
            nbd_port: None,
            refused: Vec::new(),
            host_placement: None,
        }
    );
    // 복사할 디스크는 요청에 실려 가고 NBD 포트가 돌아온다.
    let disk = IncomingDisk {
        volume: Uuid::now_v7(),
        size_bytes: 1 << 30,
        base_synced_at: None,
    };
    let reply = peers
        .migrate_incoming(
            &target.addr,
            MigrateIncomingRequest {
                disks: vec![disk],
                ..req("8.2.2")
            },
        )
        .await
        .unwrap();
    assert_eq!(reply.nbd_port, Some(60008));
    // 받는 쪽의 거절과 실패는 그 종류 그대로 온다.
    let err = peers
        .migrate_incoming(&target.addr, req("9.0.0"))
        .await
        .unwrap_err();
    assert!(matches!(err, IncomingError::Incompatible(_)), "{err:?}");
    let migration = IncomingMigration { vm, task };
    let err = peers
        .migrate_incoming_wait(&target.addr, migration)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        IncomingError::Failed("the receiving QEMU exited".into())
    );
    peers
        .migrate_incoming_abort(&target.addr, migration)
        .await
        .unwrap();
    assert_eq!(
        *receiver.calls.lock().unwrap(),
        [
            format!("incoming {vm} {task} 8.2.2 []"),
            format!("incoming {vm} {task} 8.2.2 {:?}", [disk]),
            format!("incoming {vm} {task} 9.0.0 []"),
            format!("wait {vm} {task}"),
            format!("abort {vm} {task}"),
        ]
    );

    // 받는 처리가 없는 노드는 거부한다.
    let err = target
        .peers
        .migrate_incoming_abort(&nodes[0].addr, migration)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, IncomingError::Unavailable(m) if m.contains("does not receive migrations")),
        "{err:?}"
    );
    // 멤버가 아닌 노드의 요청은 받는 쪽에 닿지 않는다.
    let outsider = Node::start(&ca, &root).await;
    let err = outsider
        .peers
        .migrate_incoming(&target.addr, req("8.2.2"))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, IncomingError::Unavailable(m) if m.contains("not a member")),
        "{err:?}"
    );
    assert_eq!(receiver.calls.lock().unwrap().len(), 5);
}

/// 받는 처리가 돈 스레드와, 그 처리가 띄운 작업(받은 VM의 QMP·모니터에 해당)이 돈 스레드를 적는다.
#[derive(Default)]
struct ThreadReceiver {
    threads: std::sync::Mutex<Vec<String>>,
}

fn thread_name() -> String {
    std::thread::current()
        .name()
        .unwrap_or_default()
        .to_string()
}

#[async_trait::async_trait]
impl MigrationReceiver for ThreadReceiver {
    async fn incoming(
        &self,
        _req: MigrateIncomingRequest,
    ) -> Result<MigrateIncomingResponse, IncomingError> {
        let spawned = tokio::spawn(async { thread_name() }).await.unwrap();
        self.threads
            .lock()
            .unwrap()
            .extend([thread_name(), spawned]);
        Ok(MigrateIncomingResponse {
            port: 60007,
            nbd_port: None,
            refused: Vec::new(),
            host_placement: None,
        })
    }

    async fn wait(&self, _req: IncomingMigration) -> Result<(), IncomingError> {
        Ok(())
    }

    async fn abort(&self, _req: IncomingMigration) -> Result<(), IncomingError> {
        Ok(())
    }
}

/// `work` 실행기를 받은 노드 간 서버는 마이그레이션 받기를 그 실행기에서 돌린다. 받는 처리가 띄운
/// 작업도 그 실행기에 생긴다(노드 간 서버의 실행기에는 Raft·리스만 남는다).
#[tokio::test]
async fn incoming_migrations_run_on_the_work_runtime() {
    let work = Background::of(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("peer-work")
            .enable_all()
            .build()
            .unwrap(),
    );
    let (ca, root, nodes) = start(1).await;
    let receiver = Arc::new(ThreadReceiver::default());
    let target = Node::start_with(
        &ca,
        &root,
        Some(receiver.clone()),
        None,
        None,
        Some(work.handle().clone()),
        None,
    )
    .await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let req = MigrateIncomingRequest {
        vm: Uuid::now_v7(),
        task: Uuid::now_v7(),
        qemu_version: "8.2.2".into(),
        disks: vec![],
        transport: Default::default(),
        machine: None,
        usb: vec![],
    };
    nodes[0]
        .peers
        .migrate_incoming(&target.addr, req)
        .await
        .unwrap();
    assert_eq!(
        *receiver.threads.lock().unwrap(),
        ["peer-work", "peer-work"]
    );
}

#[tokio::test]
async fn replica_requests_reach_the_receiver_of_a_member() {
    let (ca, root, nodes) = start(1).await;
    let receiver = Arc::new(FakeReplicas::default());
    let target = Node::start_serving(&ca, &root, {
        let receiver = receiver.clone();
        |service| service.with_replicas(receiver)
    })
    .await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let source = nodes[0].id();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(source) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let (vm, run, id) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let volume = |mode| PrepareVolume {
        id,
        pool: "b".into(),
        format: ImageFormat::Qcow2,
        size_bytes: 1 << 30,
        allocated_bytes: 1 << 20,
        mode,
    };
    let req = |mode| ReplicaPrepareRequest {
        vm,
        task: run,
        run,
        volumes: vec![volume(mode)],
        dirty_bytes: 4096,
    };
    let peers = &nodes[0].peers;
    let reply = peers
        .replica_prepare(&target.addr, req(PrepareMode::Full))
        .await
        .unwrap();
    assert_eq!(
        reply,
        ReplicaPrepareResponse {
            port: 60009,
            exports: vec![id.simple().to_string()],
            refused: vec![],
        }
    );
    // 받는 쪽이 거절한 디스크는 응답에 실려 온다.
    let reply = peers
        .replica_prepare(
            &target.addr,
            req(PrepareMode::Incremental { base_synced_at: 7 }),
        )
        .await
        .unwrap();
    assert_eq!(reply.refused, [id]);
    let finish = |ok| ReplicaFinishRequest {
        vm,
        task: run,
        run,
        ok,
        synced_at: 1700,
        volumes: vec![id],
    };
    peers
        .replica_finish(&target.addr, finish(true))
        .await
        .unwrap();
    // 받는 쪽의 실패는 그 종류 그대로 온다.
    let err = peers
        .replica_finish(&target.addr, finish(false))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        ReplicaError::Failed("the replica receiver failed".into())
    );
    let abort = ReplicaAbortRequest { vm, task: run, run };
    peers.replica_abort(&target.addr, abort).await.unwrap();
    assert_eq!(
        *receiver.calls.lock().unwrap(),
        [
            format!("prepare {vm} {run} 4096"),
            format!("prepare {vm} {run} 4096"),
            format!("finish {run} true 1700"),
            format!("finish {run} false 1700"),
            format!("abort {run}"),
        ]
    );

    // 받는 처리가 없는 노드(옛 노드)는 unimplemented로 거부한다.
    let err = target
        .peers
        .replica_abort(&nodes[0].addr, abort)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ReplicaError::Unavailable(m) if m.contains("does not receive replicas")),
        "{err:?}"
    );
    // 멤버가 아닌 노드의 요청은 받는 쪽에 닿지 않는다.
    let outsider = Node::start(&ca, &root).await;
    let err = outsider
        .peers
        .replica_prepare(&target.addr, req(PrepareMode::Full))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ReplicaError::Unavailable(m) if m.contains("not a member")),
        "{err:?}"
    );
    assert_eq!(receiver.calls.lock().unwrap().len(), 5);
}

/// 받는 처리가 panic한다.
struct PanickingReceiver;

#[async_trait::async_trait]
impl MigrationReceiver for PanickingReceiver {
    async fn incoming(
        &self,
        _req: MigrateIncomingRequest,
    ) -> Result<MigrateIncomingResponse, IncomingError> {
        panic!("receiver bug");
    }

    async fn wait(&self, _req: IncomingMigration) -> Result<(), IncomingError> {
        Ok(())
    }

    async fn abort(&self, _req: IncomingMigration) -> Result<(), IncomingError> {
        Ok(())
    }
}

/// `work` 실행기에서 돈 처리가 panic하면 그 요청만 `internal`로 답하고 서버는 계속 답한다.
#[tokio::test]
async fn a_panicking_handler_answers_internal() {
    let work = Background::new();
    let ca = ClusterCa::generate("test").unwrap();
    let root = TempDir::new().unwrap();
    let node = Node::start_with(
        &ca,
        &root,
        Some(Arc::new(PanickingReceiver)),
        None,
        None,
        Some(work.handle().clone()),
        None,
    )
    .await;
    let members = BTreeMap::from([(node.id(), OrbNode::single(&node.addr))]);
    node.cluster.initialize(members).await.unwrap();
    let nodes = [node];
    wait_leader(&nodes).await;

    let req = MigrateIncomingRequest {
        vm: Uuid::now_v7(),
        task: Uuid::now_v7(),
        qemu_version: "8.2.2".into(),
        disks: vec![],
        transport: Default::default(),
        machine: None,
        usb: vec![],
    };
    let err = nodes[0]
        .peers
        .migrate_incoming(&nodes[0].addr, req)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, IncomingError::Unavailable(m) if m.contains("panicked")),
        "{err:?}"
    );
    assert_eq!(
        nodes[0]
            .peers
            .ping(nodes[0].id(), &nodes[0].addr, WAIT)
            .await
            .unwrap(),
        nodes[0].id()
    );
}

#[tokio::test]
async fn uefi_vars_are_fetched_from_a_member() {
    let (ca, root, nodes) = start(2).await;
    let (from, to) = (&nodes[1], &nodes[0]);
    let vm = Uuid::now_v7();
    // 데이터 조각, 0만 있는 조각 둘, 끝이 짧은 조각(마지막 바이트만 0이 아님)
    let chunk = orbivisor_peer::firmware::CHUNK_BYTES;
    let mut vars: Vec<u8> = (0..chunk).map(|i| (i % 251) as u8 + 1).collect();
    vars.resize(3 * chunk + 100, 0);
    *vars.last_mut().unwrap() = 0xaa;
    let src = uefi_vars_path(&from.state_dir, vm);
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, &vars).unwrap();

    // 받는 노드의 옛 파일을 바꾼다.
    let dest = uefi_vars_path(&to.state_dir, vm);
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    std::fs::write(&dest, b"stale").unwrap();
    let len = to
        .peers
        .uefi_vars(from.id(), &from.addr, vm, &dest, None, None)
        .await
        .unwrap();
    assert_eq!(len, vars.len() as u64);
    assert!(std::fs::read(&dest).unwrap() == vars, "content differs");

    // 0만 있는 파일, 빈 파일도 크기 그대로 온다.
    std::fs::write(&src, vec![0u8; chunk + 1]).unwrap();
    to.peers
        .uefi_vars(from.id(), &from.addr, vm, &dest, None, None)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), vec![0u8; chunk + 1]);
    std::fs::write(&src, b"").unwrap();
    assert_eq!(
        to.peers
            .uefi_vars(from.id(), &from.addr, vm, &dest, None, None)
            .await
            .unwrap(),
        0
    );
    assert!(std::fs::read(&dest).unwrap().is_empty());

    // 그 노드의 클러스터 상태가 초기화를 모르더라도 요청한 노드가 아는 회차보다 낡은 변수는 주지 않는다.
    std::fs::write(&dest, b"kept").unwrap();
    let err = to
        .peers
        .uefi_vars(from.id(), &from.addr, vm, &dest, None, Some(1))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, UefiVarsError::Unavailable(m) if m.contains("from before a firmware reset")),
        "{err:?}"
    );
    assert_eq!(std::fs::read(&dest).unwrap(), b"kept");
    orbivisor_driver::write_firmware_epoch(&from.state_dir, vm, 1).unwrap();
    to.peers
        .uefi_vars(from.id(), &from.addr, vm, &dest, None, Some(1))
        .await
        .unwrap();
    assert!(std::fs::read(&dest).unwrap().is_empty());

    // 그 노드에 파일이 없으면 NotFound이고 받는 쪽 파일은 그대로다.
    std::fs::write(&dest, b"kept").unwrap();
    let err = to
        .peers
        .uefi_vars(from.id(), &from.addr, Uuid::now_v7(), &dest, None, None)
        .await
        .unwrap_err();
    assert_eq!(err, UefiVarsError::NotFound);
    assert_eq!(std::fs::read(&dest).unwrap(), b"kept");

    // 멤버가 아닌 노드에는 보내지 않는다.
    let outsider = Node::start(&ca, &root).await;
    let err = outsider
        .peers
        .uefi_vars(
            from.id(),
            &from.addr,
            vm,
            &root.path().join("outsider.fd"),
            None,
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, UefiVarsError::Unavailable(m) if m.contains("not a member")),
        "{err:?}"
    );
    assert!(!root.path().join("outsider.fd").exists());
}

#[tokio::test]
async fn audit_logs_are_read_from_a_member() {
    let (ca, root, nodes) = start(1).await;
    let audit = Arc::new(FakeAudit::default());
    let target = Node::start_with(&ca, &root, None, Some(audit.clone()), None, None, None).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let source = nodes[0].id();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(source) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let query = |limit, user: Option<&str>| AuditQuery {
        since: 10,
        until: 20_000,
        user: user.map(Into::into),
        action: Some("/vms".into()),
        limit,
        folders: None,
        folder_paths: Vec::new(),
    };
    let peers = &nodes[0].peers;
    let entries = peers
        .read_audit(target.id(), &target.addr, query(7, None), WAIT)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].action, "POST /vms");
    // 너무 큰 limit은 받는 쪽이 줄인다.
    peers
        .read_audit(target.id(), &target.addr, query(1_000_000, None), WAIT)
        .await
        .unwrap();
    assert_eq!(
        *audit.queries.lock().unwrap(),
        [query(7, None), query(AuditQuery::MAX_LIMIT, None)]
    );
    // 읽기 실패는 오류로 온다.
    let err = peers
        .read_audit(target.id(), &target.addr, query(7, Some("broken")), WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::Internal, "{err:?}");
    // 해시 사슬 확인(계획 127-1)은 닻을 넘긴다.
    let anchor = orbivisor_types::audit_chain::AuditAnchor {
        seq: 42,
        hash: "ab".into(),
        oldest_seq: Some(7),
        at: 1,
        checked_at: 0,
        broken: None,
        key: None,
        failing: None,
        retention: None,
    };
    let report = peers
        .verify_audit(target.id(), &target.addr, Some(anchor), WAIT)
        .await
        .unwrap();
    let orbivisor_peer::AuditVerifyOutcome::Report(report) = report else {
        panic!("{report:?}");
    };
    assert_eq!((report.entries, report.unchained), (42, 1));
    // 옛 노드의 요청에는 `signatures`가 없다.
    let old: orbivisor_peer::AuditVerifyRequest = serde_json::from_str("{}").unwrap();
    assert!(!old.signatures);

    // 감사 로그가 없는 노드는 거부한다.
    let err = target
        .peers
        .read_audit(nodes[0].id(), &nodes[0].addr, query(7, None), WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::Unimplemented, "{err:?}");
    let outcome = target
        .peers
        .verify_audit(nodes[0].id(), &nodes[0].addr, None, WAIT)
        .await
        .unwrap();
    assert_eq!(outcome, orbivisor_peer::AuditVerifyOutcome::Unsupported);
    // 멤버가 아닌 노드의 요청은 읽는 쪽에 닿지 않는다.
    let outsider = Node::start(&ca, &root).await;
    let err = outsider
        .peers
        .read_audit(target.id(), &target.addr, query(7, None), WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::PermissionDenied, "{err:?}");
    assert_eq!(audit.queries.lock().unwrap().len(), 2);
}

/// 계획 138-2: VM이 있는 노드의 로그 끝을 `ReadVmLog`로 읽는다(받는 쪽 하이퍼바이저의 `read_log`). 멤버가 아니면 거부한다.
#[tokio::test]
async fn vm_logs_are_read_from_a_member() {
    use orbivisor_types::vm_log::{VmLogKind, VmLogQuery};
    let (ca, root, nodes) = start(1).await;
    let target = Node::start(&ca, &root).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let source = nodes[0].id();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(source) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let vm = Uuid::now_v7();
    target.hv.set_log(vm, VmLogKind::Serial, "boot\nlogin: \n");
    let query = |kind, tail_bytes| VmLogQuery {
        vm,
        kind,
        tail_bytes,
    };
    let peers = &nodes[0].peers;
    let tail = peers
        .read_vm_log(
            target.id(),
            &target.addr,
            query(VmLogKind::Serial, 64),
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();
    assert!(tail.exists);
    assert_eq!(tail.text, "boot\nlogin: \n");
    let tail = peers
        .read_vm_log(target.id(), &target.addr, query(VmLogKind::Serial, 9), WAIT)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tail.text, "login: \n");
    assert!(tail.truncated);
    let none = peers
        .read_vm_log(target.id(), &target.addr, query(VmLogKind::Qemu, 64), WAIT)
        .await
        .unwrap()
        .unwrap();
    assert!(!none.exists);
    let outsider = Node::start(&ca, &root).await;
    let err = outsider
        .peers
        .read_vm_log(
            target.id(),
            &target.addr,
            query(VmLogKind::Serial, 64),
            WAIT,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::PermissionDenied, "{err:?}");
}

/// 받은 조건을 적고 경보 하나와 기록 하나를 돌려주는 경보 장부
#[derive(Default)]
struct FakeAlerts {
    queries: std::sync::Mutex<Vec<orbivisor_types::alert::AlertsQuery>>,
}

#[async_trait::async_trait]
impl orbivisor_peer::AlertsSource for FakeAlerts {
    async fn read(
        &self,
        query: orbivisor_types::alert::AlertsQuery,
    ) -> Result<orbivisor_types::alert::AlertsReply, String> {
        use orbivisor_types::alert::*;
        self.queries.lock().unwrap().push(query.clone());
        let rule = Uuid::nil();
        Ok(AlertsReply {
            active: vec![ActiveAlert {
                rule,
                subject: AlertSubject {
                    kind: SubjectKind::Node,
                    id: rule,
                    name: "n2".into(),
                    node: Some("n2".into()),
                    port: None,
                    component: None,
                },
                state: AlertState::Firing,
                since: 1_000,
                value: Some(97.5),
                last_sent: Some(1_000),
                clear_since: None,
                matched: Vec::new(),
            }],
            history: query
                .history
                .map(|_| {
                    vec![NotificationRecord {
                        at: 1_000,
                        node: "n2".into(),
                        rule: Some("cpu-hot".into()),
                        subject: Some("n2".into()),
                        state: NotificationState::Firing,
                        target: "ops".into(),
                        ok: true,
                        error: None,
                    }]
                })
                .unwrap_or_default(),
            overflow: false,
            preview: None,
        })
    }
}

#[tokio::test]
async fn alerts_are_read_from_a_member() {
    use orbivisor_types::alert::{AlertsQuery, HistoryWindow, MAX_HISTORY_LIMIT};
    let (ca, root, nodes) = start(1).await;
    let alerts = Arc::new(FakeAlerts::default());
    let source: Arc<dyn orbivisor_peer::AlertsSource> = alerts.clone();
    let target = Node::start_serving(&ca, &root, |s| s.with_alerts(source)).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let peers = &nodes[0].peers;
    let reply = peers
        .read_alerts(target.id(), &target.addr, AlertsQuery::default(), WAIT)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply.active.len(), 1);
    assert!(reply.history.is_empty());
    // 너무 큰 limit은 받는 쪽이 줄인다.
    let window = |limit| HistoryWindow {
        since: 0,
        until: 10_000,
        limit,
    };
    let reply = peers
        .read_alerts(
            target.id(),
            &target.addr,
            AlertsQuery {
                history: Some(window(1_000_000)),
                preview: None,
            },
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply.history.len(), 1);
    assert_eq!(
        alerts.queries.lock().unwrap()[1].history,
        Some(window(MAX_HISTORY_LIMIT))
    );
    // 경보 장부가 없는 노드(옛 노드)는 None이다.
    let reply = target
        .peers
        .read_alerts(nodes[0].id(), &nodes[0].addr, AlertsQuery::default(), WAIT)
        .await
        .unwrap();
    assert!(reply.is_none());
}

#[tokio::test]
async fn metrics_are_read_from_a_member() {
    let (ca, root, nodes) = start(1).await;
    let metrics = Arc::new(FakeMetrics::default());
    let target = Node::start_with(&ca, &root, None, None, Some(metrics.clone()), None, None).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let source = nodes[0].id();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(source) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let query = |since| MetricsQuery {
        scope: MetricsScope::Nodes,
        since,
    };
    let peers = &nodes[0].peers;
    let reply = peers
        .read_metrics(target.id(), &target.addr, query(Some(1_000)), WAIT)
        .await
        .unwrap()
        .unwrap();
    let samples = reply.node.unwrap().samples;
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].t, 2_000);
    assert_eq!(samples[0].cpu, Some(12.5));
    assert_eq!(*metrics.queries.lock().unwrap(), [query(Some(1_000))]);

    // 지표 소스가 없는 노드(옛 노드처럼)는 None이다.
    let none = target
        .peers
        .read_metrics(nodes[0].id(), &nodes[0].addr, query(None), WAIT)
        .await
        .unwrap();
    assert_eq!(none, None);
    // 멤버가 아닌 노드의 요청은 읽는 쪽에 닿지 않는다.
    let outsider = Node::start(&ca, &root).await;
    let err = outsider
        .peers
        .read_metrics(target.id(), &target.addr, query(None), WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::PermissionDenied, "{err:?}");
    assert_eq!(metrics.queries.lock().unwrap().len(), 1);
}

/// 틱을 방송하는 지표(계획 100-2)
struct TickingMetrics {
    ticks: tokio::sync::broadcast::Sender<Arc<MetricsTick>>,
}

impl MetricsSource for TickingMetrics {
    fn read(&self, _: &MetricsQuery) -> MetricsReply {
        MetricsReply {
            node: None,
            vms: vec![],
        }
    }

    fn subscribe(&self) -> Option<tokio::sync::broadcast::Receiver<Arc<MetricsTick>>> {
        Some(self.ticks.subscribe())
    }
}

/// 틱 `at`: 노드 표본(`node`면)과 VM 표본들
fn tick(at: i64, node: bool, vms: &[Uuid]) -> MetricsTick {
    MetricsTick {
        at,
        node: node.then(|| serde_json::from_value(serde_json::json!({ "t": at })).unwrap()),
        vms: (vms.iter())
            .map(|id| {
                let sample = serde_json::from_value(serde_json::json!({ "t": at })).unwrap();
                (*id, sample)
            })
            .collect(),
    }
}

#[tokio::test]
async fn metrics_ticks_are_streamed_from_a_member() {
    let (ca, root, nodes) = start(1).await;
    let ticks = tokio::sync::broadcast::channel(4).0;
    let metrics = Arc::new(TickingMetrics {
        ticks: ticks.clone(),
    });
    let target = Node::start_with(&ca, &root, None, None, Some(metrics), None, None).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let want = StreamMetricsRequest {
        node: false,
        vms: vec![a],
    };
    let peers = &nodes[0].peers;
    let mut stream = peers
        .stream_metrics(target.id(), &target.addr, want, WAIT)
        .await
        .unwrap()
        .unwrap();
    while ticks.receiver_count() == 0 {
        assert!(Instant::now() < deadline, "the stream never subscribed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // 바란 VM만 온다. 남는 것이 없는 틱(노드 표본뿐)은 오지 않는다.
    ticks.send(Arc::new(tick(1_000, true, &[a, b]))).unwrap();
    ticks.send(Arc::new(tick(2_000, true, &[b]))).unwrap();
    ticks.send(Arc::new(tick(3_000, false, &[a]))).unwrap();
    let got = tokio::time::timeout(WAIT, stream.next()).await.unwrap();
    assert_eq!(got, Some(tick(1_000, false, &[a])));
    let got = tokio::time::timeout(WAIT, stream.next()).await.unwrap();
    assert_eq!(got, Some(tick(3_000, false, &[a])));

    // 지표를 밀어 주지 않는 노드(옛 노드처럼)는 None이다.
    let none = target
        .peers
        .stream_metrics(
            nodes[0].id(),
            &nodes[0].addr,
            StreamMetricsRequest::default(),
            WAIT,
        )
        .await
        .unwrap();
    assert!(none.is_none());
    // 멤버가 아닌 노드는 받지 못한다.
    let outsider = Node::start(&ca, &root).await;
    let err = outsider
        .peers
        .stream_metrics(
            target.id(),
            &target.addr,
            StreamMetricsRequest::default(),
            WAIT,
        )
        .await
        .err()
        .unwrap();
    assert_eq!(err.code(), tonic::Code::PermissionDenied, "{err:?}");
}

/// 받은 조회를 적고 범위 시작을 `start`로 돌려주는 기록, 받은 VM 기록 파일을 적는 받기(`disabled`면 기록을 끈 노드)
#[derive(Default)]
struct FakeHistory {
    queries: std::sync::Mutex<Vec<HistoryQuery>>,
    pushed: std::sync::Mutex<Vec<(Uuid, Vec<u8>)>>,
    disabled: bool,
}

impl MetricsSource for FakeHistory {
    fn read(&self, _: &MetricsQuery) -> MetricsReply {
        MetricsReply {
            node: None,
            vms: vec![],
        }
    }

    fn history(&self, q: &HistoryQuery) -> Result<HistoryReply, HistoryError> {
        self.queries.lock().unwrap().push(q.clone());
        Ok(HistoryReply {
            tier: Tier::Raw5s,
            step_ms: 5_000,
            start: q.from,
            columns: BTreeMap::new(),
            stats: BTreeMap::new(),
            pct: BTreeMap::new(),
            covered_from: None,
            top: vec![],
            host_mem_mib: None,
            lb_members: vec![],
            lb_proxies: vec![],
        })
    }

    fn push_history(&self, vm: Uuid, bytes: &[u8]) -> Result<(), HistoryError> {
        if self.disabled {
            return Err(HistoryError::Disabled);
        }
        if bytes == b"bad" {
            return Err(HistoryError::Invalid("not a history file".into()));
        }
        self.pushed.lock().unwrap().push((vm, bytes.to_vec()));
        Ok(())
    }
}

/// 기록 조회(`ReadMetricsHistory`)와 VM 기록 밀어 넘기기(`PushMetricsHistory`). 지표 소스가 없는 노드(옛 노드처럼)는
/// `Unsupported`, 기록을 끈 노드는 받기를 `Disabled`로 거절한다.
#[tokio::test]
async fn metrics_history_is_read_and_pushed() {
    let (ca, root, nodes) = start(1).await;
    let mut targets = Vec::new();
    for disabled in [false, true] {
        let source = Arc::new(FakeHistory {
            disabled,
            ..Default::default()
        });
        let target =
            Node::start_with(&ca, &root, None, None, Some(source.clone()), None, None).await;
        nodes[0]
            .cluster
            .request(LeaderRequest::AddLearner {
                id: target.id(),
                addr: target.addr.clone(),
                addrs: vec![],
            })
            .await
            .unwrap();
        let deadline = Instant::now() + WAIT;
        while !target.cluster.members().contains(nodes[0].id()) {
            assert!(
                Instant::now() < deadline,
                "membership never reached the target"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        targets.push((target, source));
    }
    let peers = &nodes[0].peers;
    let (target, source) = &targets[0];
    let query = |from| HistoryQuery {
        scope: HistoryScope::Vm { id: Uuid::nil() },
        from,
        until: 10_000,
        points: 300,
    };
    let reply = peers
        .read_metrics_history(target.id(), &target.addr, query(5_000), WAIT)
        .await
        .unwrap();
    assert_eq!(reply.start, 5_000);
    assert_eq!(*source.queries.lock().unwrap(), [query(5_000)]);
    // 서버가 조회를 검증한다.
    let err = peers
        .read_metrics_history(target.id(), &target.addr, query(10_000), WAIT)
        .await
        .unwrap_err();
    assert!(matches!(err, HistoryError::Invalid(_)), "{err:?}");
    assert_eq!(source.queries.lock().unwrap().len(), 1);

    let vm = Uuid::now_v7();
    let file = vec![7u8; 336 * 1024];
    peers
        .push_metrics_history(target.id(), &target.addr, vm, file.clone().into(), WAIT)
        .await
        .unwrap();
    assert_eq!(*source.pushed.lock().unwrap(), [(vm, file)]);
    let bad = peers
        .push_metrics_history(target.id(), &target.addr, vm, "bad".into(), WAIT)
        .await
        .unwrap_err();
    assert!(matches!(bad, HistoryError::Invalid(_)), "{bad:?}");
    let big = vec![0u8; MAX_HISTORY_BYTES + 1];
    let big = peers
        .push_metrics_history(target.id(), &target.addr, vm, big.into(), WAIT)
        .await
        .unwrap_err();
    assert!(matches!(big, HistoryError::Invalid(_)), "{big:?}");
    assert_eq!(source.pushed.lock().unwrap().len(), 1);

    let (off, _) = &targets[1];
    let disabled = peers
        .push_metrics_history(off.id(), &off.addr, vm, "x".into(), WAIT)
        .await
        .unwrap_err();
    assert_eq!(disabled, HistoryError::Disabled);

    // 지표 소스가 없는 노드(옛 노드처럼)
    let old = target
        .peers
        .read_metrics_history(nodes[0].id(), &nodes[0].addr, query(5_000), WAIT)
        .await
        .unwrap_err();
    assert_eq!(old, HistoryError::Unsupported);
    let old = target
        .peers
        .push_metrics_history(nodes[0].id(), &nodes[0].addr, vm, "x".into(), WAIT)
        .await
        .unwrap_err();
    assert_eq!(old, HistoryError::Unsupported);
}

/// 받은 노드 id를 적고, 아는 노드면 방법 하나의 결과를 돌려주는 전원 읽기
#[derive(Default)]
struct FakeFence {
    asked: std::sync::Mutex<Vec<Uuid>>,
}

#[async_trait::async_trait]
impl FenceSource for FakeFence {
    async fn status(&self, node: Uuid) -> Result<Vec<FenceMethodStatus>, String> {
        self.asked.lock().unwrap().push(node);
        if node == Uuid::nil() {
            return Err(format!("node {node} has no power fencing"));
        }
        Ok(vec![FenceMethodStatus {
            kind: FenceKind::Ipmi,
            power: Power::On,
            error: None,
        }])
    }
}

#[tokio::test]
async fn fence_status_is_read_by_a_member() {
    let (ca, root, nodes) = start(1).await;
    let fence = Arc::new(FakeFence::default());
    let target = Node::start_with(&ca, &root, None, None, None, None, Some(fence.clone())).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let source = nodes[0].id();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(source) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let peers = &nodes[0].peers;
    let asked = source.0;
    let methods = peers
        .fence_status(target.id(), &target.addr, asked, WAIT)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        methods,
        [FenceMethodStatus {
            kind: FenceKind::Ipmi,
            power: Power::On,
            error: None,
        }]
    );
    // 읽는 쪽의 오류는 `failed_precondition`이다.
    let err = peers
        .fence_status(target.id(), &target.addr, Uuid::nil(), WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::FailedPrecondition, "{err:?}");
    assert!(err.message().contains("no power fencing"), "{err:?}");
    assert_eq!(*fence.asked.lock().unwrap(), [asked, Uuid::nil()]);

    // 전원 읽기가 없는 노드(옛 노드처럼)는 None이다.
    let none = target
        .peers
        .fence_status(nodes[0].id(), &nodes[0].addr, asked, WAIT)
        .await
        .unwrap();
    assert_eq!(none, None);
    // 멤버가 아닌 노드의 요청은 읽는 쪽에 닿지 않는다.
    let outsider = Node::start(&ca, &root).await;
    let err = outsider
        .peers
        .fence_status(target.id(), &target.addr, asked, WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::PermissionDenied, "{err:?}");
    assert_eq!(fence.asked.lock().unwrap().len(), 2);
}

/// 정해 둔 상태를 돌려주고, 리더가 아니면(`leader`가 거짓) 오류인 최적 배치 상태
struct FakePlacement {
    status: PlacementStatus,
    leader: std::sync::atomic::AtomicBool,
    /// 받은 자리 모자람 알림(계획 93-6)
    shortfalls: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl PlacementSource for FakePlacement {
    async fn status(&self) -> Result<PlacementStatus, String> {
        if !self.leader.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("not the leader".into());
        }
        Ok(self.status.clone())
    }

    async fn shortfall(&self, reason: String) -> Result<(), String> {
        if !self.leader.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("not the leader".into());
        }
        self.shortfalls.lock().unwrap().push(reason);
        Ok(())
    }
}

#[tokio::test]
async fn placement_is_read_from_the_leader() {
    let (ca, root, nodes) = start(1).await;
    let status = PlacementStatus {
        leader: Uuid::from_u128(1),
        settings: PlacementSettings::default(),
        last_run: Some(5),
        next_run: None,
        imbalance: None,
        paused: None,
        nodes: vec![NodeLoadView {
            node: Uuid::from_u128(1),
            name: "a".into(),
            cpu1_pct: Some(900),
            cpu5_pct: Some(850),
            mem_used_mib: Some(4096),
            mem_allocated_mib: 2048,
            mem_total_mib: 8192,
            cpu_use_pct: 850,
            mem_use_pct: 500,
            vms: 2,
            age_secs: Some(1),
        }],
        recommendations: vec![],
        ha_readiness: None,
        dpm: None,
        storage: None,
        hidden_recommendations: 0,
    };
    let source = Arc::new(FakePlacement {
        status: status.clone(),
        leader: true.into(),
        shortfalls: Default::default(),
    });
    let placement = source.clone();
    let target = Node::start_serving(&ca, &root, move |s| s.with_placement(placement)).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let peers = &nodes[0].peers;
    let got = peers
        .read_placement(target.id(), &target.addr, WAIT)
        .await
        .unwrap();
    assert_eq!(got, Some(status));
    // 자리 모자람 알림(계획 93-6)
    let sent = peers
        .record_shortfall(target.id(), &target.addr, "no node".into(), WAIT)
        .await
        .unwrap();
    assert_eq!(sent, Some(()));
    assert_eq!(*source.shortfalls.lock().unwrap(), ["no node"]);
    // 리더가 아니면 `failed_precondition`이다.
    source
        .leader
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let err = peers
        .record_shortfall(target.id(), &target.addr, "no node".into(), WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::FailedPrecondition, "{err:?}");
    let err = peers
        .read_placement(target.id(), &target.addr, WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::FailedPrecondition, "{err:?}");
    assert!(err.message().contains("not the leader"), "{err:?}");

    // 상태를 두지 않는 노드(옛 노드처럼)는 None이다.
    let none = target
        .peers
        .read_placement(nodes[0].id(), &nodes[0].addr, WAIT)
        .await
        .unwrap();
    assert_eq!(none, None);
    let none = target
        .peers
        .record_shortfall(nodes[0].id(), &nodes[0].addr, "x".into(), WAIT)
        .await
        .unwrap();
    assert_eq!(none, None);
    // 멤버가 아닌 노드의 요청은 거절된다.
    let outsider = Node::start(&ca, &root).await;
    let err = outsider
        .peers
        .read_placement(target.id(), &target.addr, WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::PermissionDenied, "{err:?}");
}

/// 정해 둔 디스크 목록과 Ceph 상태를 돌려주고, `fail`이 참이면 상태 읽기가 실패하는 Ceph 소스
struct FakeCeph {
    disks: Vec<NodeDisk>,
    report: CephReport,
    fail: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl CephSource for FakeCeph {
    async fn disks(&self) -> Result<Vec<NodeDisk>, String> {
        Ok(self.disks.clone())
    }

    async fn status(&self) -> Result<CephReport, String> {
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("ceph status: [errno 110] RADOS timed out".into());
        }
        Ok(self.report.clone())
    }
}

#[tokio::test]
async fn disks_and_the_ceph_status_are_read_from_another_node() {
    let (ca, root, nodes) = start(1).await;
    let disks = vec![NodeDisk {
        path: "/dev/sdb".into(),
        by_id: Some("/dev/disk/by-id/wwn-0x5000c500a1b2c3d4".into()),
        size_bytes: 10 << 30,
        rotational: true,
        model: None,
        serial: None,
        state: DiskState::Wipeable {
            reasons: vec!["gpt partition table".into()],
        },
    }];
    let report = CephReport {
        quorum: vec!["node1".into()],
        osd_hosts_up: 1,
        ..CephReport::default()
    };
    let source = Arc::new(FakeCeph {
        disks: disks.clone(),
        report: report.clone(),
        fail: false.into(),
    });
    let ceph = source.clone();
    let target = Node::start_serving(&ca, &root, move |s| s.with_ceph(ceph)).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let peers = &nodes[0].peers;
    let got = peers
        .node_disks(target.id(), &target.addr, WAIT)
        .await
        .unwrap();
    assert_eq!(got, Some(disks));
    let got = peers
        .ceph_status(target.id(), &target.addr, WAIT)
        .await
        .unwrap();
    assert_eq!(got, Some(report));
    // 상태를 읽지 못하면 `failed_precondition`과 그 이유다.
    source.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let err = peers
        .ceph_status(target.id(), &target.addr, WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::FailedPrecondition, "{err:?}");
    assert!(err.message().contains("RADOS timed out"), "{err:?}");

    // Ceph 소스가 없는 노드(옛 노드·위트니스)는 None이다.
    let none = target
        .peers
        .node_disks(nodes[0].id(), &nodes[0].addr, WAIT)
        .await
        .unwrap();
    assert_eq!(none, None);
    let none = target
        .peers
        .ceph_status(nodes[0].id(), &nodes[0].addr, WAIT)
        .await
        .unwrap();
    assert_eq!(none, None);
}

/// 정해 둔 값을 돌려주는 토폴로지 소스(계획 64)
struct FakeTopology(orbivisor_types::numa::TopologyLive);

#[async_trait::async_trait]
impl orbivisor_peer::TopologySource for FakeTopology {
    async fn live(&self) -> Result<orbivisor_types::numa::TopologyLive, String> {
        Ok(self.0.clone())
    }
}

#[tokio::test]
async fn the_live_topology_is_read_from_another_node() {
    use orbivisor_types::numa::{LiveNode, LivePool, TopologyLive};
    let (ca, root, nodes) = start(1).await;
    let live = TopologyLive {
        nodes: vec![LiveNode {
            id: 0,
            memory_free_mib: 1234,
            hugepages: vec![LivePool {
                size_kib: 2048,
                free: 100,
                surplus: 0,
            }],
        }],
        affinity_ok: true,
    };
    let source = Arc::new(FakeTopology(live.clone()));
    let target = Node::start_serving(&ca, &root, move |s| s.with_topology(source)).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let got = nodes[0]
        .peers
        .read_topology(target.id(), &target.addr, WAIT)
        .await
        .unwrap();
    assert_eq!(got, Some(live));
    // 소스가 없는 노드(옛 노드·macOS·위트니스)는 None이다.
    let none = target
        .peers
        .read_topology(nodes[0].id(), &nodes[0].addr, WAIT)
        .await
        .unwrap();
    assert_eq!(none, None);
}

/// 정해 둔 보안 공지를 돌려주는 노드
struct FakePatches(orbivisor_types::os_patch::OsPatchReport);

#[async_trait::async_trait]
impl orbivisor_peer::OsPackagesSource for FakePatches {
    async fn names(&self, _: &str) -> Result<orbivisor_peer::OsPackagesReply, String> {
        Ok(Default::default())
    }

    async fn patches(&self) -> Option<orbivisor_types::os_patch::OsPatchReport> {
        Some(self.0.clone())
    }
}

/// 상태에 없는 CVE의 설명을 그 노드에서 읽는다. 모르는 노드는 `unimplemented`다.
#[tokio::test]
async fn the_cve_descriptions_are_read_from_another_node() {
    use orbivisor_types::os_patch::{OsPatchReport, PackageManager, parse_dnf};
    let info = include_str!("../../orbivisor-types/tests/fixtures/os-patch/dnf-info.txt");
    let list = include_str!("../../orbivisor-types/tests/fixtures/os-patch/dnf-list.txt");
    let report = OsPatchReport::found(PackageManager::Dnf, parse_dnf(info, list).0, 7);
    let (ca, root, nodes) = start(1).await;
    let source = Arc::new(FakePatches(report.clone()));
    let target = Node::start_serving(&ca, &root, move |s| s.with_os_packages(source)).await;
    let (id, addr) = (target.id(), target.addr.clone());
    let add = LeaderRequest::AddLearner {
        id,
        addr: addr.clone(),
        addrs: vec![],
    };
    nodes[0].cluster.request(add).await.unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(Instant::now() < deadline, "membership never arrived");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let got = nodes[0].peers.os_patches(id, &addr, WAIT).await.unwrap();
    assert_eq!(got, Some(report));
    let old = &nodes[0];
    let err = target.peers.os_patches(old.id(), &old.addr, WAIT).await;
    assert_eq!(err.unwrap_err().code(), tonic::Code::Unimplemented);
}

/// 정해 둔 값을 돌려주는 하드웨어 소스(계획 82)
struct FakeHardware(orbivisor_types::hardware::HardwareLive);

#[async_trait::async_trait]
impl orbivisor_peer::HardwareSource for FakeHardware {
    async fn live(&self) -> Result<orbivisor_types::hardware::HardwareLive, String> {
        Ok(self.0.clone())
    }

    async fn test_bmc(&self) -> Result<orbivisor_types::hardware::BmcTest, String> {
        Err("this node has no BMC settings".into())
    }
}

#[tokio::test]
async fn the_live_hardware_is_read_from_another_node() {
    use orbivisor_types::hardware::{
        ComponentKind, HardwareLive, Health, Reading, SourceKind, SourceLive, SourceState,
        SourceStatus, Unit,
    };
    let (ca, root, nodes) = start(1).await;
    let live = HardwareLive {
        at: 1_700_000_000,
        sources: vec![SourceLive {
            state: SourceState {
                kind: SourceKind::Hwmon,
                state: SourceStatus::Ok,
                error: None,
            },
            read_at: Some(1_700_000_000),
        }],
        readings: vec![
            Reading::new(
                ComponentKind::Temperature,
                "coretemp Package id 0",
                SourceKind::Hwmon,
            )
            .health(Health::Warning, Some("above max".into()))
            .value(91.0, Unit::Celsius),
        ],
        events: Vec::new(),
        power: None,
    };
    let source = Arc::new(FakeHardware(live.clone()));
    let target = Node::start_serving(&ca, &root, move |s| s.with_hardware(source)).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let got = nodes[0]
        .peers
        .read_hardware(target.id(), &target.addr, WAIT)
        .await
        .unwrap();
    assert_eq!(got, Some(live));
    // BMC 시험: 설정이 없으면 노드의 오류가 그대로 온다.
    let err = nodes[0]
        .peers
        .test_bmc(target.id(), &target.addr, WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.message(), "this node has no BMC settings");
    assert_eq!(
        target
            .peers
            .test_bmc(nodes[0].id(), &nodes[0].addr, WAIT)
            .await
            .unwrap(),
        None
    );
    // 소스가 없는 노드(옛 노드·macOS·위트니스)는 None이다.
    let none = target
        .peers
        .read_hardware(nodes[0].id(), &nodes[0].addr, WAIT)
        .await
        .unwrap();
    assert_eq!(none, None);
}

/// 받은 요청을 그대로 답에 싣는 실행 기록 소스(계획 170-2)
struct EchoLog;

#[async_trait::async_trait]
impl orbivisor_peer::ExecLogSource for EchoLog {
    async fn read(
        &self,
        req: orbivisor_peer::ExecLogRequest,
    ) -> Result<orbivisor_peer::ExecLogReply, String> {
        let nonce = req.nonce.ok_or("no nonce")?;
        Ok(orbivisor_peer::ExecLogReply {
            log: format!("{nonce} {}", req.from),
            headers: req.have,
            more_log: true,
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn the_execution_log_is_read_from_another_node() {
    let (ca, root, nodes) = start(1).await;
    let target = Node::start_serving(&ca, &root, |s| s.with_exec_log(Arc::new(EchoLog))).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let request = orbivisor_peer::ExecLogRequest {
        nonce: Some("ab".into()),
        from: 7,
        have: vec!["h".into()],
        after: None,
    };
    let peers = &nodes[0].peers;
    let got = peers
        .read_exec_log(target.id(), &target.addr, WAIT, request.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((got.log.as_str(), got.more_log), ("ab 7", true));
    assert_eq!(got.headers, ["h"]);
    let err = peers
        .read_exec_log(target.id(), &target.addr, WAIT, Default::default())
        .await
        .unwrap_err();
    assert_eq!(err.message(), "no nonce");
    // 소스가 없는 노드(옛 노드)는 None이다.
    let none = target
        .peers
        .read_exec_log(nodes[0].id(), &nodes[0].addr, WAIT, request)
        .await
        .unwrap();
    assert_eq!(none, None);
}

/// 다른 노드의 로그(계획 138-1): 그 노드의 journald 읽기(가짜 실행기)가 답하고, 소스가 없는 노드는 Unavailable이다.
#[tokio::test]
async fn node_logs_are_read_from_another_node() {
    use orbivisor_driver::ceph::runner::{CmdOutput, FakeRunner};
    use orbivisor_types::logs::{LogsError, NodeLogQuery, NodeLogSource};
    let (ca, root, nodes) = start(1).await;
    let fake = Arc::new(FakeRunner::new());
    fake.reply(
        "journalctl",
        CmdOutput::ok(
            r#"{"__CURSOR":"c1","__REALTIME_TIMESTAMP":"2000","PRIORITY":"3","_SYSTEMD_UNIT":"orbivisord.service","MESSAGE":"secret=abc boom"}"#,
        ),
    );
    fake.reply(
        "systemctl",
        CmdOutput::ok("orbivisord.service loaded active running x\n"),
    );
    let journal: Arc<dyn orbivisor_peer::NodeLogsSource> =
        Arc::new(orbivisor_driver::journal::Journal::new(fake.clone()));
    let target = Node::start_serving(&ca, &root, move |s| s.with_logs(journal)).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let got = nodes[0]
        .peers
        .read_logs(
            target.id(),
            &target.addr,
            NodeLogQuery::new(NodeLogSource::Orbivisord),
            WAIT,
        )
        .await
        .unwrap();
    assert_eq!(got.lines.len(), 1);
    assert_eq!(got.lines[0].message, "secret=•••• boom");
    let sources = nodes[0]
        .peers
        .log_sources(target.id(), &target.addr, WAIT)
        .await
        .unwrap();
    assert!(sources[0].available);
    // 잘못된 질의는 그 노드가 Invalid로 거절한다.
    let mut bad = NodeLogQuery::new(NodeLogSource::Kernel);
    bad.limit = 0;
    let err = nodes[0]
        .peers
        .read_logs(target.id(), &target.addr, bad, WAIT)
        .await
        .unwrap_err();
    assert!(matches!(err, LogsError::Invalid(_)), "{err:?}");
    // 소스가 없는 노드(옛 노드·macOS)
    let err = target
        .peers
        .read_logs(
            nodes[0].id(),
            &nodes[0].addr,
            NodeLogQuery::new(NodeLogSource::Kernel),
            WAIT,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, LogsError::Unavailable(_)), "{err:?}");
}

/// 정해 둔 칸 가운데 물은 VM의 것만 돌려주는 계량기(계획 87-3)
struct FakeOpenUsage(Vec<orbivisor_types::metering::UsageSlot>);

impl orbivisor_peer::OpenUsageSource for FakeOpenUsage {
    fn open_usage(&self, vms: &[uuid::Uuid]) -> Vec<orbivisor_types::metering::UsageSlot> {
        self.0
            .iter()
            .filter(|s| vms.is_empty() || vms.contains(&s.vm))
            .cloned()
            .collect()
    }
}

/// `ReadOpenUsage`(계획 87-3): 다른 노드 계량기의 열린 칸을 VM으로 골라 읽고, 계량기가 없는 노드(옛 노드)는 None이다.
#[tokio::test]
async fn open_usage_is_read_from_another_node() {
    use orbivisor_peer::OpenUsageRequest;
    use orbivisor_types::metering::UsageSlot;
    let (ca, root, nodes) = start(1).await;
    let slot = |vm: u128, packets: u64| UsageSlot {
        vm: uuid::Uuid::from_u128(vm),
        hour: 491_525,
        node: uuid::Uuid::from_u128(9),
        instance: 1,
        net_rx_packets: packets,
        ..UsageSlot::default()
    };
    let source = Arc::new(FakeOpenUsage(vec![slot(1, 10), slot(2, 20)]));
    let target = Node::start_serving(&ca, &root, move |s| s.with_open_usage(source)).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let one = OpenUsageRequest {
        vms: vec![uuid::Uuid::from_u128(2)],
    };
    let got = nodes[0]
        .peers
        .read_open_usage(target.id(), &target.addr, one.clone(), WAIT)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.slots, [slot(2, 20)]);
    let all = nodes[0]
        .peers
        .read_open_usage(target.id(), &target.addr, OpenUsageRequest::default(), WAIT)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(all.slots.len(), 2);
    let none = target
        .peers
        .read_open_usage(nodes[0].id(), &nodes[0].addr, one, WAIT)
        .await
        .unwrap();
    assert_eq!(none, None);
}

/// 리더가 클러스터 정보의 관찰 노드 목록(`ClusterStatus.observers`)을 `observers`(id, 클러스터 주소)로 바꾼다(없으면
/// 정보를 만든다).
async fn set_observers(leader: &Node, observers: &[(NodeId, String)]) {
    let status = ClusterStatus {
        observers: observers
            .iter()
            .map(|(id, addr)| (id.0, addr.clone()))
            .collect(),
        ..ClusterStatus::default()
    };
    match leader.cluster.list::<ClusterSpec>().unwrap().1.first() {
        Some(info) => {
            leader
                .cluster
                .update_status::<ClusterSpec>(info.id, &status)
                .await
                .unwrap();
        }
        None => {
            let mut info: ClusterInfo = Resource::new(
                "test",
                ClusterSpec {
                    ca_cert_pem: String::new(),
                    ca_key_pem: String::new(),
                    ..Default::default()
                },
            );
            info.status = status;
            leader.cluster.create(&info).await.unwrap();
        }
    }
}

/// 관찰 노드를 띄운다. 실제 길처럼 learner로 가입해 따라잡은 뒤 관찰 노드 목록에 적히고 멤버십에서 빠진다. 같은
/// 저장소로 관찰 노드로 다시 열려 gRPC Follow로 투표 멤버를 따르고, 쓰기는 gRPC로 리더에 전달한다.
async fn start_observer(ca: &ClusterCa, root: &TempDir, leader: &Node) -> Node {
    let mut learner = Node::start(ca, root).await;
    let id = learner.id();
    let joined = leader
        .cluster
        .request(LeaderRequest::AddLearner {
            id,
            addr: learner.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    // `AddLearner`는 learner가 받기를 기다리지 않는다. 자기를 더한 멤버십까지 적용하기 전에 멈추면 관찰 노드의
    // 저장소에 따를 투표 멤버가 없다(느린 CI에서 그랬다).
    learner.cluster.wait_revision(joined, WAIT).await.unwrap();
    learner.stop().await;
    drop(learner);

    let tls = tls_for(ca, id);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    // 목록에 적은 뒤 멤버십에서 뺀다(그 사이에도 거절되지 않게). 리더의 키퍼처럼 `RemoveNodes`로 뺀다
    // (`LeaderRequest::Remove`는 노드를 지우는 것이라 목록에서도 뺀다).
    set_observers(leader, &[(id, addr.clone())]).await;
    leader
        .cluster
        .raft()
        .unwrap()
        .change_membership(openraft::ChangeMembers::RemoveNodes([id].into()), false)
        .await
        .unwrap();

    let peers = Arc::new(Peers::new(&tls));
    let mut config = ClusterConfig::new(id, root.path().join(id.to_string()));
    config.write_timeout = WAIT;
    // learner의 저장소 작업이 아직 파일을 쥐고 있으면 잠시 뒤 다시 연다.
    let deadline = Instant::now() + WAIT;
    let cluster = loop {
        match Cluster::open_observer(
            config.clone(),
            GrpcNetwork::new(peers.clone()),
            peers.clone(),
        )
        .await
        {
            Err(orbivisor_cluster::ClusterError::Store(_)) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            other => break other.unwrap(),
        }
    };
    let cluster = Arc::new(cluster.with_forwarder(peers.clone()));
    let hv = Arc::new(MockHypervisor::default());
    let service = PeerService::new(cluster.clone(), Some(hv.clone() as Arc<dyn Hypervisor>));
    let (stop, rx) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        orbivisor_peer::serve(listener, &tls, service, async {
            let _ = rx.await;
        })
        .await
        .unwrap();
    });
    Node {
        addr,
        cluster,
        peers,
        hv,
        state_dir: root.path().join(format!("{id}-state")),
        stop: Some(stop),
        server: Some(server),
    }
}

async fn wait_for(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 관찰 노드는 mTLS gRPC Follow로 투표 멤버의 상태를 받아 읽기에 답하고, 쓰기는 리더로 전달해 자기 쓰기를 바로 읽는다.
#[tokio::test]
async fn an_observer_follows_a_voter_over_grpc() {
    let (ca, root, nodes) = start(1).await;
    let before = volume("before");
    nodes[0].cluster.create(&before).await.unwrap();
    let observer = start_observer(&ca, &root, &nodes[0]).await;
    let o = &observer.cluster;
    assert!(o.raft().is_none());
    o.wait_revision(nodes[0].cluster.revision(), WAIT)
        .await
        .unwrap();
    assert!(o.get::<VolumeSpec>(before.id).unwrap().is_some());

    let after = volume("after");
    let revision = nodes[0].cluster.create(&after).await.unwrap();
    o.wait_revision(revision, WAIT).await.unwrap();
    assert!(o.get::<VolumeSpec>(after.id).unwrap().is_some());

    let mine = volume("mine");
    let revision = o.create(&mine).await.unwrap();
    assert!(o.revision() >= revision);
    assert!(o.get::<VolumeSpec>(mine.id).unwrap().is_some());
    assert!(
        nodes[0]
            .cluster
            .get::<VolumeSpec>(mine.id)
            .unwrap()
            .is_some()
    );
    o.renew_lease(WAIT).await.unwrap();
    wait_for("the observer knows the leader", || o.health().quorum).await;
    assert_eq!(o.members().leader, Some(nodes[0].id()));
    // 관찰 노드끼리도, 투표 멤버도 관찰 노드를 클러스터 노드로 안다(주소 찾기).
    wait_for("the leader lists the observer", || {
        nodes[0].cluster.members().addr(observer.id()) == Some(observer.addr.as_str())
    })
    .await;
    assert_eq!(
        o.members().addr(observer.id()),
        Some(observer.addr.as_str())
    );
}

/// 관찰 노드 목록에 든 노드는 피어로 받고, 목록에서도 빠진 노드는 거절한다. 관찰 노드는 Raft RPC를 받지 않고,
/// 관찰 노드에 건 Follow는 `Hello`만 오고 닫힌다.
#[tokio::test]
async fn observers_are_peers_but_not_raft_members() {
    let (ca, root, nodes) = start(1).await;
    let observer = start_observer(&ca, &root, &nodes[0]).await;
    let leader_addr = nodes[0].addr.clone();
    assert_eq!(
        observer
            .peers
            .ping(nodes[0].id(), &leader_addr, WAIT)
            .await
            .unwrap(),
        nodes[0].id()
    );
    assert_eq!(
        nodes[0]
            .peers
            .ping(observer.id(), &observer.addr, WAIT)
            .await
            .unwrap(),
        observer.id()
    );

    // 관찰 노드에 온 Raft RPC
    let mut raft = GrpcNetwork::new(nodes[0].peers.clone())
        .new_client(observer.id(), &OrbNode::single(&observer.addr))
        .await;
    let err = raft
        .vote(
            VoteRequest::new(Vote::new(1, nodes[0].id()), None),
            RPCOption::new(WAIT),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not a Raft member"), "{err}");

    // 관찰 노드에 건 Follow: 부른 쪽(투표 멤버)의 역할만 알리고 닫는다.
    let frames: Vec<FollowFrame> =
        FollowClient::follow(nodes[0].peers.as_ref(), observer.id(), &observer.addr, 0)
            .await
            .unwrap()
            .map(Result::unwrap)
            .collect()
            .await;
    assert!(
        matches!(
            frames.as_slice(),
            [FollowFrame::Hello {
                role: NodeRole::Voter,
                ..
            }]
        ),
        "{frames:?}"
    );

    // 목록에서 빼면(지운 노드) 거절한다.
    set_observers(&nodes[0], &[]).await;
    wait_for("the observer is unlisted", || {
        !nodes[0].cluster.members().contains(observer.id())
    })
    .await;
    let err = observer
        .peers
        .ping(nodes[0].id(), &leader_addr, WAIT)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::PermissionDenied, "{err}");
    let err =
        match FollowClient::follow(observer.peers.as_ref(), nodes[0].id(), &leader_addr, 0).await {
            Ok(_) => panic!("a removed node may follow"),
            Err(e) => e,
        };
    assert!(err.to_string().contains("not a member"), "{err}");
}

/// 열린 Follow 스트림도 다시 허가한다: 관찰 노드 목록과 멤버십 모두에서 빠진 노드(지운 노드)의 스트림은 끊긴다(그
/// 뒤의 쓰기, CA 키 같은 비밀을 받지 못한다). 목록 캐시가 갱신되기를 기다리지 않고 곧바로 써도, 목록에서 빼는 묶음부터
/// 받지 못한다.
#[tokio::test]
async fn a_removed_observer_stops_receiving_the_feed() {
    let (ca, root, nodes) = start(1).await;
    let observer = start_observer(&ca, &root, &nodes[0]).await;
    let mut frames = FollowClient::follow(
        observer.peers.as_ref(),
        nodes[0].id(),
        &nodes[0].addr,
        nodes[0].cluster.revision(),
    )
    .await
    .unwrap();
    assert!(matches!(
        frames.next().await,
        Some(Ok(FollowFrame::Hello { .. }))
    ));
    assert!(matches!(
        tokio::time::timeout(WAIT, frames.next()).await.unwrap(),
        Some(Ok(FollowFrame::Progress { .. }))
    ));

    set_observers(&nodes[0], &[]).await;
    // 목록에서 뺀 쓰기와 그 뒤에 쓴 것은 받지 못하고 스트림이 끝난다.
    let secret = volume("after-removal");
    nodes[0].cluster.create(&secret).await.unwrap();
    let rest: Vec<_> = tokio::time::timeout(Duration::from_secs(5), frames.collect::<Vec<_>>())
        .await
        .expect("the stream of a removed observer was not closed");
    for frame in rest.into_iter().flatten() {
        assert!(
            frame
                .observers()
                .is_none_or(|o| o.contains_key(&observer.id())),
            "a removed observer received its removal: {frame:?}"
        );
        if let FollowFrame::Batch { events, .. } = frame {
            assert!(
                events.iter().all(|e| !matches!(
                    e,
                    orbivisor_cluster::watch::WatchEvent::Put { resource, .. } if resource.id == secret.id
                )),
                "a removed observer received a later write"
            );
        }
    }
}

/// 닫힌 포트(연결은 곧바로 거절된다)
async fn closed_port() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().to_string()
}

/// 연결을 받고 아무것도 답하지 않는 리스너. 멈추면 받은 연결도 닫는다.
struct Blackhole(tokio::task::JoinHandle<()>);

impl Blackhole {
    fn start(listener: TcpListener) -> Self {
        Self(tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        }))
    }

    /// 리스너와 받은 연결을 닫는다(그 포트에 다시 bind할 수 있다).
    async fn stop(self) {
        self.0.abort();
        let _ = self.0.await;
    }
}

/// 받고 답하지 않는 첫 링크로 보낸 짧은 호출(Raft 하트비트처럼 200 ms 제한 시간)은 연속 두 번 넘기면 1초 안에
/// 둘째 링크로 간다(선거 제한 시간 전에).
#[tokio::test]
async fn short_calls_leave_a_silent_link_within_a_second() {
    let (ca, _root, nodes) = start(1).await;
    let (id, server) = (nodes[0].id(), nodes[0].addr.clone());
    let hole = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let first = hole.local_addr().unwrap().to_string();
    let hole = Blackhole::start(hole);
    let book = Arc::new(orbivisor_cluster::LinkBook::default());
    book.replace([&OrbNode::new([first.clone(), server.clone()])]);
    let peers = Peers::new(&tls_for(&ca, id));
    peers.set_link_book(book);

    let started = Instant::now();
    while peers.active_link(&first) == first {
        assert!(started.elapsed() < WAIT);
        let _ = peers.ping(id, &first, Duration::from_millis(200)).await;
    }
    let took = started.elapsed();
    assert!(took < Duration::from_secs(1), "{took:?}");
    assert_eq!(peers.active_link(&first), server);
    assert_eq!(peers.ping(id, &first, WAIT).await.unwrap(), id);
    hole.stop().await;
}

/// 링크가 다른 노드를 가리키면(노드 A의 첫 링크가 B의 주소) 대상 id를 실은 호출(리더 전달·Raft RPC·ping·bulk)을 B가
/// 거절하고, 보내는 쪽은 그것을 링크 실패로 세어 A의 다음 링크로 다시 보낸다. 대상 id가 다른 호출은 처리하지
/// 않는다.
#[tokio::test]
async fn a_link_to_another_node_is_refused_and_skipped() {
    let (ca, _root, nodes) = start(2).await;
    let leader = wait_leader(&nodes).await;
    let a = nodes.iter().find(|n| n.id() == leader).unwrap();
    let b = nodes.iter().find(|n| n.id() != leader).unwrap();
    let wrong = OrbNode::new([b.addr.clone(), a.addr.clone()]);
    let book = Arc::new(orbivisor_cluster::LinkBook::default());
    book.replace([&wrong]);
    let peers = Arc::new(Peers::new(&tls_for(&ca, b.id())));
    peers.set_link_book(book.clone());

    let renew = LeaderRequest::RenewLease {
        node: b.id(),
        checks: vec![],
        load: None,
    };
    Forwarder::forward(peers.as_ref(), a.id(), &b.addr, renew)
        .await
        .unwrap();
    assert_eq!(peers.active_link(&b.addr), a.addr);

    // ping과 bulk 호출(지표 읽기)도 대상 id를 싣는다.
    let pinging = Peers::new(&tls_for(&ca, b.id()));
    pinging.set_link_book(book.clone());
    assert_eq!(pinging.ping(a.id(), &b.addr, WAIT).await.unwrap(), a.id());
    assert_eq!(pinging.active_link(&b.addr), a.addr);
    let reading = Peers::new(&tls_for(&ca, b.id()));
    reading.set_link_book(book);
    let query = MetricsQuery {
        scope: MetricsScope::Nodes,
        since: None,
    };
    let reply = reading.read_metrics(a.id(), &b.addr, query, WAIT).await;
    assert!(reply.unwrap().is_none());
    assert_eq!(reading.active_link(&b.addr), a.addr);

    // Raft RPC도 대상 id를 싣는다(링크 책이 없는 Peers).
    let raft_only = Arc::new(Peers::new(&tls_for(&ca, b.id())));
    let mut conn = GrpcNetwork::new(raft_only.clone())
        .new_client(a.id(), &wrong)
        .await;
    conn.vote(
        VoteRequest::new(Vote::new(0, b.id()), None),
        RPCOption::new(Duration::from_secs(3)),
    )
    .await
    .unwrap();
    assert_eq!(raft_only.active_link(&b.addr), a.addr);

    // 링크가 하나뿐이면 다시 보낼 곳이 없어 거절이 그대로 온다.
    let mut lone = GrpcNetwork::new(raft_only.clone())
        .new_client(a.id(), &OrbNode::single(&b.addr))
        .await;
    let err = lone
        .vote(
            VoteRequest::new(Vote::new(0, b.id()), None),
            RPCOption::new(Duration::from_secs(3)),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("wrong node"), "{err}");
}

/// 연결하지 못한 bulk 호출도 같은 호출 안에서 둘째 링크로 다시 보내고, 시험 호출은 control 채널의 짧은 호출만이라
/// 재시도 간격이 지나도 bulk 호출은 답 없는 우선 링크로 가지 않는다.
#[tokio::test]
async fn bulk_calls_retry_on_the_next_link_and_never_try_the_preferred_one() {
    let (ca, _root, nodes) = start(1).await;
    let (id, server) = (nodes[0].id(), nodes[0].addr.clone());
    let first = closed_port().await;
    let book = Arc::new(orbivisor_cluster::LinkBook::default());
    book.replace([&OrbNode::new([first.clone(), server.clone()])]);
    let retry = Duration::from_millis(300);
    let peers = Peers::new(&tls_for(&ca, id)).with_link_retry(retry);
    peers.set_link_book(book);

    let query = MetricsQuery {
        scope: MetricsScope::Nodes,
        since: None,
    };
    // 이 노드는 지표를 모른다(옛 노드처럼 None).
    let reply = peers
        .read_metrics(id, &first, query.clone(), WAIT)
        .await
        .unwrap();
    assert!(reply.is_none());
    assert_eq!(peers.active_link(&first), server);

    // 우선 링크가 받고 답하지 않게 되고 재시도 간격이 지나도, bulk 호출은 지금 링크로 곧바로 답을 받는다.
    let hole = Blackhole::start(TcpListener::bind(&first).await.unwrap());
    tokio::time::sleep(retry * 2).await;
    let reply = tokio::time::timeout(
        Duration::from_secs(2),
        peers.read_metrics(id, &first, query, WAIT),
    )
    .await
    .expect("a bulk call went to the silent preferred link");
    assert!(reply.unwrap().is_none());
    hole.stop().await;
}

/// 주소로 쓸 수 없는 링크는 연결 실패로 세어 다음 링크로 넘어가고, 시험 호출도 거기서 끝난다.
#[tokio::test]
async fn a_link_that_is_not_an_address_is_skipped() {
    let (ca, _root, nodes) = start(1).await;
    let (id, server) = (nodes[0].id(), nodes[0].addr.clone());
    let first = "not an address:1".to_string();
    let book = Arc::new(orbivisor_cluster::LinkBook::default());
    book.replace([&OrbNode::new([first.clone(), server.clone()])]);
    let retry = Duration::from_millis(200);
    let peers = Peers::new(&tls_for(&ca, id)).with_link_retry(retry);
    peers.set_link_book(book);

    assert_eq!(peers.ping(id, &first, WAIT).await.unwrap(), id);
    assert_eq!(peers.active_link(&first), server);
    tokio::time::sleep(retry * 2).await;
    // 시험 호출이 실패해도 다음 링크로 다시 보내 답을 받는다.
    assert_eq!(peers.ping(id, &first, WAIT).await.unwrap(), id);
    assert_eq!(peers.active_link(&first), server);
}

/// 받은 연결을 `to`로 잇는 TCP 중계. 연결 수를 세고, 얼리면(`freeze`) 보내는 쪽의 바이트는 계속 넘기고 받는 쪽으로
/// 오는 답은 버린다(받고 답하지 않는 서버, 연결은 열어 둠).
struct Relay {
    addr: String,
    accepted: Arc<std::sync::atomic::AtomicUsize>,
    frozen: Arc<std::sync::atomic::AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl Relay {
    async fn start(to: String) -> Self {
        use std::sync::atomic::Ordering;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let frozen = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (count, freeze) = (accepted.clone(), frozen.clone());
        let task = tokio::spawn(async move {
            let mut conns = tokio::task::JoinSet::new();
            while let Ok((client, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let (to, freeze) = (to.clone(), freeze.clone());
                conns.spawn(async move {
                    let upstream = tokio::net::TcpStream::connect(&to).await.unwrap();
                    let (mut client_rx, mut client_tx) = client.into_split();
                    let (mut up_rx, mut up_tx) = upstream.into_split();
                    let sending = async move {
                        let _ = tokio::io::copy(&mut client_rx, &mut up_tx).await;
                    };
                    let answering = async move {
                        let mut buf = [0u8; 16 << 10];
                        loop {
                            match up_rx.read(&mut buf).await {
                                Ok(n) if n > 0 => {
                                    if !freeze.load(Ordering::SeqCst)
                                        && client_tx.write_all(&buf[..n]).await.is_err()
                                    {
                                        return;
                                    }
                                }
                                // 얼린 뒤 서버가 닫아도 받는 쪽 연결은 열어 둔다.
                                _ if freeze.load(Ordering::SeqCst) => std::future::pending().await,
                                _ => return,
                            }
                        }
                    };
                    tokio::join!(sending, answering);
                });
            }
        });
        Self {
            addr,
            accepted,
            frozen,
            task,
        }
    }

    fn freeze(&self) {
        self.frozen.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn accepted(&self) -> usize {
        self.accepted.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// 이미 보낸 쓰기가 연결에서 답을 받지 못하고 `Unavailable`로 끝나면(답하지 않는 연결의 keepalive ping 만료, 약 30초)
/// 받았을 수 있으므로 다른 링크로 다시 보내지 않는다. 링크 선택에는 연결 실패로 세어 다음 호출은 둘째 링크로 간다.
#[tokio::test]
async fn a_sent_write_that_loses_its_connection_is_not_sent_again() {
    let (ca, _root, nodes) = start(1).await;
    let (id, server) = (nodes[0].id(), nodes[0].addr.clone());
    let first = Relay::start(server.clone()).await;
    let second = Relay::start(server).await;
    let book = Arc::new(orbivisor_cluster::LinkBook::default());
    book.replace([&OrbNode::new([first.addr.clone(), second.addr.clone()])]);
    let peers = Peers::new(&tls_for(&ca, id));
    peers.set_link_book(book);
    assert_eq!(peers.ping(id, &first.addr, WAIT).await.unwrap(), id);

    first.freeze();
    let remove = LeaderRequest::Remove {
        id: NodeId(Uuid::now_v7()),
    };
    let started = Instant::now();
    let err = peers.leader_request(&first.addr, remove).await.unwrap_err();
    assert!(
        matches!(err, orbivisor_cluster::ClusterError::Unreachable(_)),
        "{err:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(60), "{err:?}");
    assert_eq!(second.accepted(), 0, "the write was sent again");
    assert_eq!(first.accepted(), 1);
    assert_eq!(peers.active_link(&first.addr), second.addr);
    peers
        .leader_request(
            &first.addr,
            LeaderRequest::RenewLease {
                node: id,
                checks: vec![],
                load: None,
            },
        )
        .await
        .unwrap();
}

/// 노드의 링크가 `[닫힌 포트, 서버]`면 첫 호출이 연결 실패로 같은 호출 안에서 둘째 링크로 다시 가고, 그 뒤의 ping·
/// 리더 요청·Follow·Raft RPC가 둘째 링크로 간다. Raft는 링크 책 없이도 멤버십의 링크로 넘어가고, 책이 있으면 책의
/// 목록을 쓴다(다른 호출과 같은 선택).
#[tokio::test]
async fn calls_fail_over_to_the_second_link() {
    let (ca, _root, nodes) = start(1).await;
    let (id, server) = (nodes[0].id(), nodes[0].addr.clone());
    let first = closed_port().await;
    let node = OrbNode::new([first.clone(), server.clone()]);
    let book = Arc::new(orbivisor_cluster::LinkBook::default());
    book.replace([&node]);
    let peers = Arc::new(Peers::new(&tls_for(&ca, id)));
    peers.set_link_book(book);
    assert_eq!(peers.active_link(&first), first);

    assert_eq!(peers.ping(id, &first, WAIT).await.unwrap(), id);
    assert_eq!(peers.active_link(&first), server);
    assert_eq!(peers.ping(id, &first, WAIT).await.unwrap(), id);
    peers
        .leader_request(
            &first,
            LeaderRequest::RenewLease {
                node: id,
                checks: vec![],
                load: None,
            },
        )
        .await
        .unwrap();
    let mut frames = FollowClient::follow(peers.as_ref(), id, &first, 0)
        .await
        .unwrap();
    assert!(matches!(
        frames.next().await,
        Some(Ok(FollowFrame::Hello { .. }))
    ));

    let vote = || VoteRequest::new(Vote::new(0, id), None);
    let option = || RPCOption::new(Duration::from_secs(3));
    // 책이 있으면 Raft도 책의 링크를 쓴다(로그의 멤버십이 아직 링크 하나여도 지금 링크 그대로).
    let mut conn = GrpcNetwork::new(peers.clone())
        .new_client(id, &OrbNode::single(&first))
        .await;
    conn.vote(vote(), option()).await.unwrap();
    assert_eq!(peers.active_link(&first), server);

    // 링크 책이 없는 Peers의 Raft도 멤버십의 링크로 넘어간다.
    let raft_only = Arc::new(Peers::new(&tls_for(&ca, id)));
    let mut conn = GrpcNetwork::new(raft_only.clone())
        .new_client(id, &node)
        .await;
    conn.vote(vote(), option()).await.unwrap();
    assert_eq!(raft_only.active_link(&first), server);
    conn.vote(vote(), option()).await.unwrap();
}

/// 받고 답하지 않는 우선 링크로 보낸 리스 갱신은 3초 제한 시간에 넘어가고 다음 갱신은 둘째 링크로 성공한다. 우선
/// 링크에 서버가 다시 뜨면 재시도 간격 뒤의 시험 호출로 돌아온다.
#[tokio::test]
async fn a_silent_link_times_out_and_the_preferred_link_comes_back() {
    let (ca, _root, nodes) = start(1).await;
    let (id, server) = (nodes[0].id(), nodes[0].addr.clone());
    let hole = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let first = hole.local_addr().unwrap().to_string();
    let hole = Blackhole::start(hole);
    let book = Arc::new(orbivisor_cluster::LinkBook::default());
    book.replace([&OrbNode::new([first.clone(), server.clone()])]);
    let retry = Duration::from_secs(2);
    let peers = Peers::new(&tls_for(&ca, id)).with_link_retry(retry);
    peers.set_link_book(book);

    let started = Instant::now();
    let renew = || LeaderRequest::RenewLease {
        node: id,
        checks: vec![],
        load: None,
    };
    assert!(peers.leader_request(&first, renew()).await.is_err());
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(2500) && took < Duration::from_secs(10),
        "{took:?}"
    );
    assert_eq!(peers.active_link(&first), server);
    peers.leader_request(&first, renew()).await.unwrap();

    // 우선 링크에 같은 노드의 서버를 띄운다.
    hole.stop().await;
    let listener = TcpListener::bind(&first).await.unwrap();
    let tls = tls_for(&ca, id);
    let service = PeerService::new(nodes[0].cluster.clone(), None);
    let (stop, rx) = oneshot::channel::<()>();
    let revived = tokio::spawn(async move {
        orbivisor_peer::serve(listener, &tls, service, async {
            let _ = rx.await;
        })
        .await
        .unwrap();
    });
    // 재시도 간격 전에는 둘째 링크에 머문다.
    peers.leader_request(&first, renew()).await.unwrap();
    assert_eq!(peers.active_link(&first), server);
    let deadline = Instant::now() + WAIT;
    while peers.active_link(&first) != first {
        assert!(
            Instant::now() < deadline,
            "did not return to the preferred link"
        );
        let _ = peers.leader_request(&first, renew()).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(started.elapsed() >= retry);
    peers.leader_request(&first, renew()).await.unwrap();
    let _ = stop.send(());
    revived.await.unwrap();
}

/// 연결에 답하지 않는 우선 링크(127.0.0.2: Mac에서는 SYN에 답이 없고 Linux에서는 거절)로 전달한 쓰기는 연결 제한
/// 시간이 전달자의 시도 제한 시간(3초)보다 짧아 연결 실패로 끝나고, 같은 시도 안에서 둘째 링크로 다시 가 성공한다.
/// 쓰기처럼 연결 실패만 세는 요청밖에 보내지 않는 노드(막 합류해 등록하는 노드)도 넘어간다.
#[tokio::test]
async fn a_forwarded_write_fails_over_from_a_link_that_never_connects() {
    let (ca, _root, nodes) = start(1).await;
    let (id, server) = (nodes[0].id(), nodes[0].addr.clone());
    let port = closed_port().await.rsplit_once(':').unwrap().1.to_string();
    let first = format!("127.0.0.2:{port}");
    let book = Arc::new(orbivisor_cluster::LinkBook::default());
    book.replace([&OrbNode::new([first.clone(), server.clone()])]);
    let peers = Peers::new(&tls_for(&ca, id));
    peers.set_link_book(book);

    let remove = LeaderRequest::Remove {
        id: NodeId(Uuid::now_v7()),
    };
    let attempt =
        tokio::time::timeout(Duration::from_secs(3), peers.leader_request(&first, remove)).await;
    assert!(matches!(attempt, Ok(Ok(_))), "{attempt:?}");
    assert_eq!(peers.active_link(&first), server);
    peers
        .leader_request(
            &first,
            LeaderRequest::RenewLease {
                node: id,
                checks: vec![],
                load: None,
            },
        )
        .await
        .unwrap();
}

/// 노드 둘(`nodes[0]`은 멤버, `target`은 `configure`로 고친 서비스로 learner로 더한 노드)
async fn with_target(
    configure: impl FnOnce(PeerService) -> PeerService,
) -> (ClusterCa, TempDir, Vec<Node>, Node) {
    let (ca, root, nodes) = start(1).await;
    let target = Node::start_serving(&ca, &root, configure).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let source = nodes[0].id();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(source) {
        assert!(
            Instant::now() < deadline,
            "membership never reached the target"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (ca, root, nodes, target)
}

/// TPM 상태는 해시가 맞을 때만 0600으로 바꾸고, 다르면 받는 쪽 파일은 그대로다.
#[tokio::test]
async fn tpm_state_is_fetched_only_when_its_hash_matches() {
    use std::os::unix::fs::PermissionsExt;
    let (_ca, _root, nodes) = start(2).await;
    let (from, to) = (&nodes[1], &nodes[0]);
    let vm = Uuid::now_v7();
    let state = b"permall-bytes".repeat(1000);
    let src = tpm_state_path(&from.state_dir, vm);
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, &state).unwrap();
    let dest = tpm_state_path(&to.state_dir, vm);

    let len = to
        .peers
        .tpm_state(from.id(), &from.addr, vm, &dest, &sha256_hex(&state))
        .await
        .unwrap();
    assert_eq!(len, state.len() as u64);
    assert_eq!(std::fs::read(&dest).unwrap(), state);
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dest), 0o600);
    assert_eq!(mode(dest.parent().unwrap()), 0o700);

    // 해시가 다르면 버린다.
    std::fs::write(&src, b"changed").unwrap();
    let err = to
        .peers
        .tpm_state(from.id(), &from.addr, vm, &dest, &sha256_hex(&state))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, TpmStateError::Invalid(m) if m.contains("SHA-256")),
        "{err:?}"
    );
    assert_eq!(std::fs::read(&dest).unwrap(), state);
    assert_eq!(
        std::fs::read_dir(dest.parent().unwrap()).unwrap().count(),
        1
    );

    // 없으면 NotFound다.
    let err = to
        .peers
        .tpm_state(
            from.id(),
            &from.addr,
            Uuid::now_v7(),
            &dest,
            &sha256_hex(b""),
        )
        .await
        .unwrap_err();
    assert_eq!(err, TpmStateError::NotFound);
}

/// 펌웨어 파일 지우기(리뷰 1 I5): 회차가 다른(초기화 전) 파일만 지우고, 스냅샷 사본은 늘 지운다. 그 노드에서 VM이
/// 돌면 초기화 지우기를 거절한다.
#[tokio::test]
async fn firmware_purge_removes_old_files_only() {
    let templates = TempDir::new().unwrap();
    let uefi = templates.path().join("vars.fd");
    std::fs::write(&uefi, vec![0u8; 4096]).unwrap();
    let t = VarsTemplates {
        uefi,
        secure_boot: None,
    };
    let (_ca, _root, nodes, target) = with_target(|s| s.with_firmware_copies(t)).await;
    let vm = Uuid::now_v7();
    let dir = &target.state_dir;
    let permall = tpm_state_path(dir, vm);
    let vars = uefi_vars_path(dir, vm);
    let snap = Uuid::now_v7();
    let snap_tpm = permall
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("snapshots/{snap}.tpm"));
    std::fs::create_dir_all(permall.parent().unwrap()).unwrap();
    std::fs::create_dir_all(snap_tpm.parent().unwrap()).unwrap();
    std::fs::write(&permall, b"tpm").unwrap();
    std::fs::write(&vars, b"vars").unwrap();
    std::fs::write(&snap_tpm, b"snap tpm").unwrap();
    orbivisor_driver::write_firmware_epoch(dir, vm, 2).unwrap();
    let peers = &nodes[0].peers;
    let purge = |epoch: u32| orbivisor_peer::PurgeFirmwareRequest {
        vm,
        epoch: Some(epoch),
        uefi_vars: false,
        tpm: true,
        snapshot: None,
    };
    // 이미 새 회차면 남긴다.
    peers
        .purge_firmware(target.id(), &target.addr, purge(2))
        .await
        .unwrap();
    assert!(permall.exists());
    peers
        .purge_firmware(target.id(), &target.addr, purge(3))
        .await
        .unwrap();
    assert!(!permall.exists());
    assert!(vars.exists());
    assert!(snap_tpm.exists());
    let snapshot = orbivisor_peer::PurgeFirmwareRequest {
        snapshot: Some(snap),
        ..purge(3)
    };
    peers
        .purge_firmware(target.id(), &target.addr, snapshot)
        .await
        .unwrap();
    assert!(!snap_tpm.exists());

    let spec: VmRuntimeSpec = serde_json::from_value(serde_json::json!({
        "id": vm, "name": "win", "cpu": {"sockets": 1, "cores": 1}, "memory_mib": 256,
        "firmware": "uefi", "machine": "virt", "disks": [], "nics": []
    }))
    .unwrap();
    target.hv.start(&spec, None).await.unwrap();
    let err = peers
        .purge_firmware(target.id(), &target.addr, purge(4))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, TpmStateError::Invalid(m) if m.contains("running")),
        "{err:?}"
    );
}

/// 밀어 둔 사본은 TPM 해시와 변수 크기가 맞을 때 두고 회차를 적는다. 해시가 다르거나 VM이 그 노드에서 돌면 거절한다.
#[tokio::test]
async fn firmware_copies_are_checked_before_they_are_kept() {
    let templates = TempDir::new().unwrap();
    let uefi = templates.path().join("vars.fd");
    std::fs::write(&uefi, vec![0u8; 4096]).unwrap();
    let t = VarsTemplates {
        uefi: uefi.clone(),
        secure_boot: None,
    };
    let (_ca, _root, nodes, target) = with_target(|s| s.with_firmware_copies(t)).await;
    let vm = Uuid::now_v7();
    let tpm = bytes::Bytes::from_static(b"tpm-state");
    let mut vars = vec![0u8; 4096];
    vars[10] = 1;
    let push =
        |sha256: String, vars: Option<Vec<UefiVarsChunk>>, secure_boot: bool| PushFirmwareRequest {
            vm,
            epoch: 3,
            secure_boot,
            sha256,
            tpm: tpm.clone(),
            vars,
        };
    let peers = &nodes[0].peers;
    peers
        .push_firmware(
            target.id(),
            &target.addr,
            push(
                sha256_hex(&tpm),
                Some(vec![UefiVarsChunk::of(&vars)]),
                false,
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(tpm_state_path(&target.state_dir, vm)).unwrap(),
        &tpm[..]
    );
    assert_eq!(
        std::fs::read(uefi_vars_path(&target.state_dir, vm)).unwrap(),
        vars
    );
    assert_eq!(read_firmware_epoch(&target.state_dir, vm).unwrap(), 3);

    // 해시가 다르다.
    let err = peers
        .push_firmware(
            target.id(),
            &target.addr,
            push(sha256_hex(b"other"), None, false),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, TpmStateError::Invalid(m) if m.contains("SHA-256")),
        "{err:?}"
    );
    // 변수 크기가 이 노드의 템플릿과 다르다. Secure Boot 펌웨어가 없는 노드는 그 변수를 받지 않는다.
    let err = peers
        .push_firmware(
            target.id(),
            &target.addr,
            push(sha256_hex(&tpm), Some(vec![UefiVarsChunk::Zero(10)]), false),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, TpmStateError::Invalid(m) if m.contains("4096")),
        "{err:?}"
    );
    let err = peers
        .push_firmware(
            target.id(),
            &target.addr,
            push(
                sha256_hex(&tpm),
                Some(vec![UefiVarsChunk::Zero(4096)]),
                true,
            ),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, TpmStateError::Invalid(m) if m.contains("Secure Boot")),
        "{err:?}"
    );
    assert_eq!(
        std::fs::read(uefi_vars_path(&target.state_dir, vm)).unwrap(),
        vars
    );
    // 회차가 바뀐 사본에 변수가 없으면(보내는 노드에 없음) 이 노드의 낡은 변수를 지운다(리뷰 1 C2).
    let mut newer = push(sha256_hex(&tpm), None, false);
    newer.epoch = 4;
    peers
        .push_firmware(target.id(), &target.addr, newer)
        .await
        .unwrap();
    assert!(!uefi_vars_path(&target.state_dir, vm).exists());
    assert_eq!(read_firmware_epoch(&target.state_dir, vm).unwrap(), 4);

    // 그 노드에서 도는 VM에는 두지 않는다.
    let spec: VmRuntimeSpec = serde_json::from_value(serde_json::json!({
        "id": vm, "name": "win", "cpu": {"sockets": 1, "cores": 1}, "memory_mib": 256,
        "firmware": "uefi", "machine": "virt", "disks": [], "nics": []
    }))
    .unwrap();
    target.hv.start(&spec, None).await.unwrap();
    let err = peers
        .push_firmware(
            target.id(),
            &target.addr,
            push(sha256_hex(&tpm), None, false),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, TpmStateError::Invalid(m) if m.contains("running")),
        "{err:?}"
    );

    // 사본을 받지 않는 노드(옛 노드)는 Unsupported다.
    let err = target
        .peers
        .push_firmware(
            nodes[0].id(),
            &nodes[0].addr,
            push(sha256_hex(&tpm), None, false),
        )
        .await
        .unwrap_err();
    assert_eq!(err, TpmStateError::Unsupported);
}

/// 받은 요청을 적는 게스트 에이전트
#[derive(Default)]
struct FakeGuest {
    calls: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl GuestAgentSource for FakeGuest {
    async fn info(&self, vm: Uuid, refresh: bool) -> orbivisor_types::guest::GuestInfoResponse {
        self.calls
            .lock()
            .unwrap()
            .push(format!("info {vm} {refresh}"));
        orbivisor_types::guest::GuestInfoResponse {
            state: orbivisor_types::guest::GuestInfoState::Answered,
            info: Some(orbivisor_types::guest::GuestInfo {
                hostname: Some("win".into()),
                ..Default::default()
            }),
        }
    }

    async fn set_password(
        &self,
        _vm: Uuid,
        user: &str,
        _password: &str,
    ) -> Result<(), GuestAgentError> {
        self.calls.lock().unwrap().push(format!("password {user}"));
        if user == "nobody" {
            return Err(GuestAgentError::Unavailable("timed out".into()));
        }
        Ok(())
    }

    async fn file(
        &self,
        _vm: Uuid,
        op: orbivisor_types::file_restore::GuestFileOp,
    ) -> Result<orbivisor_types::file_restore::GuestFileAnswer, GuestAgentError> {
        use orbivisor_types::file_restore::{GuestFileAnswer, GuestFileOp};
        self.calls.lock().unwrap().push(format!("file {op:?}"));
        match op {
            GuestFileOp::Write { data, .. } => Ok(GuestFileAnswer::Written {
                count: data.len() as u64,
            }),
            _ => Err(GuestAgentError::NotRunning),
        }
    }

    async fn update_agent(
        &self,
        _vm: Uuid,
        dry_run: bool,
    ) -> Result<orbivisor_types::guest_tools::AgentUpdate, GuestAgentError> {
        use orbivisor_types::guest_tools::{AgentUpdate, AgentUpdateRefusal};
        self.calls.lock().unwrap().push(format!("update {dry_run}"));
        if dry_run {
            return Ok(AgentUpdate {
                from: Some("0.1.0".into()),
                to: Some("0.1.1".into()),
            });
        }
        Err(GuestAgentError::UpdateRefused(
            AgentUpdateRefusal::Unsigned("orbivisor-guest-tools-0.1.1.iso".into()),
        ))
    }
}

#[tokio::test]
async fn guest_agent_requests_reach_the_node_running_the_vm() {
    let guest = Arc::new(FakeGuest::default());
    let g = guest.clone();
    let (_ca, _root, nodes, target) =
        with_target(move |s| s.with_guest_agent(g as Arc<dyn GuestAgentSource>)).await;
    let vm = Uuid::now_v7();
    let peers = &nodes[0].peers;
    let ask = |op| GuestAgentRequest { vm, op };
    let reply = peers
        .guest_agent(
            target.id(),
            &target.addr,
            ask(GuestAgentOp::Info { refresh: true }),
            WAIT,
        )
        .await
        .unwrap();
    assert_eq!(
        reply.info.unwrap().info.unwrap().hostname.as_deref(),
        Some("win")
    );
    let set = |user: &str, password: &str| {
        ask(GuestAgentOp::SetPassword {
            user: user.into(),
            password: password.into(),
        })
    };
    assert_eq!(
        peers
            .guest_agent(
                target.id(),
                &target.addr,
                set("Administrator", "s3cret"),
                WAIT
            )
            .await
            .unwrap(),
        GuestAgentReply {
            info: None,
            error: None,
            file: None,
            update: None,
            os_patches: None,
        }
    );
    let reply = peers
        .guest_agent(target.id(), &target.addr, set("nobody", "s3cret"), WAIT)
        .await
        .unwrap();
    assert_eq!(
        reply.error,
        Some(GuestAgentError::Unavailable("timed out".into()))
    );
    // 잘못된 비밀번호는 받는 쪽이 에이전트에 보내기 전에 거절한다.
    let reply = peers
        .guest_agent(target.id(), &target.addr, set("Administrator", ""), WAIT)
        .await
        .unwrap();
    assert!(
        matches!(reply.error, Some(GuestAgentError::Invalid(_))),
        "{reply:?}"
    );
    // 파일 일(계획 69): 답과 오류가 그대로 온다.
    let file = |op| ask(GuestAgentOp::File { file: op });
    let reply = peers
        .guest_agent(
            target.id(),
            &target.addr,
            file(orbivisor_types::file_restore::GuestFileOp::Write {
                handle: 1,
                data: "YWJj".into(),
            }),
            WAIT,
        )
        .await
        .unwrap();
    assert_eq!(
        reply.file,
        Some(orbivisor_types::file_restore::GuestFileAnswer::Written { count: 4 })
    );
    let reply = peers
        .guest_agent(
            target.id(),
            &target.addr,
            file(orbivisor_types::file_restore::GuestFileOp::Caps),
            WAIT,
        )
        .await
        .unwrap();
    assert_eq!(reply.error, Some(GuestAgentError::NotRunning));
    // 에이전트 업데이트(계획 140): 판과 거절 까닭이 그대로 온다.
    let update = |dry_run| ask(GuestAgentOp::UpdateAgent { dry_run });
    let reply = peers
        .guest_agent(target.id(), &target.addr, update(true), WAIT)
        .await
        .unwrap();
    assert_eq!(reply.update.unwrap().to.as_deref(), Some("0.1.1"));
    let reply = peers
        .guest_agent(target.id(), &target.addr, update(false), WAIT)
        .await
        .unwrap();
    assert!(
        matches!(
            reply.error,
            Some(GuestAgentError::UpdateRefused(
                orbivisor_types::guest_tools::AgentUpdateRefusal::Unsigned(_)
            ))
        ),
        "{reply:?}"
    );
    assert_eq!(
        *guest.calls.lock().unwrap(),
        [
            format!("info {vm} true"),
            "password Administrator".into(),
            "password nobody".into(),
            "file Write { handle: 1, base64_len: 4 }".into(),
            "file Caps".into(),
            "update true".into(),
            "update false".into()
        ]
    );
    // 게스트 에이전트를 모르는 노드는 Unsupported다.
    let err = target
        .peers
        .guest_agent(
            nodes[0].id(),
            &nodes[0].addr,
            ask(GuestAgentOp::Info { refresh: false }),
            WAIT,
        )
        .await
        .unwrap_err();
    assert_eq!(err, GuestAgentError::Unsupported);
}

/// 설정 이력 읽기(계획 73 — 관찰 노드의 API가 구성원에게 묻는다): 구성원은 자기 상태 머신의 이력 줄을 보낸다.
#[tokio::test]
async fn members_serve_their_configuration_history() {
    use orbivisor_peer::history::HistoryRequest;
    use orbivisor_types::history::HistoryOp;
    use orbivisor_types::resource::Kind;

    let (_ca, _root, nodes) = start(2).await;
    for (i, node) in nodes.iter().enumerate() {
        let mut r: Resource<NodeSpec, NodeStatus> = Resource::new(
            format!("node-{i}"),
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: node.addr.clone(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        r.id = node.id().0;
        r.status.features = orbivisor_types::node::FEATURES
            .iter()
            .map(|f| f.to_string())
            .collect();
        nodes[0].cluster.create(&r).await.unwrap();
    }
    let v = volume("disk-h");
    nodes[0].cluster.create(&v).await.unwrap();
    let rows = nodes[1]
        .peers
        .read_history(
            nodes[0].id(),
            &nodes[0].addr,
            HistoryRequest::Resource {
                kind: Kind::Volume,
                id: v.id,
            },
            WAIT,
        )
        .await
        .unwrap()
        .expect("the RPC is known");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].op, HistoryOp::Create);
    let timeline = nodes[1]
        .peers
        .read_history(
            nodes[0].id(),
            &nodes[0].addr,
            HistoryRequest::Timeline {
                before: None,
                limit: 10,
            },
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(timeline.first().map(|r| r.id), Some(v.id));
}

/// 계량 장부 질의 읽기(계획 87-4 — 관찰 노드·빈 구간이 있는 구성원의 API가 구성원에게 묻는다): 구성원은 자기 장부를 읽어
/// 적용한 index와 함께 답한다.
#[tokio::test]
async fn members_serve_ledger_reads() {
    use orbivisor_cluster::metering::{LedgerRead, LedgerReply};
    let (_ca, _root, nodes) = start(2).await;
    // 시작 직후에도 쓰기가 들어올 수 있다 — 답한 index는 묻기 전과 받은 뒤의 revision 사이다.
    let before = nodes[0].cluster.revision();
    let reply = nodes[1]
        .peers
        .read_ledger(nodes[0].id(), &nodes[0].addr, LedgerRead::Subjects, WAIT)
        .await
        .unwrap()
        .expect("the RPC is known");
    let after = nodes[0].cluster.revision();
    match reply {
        LedgerReply::Subjects { index, state, .. } => {
            assert!(
                before <= index && index <= after,
                "{before} <= {index} <= {after}"
            );
            assert!(state.gaps.is_empty(), "{state:?}");
        }
        other => panic!("{other:?}"),
    }
    let usage = nodes[1]
        .peers
        .read_ledger(
            nodes[0].id(),
            &nodes[0].addr,
            LedgerRead::Usage {
                from_day: 0,
                to_day: 1,
                vms: vec![],
                after: None,
            },
            WAIT,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        usage,
        LedgerReply::Usage {
            rows: vec![],
            next: None
        }
    );
}

/// 메우기 읽기(`ReadMeteringRange`): 자기 장부에도 빈 구간이 있는 구성원은 그 구간을 거절하고(옛 판의 요청), 부분 메우기를
/// 청하면 가진 것을 주며 빠진 부분을 알린다(그 구간을 아무도 갖지 않았는지 묻는 쪽이 가린다).
#[tokio::test]
async fn a_member_with_a_gap_serves_a_partial_metering_range_on_request() {
    use orbivisor_peer::MeteringRangeRequest;
    let (_ca, _root, nodes) = start(2).await;
    let leader = (0..2)
        .find(|i| nodes[*i].cluster.members().leader == Some(nodes[*i].id()))
        .unwrap_or(0);
    for name in ["a", "b", "c"] {
        nodes[leader].cluster.create(&volume(name)).await.unwrap();
    }
    let to = nodes[leader].cluster.revision();
    wait_for("node 0 applied", || nodes[0].cluster.revision() >= to).await;
    assert!(to >= 3, "{to}");
    nodes[0]
        .cluster
        .metering_settle_gap((0, 0), vec![(2, 3)], vec![])
        .await
        .unwrap();
    let ask = |partial| {
        nodes[1].peers.read_metering_range(
            nodes[0].id(),
            &nodes[0].addr,
            MeteringRangeRequest {
                from: 1,
                to,
                cursor: None,
                partial,
            },
            WAIT,
        )
    };
    let refused = ask(false).await.unwrap_err();
    assert_eq!(
        refused.code(),
        tonic::Code::FailedPrecondition,
        "{refused:?}"
    );
    let page = ask(true).await.unwrap().expect("the RPC is known");
    assert_eq!(page.missing, vec![(2, 3)]);
    assert!(page.next.is_none());
}

/// 복구 보류(계획 143-3) 중 되살린 노드는 지금 Raft 멤버십 밖의 노드(되살린 관찰 노드 목록에만 남은 노드)와 자기 id를 단 옛
/// 하드웨어의 Raft RPC를 거절한다. 다른 RPC는 그대로 받고, 리더가 learner로 더한 새 노드는 합류한다.
#[tokio::test]
async fn restore_hold_refuses_raft_rpcs_from_non_members() {
    let (ca, root, nodes) = start(1).await;
    let outsider = Node::start(&ca, &root).await;
    set_observers(&nodes[0], &[(outsider.id(), outsider.addr.clone())]).await;
    wait_for("the outsider is listed", || {
        nodes[0].cluster.members().contains(outsider.id())
    })
    .await;
    let vote = |peers: Arc<Peers>, from: NodeId| {
        let target = (nodes[0].id(), OrbNode::single(&nodes[0].addr));
        async move {
            GrpcNetwork::new(peers)
                .new_client(target.0, &target.1)
                .await
                .vote(
                    VoteRequest::new(Vote::new(1, from), None),
                    RPCOption::new(WAIT),
                )
                .await
        }
    };
    // 보류가 아니면 받는다(투표는 낮은 임기라 주지 않는다).
    vote(outsider.peers.clone(), outsider.id()).await.unwrap();

    let info = nodes[0].cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let mut spec = info.spec.clone();
    spec.restore_hold = Some(orbivisor_types::cluster::RestoreHold {
        file: "x.osb".into(),
        created_at: 1,
        restored_at: 2,
        as_node: None,
        audited: false,
        started: vec![],
        running_on: Default::default(),
    });
    nodes[0]
        .cluster
        .update_spec(info.id, None, info.labels.clone(), &spec)
        .await
        .unwrap();
    let err = vote(outsider.peers.clone(), outsider.id())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("restore hold"), "{err}");
    // 이 노드의 id를 단 다른 하드웨어(`--as`로 넘겨받은 옛 기계)
    let twin = Arc::new(Peers::new(&tls_for(&ca, nodes[0].id())));
    let err = vote(twin, nodes[0].id()).await.unwrap_err();
    assert!(err.to_string().contains("restore hold"), "{err}");
    // 다른 RPC는 그대로
    assert_eq!(
        outsider
            .peers
            .ping(nodes[0].id(), &nodes[0].addr, WAIT)
            .await
            .unwrap(),
        nodes[0].id()
    );

    // 저장소를 비운 노드의 다시 합류는 된다.
    let rev = nodes[0]
        .cluster
        .create(&volume("during-hold"))
        .await
        .unwrap();
    let new = Node::start(&ca, &root).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: new.id(),
            addr: new.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    new.cluster
        .raft()
        .unwrap()
        .wait(Some(WAIT))
        .applied_index_at_least(Some(rev), "learner caught up")
        .await
        .unwrap();
    assert!(new.cluster.restore_hold().unwrap().is_some());
    new.cluster
        .request(LeaderRequest::AddVoter { id: new.id() })
        .await
        .unwrap();
    nodes[0]
        .cluster
        .create(&volume("after-join"))
        .await
        .unwrap();
}

struct OneKey;

#[async_trait::async_trait]
impl orbivisor_peer::KekSource for OneKey {
    async fn kek(&self, kek_id: &str) -> Option<[u8; 32]> {
        (kek_id == "kek-1").then_some([7; 32])
    }
}

/// 디스크 키와 저장된 비밀의 키(계획 172)는 VM을 돌리는 멤버에게만 준다: 위트니스, 노드 기록이 없는 멤버(합류를 마치지 않음), 멤버십
/// 없는 노드에게 묻는 요청, 복구 보류 중 Raft 멤버십 밖의 노드는 거절한다.
#[tokio::test]
async fn keys_go_only_to_registered_members_that_are_not_witnesses() {
    let ca = ClusterCa::generate("test").unwrap();
    let root = TempDir::new().unwrap();
    let from = Node::start_serving(&ca, &root, |s| s.with_keks(Arc::new(OneKey))).await;
    let ask = |peers: Arc<Peers>| {
        let (id, addr) = (from.id(), from.addr.clone());
        async move { peers.kek_fetch(id, &addr, "kek-1", WAIT).await }
    };
    let refused = |r: Result<Option<[u8; 32]>, tonic::Status>| {
        let err = r.unwrap_err();
        assert_eq!(err.code(), tonic::Code::PermissionDenied, "{err:?}");
    };
    let nodes = [
        Node::start(&ca, &root).await,
        Node::start(&ca, &root).await,
        Node::start(&ca, &root).await,
    ];
    let [member, witness, observer] = &nodes;
    // 멤버십이 아직 없는 노드는 다른 RPC를 받아도 키는 주지 않는다.
    refused(ask(member.peers.clone()).await);

    from.cluster
        .initialize(BTreeMap::from([(from.id(), OrbNode::single(&from.addr))]))
        .await
        .unwrap();
    for n in [member, witness] {
        from.cluster
            .request(LeaderRequest::AddLearner {
                id: n.id(),
                addr: n.addr.clone(),
                addrs: vec![],
            })
            .await
            .unwrap();
    }
    set_observers(&from, &[(observer.id(), observer.addr.clone())]).await;
    refused(ask(member.peers.clone()).await);
    for (name, n) in [("m", member), ("w", witness), ("o", observer)] {
        let mut r: Resource<NodeSpec, NodeStatus> = Resource::new(
            name,
            serde_json::from_value(
                serde_json::json!({ "address": n.addr, "witness": name == "w" }),
            )
            .unwrap(),
        );
        r.id = n.id().0;
        from.cluster.create(&r).await.unwrap();
    }
    assert_eq!(ask(member.peers.clone()).await.unwrap(), Some([7; 32]));
    assert_eq!(ask(observer.peers.clone()).await.unwrap(), Some([7; 32]));
    refused(ask(witness.peers.clone()).await);
    let outsider = Node::start(&ca, &root).await;
    refused(ask(outsider.peers.clone()).await);

    let info = from.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let mut spec = info.spec.clone();
    spec.restore_hold = Some(orbivisor_types::cluster::RestoreHold {
        file: "x.osb".into(),
        created_at: 1,
        restored_at: 2,
        as_node: None,
        audited: false,
        started: vec![],
        running_on: Default::default(),
    });
    from.cluster
        .update_spec(info.id, None, info.labels.clone(), &spec)
        .await
        .unwrap();
    refused(ask(observer.peers.clone()).await);
    assert_eq!(ask(member.peers.clone()).await.unwrap(), Some([7; 32]));

    // 호스트 신뢰가 enforce면(계획 205) 신뢰되지 않은 노드에는 공급자가 가리키지 않는 디스크 키도 주지 않는다.
    for n in from.cluster.list::<NodeSpec>().unwrap().1 {
        let mut status = n.status.clone();
        status.features = vec![orbivisor_types::node::TRUST_PLACEMENT.into()];
        status.boot_id = Some("boot".into());
        from.cluster
            .update_status::<NodeSpec>(n.id, &status)
            .await
            .unwrap();
    }
    let settings: orbivisor_types::settings::Settings = Resource::new(
        orbivisor_types::settings::SETTINGS_NAME,
        serde_json::from_value(serde_json::json!({ "host_trust": { "mode": "enforce" } })).unwrap(),
    );
    from.cluster.create(&settings).await.unwrap();
    refused(ask(member.peers.clone()).await);
    // 클러스터 비밀의 키는 판정에도 쓰이므로 준다.
    spec.secrets = Some(orbivisor_types::cluster::SecretKeys {
        current: Some("kek-1".into()),
        ..Default::default()
    });
    from.cluster
        .update_spec(info.id, None, info.labels.clone(), &spec)
        .await
        .unwrap();
    assert_eq!(ask(member.peers.clone()).await.unwrap(), Some([7; 32]));
}

/// 보낸 노드를 적고, 받은 박동의 순번에 100을 더해 돌려준다.
#[derive(Default)]
struct FakeFt {
    from: std::sync::Mutex<Vec<Uuid>>,
}

#[async_trait::async_trait]
impl FtSource for FakeFt {
    async fn beat(&self, from: Uuid, beats: Vec<FtBeat>) -> Vec<FtBeat> {
        self.from.lock().unwrap().push(from);
        let back = |b: FtBeat| FtBeat {
            seq: b.seq + 100,
            ..b
        };
        beats.into_iter().map(back).collect()
    }
    async fn prepare(&self, from: Uuid, _: FtRound) -> FtPrepared {
        self.from.lock().unwrap().push(from);
        Err(FtReason::NoRoom)
    }
    async fn progress(&self, from: Uuid, round: FtRound) -> FtProgressReply {
        self.from.lock().unwrap().push(from);
        Err(format!("epoch {}", round.epoch))
    }
}

/// 박동은 인증서의 노드로 알려지고, 멤버가 아닌 노드의 것은 닿지 않는다.
#[tokio::test]
async fn ft_beats_carry_the_certified_sender() {
    let (ca, root, nodes) = start(1).await;
    let ft = Arc::new(FakeFt::default());
    let target = Node::start_serving(&ca, &root, |s| s.with_ft(ft.clone())).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while !target.cluster.members().contains(nodes[0].id()) {
        assert!(Instant::now() < deadline, "membership never arrived");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let beat = |seq| {
        vec![FtBeat {
            vm: Uuid::from_u128(7),
            epoch: 3,
            seq,
            leaving: true,
            waits: false,
        }]
    };
    let send = |peers: Arc<Peers>, to: NodeId, addr: String| async move {
        peers.ft_beat(to, &addr, beat(1), WAIT).await
    };
    let to_target = (target.id(), target.addr.clone());
    let back = send(nodes[0].peers.clone(), to_target.0, to_target.1.clone()).await;
    assert_eq!(back.unwrap(), beat(101));
    let old = send(target.peers.clone(), nodes[0].id(), nodes[0].addr.clone()).await;
    assert_eq!(old.unwrap_err().code(), tonic::Code::Unimplemented);
    let outsider = Node::start(&ca, &root).await;
    let refused = send(outsider.peers.clone(), to_target.0, to_target.1).await;
    assert_eq!(refused.unwrap_err().code(), tonic::Code::PermissionDenied);
    assert_eq!(*ft.from.lock().unwrap(), [nodes[0].id().0]);

    // 보조를 띄우는 일도 부른 노드와 함께 오고, 까닭이 그대로 돌아온다.
    let round = FtRound {
        vm: Uuid::from_u128(7),
        epoch: 3,
    };
    let peers = &nodes[0].peers;
    let refused = peers.ft_prepare(&target.addr, round).await.unwrap();
    assert_eq!(refused, Err(FtReason::NoRoom));
    let behind = peers.ft_progress(&target.addr, round, WAIT).await.unwrap();
    assert_eq!(behind, Err("epoch 3".into()));
    let denied = outsider.peers.ft_prepare(&target.addr, round).await;
    assert_eq!(denied.unwrap_err().code(), tonic::Code::PermissionDenied);
    assert_eq!(*ft.from.lock().unwrap(), [nodes[0].id().0; 3]);
}

/// 장치 대신 시험이 쥔 소켓을 주는 USB 처리(계획 187). 부른 노드와 요청을 적어 둔다.
#[derive(Default)]
struct FakeUsb {
    relay: std::sync::Mutex<Option<tokio::net::UnixStream>>,
    asked: std::sync::Mutex<Vec<(Uuid, u8, bool)>>,
}

#[async_trait::async_trait]
impl orbivisor_peer::usb::UsbDesk for FakeUsb {
    async fn open(
        &self,
        node: Uuid,
        req: &orbivisor_peer::usb::UsbOpen,
    ) -> Result<tokio::net::UnixStream, String> {
        self.asked.lock().unwrap().push((node, req.slot, req.next));
        self.relay
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| "in use".into())
    }

    async fn switch(
        &self,
        node: Uuid,
        req: &orbivisor_peer::usb::UsbSwitch,
    ) -> Result<u64, String> {
        self.asked.lock().unwrap().push((
            node,
            req.slot,
            req.step == orbivisor_peer::usb::UsbStep::Hold,
        ));
        Ok(5)
    }
}

#[tokio::test]
async fn a_usb_device_reaches_a_vm_on_another_node() {
    use orbivisor_peer::usb::{UsbOpen, UsbStep, UsbSwitch};
    use tokio::net::UnixStream;
    let (ca, root, nodes) = start(1).await;
    let (relay, mut device) = UnixStream::pair().unwrap();
    let desk = Arc::new(FakeUsb::default());
    *desk.relay.lock().unwrap() = Some(relay);
    let source = desk.clone();
    let target = Node::start_serving(&ca, &root, move |s| s.with_usb(source)).await;
    nodes[0]
        .cluster
        .request(LeaderRequest::AddLearner {
            id: target.id(),
            addr: target.addr.clone(),
            addrs: vec![],
        })
        .await
        .unwrap();
    let (vm, me) = (Uuid::now_v7(), nodes[0].id().0);
    let open = UsbOpen {
        vm,
        slot: 1,
        next: false,
    };
    let call = |qemu| {
        nodes[0]
            .peers
            .usb_open(target.id(), &target.addr, &open, qemu)
    };
    // 노드 기록이 없는 상대(합류 중이거나 이미 뺀 노드)에게는 열지 않는다.
    let refused = call(UnixStream::pair().unwrap().0).await.err().unwrap();
    assert_eq!(refused.code(), tonic::Code::PermissionDenied);
    assert!(desk.asked.lock().unwrap().is_empty());
    register_nodes(&nodes, |_| true, |_| false).await;
    let deadline = Instant::now() + WAIT;
    while !(target.cluster.members().contains(nodes[0].id())
        && target.cluster.get::<NodeSpec>(me).unwrap().is_some())
    {
        assert!(Instant::now() < deadline, "the record never came");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let (far, mut qemu) = UnixStream::pair().unwrap();
    let link = call(far).await.unwrap();
    device.write_all(b"hello").await.unwrap();
    let mut buf = [0u8; 5];
    qemu.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"hello");
    qemu.write_all(b"reply").await.unwrap();
    device.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"reply");
    let switch = UsbSwitch {
        vm,
        slot: 1,
        step: UsbStep::Hold,
    };
    let sent = nodes[0]
        .peers
        .usb_switch(target.id(), &target.addr, &switch, WAIT)
        .await
        .unwrap();
    assert_eq!(link.given(), sent);
    assert!(link.all_read());
    assert_eq!(*desk.asked.lock().unwrap(), [(me, 1, false), (me, 1, true)]);

    // 이미 쓰는 장치는 까닭과 함께 거절한다.
    let busy = call(UnixStream::pair().unwrap().0).await.err().unwrap();
    assert_eq!(busy.message(), "in use");
    // QEMU가 닫으면 장치 쪽도 닫히고, 늦게 보낸 것까지 간다.
    qemu.write_all(b"late!").await.unwrap();
    drop(qemu);
    device.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"late!");
    assert_eq!(device.read(&mut buf).await.unwrap_or(0), 0);
    drop(device);
    let deadline = Instant::now() + WAIT;
    while !link.is_closed() {
        assert!(Instant::now() < deadline, "the link stayed open");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
