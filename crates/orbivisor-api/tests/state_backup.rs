//! 클러스터 상태 백업(계획 143-2): `/cluster/state-backup` 설정·키·실행·파일 목록·내려받기, Task `state-backup`(봉인해 쓰고
//! 보관 개수만 남김, 쓰기 실패면 `last_error`·지우지 않음), 리더 일정, 권한·감사, 업그레이드 사전 점검의 `state_backup` 경고.
//! 저장소는 가짜 S3다(qemu 도구가 필요 없다).

mod common;

use common::{Client, Env};
use orbivisor_store::Backend;
use orbivisor_store::crypto::MasterKey;
use orbivisor_store::fake_s3::FakeS3;
use orbivisor_store::state_file;
use orbivisor_types::state_backup::{STATE_BACKUP_NAME, StateBackupSpec};
use orbivisor_types::task::{TaskOp, TaskSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// 가짜 S3 저장소 `s3`(접두사 `prod`)를 만든다.
async fn s3_store(admin: &Client) -> FakeS3 {
    let s3 = FakeS3::start("bkt", "AKID", "secret-key-123").await;
    let target = s3.target(Some("prod"));
    let (status, created) = admin
        .post(
            "/backup-stores",
            json!({ "name": "s3", "spec": { "backend": { "s3": serde_json::to_value(&target).unwrap() } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let task = admin.wait_task(&created["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    s3
}

fn cluster_id(env: &Env) -> String {
    let (_, info) = env
        .cluster
        .list::<orbivisor_types::cluster::ClusterSpec>()
        .unwrap();
    info[0].id.to_string()
}

fn state_files(s3: &FakeS3, cluster: &str) -> Vec<String> {
    s3.objects()
        .keys()
        .into_iter()
        .filter(|k| k.starts_with(&format!("prod/state/{cluster}/")))
        .collect()
}

async fn set(admin: &Client, keep: u32) -> Value {
    let (status, view) = admin
        .put(
            "/cluster/state-backup",
            json!({ "store": "s3", "schedule": { "at": "02:30" }, "keep": keep }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    view
}

async fn new_key(admin: &Client) -> (String, String) {
    let (status, k) = admin.post("/cluster/state-backup/key", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{k}");
    (
        k["recovery_key"].as_str().unwrap().to_string(),
        k["key_fingerprint"].as_str().unwrap().to_string(),
    )
}

async fn run(admin: &Client) -> Value {
    let (status, task) = admin.post("/cluster/state-backup/run", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await
}

/// 세 번 돌리면 보관 2개만 남고, 새 파일은 복구 키로 풀려 상태 전체(백업 저장소 리소스 포함)와 머리가 맞다. 목록은 새것부터,
/// 내려받기는 저장소의 바이트 그대로다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_writes_encrypted_file_and_prunes() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = s3_store(&admin).await;
    let id = cluster_id(&env);
    set(&admin, 2).await;
    let (recovery, fp) = new_key(&admin).await;
    for i in 0..3 {
        if i > 0 {
            // 파일 이름은 초 단위다.
            tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        }
        let task = run(&admin).await;
        assert_eq!(task["status"]["state"], "succeeded", "{task}");
    }
    let mut keys = state_files(&s3, &id);
    keys.sort();
    assert_eq!(keys.len(), 2, "{keys:?}");

    let (status, files) = admin.get("/cluster/state-backup/files").await;
    assert_eq!(status, StatusCode::OK, "{files}");
    let files = files.as_array().unwrap();
    assert_eq!(files.len(), 2, "{files:?}");
    let newest = files[0]["name"].as_str().unwrap().to_string();
    assert!(keys[1].ends_with(&newest), "{keys:?} {newest}");
    assert!(files[0]["created_at"].as_u64() >= files[1]["created_at"].as_u64());
    assert!(files[0]["last_log_index"].as_u64().unwrap() > 0);

    let (_, view) = admin.get("/cluster/state-backup").await;
    assert_eq!(view["status"]["last_file"], newest, "{view}");
    assert!(view["status"]["last_ok"].as_u64().is_some(), "{view}");
    assert!(view["status"].get("last_error").is_none(), "{view}");

    let resp = admin
        .http
        .get(format!(
            "{}/api/v1/cluster/state-backup/files/{newest}",
            admin.base
        ))
        .bearer_auth(admin.token.as_ref().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["content-type"], "application/octet-stream");
    let bytes = resp.bytes().await.unwrap().to_vec();
    assert_eq!(bytes, s3.objects().get(&keys[1]).await.unwrap());

    let mk = MasterKey::from_recovery_key(&recovery).unwrap();
    let (header, plain) = state_file::decode(&bytes, &mk).unwrap();
    assert_eq!(header.cluster_id.to_string(), id);
    assert_eq!(header.key_fingerprint, fp);
    assert_eq!(
        header.schema_version,
        orbivisor_cluster::store::SCHEMA_VERSION
    );
    let data: Value = serde_json::from_slice(&plain).unwrap();
    let objects = data["objects"].as_array().unwrap();
    assert!(
        objects
            .iter()
            .any(|o| o[0] == "backup-store" && o[1]["name"] == "s3"),
        "the backup holds the whole state"
    );
    // 같은 내용을 지금 노드에서 뜬 것과 견준다(그사이 Task가 더 썼으므로 백업 저장소 리소스만).
    let (_, now) = env.cluster.export_state().unwrap();
    let now: Value = serde_json::from_slice(&now).unwrap();
    let store_of = |d: &Value| {
        d["objects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o[0] == "backup-store")
            .map(|o| o[1]["spec"].clone())
    };
    assert_eq!(store_of(&data), store_of(&now));
}

/// 저장된 비밀을 잠근 클러스터(계획 172): 파일의 본문에 그 키가 들고, 스냅숏에는 평문 비밀이 없다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sealed_cluster_puts_its_keys_inside_the_file() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = s3_store(&admin).await;
    set(&admin, 2).await;
    let (recovery, _) = new_key(&admin).await;
    common::lock_ca(&env.cluster).await;
    let (status, v) = admin.post("/cluster/secrets/seal", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    orbivisor_api::key_ring::sync_once(&env.state).await;
    orbivisor_api::stored_secrets::tick(&env.state, 1)
        .await
        .unwrap();
    let task = run(&admin).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let files = state_files(&s3, &cluster_id(&env));
    let bytes = s3.objects().get(&files[0]).await.unwrap();
    let mk = MasterKey::from_recovery_key(&recovery).unwrap();
    let file = state_file::decode_with_keys(&bytes, &mk).unwrap();
    let (_, v) = admin.get("/cluster/secrets").await;
    let key = env.state.keys.get(v["current"].as_str().unwrap()).unwrap();
    assert_eq!(file.secret_keys.len(), 1);
    assert_eq!(file.secret_keys[0][..], key.as_bytes()[..]);
    // S3 저장소의 비밀 키는 잠근 꼴로만 있고, 파일의 키로 풀린다.
    let mut data: Value = serde_json::from_slice(&file.plain).unwrap();
    let objects = data["objects"].as_array_mut().unwrap();
    let store = objects.iter_mut().find(|o| o[0] == "backup-store").unwrap();
    let field = "/1/spec/backend/s3/secret_access_key";
    let sealed = store.pointer(field).unwrap().as_str().unwrap().to_string();
    assert!(orbivisor_types::sealed::is_sealed(&sealed), "{sealed}");
    let id: uuid::Uuid = serde_json::from_value(store[1]["id"].clone()).unwrap();
    let mut spec = store[1]["spec"].take();
    let kind = orbivisor_types::resource::Kind::BackupStore;
    let ring = &*env.state.keys;
    assert!(orbivisor_types::sealed::open(
        kind,
        id,
        &mut spec,
        &mut Value::Null,
        ring
    ));
    assert_ne!(spec["backend"]["s3"]["secret_access_key"], sealed);
}

/// 키·저장소가 없으면 409, 이름이 꼴에 맞지 않으면 400, 없는 파일은 404
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_key_no_store_and_file_names() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/cluster/state-backup/run", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "state_backup_no_key", "{body}");
    new_key(&admin).await;
    let (status, body) = admin.post("/cluster/state-backup/run", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "state_backup_no_store", "{body}");
    // 없는 저장소·범위 밖 보관 개수는 400
    let (status, body) = admin
        .put(
            "/cluster/state-backup",
            json!({ "store": "nope", "schedule": { "at": "02:30" }, "keep": 3 }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let _s3 = s3_store(&admin).await;
    for keep in [0, 366] {
        let (status, body) = admin
            .put(
                "/cluster/state-backup",
                json!({ "store": "s3", "schedule": { "at": "02:30" }, "keep": keep }),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    // 키는 몸으로 받지 않는다.
    let (status, body) = admin
        .put(
            "/cluster/state-backup",
            json!({ "store": "s3", "schedule": { "at": "02:30" }, "keep": 3, "key": "00" }),
            None,
        )
        .await;
    assert!(status.is_client_error(), "{body}");
    set(&admin, 3).await;
    for bad in [
        "..%2Fx",
        "x.osb",
        "20261222T023000Z.osb.json",
        "..%2F..%2Fstore.json",
    ] {
        let (status, body) = admin
            .get(&format!("/cluster/state-backup/files/{bad}"))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
    let (status, body) = admin
        .get("/cluster/state-backup/files/20200101T000000Z.osb")
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// 키는 응답(GET·PUT)에 없고 지문만, 돌리면 지문이 바뀐다. 복구 키는 만들 때만 온다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn key_never_in_get_and_rotation_changes_the_fingerprint() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (_, view) = admin.get("/cluster/state-backup").await;
    assert_eq!(view["schedule"]["at"], "02:30", "{view}");
    assert_eq!(view["keep"], 14, "{view}");
    assert!(view.get("key_fingerprint").is_none(), "{view}");
    let (recovery, fp) = new_key(&admin).await;
    let stored = env
        .cluster
        .get_by_name::<StateBackupSpec>(STATE_BACKUP_NAME)
        .unwrap()
        .unwrap();
    let hex = stored.spec.key.as_ref().unwrap().expose().to_string();
    assert_eq!(hex.len(), 64);
    let (_, view) = admin.get("/cluster/state-backup").await;
    let text = view.to_string();
    assert!(!text.contains(&hex) && !text.contains(&recovery), "{text}");
    assert!(view.get("key").is_none(), "{view}");
    assert_eq!(view["key_fingerprint"], fp, "{view}");
    assert_eq!(
        MasterKey::from_recovery_key(&recovery)
            .unwrap()
            .as_bytes()
            .to_vec(),
        ::hex::decode(&hex).unwrap()
    );
    let _s3 = s3_store(&admin).await;
    let put = set(&admin, 5).await;
    assert!(!put.to_string().contains(&hex), "{put}");
    assert_eq!(put["key_fingerprint"], fp, "PUT keeps the key: {put}");

    let (recovery2, fp2) = new_key(&admin).await;
    assert_ne!(fp, fp2);
    assert_ne!(recovery, recovery2);
    let (_, view) = admin.get("/cluster/state-backup").await;
    assert_eq!(view["key_fingerprint"], fp2, "{view}");
    // 감사에도 키가 없다.
    env.audit_written().await;
    let (_, audit) = admin.get("/audit?limit=100").await;
    let audit = audit.to_string();
    assert!(
        !audit.contains(&hex) && !audit.contains(&recovery2),
        "{audit}"
    );
}

/// admin만: operator·viewer는 읽기도 403
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_admin_403() {
    let env = Env::start().await;
    let operator = env.user("op1", "operator").await;
    let viewer = env.user("viewer1", "viewer").await;
    for c in [&operator, &viewer] {
        assert_eq!(
            c.get("/cluster/state-backup").await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            c.get("/cluster/state-backup/files").await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            c.get("/cluster/state-backup/files/20261222T023000Z.osb")
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            c.post("/cluster/state-backup/key", json!({})).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            c.post("/cluster/state-backup/run", json!({})).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            c.put(
                "/cluster/state-backup",
                json!({ "schedule": { "at": "02:30" }, "keep": 3 }),
                None
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
}

/// 설정·키·실행·내려받기는 감사에 남는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audit_on_set_run_download() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let _s3 = s3_store(&admin).await;
    set(&admin, 3).await;
    new_key(&admin).await;
    let task = run(&admin).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (_, files) = admin.get("/cluster/state-backup/files").await;
    let name = files[0]["name"].as_str().unwrap().to_string();
    let (status, _) = admin
        .get(&format!("/cluster/state-backup/files/{name}"))
        .await;
    assert_eq!(status, StatusCode::OK);
    // 감사는 배경 스레드가 쓴다 — 마지막에 한 내려받기가 적힐 때까지 기다린다.
    let download = format!("state-backup download {name}");
    let mut details: Vec<String> = Vec::new();
    for _ in 0..100 {
        let (_, audit) = admin.get("/audit?limit=200").await;
        details = audit["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["detail"].as_str().map(str::to_string))
            .collect();
        if details.iter().any(|d| d.starts_with(&download)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    for want in [
        "state-backup set store=s3",
        "state-backup key create",
        "state-backup run to s3",
        &download,
    ] {
        assert!(
            details.iter().any(|d| d.starts_with(want)),
            "{want}: {details:?}"
        );
    }
}

/// 저장소 쓰기가 실패하면 Task가 실패하고 `last_error`에 까닭, 있던 파일은 그대로다. 다음 성공은 `last_error`를 지운다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backend_failure_sets_last_error_and_keeps_files() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = s3_store(&admin).await;
    let id = cluster_id(&env);
    set(&admin, 1).await;
    new_key(&admin).await;
    assert_eq!(run(&admin).await["status"]["state"], "succeeded");
    let before = state_files(&s3, &id);
    assert_eq!(before.len(), 1);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    s3.fail_next(1, 403);
    let task = run(&admin).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let (_, view) = admin.get("/cluster/state-backup").await;
    let err = view["status"]["last_error"].as_str().unwrap();
    assert!(err.contains("s3"), "{view}");
    assert_eq!(state_files(&s3, &id), before);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(run(&admin).await["status"]["state"], "succeeded");
    let (_, view) = admin.get("/cluster/state-backup").await;
    assert!(view["status"].get("last_error").is_none(), "{view}");
    // 보관 1: 새 파일 하나만
    let after = state_files(&s3, &id);
    assert_eq!(after.len(), 1);
    assert_ne!(after, before);
}

fn state_tasks(env: &Env) -> usize {
    env.cluster
        .list::<TaskSpec>()
        .unwrap()
        .1
        .iter()
        .filter(|t| t.spec.op == TaskOp::StateBackup)
        .count()
}

/// 리더의 일정: 키·저장소가 없으면 아무것도 하지 않고, 있으면 다음 시각을 적고, 지나면 Task 하나를 만든 뒤 다음 시각으로 옮긴다.
/// 끝나지 않은 Task가 있으면 또 만들지 않는다(노드 하나 — 리더가 아닐 때 그만두는 것은 `tick` 첫 줄이 본다).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scheduler_only_on_leader() {
    let mut env = Env::start().await;
    env.stop_runner().await;
    let admin = env.admin().await;
    let now = 1_900_000_000; // 2030-03-17T17:46:40Z
    orbivisor_api::state_backup::tick(&env.state, now).await;
    assert_eq!(state_tasks(&env), 0);
    let _s3 = s3_store_without_runner(&env, &admin).await;
    set(&admin, 3).await;
    orbivisor_api::state_backup::tick(&env.state, now).await;
    let (_, view) = admin.get("/cluster/state-backup").await;
    assert!(view["status"].get("next_run").is_none(), "no key: {view}");
    new_key(&admin).await;
    orbivisor_api::state_backup::tick(&env.state, now).await;
    let (_, view) = admin.get("/cluster/state-backup").await;
    let next = view["status"]["next_run"].as_u64().unwrap();
    assert_eq!(next % 86_400, 2 * 3600 + 30 * 60, "{view}");
    assert!(next > now);
    assert_eq!(state_tasks(&env), 0);
    orbivisor_api::state_backup::tick(&env.state, next).await;
    assert_eq!(state_tasks(&env), 1);
    let (_, view) = admin.get("/cluster/state-backup").await;
    assert_eq!(view["status"]["next_run"], next + 86_400, "{view}");
    // 앞 Task가 끝나지 않았다(실행기를 멈춰 둠) — 또 만들지 않는다.
    orbivisor_api::state_backup::tick(&env.state, next + 86_400).await;
    assert_eq!(state_tasks(&env), 1);
}

/// 실행기가 멈춘 채 준비된 S3 저장소 리소스를 바로 만든다.
async fn s3_store_without_runner(env: &Env, _admin: &Client) -> FakeS3 {
    use orbivisor_types::backup_store::{BackupStoreSpec, StorePhase};
    let s3 = FakeS3::start("bkt", "AKID", "secret-key-123").await;
    let target = s3.target(Some("prod"));
    let spec: BackupStoreSpec = serde_json::from_value(
        json!({ "backend": { "s3": serde_json::to_value(&target).unwrap() } }),
    )
    .unwrap();
    let mut store: orbivisor_types::backup_store::BackupStore =
        orbivisor_types::resource::Resource::new("s3", spec);
    store.status.phase = StorePhase::Ready;
    store.status.store_id = Some(store.id);
    env.cluster.create(&store).await.unwrap();
    s3
}

/// 업그레이드 사전 점검: 24시간 안에 성공한 상태 백업이 없으면 경고(막지 않음), 있으면 없다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upgrade_precheck_warns_without_recent_backup() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let warned = |plan: &Value| {
        plan["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["code"] == "state_backup" && c["level"] == "warning")
    };
    let (status, plan) = admin.get("/cluster-upgrades/check").await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert!(warned(&plan), "{plan}");
    let _s3 = s3_store(&admin).await;
    set(&admin, 3).await;
    new_key(&admin).await;
    assert_eq!(run(&admin).await["status"]["state"], "succeeded");
    let (_, plan) = admin.get("/cluster-upgrades/check").await;
    assert!(!warned(&plan), "{plan}");
}

/// 섞인 판: 옛 노드는 새 종류·Task를 풀지 못하므로 설정·키·실행은 409 `cluster_upgrading`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mixed_versions_are_refused() {
    let env = Env::start().await;
    let admin = env.admin().await;
    env.without_feature(orbivisor_types::node::STATE_BACKUP)
        .await;
    let (status, body) = admin
        .put(
            "/cluster/state-backup",
            json!({ "schedule": { "at": "02:30" }, "keep": 3 }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading", "{body}");
    let (status, body) = admin.post("/cluster/state-backup/key", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading", "{body}");
}

/// 설정 바꾸기와 키 만들기가 동시에 와도 서로를 되돌리지 않는다(리비전을 걸고 다시 읽어 쓴다) — 남은 키는 마지막으로 받은
/// 복구 키의 것이다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_settings_and_key_keep_both() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let _s3 = s3_store(&admin).await;
    set(&admin, 3).await;
    for keep in 4..12 {
        let (_, (_, fp)) = tokio::join!(set(&admin, keep), new_key(&admin));
        let (_, view) = admin.get("/cluster/state-backup").await;
        assert_eq!(view["keep"], keep, "{view}");
        assert_eq!(view["key_fingerprint"], fp, "{view}");
    }
}

/// 유닉스 초 → 상태 백업 파일 이름(`YYYYMMDDTHHMMSSZ.osb`)
fn name_at(at: i64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp(at).unwrap();
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z.osb",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// 같은 초의 이름이 이미 있으면 덮어쓰지 않고 `-1`을 붙인다. 머리를 읽지 못하는 파일은 목록에서 빠지고 보관 정리가 세지도
/// 지우지도 않는다. `-N` 이름도 내려받을 수 있다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_second_name_gets_a_suffix() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = s3_store(&admin).await;
    let id = cluster_id(&env);
    set(&admin, 1).await;
    new_key(&admin).await;
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let taken: Vec<String> = (now - 2..now + 30).map(name_at).collect();
    for name in &taken {
        s3.objects()
            .put(&format!("prod/state/{id}/{name}"), b"junk".to_vec())
            .await
            .unwrap();
    }
    assert_eq!(run(&admin).await["status"]["state"], "succeeded");
    for name in &taken {
        assert_eq!(
            s3.objects()
                .get(&format!("prod/state/{id}/{name}"))
                .await
                .unwrap(),
            b"junk",
            "{name} was overwritten or removed"
        );
    }
    let (status, files) = admin.get("/cluster/state-backup/files").await;
    assert_eq!(status, StatusCode::OK, "{files}");
    let files = files.as_array().unwrap();
    assert_eq!(files.len(), 1, "{files:?}");
    let name = files[0]["name"].as_str().unwrap();
    assert!(name.ends_with("Z-1.osb"), "{name}");
    assert!(taken.contains(&name.replace("-1.osb", ".osb")), "{name}");
    let (_, view) = admin.get("/cluster/state-backup").await;
    assert_eq!(view["status"]["last_file"], name, "{view}");
    let (status, _) = admin
        .get(&format!("/cluster/state-backup/files/{name}"))
        .await;
    assert_eq!(status, StatusCode::OK);
}

/// 보관 정리는 이름(쓴 노드의 시계)이 아니라 머리의 로그 위치로 오래된 것을 지운다: 시계가 앞선 노드가 쓴 듯한 먼 미래
/// 이름의 옛 파일이 지워지고 방금 쓴 파일이 남는다. 목록도 로그 위치가 큰 것부터다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prune_orders_by_log_index_not_name() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = s3_store(&admin).await;
    let id = cluster_id(&env);
    set(&admin, 2).await;
    new_key(&admin).await;
    let header = state_file::StateFileHeader {
        format: state_file::FORMAT,
        cluster_id: id.parse().unwrap(),
        cluster_name: "x".into(),
        created_at: 32_503_680_000,
        last_log_index: 1,
        last_log_term: 1,
        schema_version: orbivisor_cluster::store::SCHEMA_VERSION,
        orbivisord_version: "0.1.0".into(),
        sha256: String::new(),
        key_fingerprint: String::new(),
    };
    let skewed = format!("prod/state/{id}/29991231T235959Z.osb");
    s3.objects()
        .put(
            &skewed,
            state_file::encode(&header, b"{}", &MasterKey::generate()),
        )
        .await
        .unwrap();
    assert_eq!(run(&admin).await["status"]["state"], "succeeded");
    // 둘(보관 2): 정리하지 않는다. 목록은 로그 위치 차례(먼 미래 이름이 뒤)
    let (_, files) = admin.get("/cluster/state-backup/files").await;
    let names: Vec<&str> = files
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 2, "{files}");
    assert_eq!(names[1], "29991231T235959Z.osb", "{files}");
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(run(&admin).await["status"]["state"], "succeeded");
    let keys = state_files(&s3, &id);
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert!(!keys.contains(&skewed), "{keys:?}");
    let (_, view) = admin.get("/cluster/state-backup").await;
    let last = view["status"]["last_file"].as_str().unwrap();
    assert!(keys.iter().any(|k| k.ends_with(last)), "{keys:?} {last}");
}
