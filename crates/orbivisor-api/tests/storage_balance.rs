//! 계획 192: 스토리지 균형 — 설정(`PATCH /settings`의 `storage_balance`), 리더의 회차와 `GET /storage-balance`, 추천을 적용하는
//! `POST /volumes/{key}/move`, `auto`의 시작·감사·쉼, 볼 수 없는 것의 가림. Mock 하이퍼바이저와 가짜 저장소로 돈다.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Client, Env, FakeStorage, set_pool_state, vm_request};
use orbivisor_api::{StorageBalancer, StorageBalancerConfig};
use orbivisor_types::auth::UserSpec;
use orbivisor_types::manifest::APPLY_SET_LABEL;
use orbivisor_types::node::{NodeSpec, PoolState};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, Volume, VolumePhase, VolumeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::upgrade::{ClusterUpgrade, ClusterUpgradeSpec, UpgradeState};
use reqwest::StatusCode;
use serde_json::{Value, json};

const GIB: u64 = 1 << 30;
const WAIT: Duration = Duration::from_secs(20);

fn balancer(env: &Env) -> StorageBalancer {
    StorageBalancer::spawn(
        env.state.clone(),
        StorageBalancerConfig {
            tick: Duration::from_millis(100),
            interval: Duration::from_millis(400),
            settle: Duration::ZERO,
        },
    )
}

/// 노드가 알린 풀 사용량(전체 100 GiB). `device`는 풀마다 다르다.
async fn usage(env: &Env, pool: &str, used: u64) {
    let state = PoolState {
        ready: true,
        total_bytes: 100 * GIB,
        available_bytes: (100 - used) * GIB,
        device: Some(format!("dev:{pool}")),
        ..Default::default()
    };
    set_pool_state(&env.cluster, env.node, pool, state).await;
}

