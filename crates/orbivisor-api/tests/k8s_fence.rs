//! 계획 88-4: 토큰 울타리(`scope.fence` — 403 `fence_violation`), 목록 `?label=`, 토큰 만료(401 `token_expired`)·마지막
//! 사용, `user_data` 가림 왕복, 섞인 판의 409. Mock 하이퍼바이저로 돌고 볼륨은 저장소에 직접 만든다.

mod common;

use common::{Client, Env, vm_request};
use orbivisor_types::auth::ApiTokenSpec;
use orbivisor_types::node::{K8S_INTEGRATION, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, Volume, VolumePhase, VolumeSpec};
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};

const MIB: u64 = 1 << 20;
const CLUSTER: &str = "k8s.orbivisor.io/cluster";

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn code(body: &Value) -> &str {
    body["code"].as_str().unwrap_or_default()
}

/// 풀 `local`과 Ready 볼륨(레이블 `cluster=<값>`)
async fn setup() -> Env {
    let env = Env::start().await;
    let pool = Resource::new(
        "local",
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: env.dir.path().join("local"),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    env.pool_ready("local").await;
    for (name, cluster) in [
        ("vol-a", "a"),
        ("vol-a2", "a"),
        ("vol-b", "b"),
        ("free", ""),
    ] {
        let mut v: Volume = Resource::new(
            name,
            VolumeSpec {
                shared: false,
                encryption: None,
                pool: "local".into(),
                size_bytes: MIB,
                format: ImageFormat::Qcow2,
                content: Default::default(),
                base: None,
                replica_of: None,
            },
        );
        if !cluster.is_empty() {
            v.labels.insert(CLUSTER.into(), cluster.into());
        }
        v.status.phase = VolumePhase::Ready;
        v.status.node = Some(env.node);
        env.cluster.create(&v).await.unwrap();
    }
    env
}

/// 관리자의 울타리 토큰(`cluster=<cluster>`, 루트 범위)으로 쓰는 클라이언트
async fn fenced(env: &Env, admin: &Client, name: &str, cluster: &str) -> Client {
    let (status, body) = admin
        .post(
            "/tokens",
            json!({
                "name": name,
                "expires_at": now() + 86_400,
                "scope": {
                    "privileges": ["vm.create", "vm.clone", "vm.delete", "vm.config", "vm.power", "vm.disk",
                                   "storage.allocate", "network.assign", "network.config", "system.read"],
                    "targets": [{ "type": "root" }],
                    "fence": { CLUSTER: cluster },
                },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Client {
        base: env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(body["secret"].as_str().unwrap().into()),
    }
}

async fn vm_labelled(admin: &Client, name: &str, cluster: &str) {
    let mut req = vm_request(name);
    req["labels"] = json!({ CLUSTER: cluster });
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn forbidden(status: StatusCode, body: &Value) {
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(body), "fence_violation", "{body}");
}

/// 울타리 행렬: 클러스터 A의 토큰은 B의 볼륨을 지우거나 B의 VM에 붙이지 못하고, A의 VM에 B의 볼륨도 붙이지 못하며,
/// 다른 값의 울타리 레이블로 만들거나 울타리 레이블을 지우지 못하고, 울타리가 모르는 쓰기 경로는 막힌다. 만들면 레이블이
/// 붙고, 울타리 안의 객체는 바꾸고 지운다.
#[tokio::test]
async fn a_fenced_token_writes_only_inside_its_fence() {
    let env = setup().await;
    let admin = env.admin().await;
    vm_labelled(&admin, "vm-a", "a").await;
    vm_labelled(&admin, "vm-b", "b").await;
    let a = fenced(&env, &admin, "k8s-a", "a").await;

    let (status, body) = a.delete("/volumes/vol-b").await;
    forbidden(status, &body);
    let (status, body) = a.delete("/volumes/free").await;
    forbidden(status, &body);
    let (status, body) = a
        .post("/vms/vm-b/disks", json!({ "volume": "vol-a" }))
        .await;
    forbidden(status, &body);
    let (status, body) = a
        .post("/vms/vm-a/disks", json!({ "volume": "vol-b" }))
        .await;
    forbidden(status, &body);
    let (status, body) = a.post("/vms/vm-b/actions/start", json!({})).await;
    forbidden(status, &body);
    let (status, body) = a.delete("/vms/vm-b").await;
    forbidden(status, &body);
    // 다른 값의 울타리 레이블로 만들기
    let (status, body) = a
        .post(
            "/volumes",
            json!({ "name": "pv-x", "spec": { "pool": "local", "size_bytes": MIB, "format": "qcow2" },
                    "labels": { CLUSTER: "b" } }),
        )
        .await;
    forbidden(status, &body);
    let mut req = vm_request("vm-x");
    req["labels"] = json!({ CLUSTER: "b" });
    let (status, body) = a.post("/vms", req).await;
    forbidden(status, &body);
    // 울타리가 모르는 쓰기 경로
    let (status, body) = a
        .post("/folders", json!({ "name": "x", "kind": "vm" }))
        .await;
    forbidden(status, &body);

    // 만들면 울타리 레이블이 붙는다.
    let (status, body) = a.post("/vms", vm_request("vm-a2")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["labels"][CLUSTER], "a", "{body}");
    // 울타리 레이블 지우기·바꾸기는 403, 지키면 된다.
    let (_, got) = a.get("/vms/vm-a2").await;
    let put = |labels: Value| json!({ "spec": got["spec"], "labels": labels });
    let (status, body) = a.put("/vms/vm-a2", put(json!({})), None).await;
    forbidden(status, &body);
    let (status, body) = a
        .put("/vms/vm-a2", put(json!({ CLUSTER: "b" })), None)
        .await;
    forbidden(status, &body);
    let (status, body) = a
        .put(
            "/vms/vm-a2",
            put(json!({ CLUSTER: "a", "role": "worker" })),
            None,
        )
        .await;
    assert!(status.is_success(), "{body}");
    // 울타리 안: 붙이기·지우기
    let (status, body) = a
        .post("/vms/vm-a/disks", json!({ "volume": "vol-a" }))
        .await;
    assert!(status.is_success(), "{status} {body}");
    let (status, body) = a.delete("/volumes/vol-a2").await;
    assert!(status.is_success(), "{status} {body}");
    // 울타리 없는 관리자 토큰은 그대로
    let (status, body) = admin.delete("/volumes/free").await;
    assert!(status.is_success(), "{status} {body}");
}

/// `?label=k=v`(여러 번 = 그리고)와 `?label=k`(키만): VM·볼륨 목록
#[tokio::test]
async fn lists_filter_by_label() {
    let env = setup().await;
    let admin = env.admin().await;
    vm_labelled(&admin, "vm-a", "a").await;
    vm_labelled(&admin, "vm-b", "b").await;
    let names = |list: &Value| -> Vec<String> {
        let mut v: Vec<String> = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["name"].as_str().unwrap().to_string())
            .collect();
        v.sort();
        v
    };
    let (status, list) = admin
        .get("/volumes?label=k8s.orbivisor.io%2Fcluster%3Da")
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(names(&list), ["vol-a", "vol-a2"]);
    let (_, list) = admin.get("/volumes?label=k8s.orbivisor.io/cluster").await;
    assert_eq!(names(&list), ["vol-a", "vol-a2", "vol-b"]);
    let (_, list) = admin
        .get("/volumes?label=k8s.orbivisor.io/cluster=a&label=k8s.orbivisor.io/cluster=b")
        .await;
    assert!(names(&list).is_empty());
    let (_, list) = admin.get("/vms?label=k8s.orbivisor.io/cluster=b").await;
    assert_eq!(names(&list), ["vm-b"]);
    let (_, list) = admin.get("/volume-snapshots?label=x=y").await;
    assert!(names(&list).is_empty());
    let (status, list) = admin.get("/load-balancers?label=x=y").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(names(&list).is_empty());
}

/// 만료가 지난 토큰은 401 `token_expired`, 지난 만료로 만들기는 400. 쓰면 마지막 사용 시각이 적힌다.
#[tokio::test]
async fn expired_tokens_are_refused_and_use_is_recorded() {
    let env = setup().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .post(
            "/tokens",
            json!({ "name": "old", "expires_at": now() - 10 }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .post(
            "/tokens",
            json!({ "name": "short", "expires_at": now() + 3600 }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["token"]["expires_at"],
        now_ish(&body["token"]["expires_at"])
    );
    let short = Client {
        base: env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(body["secret"].as_str().unwrap().into()),
    };
    let (status, _) = short.get("/volumes").await;
    assert_eq!(status, StatusCode::OK);
    // 마지막 사용은 뒤에서 적힌다.
    let mut used = None;
    for _ in 0..100 {
        let (_, list) = admin.get("/tokens").await;
        used = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "short")
            .and_then(|t| t["last_used_at"].as_u64());
        if used.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(used.unwrap() >= now() - 60);

    // 만료를 지난 시각으로 돌린다.
    let mut token = env
        .cluster
        .get_by_name::<ApiTokenSpec>("short")
        .unwrap()
        .unwrap();
    token.spec.expires_at = Some(now() - 1);
    env.cluster
        .update_spec(token.id, None, token.labels.clone(), &token.spec)
        .await
        .unwrap();
    let (status, body) = short.get("/volumes").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(code(&body), "token_expired");
}

fn now_ish(v: &Value) -> Value {
    let at = v.as_u64().unwrap();
    assert!(at > now() + 3000 && at <= now() + 3600, "{at}");
    v.clone()
}

/// 울타리 토큰은 울타리 밖의 켜진 VM을 복제하지 못한다(스냅샷이 도는 게스트를 건드린다, 계획 157). 꺼진 VM은 읽기만 한다.
#[tokio::test]
async fn a_fenced_token_does_not_snapshot_a_running_vm_outside() {
    let env = setup().await;
    let admin = env.admin().await;
    vm_labelled(&admin, "vm-b", "b").await;
    let a = fenced(&env, &admin, "k8s-a", "a").await;
    let (status, body) = a.post("/vms/vm-b/clone", json!({ "name": "c1" })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert!(body["spec"]["op"].get("auto_snapshot").is_none(), "{body}");
    admin.wait_task(&body).await;
    admin.act("vm-b", "start").await;
    let (status, body) = a.post("/vms/vm-b/clone", json!({ "name": "c2" })).await;
    forbidden(status, &body);
}

/// `user_data`는 쓰기 권한이 있어도 가려 보이고, 가린 값을 되보내면 저장한 값이 남는다.
#[tokio::test]
async fn user_data_is_masked_and_kept_on_round_trip() {
    let env = setup().await;
    let admin = env.admin().await;
    let mut req = vm_request("ci");
    req["spec"]["cloud_init"] = json!({ "user_data": "#cloud-config\nbootstrap_token: s3cret\n" });
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(!body.to_string().contains("s3cret"), "{body}");
    let (_, got) = admin.get("/vms/ci").await;
    let masked = got["spec"]["cloud_init"]["user_data"].clone();
    assert!(
        masked.is_string() && !masked.to_string().contains("s3cret"),
        "{got}"
    );
    let (status, body) = admin
        .put("/vms/ci", json!({ "spec": got["spec"] }), None)
        .await;
    assert!(status.is_success(), "{body}");
    let stored = env.cluster.get_by_name::<VmSpec>("ci").unwrap().unwrap();
    assert_eq!(
        stored.spec.cloud_init.unwrap().user_data.as_deref(),
        Some("#cloud-config\nbootstrap_token: s3cret\n")
    );
}

/// 섞인 판(어느 노드가 `k8s-integration`을 모름): 울타리·만료 토큰, instance-id = VM id, 계획 88 복제 칸은 409
/// `cluster_upgrading`. 그런 칸이 없는 토큰은 그대로 만든다.
#[tokio::test]
async fn mixed_version_clusters_refuse_k8s_fields() {
    let env = setup().await;
    let admin = env.admin().await;
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != K8S_INTEGRATION);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let upgrading = |s: StatusCode, b: &Value| {
        assert_eq!(s, StatusCode::CONFLICT, "{b}");
        assert_eq!(code(b), "cluster_upgrading", "{b}");
    };
    let (s, b) = admin
        .post(
            "/tokens",
            json!({ "name": "f", "scope": { "privileges": ["vm.disk"], "targets": [{ "type": "root" }],
                                           "fence": { CLUSTER: "a" } } }),
        )
        .await;
    upgrading(s, &b);
    let (s, b) = admin
        .post("/tokens", json!({ "name": "e", "expires_at": now() + 100 }))
        .await;
    upgrading(s, &b);
    let mut req = vm_request("iid");
    req["spec"]["cloud_init"] = json!({ "instance_id": "vm" });
    let (s, b) = admin.post("/vms", req).await;
    upgrading(s, &b);
    vm_labelled(&admin, "src", "a").await;
    let (s, b) = admin
        .post(
            "/vms/src/clone",
            json!({ "name": "c", "scsi_controller": true }),
        )
        .await;
    upgrading(s, &b);
    let (s, b) = admin.post("/tokens", json!({ "name": "plain" })).await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
}
