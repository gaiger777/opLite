//! 지표 읽기 API(한 노드): `GET /metrics/nodes`·`/nodes/{key}/metrics`·`/vms/{key}/metrics`의 응답,
//! `since`, 지표 소스가 없는 노드(`unsupported`·409), 위트니스·멤버가 아닌 노드, 권한과 404·400.
//! 다른 노드에서 읽기는 `two_nodes.rs`가 본다.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use common::{ADMIN_PASSWORD, Client, Env, WAIT, login_at, vm_request};
use orbivisor_api::{Action, AppState, Authorizer, Principal};
use orbivisor_peer::{MetricsReply, MetricsSource};
use orbivisor_types::metrics::{
    MetricsQuery, MetricsScope, NodeSample, NodeSeries, VmSample, VmSeries,
};
use orbivisor_types::node::{NodeSpec, NodeStatus};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{Volume, VolumeSpec};
use orbivisor_types::vm::{VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::json;
use uuid::Uuid;

/// 점은 `t` 1000·2000. `Vm`은 어떤 VM이든 그 VM의 점으로 돌려준다.
struct FakeMetrics {
    node: Uuid,
    /// VM마다 CPU % (없으면 50). 값 정렬 시험이 VM마다 다른 값을 준다.
    cpu: Arc<Mutex<HashMap<Uuid, f64>>>,
}

impl FakeMetrics {
    fn vm_sample(&self, id: Uuid, t: i64) -> VmSample {
        let mut s = vm_sample(t);
        if let Some(cpu) = self.cpu.lock().unwrap().get(&id) {
            s.cpu = Some(*cpu);
        }
        s
    }
}

impl MetricsSource for FakeMetrics {
    fn read(&self, q: &MetricsQuery) -> MetricsReply {
        let times = || {
            [1_000, 2_000]
                .into_iter()
                .filter(|t| q.since.is_none_or(|since| *t > since))
        };
        match q.scope {
            MetricsScope::Nodes => MetricsReply {
                node: Some(NodeSeries {
                    node: self.node,
                    samples: times().map(node_sample).collect(),
                }),
                vms: vec![],
            },
            MetricsScope::Vm { id } => MetricsReply {
                node: None,
                vms: vec![VmSeries {
                    vm: id,
                    node: self.node,
                    samples: times().map(|t| self.vm_sample(id, t)).collect(),
                }],
            },
            MetricsScope::Vms { ref ids, last } => MetricsReply {
                node: None,
                vms: ids
                    .iter()
                    .map(|id| {
                        let mut samples: Vec<VmSample> =
                            times().map(|t| self.vm_sample(*id, t)).collect();
                        samples.drain(..samples.len().saturating_sub(last as usize));
                        VmSeries {
                            vm: *id,
                            node: self.node,
                            samples,
                        }
                    })
                    .collect(),
            },
        }
    }
}

fn node_sample(t: i64) -> NodeSample {
    NodeSample {
        t,
        cpu: Some(25.0),
        mem_used_mib: Some(1024),
        mem_total_mib: Some(8192),
        disk_read_bps: None,
        disk_write_bps: None,
        net_rx_bps: Some(10.0),
        net_tx_bps: Some(20.0),
        fs_used_mib: Some(1),
        fs_total_mib: Some(2),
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
    }
}

fn vm_sample(t: i64) -> VmSample {
    VmSample {
        t,
        cpu: Some(50.0),
        mem_rss_mib: Some(300),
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
    }
}

/// 모든 것을 거부하는 권한 검사
struct DenyAll;

impl Authorizer for DenyAll {
    fn check(&self, _: &Principal, _: Action, _: Kind) -> bool {
        false
    }
}

/// 같은 노드의 API를 `tweak`한 상태로 하나 더 띄우고 그 주소를 돌려준다.
async fn serve(env: &Env, tweak: impl FnOnce(&mut AppState)) -> String {
    let hv: Arc<dyn orbivisor_driver::Hypervisor> = env.hv.clone();
    let mut state = AppState::new(
        env.cluster.clone(),
        env.node,
        hv,
        env.dir.path().join("uploads2"),
    );
    tweak(&mut state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = orbivisor_api::router(Arc::new(state));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

async fn with_metrics(env: &Env) -> String {
    with_vm_cpu(env, Default::default()).await
}

/// `with_metrics`에 VM마다 CPU %를 바꿀 수 있는 표를 둔다.
async fn with_vm_cpu(env: &Env, cpu: Arc<Mutex<HashMap<Uuid, f64>>>) -> String {
    let source = Arc::new(FakeMetrics {
        node: env.node,
        cpu,
    });
    serve(env, |s| s.metrics = Some(source)).await
}

/// 이름이 `name`인 Node 리소스를 클러스터 멤버로 두지 않고 만든다.
async fn add_node(env: &Env, name: &str, witness: bool) {
    let r: Resource<NodeSpec, NodeStatus> = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness,
            roles: None,
            gpu: None,
        },
    );
    env.cluster.create(&r).await.unwrap();
}

fn times(samples: &serde_json::Value) -> Vec<i64> {
    samples
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["t"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
async fn a_viewer_reads_node_metrics() {
    let env = Env::start().await;
    let base = with_metrics(&env).await;
    env.user("vera", "viewer").await;
    let viewer = login_at(&base, "vera", "password-1").await;

    let (status, body) = viewer.get("/metrics/nodes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["unreachable"], json!([]));
    assert_eq!(body["unsupported"], json!([]));
    let nodes = body["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "{body:#}");
    assert_eq!(nodes[0]["node"], json!(env.node));
    assert_eq!(times(&nodes[0]["samples"]), [1_000, 2_000]);
    assert_eq!(nodes[0]["samples"][0]["cpu"], 25.0);
    assert_eq!(
        nodes[0]["samples"][0]["disk_read_bps"],
        serde_json::Value::Null
    );
    let (_, body) = viewer.get("/metrics/nodes?since=1000").await;
    assert_eq!(times(&body["nodes"][0]["samples"]), [2_000]);

    // 노드 하나: 이름이나 id로
    let (status, body) = viewer.get("/nodes/node1/metrics?since=1000").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["node"], json!(env.node));
    assert_eq!(times(&body["samples"]), [2_000]);
    let (status, body) = viewer.get(&format!("/nodes/{}/metrics", env.node)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(times(&body["samples"]), [1_000, 2_000]);
}

#[tokio::test]
async fn vm_metrics_are_read_by_vm_key() {
    let env = Env::start().await;
    let base = with_metrics(&env).await;
    let admin = login_at(&base, "admin", ADMIN_PASSWORD).await;
    let (status, vm) = admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");

    let (status, body) = admin.get("/vms/web/metrics").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["vm"], vm["id"]);
    assert_eq!(times(&body["samples"]), [1_000, 2_000]);
    assert_eq!(body["samples"][0]["mem_rss_mib"], 300);
    assert_eq!(body["unreachable"], json!([]));
    assert_eq!(body["unsupported"], json!([]));
    let id = vm["id"].as_str().unwrap();
    let (status, body) = admin.get(&format!("/vms/{id}/metrics?since=1000")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(times(&body["samples"]), [2_000]);
}

#[tokio::test]
async fn a_node_without_metrics_is_unsupported() {
    // 기본 Env의 API에는 지표 소스가 없다(옛 노드처럼).
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin.get("/metrics/nodes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["nodes"], json!([]));
    assert_eq!(body["unsupported"], json!(["node1"]));
    assert_eq!(body["unreachable"], json!([]));

    let (status, body) = admin.get("/nodes/node1/metrics").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    assert_eq!(
        body["message"],
        "node \"node1\" does not report metrics yet"
    );

    admin.post("/vms", vm_request("web")).await;
    let (status, body) = admin.get("/vms/web/metrics").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["samples"], json!([]));
    assert_eq!(body["unsupported"], json!(["node1"]));
}

#[tokio::test]
async fn witness_and_non_member_nodes_are_not_read() {
    let env = Env::start().await;
    let base = with_metrics(&env).await;
    let admin = login_at(&base, "admin", ADMIN_PASSWORD).await;
    add_node(&env, "w1", true).await;
    add_node(&env, "ghost", false).await;

    let (status, body) = admin.get("/nodes/w1/metrics").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "node_unavailable");
    assert_eq!(
        body["message"],
        "node \"w1\" is a witness node and runs no workloads"
    );
    let (status, body) = admin.get("/nodes/ghost/metrics").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "node_unreachable");
    assert_eq!(
        body["message"],
        "node \"ghost\" did not answer: not a cluster member"
    );
    // 목록은 클러스터 멤버만 묻는다.
    let (_, body) = admin.get("/metrics/nodes").await;
    assert_eq!(body["nodes"].as_array().unwrap().len(), 1, "{body:#}");
    assert_eq!(body["unreachable"], json!([]));
}

#[tokio::test]
async fn bad_requests_and_missing_resources_are_rejected() {
    let env = Env::start().await;
    let base = with_metrics(&env).await;
    let admin = login_at(&base, "admin", ADMIN_PASSWORD).await;
    for path in [
        "/metrics/nodes?since=yesterday",
        "/nodes/node1/metrics?since=1.5",
        "/vms/web/metrics?since=x",
        "/metrics/nodes?until=5",
    ] {
        let (status, body) = admin.get(path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
        assert_eq!(body["code"], "invalid_request", "{path}");
    }
    for path in ["/nodes/nope/metrics", "/vms/nope/metrics"] {
        let (status, body) = admin.get(path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        assert_eq!(body["code"], "not_found", "{path}");
    }

    // 로그인하지 않으면 401, 권한이 없으면 403
    let (status, _) = env.anonymous().get("/metrics/nodes").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let denied = serve(&env, |s| s.authorizer = Arc::new(DenyAll)).await;
    let admin = login_at(&denied, "admin", ADMIN_PASSWORD).await;
    // 플러그인은 루트 확인만 정한다(VM 지표는 폴더·grant 색인을 따른다, 계획 62 — 노드 지표도 계획 101부터 호스트 폴더를 따른다).
    for path in ["/metrics/nodes"] {
        let (status, body) = admin.get(path).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
    }
}

// ---- VM 사용 목록(계획 80-4) ----

/// VM `name`의 상태가 `running`이 될 때까지 기다린다.
async fn wait_running(client: &Client, name: &str) {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let (_, vm) = client.get(&format!("/vms/{name}")).await;
        if vm["status"]["phase"] == "running" {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "{vm}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// 응답 VM 이름들(응답 순서)
fn usage_names(body: &serde_json::Value) -> Vec<String> {
    body["vms"]
        .as_array()
        .unwrap_or_else(|| panic!("{body}"))
        .iter()
        .map(|v| v["name"].as_str().unwrap().to_string())
        .collect()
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

/// 꺼진 VM `name`(vCPU 2×2, 메모리 2 GiB, 볼륨 `disk-<name>` 10 GiB·`data-<name>` 5 GiB)을 저장소에 직접 만든다.
async fn stopped_vm_with_disks(env: &Env, name: &str) {
    let mut disks = Vec::new();
    for (vol, gib) in [(format!("disk-{name}"), 10u64), (format!("data-{name}"), 5)] {
        let volume: Volume = Resource::new(
            &vol,
            VolumeSpec {
                shared: false,
                encryption: None,
                pool: "nowhere".into(),
                size_bytes: gib << 30,
                format: ImageFormat::Qcow2,
                content: Default::default(),
                base: None,
                replica_of: None,
            },
        );
        env.cluster.create(&volume).await.unwrap();
        disks.push(json!({ "volume": vol, "bus": "virtio-blk" }));
    }
    let mut spec: VmSpec = serde_json::from_value(vm_request(name)["spec"].clone()).unwrap();
    spec.cpu.sockets = 2;
    spec.cpu.cores = 2;
    spec.memory_mib = 2048;
    spec.disks = serde_json::from_value(json!(disks)).unwrap();
    let vm: orbivisor_types::vm::Vm = Resource::new(name, spec);
    env.cluster.create(&vm).await.unwrap();
}

/// 할당은 스펙의 고정 값(vCPU·메모리·디스크 볼륨 크기 합), 사용은 도는 VM만 이 노드에서 읽은 점이다. 꺼진 VM은 `stopped`에
/// 점이 없다. 정렬·자르기·`vms`·`since`.
#[tokio::test]
async fn vm_usage_lists_allocation_and_recent_usage() {
    let env = Env::start().await;
    let base = with_metrics(&env).await;
    let admin = login_at(&base, "admin", ADMIN_PASSWORD).await;
    let (status, web) = admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{web}");
    stopped_vm_with_disks(&env, "db").await;
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    wait_running(&admin, "web").await;

    let (status, body) = admin.get("/metrics/vms").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(usage_names(&body), ["db", "web"]);
    assert_eq!(body["total"], 2);
    assert_eq!(body["unreachable"], json!([]));
    assert_eq!(body["unsupported"], json!([]));
    let db = usage_row(&body, "db");
    assert_eq!(db["usage"], "stopped");
    assert_eq!(db["phase"], "stopped");
    assert_eq!(
        db["alloc"],
        json!({ "vcpus": 4, "memory_mib": 2048, "disk_bytes": 15u64 << 30 })
    );
    assert_eq!(db["samples"], json!([]));
    let row = usage_row(&body, "web");
    assert_eq!(row["vm"], web["id"]);
    assert_eq!(row["usage"], "ok");
    assert_eq!(row["phase"], "running");
    assert_eq!(row["node"], json!(env.node));
    assert_eq!(
        row["alloc"],
        json!({ "vcpus": 1, "memory_mib": 256, "disk_bytes": 0 })
    );
    assert_eq!(times(&row["samples"]), [1_000, 2_000]);
    assert_eq!(row["samples"][1]["cpu"], 50.0);
    let (_, body) = admin.get("/metrics/vms?since=1000").await;
    assert_eq!(times(&usage_row(&body, "web")["samples"]), [2_000]);

    // 값 정렬: 사용 값이 있는 VM이 먼저, 자른 뒤에도 `total`은 자르기 전 수
    let (status, body) = admin.get("/metrics/vms?sort=cpu&limit=1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(usage_names(&body), ["web"]);
    assert_eq!(body["total"], 2);
    assert_eq!(times(&body["vms"][0]["samples"]), [1_000, 2_000]);
    let (_, body) = admin.get("/metrics/vms?sort=memory").await;
    assert_eq!(usage_names(&body), ["web", "db"]);
    let (_, body) = admin.get("/metrics/vms?limit=1").await;
    assert_eq!(usage_names(&body), ["db"]);

    // 이름이나 id로 고르기. 없는 VM은 빠진다.
    let id = web["id"].as_str().unwrap();
    let (_, body) = admin.get(&format!("/metrics/vms?vms={id},nope")).await;
    assert_eq!(usage_names(&body), ["web"]);
    assert_eq!(body["total"], 1);
    let (_, body) = admin.get("/metrics/vms?vms=db").await;
    assert_eq!(usage_names(&body), ["db"]);

    // 잘못된 조건은 400
    let many = vec!["x"; 201].join(",");
    for path in [
        "/metrics/vms?limit=0".to_string(),
        "/metrics/vms?limit=101".into(),
        "/metrics/vms?sort=size".into(),
        "/metrics/vms?since=x".into(),
        "/metrics/vms?until=5".into(),
        format!("/metrics/vms?vms={many}"),
    ] {
        let (status, body) = admin.get(&path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
        assert_eq!(body["code"], "invalid_request", "{path}");
    }
    let (status, _) = env.anonymous().get("/metrics/vms").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// 값 정렬의 순위는 `since`와 상관없이 VM마다 가장 최근 점으로 매긴다: `since`가 모든 점보다 뒤여도(브라우저 시계가 노드보다
/// 앞섬) 값 순이고, 자르기(`limit` < 도는 VM 수 — 두 단계 읽기)에서도 값 순으로 앞의 것만 남는다.
#[tokio::test]
async fn vm_usage_ranks_by_latest_value_regardless_of_since() {
    let env = Env::start().await;
    let cpu: Arc<Mutex<HashMap<Uuid, f64>>> = Default::default();
    let base = with_vm_cpu(&env, cpu.clone()).await;
    let admin = login_at(&base, "admin", ADMIN_PASSWORD).await;
    for (name, value) in [("a", 10.0), ("b", 90.0), ("c", 40.0)] {
        let (status, vm) = admin.post("/vms", vm_request(name)).await;
        assert_eq!(status, StatusCode::CREATED, "{vm}");
        let id: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
        cpu.lock().unwrap().insert(id, value);
        let task = admin.act(name, "start").await;
        assert_eq!(task["status"]["state"], "succeeded", "{task}");
        wait_running(&admin, name).await;
    }

    let (status, body) = admin.get("/metrics/vms?sort=cpu").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(usage_names(&body), ["b", "c", "a"]);
    // 두 단계: 앞의 둘만, 값 순
    let (_, body) = admin.get("/metrics/vms?sort=cpu&limit=2").await;
    assert_eq!(usage_names(&body), ["b", "c"]);
    assert_eq!(body["total"], 3);
    assert_eq!(times(&body["vms"][0]["samples"]), [1_000, 2_000]);
    // `since`가 모든 점보다 뒤: 점은 비지만 순위는 그대로
    for path in [
        "/metrics/vms?sort=cpu&since=5000",
        "/metrics/vms?sort=cpu&limit=2&since=5000",
    ] {
        let (_, body) = admin.get(path).await;
        let names = usage_names(&body);
        assert_eq!(names, ["b", "c", "a"][..names.len()], "{path}: {body:#}");
        assert_eq!(body["vms"][0]["samples"], json!([]), "{path}");
    }
}

/// 폴더 권한으로 거른다: 폴더 하나만 받은 사용자는 그 폴더의 VM만 보고, 이름을 대도 다른 VM은 보이지 않는다.
#[tokio::test]
async fn vm_usage_shows_only_readable_vms() {
    let env = Env::start().await;
    let base = with_metrics(&env).await;
    let admin = login_at(&base, "admin", ADMIN_PASSWORD).await;
    let (status, folder) = admin
        .post("/folders", json!({ "name": "team", "kind": "vm" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{folder}");
    let mut req = vm_request("mine");
    req["spec"]["folder"] = folder["id"].clone();
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin.post("/vms", vm_request("theirs")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "alice", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let (status, body) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": user["id"] },
                "role": { "type": "builtin", "role": "viewer" },
                "target": { "type": "folder", "id": folder["id"] },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let alice = login_at(&base, "alice", "password-1").await;

    let (status, body) = alice.get("/metrics/vms").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(usage_names(&body), ["mine"]);
    assert_eq!(body["total"], 1);
    let (_, body) = alice.get("/metrics/vms?vms=theirs,mine").await;
    assert_eq!(usage_names(&body), ["mine"]);
    let (_, body) = admin.get("/metrics/vms").await;
    assert_eq!(usage_names(&body), ["mine", "theirs"]);
    // 전역 역할도 grant도 없으면 빈 목록(403이 아니다 — `GET /vms`와 같다)
    env.user("nobody", "none").await;
    let nobody = login_at(&base, "nobody", "password-1").await;
    let (status, body) = nobody.get("/metrics/vms").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["vms"], json!([]));
    assert_eq!(body["total"], 0);
}

/// 도는 노드가 닿지 않으면(멤버가 아닌 노드) 그 VM은 `unavailable`, 지표 소스가 없는 노드(옛 노드처럼)면 `unsupported`다.
#[tokio::test]
async fn vm_usage_marks_vms_on_nodes_that_cannot_answer() {
    // 기본 Env의 API에는 지표 소스가 없다.
    let env = Env::start().await;
    let admin = env.admin().await;
    admin.post("/vms", vm_request("web")).await;
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    wait_running(&admin, "web").await;
    let (status, body) = admin.get("/metrics/vms").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(usage_row(&body, "web")["usage"], "unsupported");
    assert_eq!(body["unsupported"], json!(["node1"]));

    // 멤버가 아닌 노드 `ghost`에서 도는 것으로 적힌 VM
    add_node(&env, "ghost", false).await;
    let ghost = env
        .cluster
        .get_by_name::<NodeSpec>("ghost")
        .unwrap()
        .unwrap();
    admin.post("/vms", vm_request("lost")).await;
    let lost = env.cluster.get_by_name::<VmSpec>("lost").unwrap().unwrap();
    let mut status = lost.status.clone();
    status.phase = VmPhase::Running;
    status.node = Some(ghost.id);
    env.cluster
        .update_status::<VmSpec>(lost.id, &status)
        .await
        .unwrap();
    let (status, body) = admin.get("/metrics/vms").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = usage_row(&body, "lost");
    assert_eq!(row["usage"], "unavailable", "{body:#}");
    assert_eq!(row["node"], json!(ghost.id));
    assert_eq!(row["samples"], json!([]));
    assert_eq!(body["unreachable"], json!(["ghost"]));
    assert_eq!(body["unsupported"], json!(["node1"]));
}