async fn disk(env: &Env, storage: &FakeStorage, name: &str, pool: &str, gib: u64) {
    let mut volume: Volume = Resource::new(
        name,
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: pool.into(),
            size_bytes: gib * GIB,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    volume.status.phase = VolumePhase::Ready;
    volume.status.node = Some(env.node);
    env.cluster.create(&volume).await.unwrap();
    storage.set_size(volume.id, gib * GIB);
}

/// 로컬 풀 `a`(90 %)·`b`(10 %)·`c`(10 %, 묶음 밖)와 `a`의 볼륨 `boot`(12 GiB)·`data`(4 GiB)·`spare`(30 GiB)
async fn setup() -> (Env, Arc<FakeStorage>) {
    let mut env = Env::start().await;
    for (pool, used) in [("a", 90), ("b", 10), ("c", 10)] {
        let p = Resource::new(
            pool,
            StoragePoolSpec {
                backend: PoolBackend::Dir {
                    path: env.dir.path().join(pool),
                },
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        env.cluster.create(&p).await.unwrap();
        usage(&env, pool, used).await;
    }
    let storage = Arc::new(FakeStorage::default());
    for (name, gib) in [("boot", 12), ("data", 4), ("spare", 30)] {
        disk(&env, &storage, name, "a", gib).await;
    }
    env.stop_runner().await;
    env.start_runner_with(storage.clone()).await;
    (env, storage)
}

async fn set(admin: &Client, balance: Value) {
    let (status, body) = admin
        .patch("/settings", json!({ "storage_balance": balance }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn group() -> Value {
    json!([{ "name": "ssd", "pools": ["a", "b"] }])
}

async fn status(c: &Client) -> Value {
    let (code, body) = c.get("/storage-balance").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    body
}

async fn until(c: &Client, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let start = Instant::now();
    loop {
        let got = status(c).await;
        if ok(&got) {
            return got;
        }
        assert!(start.elapsed() < WAIT, "{what}: {got}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn pool_of(env: &Env, volume: &str) -> String {
    let v = env.cluster.get_by_name::<VolumeSpec>(volume).unwrap();
    v.unwrap().spec.pool
}

async fn vm(admin: &Client, name: &str, disks: &[&str]) {
    let mut req = vm_request(name);
    let disks = disks
        .iter()
        .map(|d| json!({ "volume": d, "bus": "virtio-blk" }));
    req["spec"]["disks"] = disks.collect();
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
}

fn names(m: &Value) -> Vec<&str> {
    let disks = m["disks"].as_array().unwrap();
    disks.iter().map(|d| d["name"].as_str().unwrap()).collect()
}

/// 설정: 준 칸만 바꾸고, 범위 밖·없는 풀·겹친 풀은 400, 모두 기본이면 저장하지 않는다. 묶은 뒤 지운 풀이 있어도 다른 칸을 바꾼다.
#[tokio::test]
async fn settings_are_checked_and_merged() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    set(&admin, json!({ "groups": group(), "threshold": 90 })).await;
    set(&admin, json!({ "mode": "auto" })).await;
    let (_, s) = admin.get("/settings").await;
    assert_eq!(
        s["spec"]["storage_balance"],
        json!({ "mode": "auto", "threshold": 90, "groups": group() })
    );
    for (bad, text) in [
        (json!({ "threshold": 40 }), "between 50 and 95"),
        (json!({ "days": 91 }), "between 0 and 90"),
        (
            json!({ "groups": [{ "name": "x", "pools": ["a", "nope"] }] }),
            "does not exist",
        ),
        (
            json!({ "groups": [{ "name": "x", "pools": ["a", "a"] }] }),
            "listed twice",
        ),
        (
            json!({ "groups": [{ "name": "x", "pools": ["a"] }] }),
            "2 to 32",
        ),
    ] {
        let (status, body) = admin
            .patch("/settings", json!({ "storage_balance": bad }), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["message"].as_str().unwrap().contains(text), "{body}");
    }
    let (status, body) = admin.delete("/storage-pools/b").await;
    assert!(status.is_success(), "{body}");
    set(&admin, json!({ "threshold": 85 })).await;
    set(
        &admin,
        json!({ "groups": [{ "name": "ssd", "pools": ["a", "b", "c"] }] }),
    )
    .await;
    set(
        &admin,
        json!({ "mode": "recommend", "threshold": 80, "days": 14, "groups": [] }),
    )
    .await;
    let (_, s) = admin.get("/settings").await;
    assert!(s["spec"].get("storage_balance").is_none(), "{s}");
    let operator = env.user("op", "operator").await;
    let (status, body) = operator
        .patch(
            "/settings",
            json!({ "storage_balance": { "mode": "auto" } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// 추천은 옮기지 않는다. 적용(볼륨 이동 API)하면 추천에서 빠지고, 옮긴 디스크는 24시간 동안 다시 고르지 않는다.
#[tokio::test]
async fn a_recommended_move_is_applied_by_the_volume_api() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let balancer = balancer(&env);
    let empty = status(&admin).await;
    assert_eq!(empty["groups"], json!([]));
    assert!(empty.get("last_run").is_none(), "{empty}");
    set(&admin, json!({ "groups": group() })).await;
    // 75 %까지 15 GiB: 혼자 채우는 것은 spare(30)뿐
    let got = until(&admin, "a move", |s| s["moves"][0].is_object()).await;
    let m = &got["moves"][0];
    assert_eq!(names(m), ["spare"], "{got}");
    assert_eq!((&m["from_pool"], &m["to_pool"]), (&json!("a"), &json!("b")));
    assert_eq!(
        (&m["from_before"], &m["from_after"], &m["to_after"]),
        (&json!(900), &json!(600), &json!(400))
    );
    let places = got["groups"][0]["places"].as_array().unwrap();
    assert_eq!(places.len(), 2, "{got}");
    assert_eq!(places[0]["reason"], "high");
    assert_eq!(places[0]["after_bytes"], 60 * GIB);
    assert!(places[1].get("reason").is_none(), "{got}");
    assert_eq!(pool_of(&env, "spare"), "a");
    // `GET /placement`에는 싣지 않는다.
    let (_, placement) = admin.get("/placement").await;
    assert!(placement.get("storage").is_none(), "{placement}");

    let (code, task) = admin
        .post("/volumes/spare/move", json!({ "pool": m["to_pool"] }))
        .await;
    assert_eq!(code, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    // 사용량이 그대로인 채(노드가 아직 알리지 않음)로도 옮긴 디스크는 추천하지 않는다.
    let got = until(&admin, "the next round", |s| {
        s["moves"][0].is_object() && names(&s["moves"][0]) != ["spare"]
    })
    .await;
    assert_eq!(names(&got["moves"][0]), ["boot"], "{got}");
    usage(&env, "a", 60).await;
    usage(&env, "b", 40).await;
    until(&admin, "nothing to move", |s| s["moves"] == json!([])).await;
    // 이번에는 b가 넘쳐도 방금 받은 디스크를 돌려보내지 않는다.
    usage(&env, "b", 90).await;
    let got = until(&admin, "b is full", |s| {
        s["groups"][0]["places"][1]["reason"] == "high"
    })
    .await;
    assert_eq!(got["moves"], json!([]), "{got}");
    let b = &got["groups"][0]["places"][1];
    assert_eq!(
        b["blocked"],
        json!([{ "reason": "recent", "count": 1, "bytes": 30 * GIB }])
    );
    assert_eq!(b["short_bytes"], 15 * GIB);
    balancer.shutdown().await;
}

/// `auto`: VM의 디스크를 함께 옮기고 감사에 남긴다. 유지보수 중인 노드가 있으면 추천만 하고 까닭을 보인다.
#[tokio::test]
async fn auto_moves_the_disks_of_a_vm_together() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    vm(&admin, "web", &["boot", "data"]).await;
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.spec.maintenance = true;
    env.cluster
        .update_spec::<NodeSpec>(n.id, None, n.labels, &n.spec)
        .await
        .unwrap();
    let balancer = balancer(&env);
    set(&admin, json!({ "mode": "auto", "groups": group() })).await;
    let got = until(&admin, "paused", |s| s["paused"].is_object()).await;
    assert_eq!(got["paused"]["code"], "maintenance", "{got}");
    assert_eq!(got["moves"].as_array().unwrap().len(), 1, "{got}");
    // 혼자 채우는 가장 작은 것: web(16 GiB) < spare(30 GiB)
    assert_eq!(names(&got["moves"][0]), ["boot", "data"], "{got}");
    assert_eq!(got["moves"][0]["vm_name"], "web");
    assert_eq!(pool_of(&env, "boot"), "a");

    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.spec.maintenance = false;
    env.cluster
        .update_spec::<NodeSpec>(n.id, None, n.labels, &n.spec)
        .await
        .unwrap();
    let start = Instant::now();
    while pool_of(&env, "boot") != "b" || pool_of(&env, "data") != "b" {
        assert!(start.elapsed() < WAIT, "{}", status(&admin).await);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    balancer.shutdown().await;
    env.audit_written().await;
    let (_, audit) = admin.get("/audit?action=storage.balance-move").await;
    let keys: Vec<&str> = audit["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["target"]["key"].as_str().unwrap())
        .collect();
    assert!(keys.contains(&"boot") && keys.contains(&"data"), "{audit}");
}

/// 클러스터 업그레이드가 끝나지 않았으면(노드와 노드 사이처럼 유지보수 중인 노드가 없어도) 시작하지 않는다. 선언형이 관리하는
/// 볼륨은 추천만 한다.
#[tokio::test]
async fn auto_waits_for_an_upgrade_and_leaves_declared_disks() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let spec = serde_json::from_value(json!({ "packages": "apt", "restart": "auto", "nodes": [] }));
    let mut upgrade: ClusterUpgrade = Resource::new("up", spec.unwrap());
    env.cluster.create(&upgrade).await.unwrap();
    let mut spare = env.cluster.get_by_name::<VolumeSpec>("spare").unwrap();
    let spare = spare.as_mut().unwrap();
    let labels = [(APPLY_SET_LABEL.to_string(), "web".to_string())].into();
    env.cluster
        .update_spec::<VolumeSpec>(spare.id, None, labels, &spare.spec)
        .await
        .unwrap();
    let balancer = balancer(&env);
    set(&admin, json!({ "mode": "auto", "groups": group() })).await;
    let got = until(&admin, "paused", |s| s["paused"].is_object()).await;
    assert_eq!(got["paused"], json!({ "code": "upgrading" }), "{got}");
    assert_eq!(names(&got["moves"][0]), ["spare"], "{got}");
    assert_eq!(got["moves"][0]["declared"], true, "{got}");

    upgrade.status.state = UpgradeState::Succeeded;
    env.cluster
        .update_status::<ClusterUpgradeSpec>(upgrade.id, &upgrade.status)
        .await
        .unwrap();
    let got = until(&admin, "not paused", |s| {
        s["paused"].is_null() && s["moves"][0].is_object()
    })
    .await;
    let run = got["last_run"].as_u64().unwrap();
    until(&admin, "more rounds", |s| {
        s["last_run"].as_u64() > Some(run + 1)
    })
    .await;
    assert_eq!(pool_of(&env, "spare"), "a");
    balancer.shutdown().await;
}

/// 옮긴 볼륨의 원본 사본을 지우는 동안(볼륨은 대상 풀에 있고 Task는 도는 중)에는 셈하지 않는다.
#[tokio::test]
async fn rounds_wait_until_the_old_copy_is_gone() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let boot = env.cluster.get_by_name::<VolumeSpec>("boot").unwrap();
    let mut wiping: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::VolumeMove { pool: "a".into() },
            target: boot.unwrap().id,
            node: env.node,
        },
    );
    wiping.status.state = TaskState::Running;
    env.cluster.create(&wiping).await.unwrap();
    let balancer = balancer(&env);
    set(&admin, json!({ "groups": group() })).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let got = status(&admin).await;
    assert!(got["last_run"].is_null(), "{got}");
    wiping.status.state = TaskState::Succeeded;
    env.cluster
        .update_status::<TaskSpec>(wiping.id, &wiping.status)
        .await
        .unwrap();
    let got = until(&admin, "a round", |s| s["last_run"].is_u64()).await;
    assert_eq!(names(&got["moves"][0]), ["spare"], "{got}");
    balancer.shutdown().await;
}

/// 끄면 고르지 않고 사용량만 보인다. 같은 장치의 풀로는 옮기지 않는다.
#[tokio::test]
async fn off_and_same_device_recommend_nothing() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let balancer = balancer(&env);
    set(&admin, json!({ "mode": "off", "groups": group() })).await;
    let got = until(&admin, "a round", |s| s["last_run"].is_u64()).await;
    assert_eq!(got["moves"], json!([]), "{got}");
    let a = &got["groups"][0]["places"][0];
    assert_eq!(a["reason"], "high");
    assert!(a.get("short_bytes").is_none(), "{got}");
    let same = PoolState {
        ready: true,
        total_bytes: 100 * GIB,
        available_bytes: 90 * GIB,
        device: Some("dev:a".into()),
        ..Default::default()
    };
    set_pool_state(&env.cluster, env.node, "b", same).await;
    set(&admin, json!({ "mode": "recommend" })).await;
    let got = until(&admin, "no room", |s| {
        s["groups"][0]["places"][0]["no_room"] == true
    })
    .await;
    assert_eq!(got["moves"], json!([]), "{got}");
    assert_eq!(got["groups"][0]["places"][0]["short_bytes"], 15 * GIB);
    balancer.shutdown().await;
}

/// 볼 수 없는 풀의 자리와 볼륨의 추천은 이름 없이 수로만 준다. 루트 `cluster.read`가 없으면 403이다.
#[tokio::test]
async fn hidden_volumes_are_only_counted() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let balancer = balancer(&env);
    set(&admin, json!({ "groups": group() })).await;
    until(&admin, "a move", |s| s["moves"][0].is_object()).await;
    // 루트에서만(아래로 물려주지 않는) `cluster.read`
    let client = env.user("reader", "none").await;
    let (code, body) = client.get("/storage-balance").await;
    assert_eq!(code, StatusCode::FORBIDDEN, "{body}");
    let role = json!({ "name": "reader", "privileges": ["cluster.read"] });
    let (code, role) = admin.post("/access-roles", role).await;
    assert_eq!(code, StatusCode::CREATED, "{role}");
    let user = env.cluster.get_by_name::<UserSpec>("reader").unwrap();
    let grant = json!({
        "principal": { "type": "user", "id": user.unwrap().id },
        "role": { "type": "custom", "id": role["id"] },
        "target": { "type": "root" },
        "propagate": false,
    });
    let (code, body) = admin.post("/grants", grant).await;
    assert_eq!(code, StatusCode::CREATED, "{body}");
    let (_, volumes) = client.get("/volumes").await;
    assert_eq!(volumes["items"], json!([]), "{volumes}");
    let got = status(&client).await;
    assert_eq!(got["moves"], json!([]), "{got}");
    assert_eq!(got["hidden_moves"], 1, "{got}");
    assert_eq!(got["groups"][0]["places"], json!([]), "{got}");
    assert!(!got.to_string().contains("spare"), "{got}");
    balancer.shutdown().await;
}

/// 다른 폴더의 풀로는 옮기지 않는다(붙지 않은 디스크를 보는 사람이 바뀐다).
#[tokio::test]
async fn a_pool_in_another_folder_does_not_take_the_disk() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let (status, folder) = admin
        .post("/folders", json!({ "name": "team", "kind": "storage" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{folder}");
    let mut b = env
        .cluster
        .get_by_name::<StoragePoolSpec>("b")
        .unwrap()
        .unwrap();
    b.spec.folder = Some(folder["id"].as_str().unwrap().parse().unwrap());
    env.cluster
        .update_spec::<StoragePoolSpec>(b.id, None, b.labels, &b.spec)
        .await
        .unwrap();
    let balancer = balancer(&env);
    set(&admin, json!({ "groups": group() })).await;
    let got = until(&admin, "a round", |s| s["last_run"].is_u64()).await;
    assert_eq!(got["moves"], json!([]), "{got}");
    assert_eq!(got["groups"][0]["places"][0]["no_room"], true, "{got}");
    balancer.shutdown().await;
}
