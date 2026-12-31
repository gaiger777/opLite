//! 백업 잠금(계획 78 §3): 대상 정책(풀 `backup_lock_days`·저장소 `immutability`)으로 잠긴 백업은 지우기·`force` 지우기가 409
//! `backup_locked`(문구에 언제까지·왜), 만든 지 정책 날 수가 지나면 풀림, 목록·조회의 셈한 `status.lock`, 손 잠금
//! `POST /backups/{key}/actions/lock`(늘리기만·과거 400·관리자만·`ready`만·기능 게이트), 백업 작업 보존이 잠긴 것을 건너뛰고
//! `last_run.kept_locked`를 적음, 정책 줄이기·끄기 409 `lock_policy_decrease`(풀·저장소·선언형), 잠긴 자식이 증분 체인을
//! 지킴. Task 실행기를 멈춰 두고 백업은 클러스터에 바로 쓴다(qemu-img 없이 — CI check).

mod common;

use std::time::{Duration, Instant};

use common::acme::drop_feature;
use common::{Client, Env, WAIT, vm_request};
use orbivisor_api::{BackupJobScheduler, BackupJobSchedulerConfig};
use orbivisor_store::fake_s3::FakeS3;
use orbivisor_types::backup::{Backup, BackupPhase, BackupSpec, BackupStatus};
use orbivisor_types::backup_job::{BackupJobSpec, JobRunResult};
use orbivisor_types::backup_store::BackupStoreSpec;
use orbivisor_types::node::BACKUP_LOCKS;
use orbivisor_types::ransomware::{RansomwareIncident, RansomwareIncidentSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use orbivisor_types::task::{TaskOp, TaskSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const DAY: u64 = 86_400;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

/// Task 실행기 없이 띄운다.
async fn env() -> Env {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env
}

/// 이 노드에서 준비된 백업 dir 풀 `name`(정책 `days`)
async fn backup_pool(env: &Env, name: &str, days: Option<u32>) {
    let path = env.dir.path().join(name);
    std::fs::create_dir_all(&path).unwrap();
    let pool = Resource::new(
        name,
        StoragePoolSpec {
            backend: PoolBackend::Dir { path },
            nodes: vec![],
            shared: false,
            backups: true,
            folder: None,
            backup_lock_days: days,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    env.pool_ready(name).await;
}

/// 풀 `pool`의 `ready` 백업 `name`(VM `vm`, `created_at`)을 클러스터에 바로 만든다.
async fn ready_backup(
    env: &Env,
    name: &str,
    pool: &str,
    vm: Uuid,
    job: Option<Uuid>,
    created_at: u64,
) -> Backup {
    let spec = BackupSpec {
        vm,
        vm_name: "web".into(),
        pool: pool.into(),
        vm_spec: serde_json::from_value(vm_request("web")["spec"].clone()).unwrap(),
        job,
        origin: None,
        incremental: false,
        max_chain: None,
        source: None,
        store: None,
    };
    let mut backup: Backup = Resource::new(name, spec);
    backup.status = BackupStatus {
        phase: BackupPhase::Ready,
        created_at: Some(created_at),
        node: Some(env.node),
        ..Default::default()
    };
    env.cluster.create(&backup).await.unwrap();
    backup
}

async fn set_status(env: &Env, id: Uuid, change: impl FnOnce(&mut BackupStatus)) {
    let mut b = env.cluster.get::<BackupSpec>(id).unwrap().unwrap();
    change(&mut b.status);
    env.cluster
        .update_status::<BackupSpec>(id, &b.status)
        .await
        .unwrap();
}

fn get(env: &Env, id: Uuid) -> Backup {
    env.cluster.get::<BackupSpec>(id).unwrap().unwrap()
}

/// 지우기 Task가 있는 백업
fn delete_tasks(env: &Env) -> Vec<Uuid> {
    let (_, tasks) = env.cluster.list::<TaskSpec>().unwrap();
    tasks
        .into_iter()
        .filter(|t| t.spec.op == TaskOp::BackupDelete)
        .map(|t| t.spec.target)
        .collect()
}

/// 풀 정책 안(만든 지 days 안)의 백업은 지우기·`force` 모두 409 `backup_locked`이고 문구에 언제까지·왜가 든다. 목록·조회·watch
/// 처럼 응답에 셈한 `status.lock`이 있다. 정책 날 수가 지난 백업은 지운다(202).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn policy_locks_refuse_deletes_until_they_expire() {
    let env = env().await;
    let admin = env.admin().await;
    backup_pool(&env, "bk", Some(30)).await;
    let vm = Uuid::now_v7();
    let made = now() - DAY;
    let fresh = ready_backup(&env, "web-fresh", "bk", vm, None, made).await;
    let old = ready_backup(&env, "web-old", "bk", vm, None, now() - 31 * DAY).await;

    for path in ["/backups/web-fresh", "/backups/web-fresh?force=true"] {
        let got = admin.delete(path).await;
        assert_error(&got, StatusCode::CONFLICT, "backup_locked");
        let msg = got.1["message"].as_str().unwrap();
        assert!(msg.contains("is locked until "), "{msg}");
        assert!(
            msg.contains("storage pool \"bk\" keeps its backups for 30 days"),
            "{msg}"
        );
        assert_eq!(got.1["details"]["until"], made + 30 * DAY);
        assert_eq!(got.1["details"]["source"], "policy");
    }
    assert!(delete_tasks(&env).is_empty());
    assert!(env.cluster.get::<BackupSpec>(fresh.id).unwrap().is_some());

    let (status, b) = admin.get("/backups/web-fresh").await;
    assert_eq!(status, StatusCode::OK, "{b}");
    assert_eq!(
        b["status"]["lock"],
        json!({ "until": made + 30 * DAY, "source": "policy" })
    );
    assert_eq!(b["status"]["phase"], "ready");
    let (_, list) = admin.get("/backups").await;
    let items = list["items"].as_array().unwrap();
    let of = |name: &str| items.iter().find(|b| b["name"] == name).unwrap().clone();
    assert_eq!(of("web-fresh")["status"]["lock"]["source"], "policy");
    // 끝난 잠금도 보인다(지울 수 있다).
    assert!(of("web-old")["status"]["lock"]["until"].as_u64().unwrap() < now());

    let (status, task) = admin.delete("/backups/web-old").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(delete_tasks(&env), [old.id]);
    // 셈한 잠금은 Raft에 쓰지 않는다.
    let raw = serde_json::to_value(get(&env, fresh.id)).unwrap();
    assert!(raw["status"].get("lock").is_none(), "{raw}");
    assert!(raw["status"].get("locked_until").is_none(), "{raw}");
}

/// watch 이벤트의 백업에도 셈한 잠금이 있다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_events_carry_the_lock() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let env = env().await;
    let admin = env.admin().await;
    backup_pool(&env, "bk", Some(7)).await;
    let since = admin.get("/backups").await.1["revision"].as_u64().unwrap();
    let url = format!(
        "{}/api/v1/watch?kinds=backup&since={since}",
        admin.base.replace("http://", "ws://")
    );
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {}", admin.token.as_ref().unwrap())
            .parse()
            .unwrap(),
    );
    let mut ws = tokio_tungstenite::connect_async(req).await.unwrap().0;
    let made = now();
    ready_backup(&env, "web-1", "bk", Uuid::now_v7(), None, made).await;
    loop {
        let msg = tokio::time::timeout(WAIT, ws.next())
            .await
            .expect("no backup event")
            .unwrap()
            .unwrap();
        let Message::Text(text) = msg else { continue };
        let event: Value = serde_json::from_str(&text).unwrap();
        if event["resource"]["name"] == "web-1" {
            assert_eq!(
                event["resource"]["status"]["lock"],
                json!({ "until": made + 7 * DAY, "source": "policy" }),
                "{event}"
            );
            break;
        }
    }
}

/// 손 잠금: 관리자만(`backup.lock` — operator 403), 늘리기만(앞당김·과거·3650일 넘음 400), `ready`만(409), 까닭은
/// `manual by <user>`, 감사에 남는다. 잠긴 동안 지우기 409.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_locks_only_extend_and_need_an_admin() {
    let env = env().await;
    let admin = env.admin().await;
    backup_pool(&env, "bk", None).await;
    let b = ready_backup(&env, "web-1", "bk", Uuid::now_v7(), None, now()).await;
    let lock = |c: &Client, body: Value| {
        let c = c.clone();
        async move { c.post("/backups/web-1/actions/lock", body).await }
    };

    let op = env.user("op", "operator").await;
    assert_error(
        &lock(&op, json!({ "days": 1 })).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );
    let (status, got) = lock(&admin, json!({ "days": 2 })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let until = got["status"]["lock"]["until"].as_u64().unwrap();
    assert!(
        until >= now() + 2 * DAY - 5 && until <= now() + 2 * DAY,
        "{got}"
    );
    assert_eq!(got["status"]["lock"]["source"], "manual");
    assert_eq!(got["status"]["lock"]["reason"], "manual by admin");
    assert_eq!(get(&env, b.id).status.locked_until, Some(until));
    assert_eq!(
        get(&env, b.id).status.lock_reason.as_deref(),
        Some("manual by admin")
    );
    assert_error(
        &admin.delete("/backups/web-1").await,
        StatusCode::CONFLICT,
        "backup_locked",
    );

    // 앞당기기·과거·너무 김·둘 다·없음은 400
    for body in [
        json!({ "days": 1 }),
        json!({ "until": until - 1 }),
        json!({ "until": now() - 10 }),
        json!({ "days": 3651 }),
        json!({ "until": now() + 3651 * DAY }),
        json!({ "days": 3, "until": until + 5 }),
        json!({}),
    ] {
        assert_error(
            &lock(&admin, body.clone()).await,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        );
    }
    assert_eq!(get(&env, b.id).status.locked_until, Some(until));
    // 같은 끝은 그대로, 늘리기는 된다.
    let (status, got) = lock(&admin, json!({ "until": until + 60 })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(get(&env, b.id).status.locked_until, Some(until + 60));

    // 감사에 남는다.
    env.audit_written().await;
    let (status, audit) = admin.get("/audit?since=0").await;
    assert_eq!(status, StatusCode::OK, "{audit}");
    assert!(
        audit.to_string().contains("backup lock web-1 until"),
        "{audit}"
    );

    // `ready`가 아닌 백업은 잠그지 않는다.
    let mut pending = ready_backup(&env, "web-2", "bk", Uuid::now_v7(), None, now()).await;
    pending.status.phase = BackupPhase::Pending;
    env.cluster
        .update_status::<BackupSpec>(pending.id, &pending.status)
        .await
        .unwrap();
    assert_error(
        &admin
            .post("/backups/web-2/actions/lock", json!({ "days": 1 }))
            .await,
        StatusCode::CONFLICT,
        "backup_not_ready",
    );
}

/// 손 잠금은 정책보다 앞으로 당길 수 없다(정책 끝이 지금 잠금이다).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_locks_cannot_undercut_the_policy() {
    let env = env().await;
    let admin = env.admin().await;
    backup_pool(&env, "bk", Some(30)).await;
    ready_backup(&env, "web-1", "bk", Uuid::now_v7(), None, now()).await;
    assert_error(
        &admin
            .post("/backups/web-1/actions/lock", json!({ "days": 10 }))
            .await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    let (status, got) = admin
        .post("/backups/web-1/actions/lock", json!({ "days": 40 }))
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["status"]["lock"]["source"], "manual");
}

/// 옛 노드가 있으면 손 잠금과 정책 켜기·늘리기는 409 `cluster_upgrading`이다(지우기 강제는 그대로).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn locks_wait_for_every_node() {
    let env = env().await;
    let admin = env.admin().await;
    backup_pool(&env, "bk", None).await;
    ready_backup(&env, "web-1", "bk", Uuid::now_v7(), None, now()).await;
    drop_feature(&env.cluster, env.node, BACKUP_LOCKS).await;
    assert_error(
        &admin
            .post("/backups/web-1/actions/lock", json!({ "days": 1 }))
            .await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    assert_error(
        &admin
            .patch("/storage-pools/bk", json!({ "backup_lock_days": 7 }), None)
            .await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    let path = env.dir.path().join("bk2");
    assert_error(
        &admin
            .post(
                "/storage-pools",
                json!({ "name": "bk2", "spec": { "backend": { "kind": "dir", "path": path },
                        "backups": true, "backup_lock_days": 7 } }),
            )
            .await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    assert_error(
        &admin
            .post(
                "/access-roles",
                json!({ "name": "locker", "privileges": ["system.read", "backup.lock"] }),
            )
            .await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
}

/// 풀 정책: 만들기·PATCH로 켜고 늘린다. 줄이기·`null`(끄기)은 409 `lock_policy_decrease`, 백업 풀이 아니면 400. 다른 칸을
/// 바꾸는 PATCH는 정책을 그대로 둔다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pool_policies_only_grow() {
    let env = env().await;
    let admin = env.admin().await;
    let path = env.dir.path().join("bk");
    let (status, pool) = admin
        .post(
            "/storage-pools",
            json!({ "name": "bk", "spec": { "backend": { "kind": "dir", "path": path },
                    "backups": true, "backup_lock_days": 7 } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{pool}");
    assert_eq!(pool["spec"]["backup_lock_days"], 7);
    let patch = |body: Value| {
        let admin = admin.clone();
        async move { admin.patch("/storage-pools/bk", body, None).await }
    };
    for body in [
        json!({ "backup_lock_days": 6 }),
        json!({ "backup_lock_days": null }),
    ] {
        let got = patch(body).await;
        assert_error(&got, StatusCode::CONFLICT, "lock_policy_decrease");
        assert!(
            got.1["message"]
                .as_str()
                .unwrap()
                .starts_with("storage pool \"bk\": the backup lock policy cannot be"),
            "{}",
            got.1
        );
    }
    let (status, got) = patch(json!({ "backup_lock_days": 9 })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["backup_lock_days"], 9);
    // 다른 칸만 바꿔도 정책은 남는다.
    let (status, got) = patch(json!({ "shared": true })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["backup_lock_days"], 9);
    assert_eq!(
        env.cluster
            .get_by_name::<StoragePoolSpec>("bk")
            .unwrap()
            .unwrap()
            .spec
            .backup_lock_days,
        Some(9)
    );
    // 켜기·늘리기는 루트 `backup.lock`도 든다(리뷰 1 C I2 — `storage.config`만으로는 403). 다른 칸은 된다.
    let (status, role) = admin
        .post(
            "/access-roles",
            json!({ "name": "storer", "privileges": ["system.read", "storage.config"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "st1", "password": "password-1", "role": "viewer" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let (status, grant) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": user["id"] },
                "role": { "type": "custom", "id": role["id"] },
                "target": { "type": "root" },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    let storer = env.login("st1", "password-1").await;
    let (status, got) = storer
        .patch(
            "/storage-pools/bk",
            json!({ "backup_lock_days": 3650 }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{got}");
    let (status, got) = storer
        .patch("/storage-pools/bk", json!({ "shared": true }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (status, got) = storer
        .post(
            "/backup-stores",
            json!({ "name": "st9", "spec": { "backend": { "pool": "bk" }, "immutability": { "days": 30 } } }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{got}");
    // 정책을 남긴 채 백업 표시를 끌 수는 없다.
    assert_error(
        &patch(json!({ "backups": false })).await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    // 백업 풀이 아니면 400
    let path = env.dir.path().join("vm");
    assert_error(
        &admin
            .post(
                "/storage-pools",
                json!({ "name": "vm", "spec": { "backend": { "kind": "dir", "path": path },
                        "backup_lock_days": 7 } }),
            )
            .await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
}

/// 저장소 정책: 만들기·PATCH로 켜고 늘린다. 줄이기·끄기 409 `lock_policy_decrease`, 범위 밖 400. 응답에 정책이 보인다.
/// 정책을 켜면 이미 있는 백업도 곧바로 잠긴다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_policies_only_grow_and_lock_existing_backups() {
    let env = env().await;
    let admin = env.admin().await;
    backup_pool(&env, "bk", None).await;
    let s3 = FakeS3::start("bkt", "AKID", "S3SECRETACCESSKEY").await;
    let target = serde_json::to_value(s3.target(Some("prod"))).unwrap();
    let (status, created) = admin
        .post(
            "/backup-stores",
            json!({ "name": "st", "spec": { "backend": { "s3": target }, "immutability": { "days": 0 } } }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{created}");
    let (status, created) = admin
        .post(
            "/backup-stores",
            json!({ "name": "st", "spec": { "backend": { "s3": target } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert!(created["store"]["spec"].get("immutability").is_none());

    // 저장소 백업 하나(정책 전)는 지울 수 있게 보인다.
    let mut b = ready_backup(&env, "web-1", "", Uuid::now_v7(), None, now()).await;
    b.spec.store = Some("st".into());
    env.cluster
        .update_spec(b.id, None, b.labels.clone(), &b.spec)
        .await
        .unwrap();
    let (_, got) = admin.get("/backups/web-1").await;
    assert!(got["status"].get("lock").is_none(), "{got}");

    let patch = |body: Value| {
        let admin = admin.clone();
        async move { admin.patch("/backup-stores/st", body, None).await }
    };
    let (status, got) = patch(json!({ "immutability": { "days": 30 } })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["immutability"], json!({ "days": 30 }));
    let (_, got) = admin.get("/backups/web-1").await;
    assert_eq!(got["status"]["lock"]["source"], "policy", "{got}");
    let got = admin.delete("/backups/web-1").await;
    assert_error(&got, StatusCode::CONFLICT, "backup_locked");
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("backup store \"st\" keeps its backups for 30 days"),
        "{}",
        got.1
    );

    for body in [
        json!({ "immutability": { "days": 29 } }),
        json!({ "immutability": null }),
    ] {
        assert_error(
            &patch(body).await,
            StatusCode::CONFLICT,
            "lock_policy_decrease",
        );
    }
    assert_error(
        &patch(json!({ "immutability": { "days": 3651 } })).await,
        StatusCode::BAD_REQUEST,
        "invalid_backup_store",
    );
    // 다른 칸만 바꿔도 정책은 남는다.
    let (status, got) = patch(json!({ "max_streams": 4 })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["immutability"], json!({ "days": 30 }));
    let (status, got) = patch(json!({ "immutability": { "days": 60 } })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (_, list) = admin.get("/backup-stores").await;
    assert_eq!(
        list["items"][0]["spec"]["immutability"],
        json!({ "days": 60 })
    );
    assert_eq!(
        env.cluster
            .get_by_name::<BackupStoreSpec>("st")
            .unwrap()
            .unwrap()
            .spec
            .immutability
            .map(|i| i.days),
        Some(60)
    );
}

fn doc(kind: &str, name: &str, spec: Value) -> Value {
    json!({ "apiVersion": "orbivisor.io/v1", "kind": kind, "metadata": { "name": name }, "spec": spec })
}

/// 이름이 `name`인 계획 단계
fn step(plan: &Value, name: &str) -> Value {
    plan["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no step {name}: {plan}"))
        .clone()
}

/// 선언형: 풀·저장소 정책 줄이기·끄기(적용 묶음에서 칸을 뺌)는 계획 단계에서 막힘 `lock_policy_decrease`, 늘리기는 update로 적용된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn declarative_policies_only_grow() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = FakeS3::start("bkt", "AKID", "S3SECRETACCESSKEY").await;
    let target = serde_json::to_value(s3.target(Some("prod"))).unwrap();
    let path = env.dir.path().join("bk");
    let docs = |pool_days: Option<u32>, store_days: Option<u32>| {
        let mut pool = json!({ "backend": { "kind": "dir", "path": path }, "backups": true });
        if let Some(d) = pool_days {
            pool["backup_lock_days"] = json!(d);
        }
        let mut store = json!({ "backend": { "s3": target } });
        if let Some(d) = store_days {
            store["immutability"] = json!({ "days": d });
        }
        // 적용 묶음이 있어야 문서에서 뺀 칸이 끄기로 읽힌다.
        json!({ "documents": [doc("StoragePool", "bk", pool), doc("BackupStore", "st", store)],
                "apply_set": "locks" })
    };
    let (status, started) = admin.post("/apply", docs(Some(7), Some(30))).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let task = admin.wait_task(&started["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let pool_days = || {
        env.cluster
            .get_by_name::<StoragePoolSpec>("bk")
            .unwrap()
            .unwrap()
            .spec
            .backup_lock_days
    };
    let store_days = || {
        env.cluster
            .get_by_name::<BackupStoreSpec>("st")
            .unwrap()
            .unwrap()
            .spec
            .immutability
            .map(|i| i.days)
    };
    assert_eq!((pool_days(), store_days()), (Some(7), Some(30)));

    for (p, s) in [(Some(6), Some(29)), (None, None)] {
        let (status, plan) = admin.post("/apply?dry_run=true", docs(p, s)).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        for name in ["bk", "st"] {
            let st = step(&plan, name);
            assert_eq!(st["action"], "blocked", "{plan}");
            assert_eq!(st["problems"][0]["code"], "lock_policy_decrease", "{plan}");
        }
    }
    let (status, started) = admin.post("/apply", docs(Some(8), Some(31))).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let task = admin.wait_task(&started["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!((pool_days(), store_days()), (Some(8), Some(31)));
}

/// 증분 체인: 잠긴 자식은 지우지 못하고(409 `backup_locked`), 자식이 있는 부모도 지우지 못한다(409 `backup_in_use`) —
/// 잠긴 자식이 체인을 지킨다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_locked_child_keeps_its_chain() {
    let env = env().await;
    let admin = env.admin().await;
    backup_pool(&env, "bk", None).await;
    let vm = Uuid::now_v7();
    let parent = ready_backup(&env, "web-full", "bk", vm, None, now() - DAY).await;
    let child = ready_backup(&env, "web-incr", "bk", vm, None, now()).await;
    set_status(&env, child.id, |s| s.parent = Some(parent.id)).await;
    let (status, got) = admin
        .post("/backups/web-incr/actions/lock", json!({ "days": 5 }))
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_error(
        &admin.delete("/backups/web-incr").await,
        StatusCode::CONFLICT,
        "backup_locked",
    );
    for path in ["/backups/web-full", "/backups/web-full?force=true"] {
        assert_error(
            &admin.delete(path).await,
            StatusCode::CONFLICT,
            "backup_in_use",
        );
    }
    assert!(delete_tasks(&env).is_empty());
}

/// 백업 작업 보존: 보존 규칙이 고른 백업 가운데 잠긴 것은 지우지 않고(오류 아님) `last_run.kept_locked`에 센다. 잠기지
/// 않은 것은 지운다. 랜섬웨어 사건이 열린 VM의 백업은 의심이 시작된 뒤에 만든 것만 지운다(계획 203).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retention_skips_locked_backups() {
    let env = env().await;
    let admin = env.admin().await;
    backup_pool(&env, "bk", None).await;
    let (status, job) = admin
        .post(
            "/backup-jobs",
            json!({ "name": "nightly", "spec": {
                "vms": { "all": true }, "pool": "bk",
                "schedule": { "at": "03:00" }, "keep": { "last": 1 },
            }}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let job: Uuid = job["id"].as_str().unwrap().parse().unwrap();
    let vm = Uuid::now_v7();
    let t = now() - 10 * DAY;
    let a = ready_backup(&env, "web-a", "bk", vm, Some(job), t).await;
    let b = ready_backup(&env, "web-b", "bk", vm, Some(job), t + DAY).await;
    let c = ready_backup(&env, "web-c", "bk", vm, Some(job), t + 2 * DAY).await;
    let newest = ready_backup(&env, "web-d", "bk", vm, Some(job), t + 3 * DAY).await;
    let attacked = Uuid::now_v7();
    ready_backup(&env, "db-a", "bk", attacked, Some(job), t).await;
    ready_backup(&env, "db-b", "bk", attacked, Some(job), t + DAY).await;
    let since = t + DAY + 3600;
    let late = ready_backup(&env, "db-c", "bk", attacked, Some(job), t + 2 * DAY).await;
    ready_backup(&env, "db-d", "bk", attacked, Some(job), t + 3 * DAY).await;
    let incident: RansomwareIncident = Resource::new(
        "db-1",
        RansomwareIncidentSpec {
            vm: attacked,
            vm_name: "db".into(),
            policy: Uuid::now_v7(),
            policy_name: "all".into(),
            opened_at: now(),
            since,
        },
    );
    env.cluster.create(&incident).await.unwrap();
    for id in [a.id, c.id] {
        set_status(&env, id, |s| {
            s.locked_until = Some(now() + DAY);
            s.lock_reason = Some("manual by admin".into());
        })
        .await;
    }
    let mut got = env.cluster.get::<BackupJobSpec>(job).unwrap().unwrap();
    got.status.next_run = Some(now() + DAY);
    got.status.last_run = Some(JobRunResult {
        started_at: now() - 60,
        finished_at: now() - 30,
        ok: 1,
        failed: 0,
        kept_locked: 0,
    });
    env.cluster
        .update_status::<BackupJobSpec>(job, &got.status)
        .await
        .unwrap();
    let sched = BackupJobScheduler::spawn(
        env.state.clone(),
        BackupJobSchedulerConfig {
            tick: Duration::from_millis(50),
            max_concurrent: 2,
        },
    );
    let deadline = Instant::now() + WAIT;
    loop {
        let kept = env
            .cluster
            .get::<BackupJobSpec>(job)
            .unwrap()
            .unwrap()
            .status
            .last_run
            .unwrap()
            .kept_locked;
        if kept == 2 && delete_tasks(&env).len() >= 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "kept {kept}, {:?}",
            delete_tasks(&env)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    sched.shutdown().await;
    let mut deleted = delete_tasks(&env);
    deleted.sort();
    assert_eq!(deleted, [b.id, late.id]);
    let _ = newest;
    let (_, job) = admin.get(&format!("/backup-jobs/{job}")).await;
    assert_eq!(job["status"]["last_run"]["kept_locked"], 2, "{job}");
}
