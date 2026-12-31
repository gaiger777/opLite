//! Ceph 자동 구성(계획 56)의 API `/ceph`와 노드 디스크 목록. 노드의 명령은 가짜 실행기가 받고 파일은 임시
//! 디렉터리에 쓴다. Task 실행기는 멈춰 두어(만든 Task가 끝나지 않음) API가 만든 Task와 리소스만 본다.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Client, Env, WAIT};
use orbivisor_api::{AppState, AuditConfig, AuditLog};
use orbivisor_driver::ceph::{CephHost, CephOptions, CephPaths, CmdOutput, FakeRunner};
use orbivisor_types::audit::AuditQuery;
use orbivisor_types::ceph::{CEPH_NAME, CephMon, CephPhase, CephSpec, CephStatus, valid_key};
use orbivisor_types::node::{NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

const LSBLK: &[u8] = include_bytes!("../../orbivisor-driver/src/ceph/fixtures/lsblk-root.json");
const PVS: &[u8] = include_bytes!("../../orbivisor-driver/src/ceph/fixtures/pvs.json");

/// 상태 보고서의 명령 여덟(앞부분)과 ceph 19.2 고정 출력
const REPORT: [(&str, &[u8]); 8] = [
    (
        "ceph --connect-timeout 10 status",
        include_bytes!("../../orbivisor-driver/src/ceph/fixtures/status-ok.json"),
    ),
    (
        "ceph --connect-timeout 10 quorum_status",
        include_bytes!("../../orbivisor-driver/src/ceph/fixtures/quorum-status.json"),
    ),
    (
        "ceph --connect-timeout 10 mgr dump",
        include_bytes!("../../orbivisor-driver/src/ceph/fixtures/mgr-dump.json"),
    ),
    (
        "ceph --connect-timeout 10 osd tree",
        include_bytes!("../../orbivisor-driver/src/ceph/fixtures/osd-tree.json"),
    ),
    (
        "ceph --connect-timeout 10 osd df",
        include_bytes!("../../orbivisor-driver/src/ceph/fixtures/osd-df.json"),
    ),
    (
        "ceph --connect-timeout 10 df",
        include_bytes!("../../orbivisor-driver/src/ceph/fixtures/df.json"),
    ),
    (
        "ceph --connect-timeout 10 osd metadata",
        include_bytes!("../../orbivisor-driver/src/ceph/fixtures/osd-metadata.json"),
    ),
    (
        "ceph --connect-timeout 10 osd pool ls detail",
        include_bytes!("../../orbivisor-driver/src/ceph/fixtures/pool-ls-detail.json"),
    ),
];

/// OSD 하나가 up인 호스트 하나의 `ceph osd tree`
const ONE_HOST_TREE: &str = r#"{"nodes":[{"id":-1,"name":"default","type":"root","children":[-3]},{"id":-3,"name":"node1","type":"host","children":[0]},{"id":0,"device_class":"hdd","name":"osd.0","type":"osd","crush_weight":0.0098,"status":"up","reweight":1}],"stray":[]}"#;

/// 가짜 Ceph 단계를 쓰는 API(같은 노드의 둘째 API 서버). 그 감사 로그도 둔다.
struct Ceph {
    env: Env,
    _dir: TempDir,
    fake: Arc<FakeRunner>,
    host: Arc<CephHost>,
    admin: Client,
    audit: Arc<AuditLog>,
}

impl Ceph {
    async fn start() -> Self {
        let mut env = Env::start().await;
        env.stop_runner().await;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let fake = Arc::new(FakeRunner::new());
        let paths = CephPaths {
            etc_ceph: root.join("etc/ceph"),
            var_lib_ceph: root.join("var/lib/ceph"),
            client_dir: root.join("etc/orbivisor/ceph"),
            by_id: root.join("dev/disk/by-id"),
            yum_repos: root.join("etc/yum.repos.d"),
        };
        let options = CephOptions {
            any_os: true,
            ..CephOptions::default()
        };
        let host = Arc::new(CephHost::new(fake.clone(), paths, options));
        let audit = Arc::new(
            AuditLog::open(AuditConfig {
                dir: root.join("audit"),
                node: "node1".into(),
                max_file_size: 1 << 20,
                max_files: 2,
            })
            .unwrap(),
        );
        let base = serve(&env, |s| {
            s.ceph = Some(host.clone());
            s.audit = audit.clone();
        })
        .await;
        let mut admin = env.admin().await;
        admin.base = base;
        Self {
            env,
            _dir: dir,
            fake,
            host,
            admin,
            audit,
        }
    }

    /// `client`가 같은 토큰으로 이 API에 묻게 한다.
    fn here(&self, mut client: Client) -> Client {
        client.base = self.admin.base.clone();
        client
    }

    fn ceph(&self) -> Option<Resource<CephSpec, CephStatus>> {
        self.env.cluster.get_by_name::<CephSpec>(CEPH_NAME).unwrap()
    }

    /// `Ceph` 리소스를 상태 `status`로 만든다(public 망 127.0.0.0/8).
    async fn create(&self, status: CephStatus) -> Uuid {
        let mut ceph = Resource::new(
            CEPH_NAME,
            CephSpec {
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
        ceph.status = status;
        self.env.cluster.create(&ceph).await.unwrap();
        ceph.id
    }

    async fn set_status(&self, status: CephStatus) {
        let id = self.ceph().unwrap().id;
        self.env
            .cluster
            .update_status::<CephSpec>(id, &status)
            .await
            .unwrap();
    }

    /// 이 노드에 mon·mgr이 있는 준비된 클러스터
    fn ready(&self) -> CephStatus {
        CephStatus {
            phase: CephPhase::Ready,
            mons: vec![mon(self.env.node, "node1", "127.0.0.1")],
            mgrs: vec![self.env.node],
            release: Some("19.2.3 squid".into()),
            init_node: Some(self.env.node),
            ..CephStatus::default()
        }
    }

    /// 상태 보고서의 명령 여덟에 고정 출력으로 답한다.
    fn report(&self) {
        for (prefix, out) in REPORT {
            self.fake.reply(prefix, CmdOutput::ok(out));
        }
    }

    /// 상태 보고서의 monmap을 mon `names`(정족수는 `status-ok.json`의 node1·node2·node3)로 한다.
    fn monmap(&self, names: &[&str]) {
        let mons: Vec<Value> = names
            .iter()
            .map(|n| json!({ "name": n, "public_addrs": { "addrvec": [{ "type": "v2", "addr": "127.0.0.1:3300" }] } }))
            .collect();
        self.fake.reply(
            "ceph --connect-timeout 10 quorum_status",
            CmdOutput::ok(json!({ "quorum_names": names, "monmap": { "mons": mons } }).to_string()),
        );
    }

    /// `prefix`로 시작하는 명령 줄의 수
    fn count(&self, prefix: &str) -> usize {
        self.fake
            .calls()
            .iter()
            .filter(|c| c.starts_with(prefix))
            .count()
    }

    /// 이 API의 감사 로그에서 동작 `action`이 202로 끝난 가장 새 항목의 설명(적힐 때까지 기다린다)
    async fn audit_detail(&self, action: &str) -> Option<String> {
        let deadline = Instant::now() + WAIT;
        loop {
            let entries = self
                .audit
                .read(AuditQuery {
                    since: 0,
                    until: u64::MAX,
                    user: None,
                    action: Some(action.into()),
                    limit: 100,
                    folders: None,
                    folder_paths: Vec::new(),
                })
                .await
                .unwrap();
            if let Some(e) = entries
                .into_iter()
                .find(|e| e.action == action && e.status == 202)
            {
                return e.detail;
            }
            assert!(Instant::now() < deadline, "no audit entry for {action}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

fn mon(node: Uuid, name: &str, addr: &str) -> CephMon {
    CephMon {
        node,
        name: name.into(),
        addr: addr.parse().unwrap(),
    }
}

/// 같은 노드의 API를 `tweak`한 상태로 하나 더 띄우고 그 주소를 돌려준다.
async fn serve(env: &Env, tweak: impl FnOnce(&mut AppState)) -> String {
    let mut state = AppState::new(
        env.cluster.clone(),
        env.node,
        env.hv.clone(),
        env.dir.path().join("uploads2"),
    );
    tweak(&mut state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = orbivisor_api::router(Arc::new(state));
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    base
}

/// 이름이 `name`인 노드 리소스(온라인, 모든 기능)를 만든다.
async fn add_node(env: &Env, name: &str, address: &str, witness: bool, online: bool) -> Uuid {
    let mut r: Resource<NodeSpec, NodeStatus> = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: address.into(),
            maintenance: false,
            witness,
            roles: None,
            gpu: None,
        },
    );
    r.status.online = online;
    r.status.version = Some(orbivisor_types::version::BUILD.into());
    r.status.features = orbivisor_types::node::FEATURES
        .iter()
        .map(|f| f.to_string())
        .collect();
    env.cluster.create(&r).await.unwrap();
    r.id
}

fn task(cluster: &orbivisor_cluster::Cluster, body: &Value) -> Task {
    let id: Uuid = body["id"].as_str().unwrap().parse().unwrap();
    cluster.get::<TaskSpec>(id).unwrap().unwrap()
}

fn message(body: &Value) -> &str {
    body["message"].as_str().unwrap_or_default()
}

/// Ceph Task에 요청자(관리자) id·이름과 대상(`Ceph` 리소스) 이름·종류 레이블이 있다.
fn assert_labelled(t: &Task, ceph: &Resource<CephSpec, CephStatus>) {
    let label = |k: &str| t.labels.get(k).map(String::as_str);
    assert!(label("requested-by").is_some(), "{:?}", t.labels);
    assert_eq!(label("requested-by-name"), Some("admin"), "{:?}", t.labels);
    assert_eq!(
        label("target-name"),
        Some(ceph.name.as_str()),
        "{:?}",
        t.labels
    );
    assert_eq!(label("target-kind"), Some("ceph"), "{:?}", t.labels);
}

/// 부트스트랩: 키 넷과 fsid를 만들어 `bootstrapping` 리소스와 `ceph-init` Task를 만든다. 키는 응답·watch 어디에도
/// 나가지 않는다. 같은 노드로 다시 부르면 끝난 Task 뒤에 새 Task만 만들고, 다른 노드면 거절한다.
#[tokio::test]
async fn init_creates_the_cluster_and_keeps_the_keys_out_of_responses() {
    let mut c = Ceph::start().await;
    let (status, body) = c
        .admin
        .post(
            "/ceph",
            json!({ "node": "node1", "public_network": "127.0.0.0/8" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let first = task(&c.env.cluster, &body);
    let ceph = c.ceph().unwrap();
    assert_eq!(
        (first.spec.op.clone(), first.spec.target, first.spec.node),
        (TaskOp::CephInit, ceph.id, c.env.node)
    );
    assert_eq!(ceph.status.phase, CephPhase::Bootstrapping);
    assert_eq!(ceph.status.init_node, Some(c.env.node));
    // 계획 77-1 리뷰 I3: 요청자와 대상 이름 레이블(Task 목록·서랍의 "요청자"가 "자동"이 아니다).
    assert_labelled(&first, &ceph);
    assert_eq!(ceph.spec.public_network.to_string(), "127.0.0.0/8");
    let keys = &ceph.spec.keys;
    let all = [&keys.mon, &keys.admin, &keys.bootstrap_osd, &keys.client];
    for key in all {
        assert!(valid_key(key), "{key}");
    }
    assert_eq!(
        c.audit_detail("POST /ceph").await.as_deref(),
        Some("ceph init on node1 (public 127.0.0.0/8)")
    );

    let viewer = c.here(c.env.user("viewer", "viewer").await);
    let (status, view) = viewer.get("/ceph").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["fsid"], ceph.spec.fsid.to_string());
    assert_eq!(view["phase"], "bootstrapping");
    assert_eq!(view["tasks"], json!([first.id]));
    assert!(
        view["managed_conf"]
            .as_str()
            .unwrap()
            .ends_with("etc/orbivisor/ceph/ceph.conf"),
        "{view}"
    );
    let text = view.to_string();
    for key in all {
        assert!(!text.contains(key.as_str()), "{text}");
    }
    let (status, body) = viewer.get("/watch?kinds=ceph&since=0").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 부트스트랩 Task가 끝나지 않았다.
    let again = json!({ "node": "node1" });
    let (status, body) = c.admin.post("/ceph", again.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy");
    assert_eq!(
        message(&body),
        format!("another Ceph task is running (task {})", first.id)
    );
    // 이 실행기는 Ceph Task를 돌리지 못해 실패로 끝낸다. 그 뒤 다시 부르면 새 Task만 만든다.
    c.env.start_runner().await;
    c.admin.wait_task(&json!({ "id": first.id })).await;
    let (status, body) = c.admin.post("/ceph", again).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let second = task(&c.env.cluster, &body);
    assert_ne!(second.id, first.id);
    assert_eq!(second.spec.op, TaskOp::CephInit);
    assert_eq!(c.ceph().unwrap().spec.fsid, ceph.spec.fsid);
    c.admin.wait_task(&body).await;
    // 만든 뒤 망은 바뀌지 않는다.
    let (status, body) = c
        .admin
        .post(
            "/ceph",
            json!({ "node": "node1", "public_network": "10.0.0.0/24" }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_exists");

    // 다른 노드에서는 다시 하지 않는다.
    add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    let (status, body) = c.admin.post("/ceph", json!({ "node": "node2" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_exists");
    assert_eq!(
        message(&body),
        "Ceph is being set up on node \"node1\"; retry there"
    );
    // 준비된 클러스터는 다시 세우지 않는다.
    c.set_status(c.ready()).await;
    let (status, body) = c.admin.post("/ceph", json!({ "node": "node1" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_exists");
}

/// 부트스트랩 요청의 확인: 권한, 노드, 위트니스, 망, 온라인, 기능
#[tokio::test]
async fn init_checks_the_request() {
    let c = Ceph::start().await;
    add_node(&c.env, "witness", "127.0.0.3:1", true, true).await;
    add_node(&c.env, "down", "127.0.0.4:1", false, false).await;
    let operator = c.here(c.env.user("op", "operator").await);
    let (status, _) = operator.post("/ceph", json!({ "node": "node1" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let cases = [
        (json!({ "node": "nope" }), "node \"nope\" not found"),
        (
            json!({ "node": "witness" }),
            "node \"witness\" is a witness and cannot run Ceph daemons",
        ),
        (
            json!({ "node": "node1", "public_network": "10.0.0.1/24" }),
            "",
        ),
        (
            json!({ "node": "node1", "public_network": "10.9.0.0/24" }),
            "node \"node1\" has no address in the Ceph public network 10.9.0.0/24",
        ),
        // 127.0.0.1을 가진 인터페이스가 없다.
        (
            json!({ "node": "node1" }),
            "give public_network: cannot tell the network of node \"node1\" from its address \"127.0.0.1:0\"",
        ),
        (
            json!({ "node": "node1", "public_network": "127.0.0.0/8", "cluster_network": "x" }),
            "",
        ),
    ];
    for (req, want) in cases {
        let (status, body) = c.admin.post("/ceph", req.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{req} {body}");
        if !want.is_empty() {
            assert_eq!(message(&body), want, "{req}");
        }
    }
    let (status, body) = c.admin.post("/ceph", json!({ "node": "down" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "node_offline");
    assert!(c.ceph().is_none());

    // 이 기능을 모르는 노드가 있다.
    let mut old: Resource<NodeSpec, NodeStatus> = Resource::new(
        "old",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.5:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    old.status.online = true;
    c.env.cluster.create(&old).await.unwrap();
    let (status, body) = c
        .admin
        .post(
            "/ceph",
            json!({ "node": "node1", "public_network": "127.0.0.0/8" }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    assert!(c.ceph().is_none());
}

/// mon·mgr 더하기: 준비 전 거절, 이미 그 역할, mon 상한(더하는 중인 mon 포함), Ceph의 monmap에 Orbivisor가 모르는
/// mon, 끝나지 않은 mon·mgr Task(Raft에 잡은 자리)
#[tokio::test]
async fn adding_monitors_and_managers() {
    let c = Ceph::start().await;
    c.report();
    c.monmap(&["node1"]);
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    add_node(&c.env, "node3", "127.0.0.3:1", false, true).await;
    let (status, body) = c.admin.post("/ceph/mons", json!({ "node": "node2" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let id = c.create(CephStatus::default()).await;
    let (status, body) = c.admin.post("/ceph/mons", json!({ "node": "node2" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_not_ready");

    c.set_status(c.ready()).await;
    let (status, body) = c.admin.post("/ceph/mons", json!({ "node": "node1" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_exists");
    assert_eq!(message(&body), "node \"node1\" already runs a monitor");
    let (status, body) = c.admin.post("/ceph/mgrs", json!({ "node": "node1" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(message(&body), "node \"node1\" already runs a manager");

    // mon이 다섯이면 더하지 않는다.
    let mut full = c.ready();
    for i in 2..=5u128 {
        full.mons
            .push(mon(Uuid::from_u128(i), &format!("m{i}"), "127.0.0.9"));
    }
    c.set_status(full).await;
    let (status, body) = c.admin.post("/ceph/mons", json!({ "node": "node2" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_limit");
    assert_eq!(
        message(&body),
        "a Ceph cluster here can have at most 5 monitors"
    );

    // Ceph의 monmap에 Orbivisor가 모르는 mon(앞서 실패한 더하기가 남긴 것 등)이 있다.
    c.set_status(c.ready()).await;
    c.monmap(&["node1", "node7"]);
    let (status, body) = c.admin.post("/ceph/mons", json!({ "node": "node2" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy");
    assert_eq!(
        message(&body),
        "monitor node7 is in the Ceph monitor map but not in Orbivisor; bring it back or remove \
         it by hand with: ceph mon remove node7"
    );
    // 더하려는 노드의 mon이 이미 monmap에 있으면(앞 Task가 멈춤) 다시 한다.
    c.monmap(&["node1", "node2"]);
    let (status, body) = c.admin.post("/ceph/mons", json!({ "node": "node2" })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!(
        (t.spec.op.clone(), t.spec.target, t.spec.node),
        (TaskOp::CephMonAdd, id, node2)
    );
    assert_labelled(&t, &c.ceph().unwrap());
    assert_eq!(
        c.ceph().unwrap().status.pending,
        Some(orbivisor_types::ceph::CephPending {
            op: TaskOp::CephMonAdd,
            node: node2,
            task: t.id
        })
    );
    assert_eq!(
        c.audit_detail("POST /ceph/mons").await.as_deref(),
        Some("ceph mon add node2")
    );
    // mon Task가 끝나지 않았다(실행기가 멈춰 있다).
    let (status, body) = c.admin.post("/ceph/mgrs", json!({ "node": "node2" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy");
    let (status, view) = c.admin.get("/ceph").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["tasks"], json!([t.id]));
    // mon 넷에 하나를 더하는 중이면 다섯째로 센다.
    let mut four = c.ceph().unwrap().status;
    for i in 2..=4u128 {
        four.mons
            .push(mon(Uuid::from_u128(i), &format!("m{i}"), "127.0.0.9"));
    }
    c.set_status(four).await;
    let (status, body) = c.admin.post("/ceph/mons", json!({ "node": "node3" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_limit");

    // 자리를 잡았지만 아직 Task가 없으면(다른 노드의 API가 만드는 중) 바쁘다. 오래된 것(그 API가 멈춤)은 넘겨받는다.
    let mut held = c.ready();
    held.pending = Some(orbivisor_types::ceph::CephPending {
        op: TaskOp::CephMgrAdd,
        node: c.env.node,
        task: Uuid::now_v7(),
    });
    c.set_status(held.clone()).await;
    c.env.cluster.delete::<TaskSpec>(t.id, None).await.unwrap();
    let (status, body) = c.admin.post("/ceph/mgrs", json!({ "node": "node2" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy");
    let old = Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        1_700_000_000,
        0,
    ));
    held.pending.as_mut().unwrap().task = old;
    c.set_status(held).await;
    let (status, body) = c.admin.post("/ceph/mgrs", json!({ "node": "node2" })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");

    // 끝나지 않은 Task의 노드가 꺼져 있으면 그것을 알린다.
    for t in c.env.cluster.list::<TaskSpec>().unwrap().1 {
        c.env.cluster.delete::<TaskSpec>(t.id, None).await.unwrap();
    }
    let dead = add_node(&c.env, "dead", "127.0.0.4:1", false, false).await;
    let mut stuck: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::CephMgrAdd,
            target: id,
            node: dead,
        },
    );
    stuck.name = stuck.id.to_string();
    c.env.cluster.create(&stuck).await.unwrap();
    c.set_status(c.ready()).await;
    let (status, body) = c.admin.post("/ceph/mgrs", json!({ "node": "node3" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy");
    assert!(
        message(&body).ends_with(
            "; node \"dead\" is offline; bring it back or remove it with `cluster remove-node`"
        ),
        "{body}"
    );

    // admin만 더한다.
    let operator = c.here(c.env.user("op", "operator").await);
    let (status, _) = operator
        .post("/ceph/mgrs", json!({ "node": "node2" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = operator.get("/ceph").await;
    assert_eq!(status, StatusCode::OK);
}

/// OSD 더하기: 노드의 디스크 목록으로 먼저 확인하고, Task에는 by-id 경로를 적는다.
#[tokio::test]
async fn adding_osds_checks_the_disk_first() {
    let c = Ceph::start().await;
    c.fake.reply("lsblk", CmdOutput::ok(LSBLK));
    c.fake.reply("pvs", CmdOutput::ok(PVS));
    c.fake
        .reply("lvs", CmdOutput::ok(r#"{"report":[{"lv":[]}]}"#));
    c.fake
        .reply("ceph-volume lvm list --format json", CmdOutput::ok("{}"));
    let by_id = c.host.paths().by_id.clone();
    std::fs::create_dir_all(&by_id).unwrap();
    let wwn = by_id.join("wwn-0x5000c500a1b2c3d4");
    std::os::unix::fs::symlink("/dev/sdc", &wwn).unwrap();
    let wwn = wwn.to_string_lossy().into_owned();
    let id = c.create(c.ready()).await;

    let (status, disks) = c.admin.get("/nodes/node1/disks").await;
    assert_eq!(status, StatusCode::OK, "{disks}");
    let states: Vec<(&str, &str)> = disks
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["path"].as_str().unwrap(), d["state"].as_str().unwrap()))
        .collect();
    assert!(states.contains(&("/dev/sdb", "available")), "{disks}");
    assert!(states.contains(&("/dev/sdc", "wipeable")), "{disks}");
    assert!(states.contains(&("/dev/sda", "in-use")), "{disks}");
    // Ceph 단계가 없는 API(위트니스처럼)는 이 노드의 디스크를 읽지 못한다.
    let (status, body) = c.env.admin().await.get("/nodes/node1/disks").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "node_unavailable");

    let post = |device: &str, wipe: bool| {
        c.admin.post(
            "/ceph/osds",
            json!({ "node": "node1", "device": device, "wipe": wipe }),
        )
    };
    let (status, body) = post("/dev/sdz", false).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(message(&body), "node \"node1\" has no disk \"/dev/sdz\"");
    let (status, body) = post("/dev/sda", true).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "disk_in_use");
    assert_eq!(
        message(&body),
        "/dev/sda cannot hold an OSD: system disk (/ is on it)"
    );
    let (status, body) = post("/dev/sdc", false).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "disk_not_empty");
    assert!(
        message(&body).starts_with("/dev/sdc is not empty (")
            && message(&body).ends_with("); pass wipe to erase it"),
        "{body}"
    );
    assert_eq!(c.count("ceph-volume lvm zap"), 0);

    let (status, body) = post("/dev/sdc", true).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!(
        (t.spec.op, t.spec.target, t.spec.node),
        (
            TaskOp::CephOsdAdd {
                device: wwn.clone(),
                wipe: true
            },
            id,
            c.env.node
        )
    );
    assert_eq!(
        c.audit_detail("POST /ceph/osds").await.as_deref(),
        Some("ceph osd add node1 /dev/sdc (wipe)")
    );
    // by-id 경로로 골라도 된다. by-id가 없는 디스크는 장치 경로를 적는다.
    let (status, body) = post(&wwn, true).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let (status, body) = post("/dev/sdb", false).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(
        task(&c.env.cluster, &body).spec.op,
        TaskOp::CephOsdAdd {
            device: "/dev/sdb".into(),
            wipe: false
        }
    );
}

/// 풀 만들기: 크기는 OSD가 up인 호스트 수로 확인하고, 풀 Task는 mon 노드에서 돈다.
#[tokio::test]
async fn creating_a_pool_checks_the_size_against_the_hosts() {
    let c = Ceph::start().await;
    c.report();
    c.fake.reply(
        "ceph --connect-timeout 10 osd tree",
        CmdOutput::ok(ONE_HOST_TREE),
    );
    let id = c.create(c.ready()).await;
    let cases = [
        (
            json!({ "name": "vmpool" }),
            StatusCode::BAD_REQUEST,
            "only one host has OSDs; pass size 1 to keep a single copy (no redundancy)",
        ),
        (
            json!({ "name": "vmpool", "size": 2 }),
            StatusCode::BAD_REQUEST,
            "size 2 needs OSDs on at least 2 hosts (now 1)",
        ),
        (
            json!({ "name": "vmpool", "size": 4 }),
            StatusCode::BAD_REQUEST,
            "size must be 1, 2 or 3",
        ),
        (
            json!({ "name": "vmpool", "pool": "bad/name", "size": 1 }),
            StatusCode::BAD_REQUEST,
            "",
        ),
    ];
    for (req, code, want) in cases {
        let (status, body) = c.admin.post("/ceph/pools", req.clone()).await;
        assert_eq!(status, code, "{req} {body}");
        if !want.is_empty() {
            assert_eq!(message(&body), want, "{req}");
        }
    }
    // 다른 Orbivisor 풀이 이미 그 Ceph 풀을 쓴다(관리 conf가 아니어도).
    let used = Resource::new(
        "ext",
        StoragePoolSpec {
            backend: PoolBackend::Rbd {
                pool: "used".into(),
                namespace: None,
                user: None,
                conf: Some("/etc/ceph/ceph.conf".into()),
            },
            nodes: vec![],
            shared: true,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    c.env.cluster.create(&used).await.unwrap();
    let (status, body) = c
        .admin
        .post(
            "/ceph/pools",
            json!({ "name": "vms2", "pool": "used", "size": 1 }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "pool_exists");
    assert_eq!(
        message(&body),
        "storage pool \"ext\" already uses the Ceph pool used; choose another Ceph pool name"
    );

    // 같은 이름의 Orbivisor 풀이 있다.
    let taken = Resource::new(
        "taken",
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: "/var/lib/orbivisor/taken".into(),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    c.env.cluster.create(&taken).await.unwrap();
    let (status, body) = c
        .admin
        .post("/ceph/pools", json!({ "name": "taken", "size": 1 }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "pool_exists");

    let (status, body) = c
        .admin
        .post(
            "/ceph/pools",
            json!({ "name": "vms", "pool": "vmpool", "size": 1 }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!(
        (t.spec.op, t.spec.target, t.spec.node),
        (
            TaskOp::CephPoolCreate {
                name: "vms".into(),
                pool: "vmpool".into(),
                size: 1,
                policy: None,
            },
            id,
            c.env.node
        )
    );
    assert_eq!(
        c.audit_detail("POST /ceph/pools").await.as_deref(),
        Some("ceph pool create vms size 1")
    );
    // 호스트 수는 잠깐 둔 상태에서 읽었다(명령 여덟을 한 번만).
    assert_eq!(c.count("ceph --connect-timeout 10 osd tree"), 1);

    // OSD가 없다.
    let c = Ceph::start().await;
    c.report();
    c.fake.reply(
        "ceph --connect-timeout 10 osd tree",
        CmdOutput::ok(r#"{"nodes":[],"stray":[]}"#),
    );
    c.create(c.ready()).await;
    let (status, body) = c
        .admin
        .post("/ceph/pools", json!({ "name": "vms", "size": 1 }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_not_ready");
    assert_eq!(message(&body), "add OSDs first");
}

/// 상태: mon 노드에서 읽어 잠깐 두고, 못 읽으면 마지막 것을 `stale`로, 그것도 없으면 503이다.
#[tokio::test]
async fn the_status_is_read_from_a_monitor_and_cached() {
    let c = Ceph::start().await;
    c.report();
    let (status, body) = c.admin.get("/ceph/status").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    c.create(c.ready()).await;
    // 관리 conf를 쓰는 RBD 풀은 그 Ceph 풀로 이어진다.
    let conf = c.host.client_conf().to_string_lossy().into_owned();
    let vms = Resource::new(
        "vms",
        StoragePoolSpec {
            backend: PoolBackend::Rbd {
                pool: "vmpool".into(),
                namespace: None,
                user: Some("orbivisor".into()),
                conf: Some(conf),
            },
            nodes: vec![],
            shared: true,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    c.env.cluster.create(&vms).await.unwrap();

    let viewer = c.here(c.env.user("viewer", "viewer").await);
    let (status, report) = viewer.get("/ceph/status").await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["health"]["status"], "HEALTH_OK");
    assert_eq!(report["osd_hosts_up"], 2);
    assert_eq!(report["via"], c.env.node.to_string());
    assert!(report["read_at"].as_u64().unwrap() > 0);
    assert!(report.get("stale").is_none(), "{report}");
    let pool = report["pools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "vmpool")
        .unwrap();
    assert_eq!(pool["orbivisor_pool"], "vms");
    assert_eq!(c.fake.calls().len(), 10);

    // 잠깐 둔 것을 돌려준다. `refresh`면 새로 읽는다.
    let (status, _) = viewer.get("/ceph/status").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(c.fake.calls().len(), 10);
    let (status, _) = viewer.get("/ceph/status?refresh=true").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(c.fake.calls().len(), 20);

    // 지금 읽지 못하면 마지막 보고서를 `stale`로 준다.
    c.fake.reply(
        "ceph --connect-timeout 10 osd tree",
        CmdOutput::fail(
            1,
            "[errno 110] RADOS timed out (error connecting to the cluster)\n",
        ),
    );
    let (status, stale) = viewer.get("/ceph/status?refresh=true").await;
    assert_eq!(status, StatusCode::OK, "{stale}");
    assert_eq!(stale["stale"], true);
    assert!(
        stale["error"].as_str().unwrap().contains("RADOS timed out"),
        "{stale}"
    );
    assert_eq!(stale["health"]["status"], "HEALTH_OK");

    // 처음부터 읽지 못하면 503이다.
    let base = serve(&c.env, |s| {
        s.ceph = Some(c.host.clone());
        s.ceph_status_ttl = Duration::from_secs(600);
    })
    .await;
    let mut other = viewer.clone();
    other.base = base;
    let (status, body) = other.get("/ceph/status").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "ceph_unreachable");
    assert!(
        message(&body).starts_with("cannot read the Ceph status from any monitor node: ")
            && message(&body).contains("RADOS timed out")
            && message(&body).contains("check that ports 3300 and 6789 are open"),
        "{body}"
    );
    // 실패도 잠깐 둔다: 그동안 다시 묻지 않고 같은 답이다. `refresh`면 다시 읽는다.
    c.report();
    let before = c.fake.calls().len();
    let (status, body) = other.get("/ceph/status").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(c.fake.calls().len(), before);
    let (status, body) = other.get("/ceph/status?refresh=true").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.fake.calls().len(), before + 10);
    // 그 뒤 실패하면 잠깐 동안 마지막 보고서를 `stale`로 준다(다시 읽지 않는다).
    c.fake.reply(
        "ceph --connect-timeout 10 osd tree",
        CmdOutput::fail(1, "[errno 110] RADOS timed out\n"),
    );
    let (status, body) = other.get("/ceph/status?refresh=true").await;
    assert_eq!(
        (status, &body["stale"]),
        (StatusCode::OK, &json!(true)),
        "{body}"
    );
    let (status, body) = other.get("/ceph/status").await;
    assert_eq!(
        (status, &body["stale"]),
        (StatusCode::OK, &json!(true)),
        "{body}"
    );
    assert_eq!(c.fake.calls().len(), before + 20);
}

/// 클라이언트 꾸러미 설치: 위트니스는 거절한다.
#[tokio::test]
async fn installing_client_packages() {
    let c = Ceph::start().await;
    add_node(&c.env, "witness", "127.0.0.3:1", true, true).await;
    let id = c.create(c.ready()).await;
    let (status, body) = c
        .admin
        .post("/ceph/clients", json!({ "node": "witness" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = c
        .admin
        .post("/ceph/clients", json!({ "node": "node1" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!(
        (t.spec.op, t.spec.target, t.spec.node),
        (TaskOp::CephClientInstall, id, c.env.node)
    );
    assert_eq!(
        c.audit_detail("POST /ceph/clients").await.as_deref(),
        Some("ceph client install node1")
    );
}

/// 부트스트랩 노드가 지워졌거나 꺼져 있고 아직 mon이 없으면 다른 노드로 옮겨 다시 한다(같은 fsid·키, 버려진 옛
/// Task는 바쁨으로 보지 않는다). mon이 섰거나 그 노드가 살아 있으면 옮기지 않는다.
#[tokio::test]
async fn init_moves_off_a_dead_bootstrap_node() {
    let c = Ceph::start().await;
    let gone = add_node(&c.env, "gone", "127.0.0.4:1", false, false).await;
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    let id = c
        .create(CephStatus {
            init_node: Some(gone),
            ..CephStatus::default()
        })
        .await;
    // 옛 노드에서 돌다 만 부트스트랩 Task와 그 자리
    let mut old: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::CephInit,
            target: id,
            node: gone,
        },
    );
    old.name = old.id.to_string();
    c.env.cluster.create(&old).await.unwrap();
    let mut status = c.ceph().unwrap().status;
    status.pending = Some(orbivisor_types::ceph::CephPending {
        op: TaskOp::CephInit,
        node: gone,
        task: old.id,
    });
    // mon이 이미 섰으면 옮기지 않는다.
    status.mons = vec![mon(gone, "gone", "127.0.0.4")];
    c.set_status(status.clone()).await;
    let (code, body) = c.admin.post("/ceph", json!({ "node": "node2" })).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_exists");
    assert_eq!(
        message(&body),
        "Ceph is being set up on node \"gone\"; retry there"
    );

    status.mons.clear();
    c.set_status(status).await;
    let fsid = c.ceph().unwrap().spec.fsid;
    let (code, body) = c.admin.post("/ceph", json!({ "node": "node2" })).await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!((t.spec.op.clone(), t.spec.node), (TaskOp::CephInit, node2));
    let ceph = c.ceph().unwrap();
    assert_eq!(ceph.spec.fsid, fsid);
    assert_eq!(ceph.status.init_node, Some(node2));
    assert_eq!(ceph.status.pending.map(|p| p.task), Some(t.id));
    // 옛 노드의 Task는 실패로 끝낸다(돌아와도 시작하지 않는다).
    let abandoned = c.env.cluster.get::<TaskSpec>(old.id).unwrap().unwrap();
    assert_eq!(
        (abandoned.status.state, abandoned.status.error.as_deref()),
        (
            orbivisor_types::task::TaskState::Failed,
            Some("the Ceph bootstrap was moved to node \"node2\"")
        )
    );
    assert_eq!(
        c.audit_detail("POST /ceph").await.as_deref(),
        Some("ceph init on node2 (public 127.0.0.0/8, retry, moved from gone)")
    );
    // 이제 node2에서 세우는 중이다(살아 있다).
    let (code, body) = c.admin.post("/ceph", json!({ "node": "node1" })).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_exists");

    // 지워진 부트스트랩 노드
    let c = Ceph::start().await;
    c.create(CephStatus {
        init_node: Some(Uuid::now_v7()),
        ..CephStatus::default()
    })
    .await;
    let (code, body) = c.admin.post("/ceph", json!({ "node": "node1" })).await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    assert_eq!(c.ceph().unwrap().status.init_node, Some(c.env.node));

    // 준비된 클러스터의 mon을 모두 잃었으면(mon 노드를 모두 뺌) 다시 세우지 않는다.
    let c = Ceph::start().await;
    let fsid = {
        c.create(CephStatus {
            mons: vec![],
            ..c.ready()
        })
        .await;
        c.ceph().unwrap().spec.fsid
    };
    let (code, body) = c.admin.post("/ceph", json!({ "node": "node1" })).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_exists");
    assert_eq!(
        message(&body),
        format!(
            "the Ceph cluster (fsid {fsid}) is set up but Orbivisor knows none of its monitors; \
             Orbivisor does not set it up again — recover a monitor by hand, or remove the Ceph \
             record from the cluster state (Raft) by hand before a new ceph init"
        )
    );
}

/// Ceph 데몬 노드를 클러스터에서 빼면 Orbivisor의 Ceph 기록에서도 빼고(Ceph는 그대로), 손으로 할 일을 경고로 준다.
/// Ceph와 상관없는 노드는 지금처럼 204다.
#[tokio::test]
async fn removing_a_ceph_node_forgets_its_daemons() {
    let c = Ceph::start().await;
    let dead = add_node(&c.env, "dead", "127.0.0.4:1", false, false).await;
    add_node(&c.env, "other", "127.0.0.5:1", false, false).await;
    let mut status = c.ready();
    status.mons.push(mon(dead, "dead", "127.0.0.4"));
    status.mgrs.push(dead);
    status.osd_nodes = vec![dead, c.env.node];
    status.mds = vec![dead, c.env.node];
    status.rgw = vec![dead, c.env.node];
    status.rgw_down = vec![dead];
    c.create(status).await;

    let (code, body) = c.admin.delete("/nodes/dead").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let warnings: Vec<&str> = body["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect();
    assert_eq!(
        warnings,
        [
            "node \"dead\" ran a Ceph monitor; remove it from the Ceph monitor map by hand with: \
             ceph mon remove dead",
            "node \"dead\" had Ceph OSDs; they stay in Ceph as down until you remove them by hand \
             (ceph osd purge ID --yes-i-really-mean-it)",
            "node \"dead\" ran a Ceph manager; remove its key by hand with: ceph auth del mgr.dead",
            "node \"dead\" ran a Ceph metadata server; remove its key by hand with: ceph auth del mds.dead",
            "node \"dead\" ran an S3 gateway; remove its key by hand with: ceph auth del client.rgw.dead",
        ]
    );
    let status = c.ceph().unwrap().status;
    assert_eq!(status, {
        let mut want = c.ready();
        want.osd_nodes = vec![c.env.node];
        want.mds = vec![c.env.node];
        want.rgw = vec![c.env.node];
        want
    });

    let (code, body) = c.admin.delete("/nodes/other").await;
    assert_eq!(code, StatusCode::NO_CONTENT, "{body}");
}

/// 계획 130-2: OSD 빼기·바꾸기는 지금 읽은 상태에서 OSD와 그 노드(CRUSH 호스트 이름 = 노드 이름)를 찾고, 빼면 사본을 둘
/// 호스트가 모자라면 거절한다. 만든 Task는 OSD 노드에서 돈다.
#[tokio::test]
async fn removing_and_replacing_osds() {
    let c = Ceph::start().await;
    c.report();
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    c.create(c.ready()).await;
    let (status, body) = c.admin.post("/ceph/osds/9/remove", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(message(&body), "osd.9 not found");

    // osd.0은 node1의 유일한 up OSD(osd.1은 down)이고, 빼면 up OSD가 있는 호스트는 node2뿐인데 vmpool은 사본 셋이다.
    let (status, body) = c.admin.post("/ceph/osds/0/remove", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_not_safe");
    assert!(
        message(&body).contains("pool vmpool keeps 3 copies"),
        "{body}"
    );

    // node2에는 up OSD가 둘이라 하나를 빼도 된다.
    let (status, body) = c
        .admin
        .post("/ceph/osds/3/remove", json!({ "zap": true }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!(t.spec.op, TaskOp::CephOsdRemove { id: 3, zap: true });
    assert_eq!(t.spec.node, node2);
    assert_eq!(
        c.audit_detail("POST /ceph/osds/{id}/remove")
            .await
            .as_deref(),
        Some("ceph osd remove 3 on node2 (zap)")
    );
    // 같은 OSD의 Task가 끝나지 않았으면 다시 받지 않는다.
    let (status, body) = c.admin.post("/ceph/osds/3/remove", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy");

    // 바꾸기는 새 디스크를 그 노드의 디스크 목록으로 확인한다(node2는 RPC로 읽으므로 여기서는 이 노드의 OSD로 본다).
    c.fake.reply("lsblk", CmdOutput::ok(LSBLK));
    c.fake.reply("pvs", CmdOutput::ok(PVS));
    c.fake
        .reply("lvs", CmdOutput::ok(r#"{"report":[{"lv":[]}]}"#));
    c.fake
        .reply("ceph-volume lvm list --format json", CmdOutput::ok("{}"));
    let (status, body) = c
        .admin
        .post("/ceph/osds/1/replace", json!({ "device": "/dev/sdz" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(message(&body), "node \"node1\" has no disk \"/dev/sdz\"");
    let (status, body) = c
        .admin
        .post("/ceph/osds/1/replace", json!({ "device": "/dev/sda" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "disk_in_use");
}

/// 계획 130-2: mon 빼기 — 마지막 mon은 빼지 않고, 셋에서 둘로는 force가 있어야 하고, 정족수 밖의 mon이 남으면 거절한다.
/// mgr 빼기 — 마지막 mgr은 force가 있어야 한다. 둘 다 그 노드의 Task다.
#[tokio::test]
async fn removing_monitors_and_managers() {
    let c = Ceph::start().await;
    c.report();
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    let node3 = add_node(&c.env, "node3", "127.0.0.3:1", false, true).await;
    c.create(c.ready()).await;
    let (status, body) = c.admin.delete("/ceph/mons/node1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_limit");
    let (status, body) = c.admin.delete("/ceph/mons/node2").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = c.admin.delete("/ceph/mgrs/node1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        message(&body).starts_with("this is the last manager"),
        "{body}"
    );

    let mut three = c.ready();
    three.mons.push(mon(node2, "node2", "127.0.0.2"));
    three.mons.push(mon(node3, "node3", "127.0.0.3"));
    three.mgrs.push(node2);
    c.set_status(three).await;
    c.monmap(&["node1", "node2", "node3"]);
    let (status, body) = c.admin.delete("/ceph/mons/node2").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_limit");
    assert!(message(&body).contains("pass force"), "{body}");
    // node3이 정족수 밖이면 force여도 거절한다.
    let status_ok = String::from_utf8(REPORT[0].1.to_vec()).unwrap();
    c.fake.reply(
        "ceph --connect-timeout 10 status",
        CmdOutput::ok(status_ok.replace(
            r#""quorum_names":["node1","node2","node3"]"#,
            r#""quorum_names":["node1","node2"]"#,
        )),
    );
    let (status, body) = c.admin.delete("/ceph/mons/node2?force=true").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_not_safe");
    c.report();
    c.monmap(&["node1", "node2", "node3"]);
    let (status, body) = c.admin.delete("/ceph/mons/node2?force=true").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!(
        (t.spec.op.clone(), t.spec.node),
        (TaskOp::CephMonRemove, node2)
    );
    // mon·mgr Task는 한 번에 하나
    let (status, body) = c.admin.delete("/ceph/mgrs/node2").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy");
    assert_eq!(
        c.audit_detail("DELETE /ceph/mons/{node}").await.as_deref(),
        Some("ceph mon remove node2 (force)")
    );
}

/// 계획 130-3: Ceph 데몬 노드를 유지보수로 바꾸거나 비우기 전에 Ceph에 멈춰도 되는지 묻는다(`osd ok-to-stop`·`mon ok-to-stop`).
/// 안 된다면 409 `ceph_not_ok_to_stop`(Ceph의 까닭), `force`면 묻지 않는다. Ceph 데몬이 없는 노드는 묻지 않는다.
#[tokio::test]
async fn maintenance_asks_ceph_first() {
    let c = Ceph::start().await;
    c.report();
    let node1 = c.env.node;
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    let mut status = c.ready();
    status.osd_nodes = vec![node1];
    c.create(status).await;
    c.fake.reply(
        "ceph --connect-timeout 10 osd ok-to-stop",
        CmdOutput::fail(
            16,
            "Error EBUSY: unsafe to stop osd(s) at this time (33 PGs are or would become offline)\n",
        ),
    );
    let (status, body) = c
        .admin
        .post(
            &format!("/nodes/{node1}/maintenance"),
            json!({ "enabled": true }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_not_ok_to_stop");
    assert!(message(&body).contains("33 PGs"), "{body}");
    assert!(message(&body).contains("pass force"), "{body}");
    let (status, body) = c
        .admin
        .post(&format!("/nodes/{node1}/drain"), json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_not_ok_to_stop");
    let node = c.env.cluster.get::<NodeSpec>(node1).unwrap().unwrap();
    assert!(!node.spec.maintenance);
    assert!(
        c.fake
            .calls()
            .contains(&"ceph --connect-timeout 10 osd ok-to-stop 0 1".to_string()),
        "{:?}",
        c.fake.calls()
    );
    assert_eq!(c.count("ceph --connect-timeout 10 mon ok-to-stop"), 0);

    // Ceph 데몬이 없는 노드는 묻지 않는다.
    let asked = c.count("ceph --connect-timeout 10 osd ok-to-stop");
    let (status, body) = c
        .admin
        .post(
            &format!("/nodes/{node2}/maintenance"),
            json!({ "enabled": true }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.count("ceph --connect-timeout 10 osd ok-to-stop"), asked);

    // force면 묻지 않고 들어간다.
    let (status, body) = c
        .admin
        .post(
            &format!("/nodes/{node1}/maintenance"),
            json!({ "enabled": true, "force": true }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.count("ceph --connect-timeout 10 osd ok-to-stop"), asked);

    // Ceph가 된다고 하면 노드 쓰기(PUT)로도 들어간다 — OSD와 mon 둘 다 묻는다.
    let (status, body) = c
        .admin
        .post(
            &format!("/nodes/{node1}/maintenance"),
            json!({ "enabled": false }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    c.fake.reply(
        "ceph --connect-timeout 10 osd ok-to-stop",
        CmdOutput::ok(""),
    );
    let node = c.env.cluster.get::<NodeSpec>(node1).unwrap().unwrap();
    let mut spec = serde_json::to_value(&node.spec).unwrap();
    spec["maintenance"] = json!(true);
    let (status, body) = c
        .admin
        .put(
            &format!("/nodes/{node1}"),
            json!({ "labels": node.labels, "spec": spec }),
            Some(node.revision),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 이미 유지보수 중인 node2의 OSD(2·3)도 함께 묻는다.
    assert!(
        c.fake
            .calls()
            .contains(&"ceph --connect-timeout 10 osd ok-to-stop 0 1 2 3".to_string()),
        "{:?}",
        c.fake.calls()
    );
    assert!(
        c.fake
            .calls()
            .contains(&"ceph --connect-timeout 10 mon ok-to-stop node1".to_string()),
        "{:?}",
        c.fake.calls()
    );
}

/// 계획 130-3: 차례 재시작은 mon 노드의 Task 하나다(HEALTH_ERR이면 거절, mon·mgr Task와 한 번에 하나).
#[tokio::test]
async fn rolling_restart_runs_on_a_monitor_node() {
    let c = Ceph::start().await;
    c.report();
    c.create(c.ready()).await;
    let status_err = String::from_utf8(REPORT[0].1.to_vec()).unwrap().replace(
        r#""health":{"status":"HEALTH_OK""#,
        r#""health":{"status":"HEALTH_ERR""#,
    );
    c.fake.reply(
        "ceph --connect-timeout 10 status",
        CmdOutput::ok(status_err),
    );
    let (status, body) = c.admin.post("/ceph/restart", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_not_healthy");
    c.report();
    let (status, body) = c
        .admin
        .post("/ceph/restart", json!({ "upgrade": true }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!(
        (t.spec.op.clone(), t.spec.node),
        (TaskOp::CephRollingRestart { upgrade: true }, c.env.node)
    );
    assert_eq!(
        c.audit_detail("POST /ceph/restart").await.as_deref(),
        Some("ceph restart (upgrade)")
    );
    let (status, body) = c.admin.post("/ceph/restart", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy");
    let (status, body) = c.admin.post("/ceph/restart", json!({ "bogus": 1 })).await;
    assert!(status.is_client_error(), "{body}");
}

/// 계획 130-4: 저장 정책 — 이레이저 코딩은 k+m개의 자리(장애 영역이 host면 호스트, osd면 OSD)가 있어야 하고, 장치 종류는 그
/// 종류의 up OSD만 센다. 이레이저 코딩에는 size를 주지 않는다.
#[tokio::test]
async fn pool_policies_are_checked_against_the_osds() {
    let c = Ceph::start().await;
    c.report();
    let id = c.create(c.ready()).await;
    // osd-tree.json: node1에 osd.0(hdd, up)·osd.1(hdd, down), node2에 osd.2(ssd, up)·osd.3(ssd, up이지만 out)
    let cases = [
        (
            json!({ "name": "ec", "policy": { "ec": { "k": 2, "m": 1 } } }),
            StatusCode::BAD_REQUEST,
            "erasure coding 2+1 needs OSDs on at least 3 hosts (now 2)",
        ),
        (
            json!({ "name": "ssd", "policy": { "device_class": "ssd" } }),
            StatusCode::BAD_REQUEST,
            "only one host has OSDs; pass size 1 to keep a single copy (no redundancy)",
        ),
        (
            json!({ "name": "nv", "policy": { "device_class": "nvme" } }),
            StatusCode::CONFLICT,
            "no OSD of device class nvme is up; add one first",
        ),
        (
            json!({ "name": "ec", "size": 2,
                    "policy": { "ec": { "k": 2, "m": 1 }, "failure_domain": "osd" } }),
            StatusCode::BAD_REQUEST,
            "size is for replicated pools; an erasure-coded pool keeps k+m pieces",
        ),
        (
            json!({ "name": "ec", "policy": { "ec": { "k": 2, "m": 1 }, "failure_domain": "osd" } }),
            StatusCode::BAD_REQUEST,
            "erasure coding 2+1 needs OSDs on at least 3 OSDs (now 2)",
        ),
        (
            json!({ "name": "ec", "policy": { "ec": { "k": 1, "m": 1 } } }),
            StatusCode::BAD_REQUEST,
            "ec k must be 2 to 10 (got 1)",
        ),
    ];
    for (req, code, want) in cases {
        let (status, body) = c.admin.post("/ceph/pools", req.clone()).await;
        assert_eq!(status, code, "{req} {body}");
        assert_eq!(message(&body), want, "{req}");
    }
    let (status, body) = c
        .admin
        .post(
            "/ceph/pools",
            json!({ "name": "lab", "size": 2, "policy": { "failure_domain": "osd" } }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!(t.spec.target, id);
    assert_eq!(
        t.spec.op,
        TaskOp::CephPoolCreate {
            name: "lab".into(),
            pool: "lab".into(),
            size: 2,
            policy: Some(orbivisor_types::ceph::CephPoolPolicy {
                failure_domain: orbivisor_types::ceph::CephFailureDomain::Osd,
                ..Default::default()
            }),
        }
    );
    assert_eq!(
        c.audit_detail("POST /ceph/pools").await.as_deref(),
        Some("ceph pool create lab size 2 domain osd")
    );
    // 기본 정책은 정책 없음과 같다.
    let (status, body) = c
        .admin
        .post(
            "/ceph/pools",
            json!({ "name": "plain", "size": 2, "policy": {} }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert!(matches!(
        t.spec.op,
        TaskOp::CephPoolCreate { policy: None, .. }
    ));
}

/// 계획 131-1: 이미 있는 풀의 정책 바꾸기. 미리 보기(읽기)는 바꾸지 않고, 바꾸기는 같은 확인 뒤 mon 노드의 `ceph-pool-change`
/// Task를 만든다. 남의 풀·자리 모자람·확인 없는 min_size 1은 거절한다.
#[tokio::test]
async fn changing_a_pool_policy_previews_and_checks_first() {
    let c = Ceph::start().await;
    c.report();
    c.fake.reply(
        "ceph --connect-timeout 10 osd crush rule dump",
        CmdOutput::ok(
            &include_bytes!("../../orbivisor-driver/src/ceph/fixtures/crush-rule-dump.json")[..],
        ),
    );
    let id = c.create(c.ready()).await;
    // vmpool(size 3·min 2)을 쓰는 관리 RBD 풀 vms. osd-tree.json의 up·in OSD는 node1(hdd)·node2(ssd) — 자리 둘
    let vms = Resource::new(
        "vms",
        StoragePoolSpec {
            backend: PoolBackend::Rbd {
                pool: "vmpool".into(),
                namespace: None,
                user: Some("orbivisor".into()),
                conf: Some(c.host.client_conf().to_string_lossy().into_owned()),
            },
            nodes: vec![],
            shared: true,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    c.env.cluster.create(&vms).await.unwrap();
    let cases = [
        (
            "/ceph/pools/.mgr/preview",
            json!({ "size": 2 }),
            StatusCode::CONFLICT,
            "ceph_pool_foreign",
        ),
        (
            "/ceph/pools/nope/preview",
            json!({ "size": 2 }),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            "/ceph/pools/vmpool/preview",
            json!({ "min_size": 1 }),
            StatusCode::CONFLICT,
            "ceph_min_size_one",
        ),
        (
            "/ceph/pools/vmpool/policy",
            json!({ "size": 2 }),
            StatusCode::CONFLICT,
            "ceph_min_size_one",
        ),
    ];
    for (path, req, code, want) in cases {
        let (status, body) = c.admin.post(path, req.clone()).await;
        assert_eq!(status, code, "{path} {req} {body}");
        assert_eq!(body["code"], want, "{path} {req} {body}");
    }
    // ssd OSD는 node2에만 있다: size 3을 ssd로 옮길 수 없다.
    let (status, body) = c
        .admin
        .post(
            "/ceph/pools/vmpool/preview",
            json!({ "placement": { "device_class": "ssd" } }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        message(&body),
        "size 3 needs OSDs on at least 3 hosts (now 1)"
    );
    // min_size만 바꾸면 이미 자리가 모자란 풀(size 3, 호스트 둘)도 된다.
    let (status, body) = c
        .admin
        .post("/ceph/pools/vmpool/preview", json!({ "min_size": 3 }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["after"]["min_size"], 3);

    let (status, body) = c
        .admin
        .post(
            "/ceph/pools/vmpool/preview",
            json!({ "size": 2, "min_size": 2 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["storage_pool"], "vms");
    assert_eq!(body["before"]["rule"], "replicated_rule");
    assert_eq!(body["before"]["failure_domain"], "host");
    assert_eq!(body["after"]["size"], 2);
    assert_eq!(body["loss_blocks_io"], true);
    assert_eq!(body["warnings"], json!(["loss-blocks-io", "no-refill"]));
    // 미리 보기는 Task를 만들지 않는다.
    assert!(c.env.cluster.list::<TaskSpec>().unwrap().1.is_empty());

    let (status, body) = c
        .admin
        .post(
            "/ceph/pools/vmpool/policy",
            json!({ "size": 2, "allow_min_size_one": true }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!(t.spec.target, id);
    assert_eq!(t.spec.node, c.env.node);
    assert_eq!(
        t.spec.op,
        TaskOp::CephPoolChange {
            pool: "vmpool".into(),
            change: orbivisor_types::ceph::CephPoolChange {
                size: Some(2),
                min_size: Some(1),
                placement: None,
            },
        }
    );
    assert_eq!(
        c.audit_detail("POST /ceph/pools/{pool}/policy")
            .await
            .as_deref(),
        Some("ceph pool policy vmpool size 2 min_size 1")
    );
    // 같은 풀의 바꾸기가 끝나지 않았으면 409 `ceph_busy`
    let (status, body) = c
        .admin
        .post(
            "/ceph/pools/vmpool/policy",
            json!({ "size": 2, "min_size": 2 }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy", "{body}");
}

/// 노드 `id`에 레이블 `labels`를 붙인다.
async fn label_node(env: &Env, id: Uuid, labels: &[(&str, &str)]) {
    let node = env.cluster.get::<NodeSpec>(id).unwrap().unwrap();
    let labels = labels
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    env.cluster
        .update_spec(id, Some(node.revision), labels, &node.spec)
        .await
        .unwrap();
}

/// 계획 131-2: 노드 레이블 `rack`으로 CRUSH 맞추기. 읽기로 계획을 보고, 레이블이 어긋나면 409 `ceph_crush_invalid`, 맞으면
/// mon 노드의 `ceph-crush-sync` Task. 랙 장애 영역의 자리는 랙 아래 OSD로만 센다.
#[tokio::test]
async fn crush_follows_node_labels() {
    let c = Ceph::start().await;
    c.report();
    let id = c.create(c.ready()).await;
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    // 레이블이 없으면 옮길 것이 없다.
    let (status, view) = c.admin.get("/ceph/crush").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["problems"], json!([]));
    assert_eq!(view["hosts"].as_array().unwrap().len(), 2, "{view}");
    let (status, body) = c.admin.post("/ceph/crush", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_crush_in_sync");

    // 랙 이름이 다른 호스트 이름과 겹치면 하나도 옮기지 않는다.
    label_node(&c.env, c.env.node, &[("rack", "node2")]).await;
    let (status, body) = c.admin.post("/ceph/crush", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_crush_invalid");
    assert!(
        message(&body).contains("has the name of a Ceph host"),
        "{body}"
    );

    label_node(&c.env, c.env.node, &[("rack", "r1")]).await;
    label_node(&c.env, node2, &[("rack", "r2"), ("room", "hall")]).await;
    let (status, view) = c.admin.get("/ceph/crush").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["hosts"][0]["host"], "node1");
    assert_eq!(view["hosts"][0]["want"], json!({ "rack": "r1" }));
    assert_eq!(view["hosts"][0]["moves"], true);
    // 아직 옮기지 않았으므로 랙 장애 영역의 자리가 없다.
    let (status, body) = c
        .admin
        .post(
            "/ceph/pools",
            json!({ "name": "racked", "policy": { "failure_domain": "rack" } }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_not_ready", "{body}");

    let (status, body) = c.admin.post("/ceph/crush", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!((t.spec.target, t.spec.node), (id, c.env.node));
    let TaskOp::CephCrushSync { moves } = &t.spec.op else {
        panic!("{:?}", t.spec.op);
    };
    assert_eq!(moves.len(), 2);
    assert_eq!(
        c.audit_detail("POST /ceph/crush").await.as_deref(),
        Some("ceph crush sync node1 rack=r1, node2 room=hall/rack=r2")
    );
    // 맞추기가 끝나지 않았으면 409 `ceph_busy`
    let (status, body) = c.admin.post("/ceph/crush", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy", "{body}");

    // 보는 사람은 읽기만
    let viewer = c.here(c.env.user("crush-viewer", "viewer").await);
    let (status, _) = viewer.get("/ceph/crush").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = viewer.post("/ceph/crush", json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// 계획 131-3: 키 바꾸기는 다음 세대의 `ceph-key-rotate` Task(mon 노드), 옛 키가 없으면 지우기는 409, `GET /ceph`에는 이름만
/// 나오고 키는 없다. 보는 사람은 못 한다.
#[tokio::test]
async fn client_key_rotation_routes() {
    let c = Ceph::start().await;
    let id = c.create(c.ready()).await;
    let (status, view) = c.admin.get("/ceph").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(
        view["client"],
        json!({ "id": "orbivisor", "generation": 0, "rotating": false, "old": [] })
    );
    assert!(!view.to_string().contains("AQclient"), "{view}");

    let (status, body) = c.admin.post("/ceph/keys/revoke", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_no_old_key");

    let viewer = c.here(c.env.user("key-viewer", "viewer").await);
    let (status, _) = viewer.post("/ceph/keys/rotate", json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = viewer.post("/ceph/keys/revoke", json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, body) = c.admin.post("/ceph/keys/rotate", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!((t.spec.target, t.spec.node), (id, c.env.node));
    assert_eq!(t.spec.op, TaskOp::CephKeyRotate { generation: 1 });
    assert_eq!(
        c.audit_detail("POST /ceph/keys/rotate").await.as_deref(),
        Some("ceph key rotate client.orbivisor-1")
    );
    // 키 Task가 돌고 있으면 409 `ceph_busy`
    let (status, body) = c.admin.post("/ceph/keys/rotate", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy", "{body}");
}

/// 계획 194: MDS와 파일 시스템의 API — 고른 노드(없으면 둘)에 MDS를 더하고 하나만 만든다. 이레이저 코딩·옛 노드·보기 권한은 거절한다.
#[tokio::test]
async fn file_system_routes() {
    let c = Ceph::start().await;
    c.report();
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    add_node(&c.env, "wit", "127.0.0.3:1", true, true).await;
    let id = c.create(c.ready()).await;
    let viewer = c.here(c.env.user("fs-viewer", "viewer").await);
    for (path, body) in [
        ("/ceph/mds", json!({ "node": "node1" })),
        ("/ceph/fs", json!({})),
    ] {
        let (status, _) = viewer.post(path, body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        c.env.without_feature("ceph-fs").await;
        let (status, reply) = c.admin.post(path, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{reply}");
        assert_eq!(reply["code"], "cluster_upgrading");
        c.env.with_feature("ceph-fs").await;
    }
    let (status, _) = viewer.delete("/ceph/mds/node1").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for (req, code, want) in [
        (
            json!({ "policy": { "ec": { "k": 2, "m": 1 } } }),
            "ceph_fs_policy",
            "erasure coding",
        ),
        (json!({ "name": "a/b" }), "invalid_request", ""),
        (json!({ "name": "f".repeat(60) }), "invalid_request", ""),
        (json!({ "size": 4 }), "invalid_request", "size must be"),
        (json!({ "mds": ["wit"] }), "invalid_request", "witness"),
        (json!({ "mds": ["nope"] }), "invalid_request", "not found"),
        (json!({ "mds": [] }), "invalid_request", "at least one"),
    ] {
        let (status, body) = c.admin.post("/ceph/fs", req.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{req} {body}");
        assert_eq!(body["code"], code, "{req} {body}");
        assert!(message(&body).contains(want), "{req} {body}");
    }

    let (status, body) = c.admin.post("/ceph/fs", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!((t.spec.target, t.spec.node), (id, c.env.node));
    let TaskOp::CephFsCreate {
        name, size, mds, ..
    } = &t.spec.op
    else {
        panic!("{:?}", t.spec.op);
    };
    assert_eq!((name.as_str(), *size), ("files", 2));
    let mut mds = mds.clone();
    mds.sort();
    let mut want = [c.env.node, node2];
    want.sort();
    assert_eq!(mds, want);
    let detail = c.audit_detail("POST /ceph/fs").await.unwrap();
    assert!(
        detail.starts_with("ceph fs create files size 2 mds "),
        "{detail}"
    );
    // 만드는 동안은 mon·mgr·MDS·RBD 풀·키 교체를 받지 않는다.
    for (path, body) in [
        ("/ceph/mds", json!({ "node": "node1" })),
        ("/ceph/mgrs", json!({ "node": "node2" })),
        ("/ceph/pools", json!({ "name": "vmpool" })),
        ("/ceph/keys/rotate", json!({})),
    ] {
        let (status, reply) = c.admin.post(path, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path} {reply}");
        assert_eq!(reply["code"], "ceph_busy", "{path} {reply}");
    }
}

/// 만들다 멈춘 파일 시스템: 다시 부르면 모자란 MDS를 채우고, 그만두면 마지막 MDS도 뺄 수 있다.
#[tokio::test]
async fn an_unfinished_file_system_is_filled_or_given_up() {
    let c = Ceph::start().await;
    c.report();
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    let mut status = c.ready();
    status.mds = vec![c.env.node];
    status.fs = Some("files".into());
    c.create(status).await;
    let (_, view) = c.admin.get("/ceph").await;
    assert_eq!(view["fs_made"], json!(null), "{view}");
    let (code, body) = c.admin.post("/ceph/fs", json!({})).await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    let mut t = task(&c.env.cluster, &body);
    let TaskOp::CephFsCreate { mds, .. } = &t.spec.op else {
        panic!("{:?}", t.spec.op);
    };
    assert_eq!(*mds, [node2]);
    t.status.state = orbivisor_types::task::TaskState::Failed;
    c.env
        .cluster
        .update_status::<orbivisor_types::task::TaskSpec>(t.id, &t.status)
        .await
        .unwrap();
    let (code, body) = c.admin.delete("/ceph/mds/node1").await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
}

/// 파일 시스템이 있으면 마지막 MDS는 빼지 못하고, standby가 남지 않게 되면 `force`가 있어야 한다. 파일 시스템은 하나만 만든다.
#[tokio::test]
async fn the_last_mds_cannot_be_removed_while_the_file_system_exists() {
    let c = Ceph::start().await;
    c.report();
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    let mut status = c.ready();
    status.mds = vec![c.env.node];
    status.fs = Some("files".into());
    c.create(status.clone()).await;
    let mut ceph = c.ceph().unwrap();
    ceph.spec.keys.fs = Some(orbivisor_types::ceph::CephFsKeys {
        key: "AQfs".into(),
        ..Default::default()
    });
    c.env
        .cluster
        .update_spec(
            ceph.id,
            Some(ceph.revision),
            ceph.labels.clone(),
            &ceph.spec,
        )
        .await
        .unwrap();
    let (code, view) = c.admin.get("/ceph").await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert_eq!(view["fs"], "files", "{view}");
    assert_eq!(view["fs_made"], true, "{view}");
    assert!(!view.to_string().contains("AQfs"), "{view}");

    let (code, body) = c.admin.delete("/ceph/mds/node2").await;
    assert_eq!(code, StatusCode::NOT_FOUND, "{body}");
    let (code, body) = c.admin.delete("/ceph/mds/node1?force=true").await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_mds_needed");
    let (code, body) = c
        .admin
        .post("/ceph/fs", json!({ "name": "other", "size": 2 }))
        .await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_fs_exists");
    let (code, body) = c.admin.post("/ceph/mds", json!({ "node": "node1" })).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_exists");

    status.mds.push(node2);
    c.set_status(status).await;
    let (code, body) = c.admin.delete("/ceph/mds/node2").await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_limit");
    let (code, body) = c.admin.delete("/ceph/mds/node2?force=true").await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    let t = task(&c.env.cluster, &body);
    assert_eq!((t.spec.op, t.spec.node), (TaskOp::CephMdsRemove, node2));
    assert_eq!(
        c.audit_detail("DELETE /ceph/mds/{node}").await.as_deref(),
        Some("ceph mds remove node2 (force)")
    );
}

/// 계획 194: MDS만 있는 노드도 유지보수 전에 묻는다. 이어받을 MDS가 없으면(다른 MDS 노드가 유지보수 중이어도) 묻기 전에 거절한다.
#[tokio::test]
async fn maintenance_of_a_metadata_server_node() {
    let c = Ceph::start().await;
    c.report();
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    let node3 = add_node(&c.env, "node3", "127.0.0.3:1", false, true).await;
    let mut status = c.ready();
    status.mds = vec![node2, node3];
    status.fs = Some("files".into());
    c.create(status).await;
    let mut ceph = c.ceph().unwrap();
    ceph.spec.keys.fs = Some(orbivisor_types::ceph::CephFsKeys::default());
    let labels = ceph.labels.clone();
    c.env
        .cluster
        .update_spec(ceph.id, Some(ceph.revision), labels, &ceph.spec)
        .await
        .unwrap();
    let maintain = async |node: Uuid| {
        let path = format!("/nodes/{node}/maintenance");
        c.admin.post(&path, json!({ "enabled": true })).await
    };
    let ask = "ceph --connect-timeout 10 mds ok-to-stop";
    c.fake.reply(
        ask,
        CmdOutput::fail(
            16,
            "Error EBUSY: one or more filesystems is currently degraded\n",
        ),
    );
    let (code, body) = maintain(node2).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_not_ok_to_stop");
    assert!(message(&body).contains("degraded"), "{body}");
    c.fake.reply(ask, CmdOutput::ok(""));
    let (code, body) = maintain(node2).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(c.count(&format!("{ask} node2")), 2);
    // node2가 유지보수 중이면 node3은 남은 하나다.
    let (code, body) = maintain(node3).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(
        message(&body).contains("no other metadata server"),
        "{body}"
    );
    assert_eq!(c.count(&format!("{ask} node3")), 0);
}

/// 계획 195: 게이트웨이 노드가 유지보수로 들어가면 그 S3 주소를 맡을 게이트웨이가 남아야 한다(답하지 않거나 유지보수 중이거나 꺼진 것은
/// 세지 않는다). Ceph에는 묻지 않는다.
#[tokio::test]
async fn the_last_gateway_node_warns_before_maintenance() {
    let c = Ceph::start().await;
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    let node3 = add_node(&c.env, "node3", "127.0.0.3:1", false, true).await;
    let node4 = add_node(&c.env, "node4", "127.0.0.4:1", false, false).await;
    let mut status = c.ready();
    status.rgw = vec![node2, node3, node4];
    status.rgw_down = vec![node3];
    c.create(status.clone()).await;
    let maintain = async |node: Uuid, force: bool| {
        let path = format!("/nodes/{node}/maintenance");
        let body = json!({ "enabled": true, "force": force });
        c.admin.post(&path, body).await
    };
    let refused = |(code, body): (StatusCode, Value)| {
        assert_eq!(code, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "ceph_not_ok_to_stop");
        let why = message(&body);
        assert!(why.contains("no other S3 gateway"), "{why}");
    };
    refused(maintain(node2, false).await);
    status.rgw_down.clear();
    c.set_status(status).await;
    let (code, body) = maintain(node2, false).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    refused(maintain(node3, false).await);
    let (code, body) = maintain(node3, true).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(c.fake.calls().is_empty(), "{:?}", c.fake.calls());
}

/// 계획 195: 남는 게이트웨이가 있어도 이 노드만 닿는 서브넷의 S3 주소가 있으면 멈추지 않는다.
#[tokio::test]
async fn a_gateway_node_stays_when_only_it_can_hold_an_address() {
    let c = Ceph::start().await;
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, true).await;
    let node3 = add_node(&c.env, "node3", "127.0.0.3:1", false, true).await;
    set_addresses(&c.env, node2, &["10.0.0.2/24", "10.1.0.2/24"]).await;
    set_addresses(&c.env, node3, &["10.0.0.3/24"]).await;
    with_s3(&c, vec![node2, node3], &["10.0.0.50/24", "10.1.0.50/24"]).await;
    let maintain = async |node: Uuid| {
        let path = format!("/nodes/{node}/maintenance");
        c.admin.post(&path, json!({ "enabled": true })).await
    };
    let (code, body) = maintain(node2).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(message(&body).contains("subnet of 10.1.0.50/24"), "{body}");
    // node3이 쥘 수 있는 주소는 node2도 쥔다.
    let (code, body) = maintain(node3).await;
    assert_eq!(code, StatusCode::OK, "{body}");
}

/// 계획 195: 차례 재시작은 게이트웨이도 다시 켜므로 그 노드도 켜져 있어야 한다.
#[tokio::test]
async fn a_rolling_restart_needs_the_gateway_nodes_online() {
    let c = Ceph::start().await;
    c.report();
    let node2 = add_node(&c.env, "node2", "127.0.0.2:1", false, false).await;
    let mut status = c.ready();
    status.rgw = vec![node2];
    c.create(status).await;
    let (code, body) = c.admin.post("/ceph/restart", json!({})).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "node_offline");
}

/// 노드가 보고한 주소를 `addresses`로 한다.
async fn set_addresses(env: &Env, node: Uuid, addresses: &[&str]) {
    let interface =
        json!({ "name": "eth0", "kind": "ethernet", "state": "up", "addresses": addresses });
    let mut status = env.cluster.get::<NodeSpec>(node).unwrap().unwrap().status;
    status.interfaces = vec![serde_json::from_value(interface).unwrap()];
    let write = env.cluster.update_status::<NodeSpec>(node, &status);
    write.await.unwrap();
}

/// 만든 Task를 끝낸다(실행기는 멈춰 있다).
async fn finish(env: &Env, body: &Value) {
    let mut t = task(&env.cluster, body);
    t.status.state = orbivisor_types::task::TaskState::Succeeded;
    let write = env.cluster.update_status::<TaskSpec>(t.id, &t.status);
    write.await.unwrap();
}

const BUCKETS: &str = "radosgw-admin bucket list";

/// S3를 켠 클러스터(게이트웨이 노드 `rgw`)
async fn with_s3(c: &Ceph, rgw: Vec<Uuid>, addresses: &[&str]) -> Uuid {
    for (command, out) in [
        (
            "ceph --connect-timeout 10 osd pool ls detail",
            r#"[{"pool_name":".rgw.root","size":2,"application_metadata":{"rgw":{}}}]"#,
        ),
        (
            "radosgw-admin realm list",
            r#"{"default_info":"","realms":["orbivisor"]}"#,
        ),
        (
            "radosgw-admin zonegroup list",
            r#"{"default_info":"","zonegroups":["orbivisor"]}"#,
        ),
        (
            "radosgw-admin zone list",
            r#"{"default_info":"","zones":["s3"]}"#,
        ),
    ] {
        c.fake.reply(command, CmdOutput::ok(out));
    }
    let mut status = c.ready();
    status.rgw = rgw;
    let id = c.create(status).await;
    let ceph = c.ceph().unwrap();
    let mut spec = ceph.spec;
    let s3 = json!({ "host": "s3.example.com", "addresses": addresses });
    spec.s3 = Some(serde_json::from_value(s3).unwrap());
    let write = c.env.cluster.update_spec(id, None, ceph.labels, &spec);
    write.await.unwrap();
    id
}

/// 계획 195: S3 켜기 — 관리자만, 모든 노드가 알 때만. 관리 API나 노드의 이름·주소를 쓰지 못하고, 주소마다 그것을 쥘 게이트웨이 노드가
/// 있어야 한다.
#[tokio::test]
async fn s3_is_enabled_on_two_nodes_that_can_hold_its_addresses() {
    let c = Ceph::start().await;
    c.report();
    let (me, env) = (c.env.node, &c.env);
    let node2 = add_node(env, "node2", "127.0.0.2:1", false, true).await;
    let node3 = add_node(env, "node3.corp.example", "10.0.0.13:1", false, true).await;
    add_node(env, "wit", "127.0.0.4:1", true, true).await;
    set_addresses(env, me, &["10.0.0.11/24"]).await;
    set_addresses(env, node2, &["10.0.0.12/24", "10.0.0.200/24"]).await;
    set_addresses(env, node3, &["10.9.0.13/24"]).await;
    let vip = orbivisor_types::vip::VipHolderSpec { node: node2 };
    let vip: orbivisor_types::vip::VipHolder = Resource::new("10.0.0.201", vip);
    env.cluster.create(&vip).await.unwrap();
    let names = json!({
        "api_names": ["opl.api.example"], "web_origins": ["https://ui.web.example:8443"],
    });
    let (code, body) = c.admin.patch("/settings", names, None).await;
    assert_eq!(code, StatusCode::OK, "{body}");

    let host = |host: &str| json!({ "s3": { "host": host } });
    let ok = json!({ "s3": { "host": "s3.example.com", "addresses": ["10.0.0.50/24"] } });
    let viewer = c.here(env.user("s3-viewer", "viewer").await);
    let routes = [
        ("POST", "/ceph/s3", ok.clone()),
        ("PATCH", "/ceph/s3", json!({ "port": 8443 })),
        ("DELETE", "/ceph/s3", Value::Null),
        ("POST", "/ceph/rgw", json!({ "node": "node1" })),
        ("DELETE", "/ceph/rgw/node1", Value::Null),
    ];
    let call = async |client: &Client, (method, path, body): (&str, &str, Value)| match method {
        "POST" => client.post(path, body).await,
        "PATCH" => client.patch(path, body, None).await,
        _ => client.delete(path).await,
    };
    for route in &routes {
        let (code, body) = call(&viewer, route.clone()).await;
        assert_eq!(code, StatusCode::FORBIDDEN, "{route:?} {body}");
        // 옛 노드가 있으면 Ceph를 찾기 전에 거절한다.
        env.without_feature("ceph-s3").await;
        let (code, body) = call(&c.admin, route.clone()).await;
        assert_eq!(code, StatusCode::CONFLICT, "{route:?} {body}");
        assert_eq!(body["code"], "cluster_upgrading");
        env.with_feature("ceph-s3").await;
    }
    let id = c.create(c.ready()).await;
    let (code, _) = c.admin.get("/ceph/s3").await;
    assert_eq!(code, StatusCode::NOT_FOUND);

    let at = |address: &str| json!({ "s3": { "host": "s3.example.com", "addresses": [address] } });
    let on = |nodes: Value| json!({ "s3": { "host": "s3.example.com" }, "nodes": nodes });
    let mut on3 = ok.clone();
    on3["nodes"] = json!(["node3.corp.example"]);
    let mut size = host("s3.example.com");
    size["size"] = json!(4);
    let mut cert = host("s3.example.com");
    cert["s3"]["certificate"] = json!({ "uploaded": Uuid::nil() });
    for (req, code, want) in [
        (host("s3"), "invalid_s3", "DNS name"),
        // 이 이름의 인증서는 `*.host`도 가지므로 그 아래의 이름까지 관리 API와 겹친다.
        (host("opl.api.example"), "invalid_s3", "opl.api.example"),
        (host("api.example"), "invalid_s3", "opl.api.example"),
        (host("web.example"), "invalid_s3", "ui.web.example"),
        (host("corp.example"), "invalid_s3", "node3.corp.example"),
        (at("10.0.0.12/24"), "invalid_s3", "node2"),
        (at("10.0.0.13/24"), "invalid_s3", "node3"),
        (at("10.0.0.200/24"), "invalid_s3", "node2"),
        (at("10.0.0.201/24"), "invalid_s3", "management"),
        (at("10.5.0.50/24"), "invalid_s3", "10.5.0.50"),
        (on3, "invalid_s3", "node3"),
        (on(json!([])), "invalid_s3", "at least one"),
        (on(json!(["wit"])), "invalid_request", "witness"),
        (size, "invalid_request", "size must be"),
        (cert, "invalid_s3", "not found"),
    ] {
        let (status, body) = c.admin.post("/ceph/s3", req.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{req} {body}");
        assert_eq!(body["code"], code, "{req} {body}");
        assert!(message(&body).contains(want), "{req} {body}");
    }

    let (code, body) = c.admin.post("/ceph/s3", ok.clone()).await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    let t = task(&env.cluster, &body);
    assert_eq!((t.spec.target, t.spec.node), (id, me));
    let TaskOp::CephS3Enable {
        s3, size, nodes, ..
    } = &t.spec.op
    else {
        panic!("{:?}", t.spec.op);
    };
    assert_eq!((s3.host.as_str(), *size), ("s3.example.com", 2));
    // node3은 10.0.0.50의 서브넷에 없다.
    let sorted = |mut v: Vec<Uuid>| {
        v.sort();
        v
    };
    assert_eq!(sorted(nodes.clone()), sorted(vec![me, node2]));
    let detail = c.audit_detail("POST /ceph/s3").await.unwrap();
    assert!(
        detail.starts_with("ceph s3 enable s3.example.com addresses 10.0.0.50/24 size 2 nodes "),
        "{detail}"
    );
    // RBD 키를 좁히는 동안은 풀 만들기와 키 교체도 받지 않는다.
    for (path, body) in [
        ("/ceph/s3", ok),
        ("/ceph/mds", json!({ "node": "node1" })),
        ("/ceph/pools", json!({ "name": "vmpool" })),
        ("/ceph/keys/rotate", json!({})),
        ("/ceph/fs", json!({})),
    ] {
        let (code, reply) = c.admin.post(path, body).await;
        assert_eq!(code, StatusCode::CONFLICT, "{path} {reply}");
        assert_eq!(reply["code"], "ceph_busy", "{path} {reply}");
    }
    finish(env, &body).await;
    // 거꾸로도 그렇다.
    let (code, body) = c.admin.post("/ceph/keys/rotate", json!({})).await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    let (code, body) = c.admin.post("/ceph/s3", host("s3.example.com")).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_busy");
}

/// 계획 195: S3를 보고 고친다. 준 것만 바뀌고, 인증서는 S3용으로 받은 것만 붙는다.
#[tokio::test]
async fn s3_settings_are_shown_and_changed() {
    use orbivisor_types::acme::CertificateSpec;
    use orbivisor_types::s3::CephS3;
    let c = Ceph::start().await;
    let (me, env) = (c.env.node, &c.env);
    let node2 = add_node(env, "node2", "127.0.0.2:1", false, true).await;
    // S3 주소는 붙은 노드의 주소로도 보고된다.
    set_addresses(env, me, &["10.0.0.11/24", "10.0.0.50/24"]).await;
    set_addresses(env, node2, &["10.0.0.12/24"]).await;
    let id = with_s3(&c, vec![me, node2], &["10.0.0.50/24", "10.0.0.51/24"]).await;
    for (ip, node) in [("10.0.0.50", me), ("10.0.0.51", node2)] {
        let holder = orbivisor_types::vip::VipHolderSpec { node };
        let holder: orbivisor_types::vip::VipHolder = Resource::new(ip, holder);
        env.cluster.create(&holder).await.unwrap();
    }
    let mut status = c.ceph().unwrap().status;
    status.rgw_down = vec![node2];
    c.set_status(status).await;
    let (code, view) = c.admin.get("/ceph/s3").await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert_eq!(view["settings"]["host"], "s3.example.com");
    assert_eq!(
        view["gateways"],
        json!([{ "node": me, "name": "node1", "state": "ok" },
            { "node": node2, "name": "node2", "state": "silent" }])
    );
    assert_eq!(
        view["addresses"],
        json!([{ "address": "10.0.0.50/24", "node": "node1" }, { "address": "10.0.0.51/24" }])
    );
    let names = json!([
        "s3.example.com",
        "*.s3.example.com",
        "10.0.0.50",
        "10.0.0.51"
    ]);
    assert_eq!(view["certificate"], json!({ "names": names }));

    let change = async |body: Value| c.admin.patch("/ceph/s3", body, None).await;
    let set = async |body: Value| -> CephS3 {
        let (code, reply) = change(body.clone()).await;
        assert_eq!(code, StatusCode::ACCEPTED, "{body} {reply}");
        let t = task(&env.cluster, &reply);
        assert_eq!((t.spec.target, t.spec.node), (id, me));
        finish(env, &reply).await;
        let TaskOp::CephS3Set { s3 } = t.spec.op else {
            panic!("{:?}", t.spec.op);
        };
        s3
    };
    let s3 = set(json!({ "port": 8443 })).await;
    assert_eq!((s3.port, s3.addresses.len()), (8443, 2));
    let detail = c.audit_detail("PATCH /ceph/s3").await.unwrap();
    assert_eq!(detail, "ceph s3 set port 8443");
    // 있던 주소는 노드의 주소여도 S3의 것이다.
    let s3 = set(json!({ "addresses": ["10.0.0.50/24"] })).await;
    assert_eq!((s3.port, s3.addresses.len()), (443, 1));
    for body in [json!({}), json!({ "addresses": ["10.5.0.50/24"] })] {
        let (code, reply) = change(body.clone()).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{body} {reply}");
    }

    let acme = async |name: &str, host: &str, install: &str, issued: bool| {
        let spec = json!({ "account": "le", "names": [host], "install": install,
            "scope": { "kind": "shared" }, "challenge": { "kind": "http01" } });
        let spec: CertificateSpec = serde_json::from_value(spec).unwrap();
        let mut cert: orbivisor_types::acme::Certificate = Resource::new(name, spec);
        if issued {
            let (chain_pem, _) = common::acme::TestCa::new("LE").issue(&[host]);
            let shared = json!({ "serial": "1", "not_before": 0, "not_after": 4_000_000_000_i64,
                "names": [host], "chain_pem": chain_pem, "renew_at": 0 });
            cert.status.shared = Some(serde_json::from_value(shared).unwrap());
        }
        env.cluster.create(&cert).await.unwrap();
        json!({ "certificate": { "acme": cert.id } })
    };
    for (cert, want) in [
        (
            acme("lb", "s3.example.com", "load_balancer", true).await,
            "install",
        ),
        (
            acme("new", "s3.example.com", "s3", false).await,
            "not been issued",
        ),
        (
            acme("other", "other.example.com", "s3", true).await,
            "s3.example.com",
        ),
    ] {
        let (code, body) = change(cert).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{want} {body}");
        assert_eq!(body["code"], "invalid_s3", "{want} {body}");
        assert!(message(&body).contains(want), "{want} {body}");
    }
    // 관리 API의 이름까지 증명하는 인증서는 받지 않는다: 게이트웨이가 그 키를 쥔다.
    let names = json!({ "api_names": ["opl.example.com"] });
    let (code, body) = c.admin.patch("/settings", names, None).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let (code, body) = change(acme("wild", "*.example.com", "s3", true).await).await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
    assert!(message(&body).contains("opl.example.com"), "{body}");
    let good = acme("good", "s3.example.com", "s3", true).await;
    let s3 = set(good.clone()).await;
    assert_eq!(
        serde_json::to_value(s3.certificate).unwrap(),
        good["certificate"]
    );
    // 붙인 뒤의 보기에는 그 인증서의 이름과 만료가 있다.
    let ceph = c.ceph().unwrap();
    let mut spec = ceph.spec;
    spec.s3.as_mut().unwrap().certificate = s3.certificate;
    let write = env.cluster.update_spec(id, None, ceph.labels, &spec);
    write.await.unwrap();
    let (_, view) = c.admin.get("/ceph/s3").await;
    assert_eq!(
        view["certificate"],
        json!({ "name": "good", "names": ["s3.example.com"], "not_after": 4_000_000_000_i64 })
    );
    // S3가 쓰는 인증서는 S3의 이름이 없거나 관리 API의 이름이 든 것으로 바꾸지 못한다.
    common::acme::seed_account(&env.cluster, "le", "https://127.0.0.1:1/dir").await;
    for node in [me, node2] {
        common::acme::add_feature(&env.cluster, node, orbivisor_types::node::HTTP01).await;
    }
    for (names, want) in [
        (json!(["other.example.com"]), "not for s3.example.com"),
        (
            json!(["s3.example.com", "opl.example.com"]),
            "opl.example.com",
        ),
    ] {
        let patch = json!({ "names": names });
        let (code, body) = c.admin.patch("/certificates/good", patch, None).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
        assert!(message(&body).contains(want), "{body}");
    }
    // `null`이면 클러스터 CA로 돌아가고, 주지 않으면 그대로다.
    let back = set(json!({ "certificate": null })).await;
    assert_eq!(back.certificate, None);
    let kept = set(json!({ "port": 443 })).await;
    assert_eq!(kept.certificate, s3.certificate);
}

/// 계획 195: 버킷이 있으면 마지막 게이트웨이를 빼거나 S3를 끄지 못한다. 하나 아래로 남게 되는 것은 `force`가 있어야 한다.
#[tokio::test]
async fn s3_with_buckets_keeps_its_last_gateway() {
    let c = Ceph::start().await;
    let (me, env) = (c.env.node, &c.env);
    let node2 = add_node(env, "node2", "127.0.0.2:1", false, true).await;
    let node3 = add_node(env, "node3", "127.0.0.3:1", false, true).await;
    set_addresses(env, me, &["10.0.0.11/24"]).await;
    set_addresses(env, node2, &["10.0.0.12/24"]).await;
    set_addresses(env, node3, &["10.9.0.13/24"]).await;
    with_s3(&c, vec![me], &["10.0.0.50/24"]).await;
    c.fake.reply(BUCKETS, CmdOutput::ok(r#"["photos"]"#));

    let add = async |node: &str| c.admin.post("/ceph/rgw", json!({ "node": node })).await;
    let refused = |(code, body): (StatusCode, Value), want: &str| {
        assert_eq!(code, StatusCode::CONFLICT, "{want} {body}");
        assert_eq!(body["code"], want, "{body}");
    };
    let (code, body) = add("node3").await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "invalid_s3");
    refused(add("node1").await, "ceph_exists");
    // 답하지 않는 게이트웨이(만들다 만 것)는 다시 맞춘다.
    let mut status = c.ceph().unwrap().status;
    status.rgw_down = vec![me];
    c.set_status(status.clone()).await;
    let (code, body) = add("node1").await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    finish(env, &body).await;
    status.rgw_down.clear();
    c.set_status(status).await;
    let (code, body) = add("node2").await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    let t = task(&env.cluster, &body);
    assert_eq!((t.spec.op, t.spec.node), (TaskOp::CephRgwAdd, node2));
    finish(env, &body).await;

    let last = c.admin.delete("/ceph/rgw/node1?force=true").await;
    refused(last, "ceph_s3_buckets");
    refused(c.admin.delete("/ceph/s3").await, "ceph_s3_buckets");
    let (code, body) = c.admin.delete("/ceph/rgw/node2").await;
    assert_eq!(code, StatusCode::NOT_FOUND, "{body}");

    // 버킷이 없으면 끌 수 있고, 마지막 게이트웨이는 `force`로 뺀다.
    c.fake.reply(BUCKETS, CmdOutput::ok("[]"));
    refused(c.admin.delete("/ceph/rgw/node1").await, "ceph_limit");
    let (code, body) = c.admin.delete("/ceph/s3").await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    assert_eq!(task(&env.cluster, &body).spec.op, TaskOp::CephS3Disable);
    let rotate = c.admin.post("/ceph/keys/rotate", json!({})).await;
    refused(rotate, "ceph_busy");
    finish(env, &body).await;

    let mut status = c.ceph().unwrap().status;
    status.rgw = vec![me, node2];
    c.set_status(status.clone()).await;
    let one = c.admin.delete("/ceph/rgw/node2").await;
    assert!(message(&one.1).contains("node1"), "{}", one.1);
    refused(one, "ceph_limit");
    // 꺼진 게이트웨이가 있으면 설정을 맞추거나 끌 수 없다.
    let mut off = env.cluster.get::<NodeSpec>(node2).unwrap().unwrap().status;
    off.online = false;
    let write = env.cluster.update_status::<NodeSpec>(node2, &off);
    write.await.unwrap();
    let set = c
        .admin
        .patch("/ceph/s3", json!({ "port": 8443 }), None)
        .await;
    refused(set, "node_offline");
    refused(c.admin.delete("/ceph/s3").await, "node_offline");
    let (code, body) = c.admin.delete("/ceph/rgw/node1?force=true").await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    assert_eq!(task(&env.cluster, &body).spec.op, TaskOp::CephRgwRemove);
    let detail = c.audit_detail("DELETE /ceph/rgw/{node}").await;
    assert_eq!(detail.as_deref(), Some("ceph rgw remove node1 (force)"));
}

/// 계획 195: S3의 이름 아래를 API 이름으로 쓰지 못한다(게이트웨이의 `*.host` 인증서로 API를 흉내 낼 수 있다).
#[tokio::test]
async fn an_api_name_under_the_s3_host_is_refused() {
    let c = Ceph::start().await;
    with_s3(&c, vec![c.env.node], &[]).await;
    for names in [
        json!({ "api_names": ["opl.s3.example.com"] }),
        json!({ "web_origins": ["https://s3.example.com:8006"] }),
    ] {
        let (code, body) = c.admin.patch("/settings", names, None).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
        assert!(message(&body).contains("S3"), "{body}");
    }
    let names = json!({ "api_names": ["opl.example.com"] });
    let (code, body) = c.admin.patch("/settings", names, None).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    // 관리 API에 붙일 인증서의 이름도 그렇다.
    let cert = |host: &str| {
        json!({ "name": "api", "account": "le", "names": [host], "install": "api",
            "scope": { "kind": "shared" }, "challenge": { "kind": "http01" } })
    };
    let (code, body) = c
        .admin
        .post("/certificates", cert("opl.s3.example.com"))
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
    assert!(message(&body).contains("S3"), "{body}");
    let (_, body) = c.admin.post("/certificates", cert("opl.example.com")).await;
    assert!(message(&body).contains("acme-account"), "{body}");
}

/// 계획 194: 상태에 파일 시스템의 MDS와 사용량이 있다. 파일 시스템이 없으면 `ceph fs status`를 부르지 않는다.
#[tokio::test]
async fn the_status_includes_the_file_system() {
    let c = Ceph::start().await;
    c.report();
    let fs_status = "ceph --connect-timeout 10 fs status files";
    c.fake.reply(
        fs_status,
        CmdOutput::ok(include_bytes!(
            "../../orbivisor-driver/src/ceph/fixtures/fs-status.json"
        )),
    );
    let mut status = c.ready();
    c.create(status.clone()).await;
    let (code, body) = c.admin.get("/ceph/status?refresh=true").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body.get("fs"), None, "{body}");
    assert_eq!(c.count(fs_status), 0);
    status.fs = Some("files".into());
    c.set_status(status).await;
    let mut ceph = c.ceph().unwrap();
    ceph.spec.keys.fs = Some(orbivisor_types::ceph::CephFsKeys::default());
    let labels = ceph.labels.clone();
    c.env
        .cluster
        .update_spec(ceph.id, Some(ceph.revision), labels, &ceph.spec)
        .await
        .unwrap();
    let (code, body) = c.admin.get("/ceph/status?refresh=true").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["fs"]["active"], "b", "{body}");
    assert_eq!(body["fs"]["standby"], json!(["a"]), "{body}");
}
