//! 의심 백업 탐지(계획 78 §5): 실행 중인 VM(가짜 하이퍼바이저의 fleecing NBD — qemu 없이)을 백업 풀 안 저장소에 백업한다.
//! 평범한 백업 넷 뒤 디스크 대부분을 무작위 데이터로 바꾼 백업이 의심이 되고, 앞 백업이 자동으로 잠기며(까닭·14일),
//! `dismiss-suspicion`으로 오탐 표시한 백업은 다음 판정의 기준에 든다. 기록이 모자라거나 원래 안 눌리는 VM이면 판정하지
//! 않고, 자동 잠금은 이미 더 긴 손 잠금을 줄이지 않고, 옛 노드가 있으면 판정하지 않는다. 경보는 `alerts.rs`.

mod common;

use std::sync::Arc;

use common::acme::drop_feature;
use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_store::format::StoreInfo;
use orbivisor_types::backup::{Backup, BackupPhase, BackupSpec};
use orbivisor_types::backup_lock::{DAY_SECS, auto_reason};
use orbivisor_types::backup_store::{BackupStore, BackupStoreSpec, StorePhase};
use orbivisor_types::node::BACKUP_SUSPICION;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use orbivisor_types::task::{TaskOp, TaskSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const CHUNK: usize = 4 << 20;
/// 디스크 청크 수(64 MiB)
const CHUNKS: usize = 16;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

async fn create_pool(env: &Env, name: &str, backups: bool) {
    let path = env.dir.path().join(name);
    std::fs::create_dir_all(&path).unwrap();
    let pool = Resource::new(
        name,
        StoragePoolSpec {
            backend: PoolBackend::Dir { path },
            nodes: vec![],
            shared: false,
            backups,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    env.pool_ready(name).await;
}

/// 백업 풀 `bk` 안 저장소 `name`을 준비된 상태로 만든다.
async fn seed_store(env: &Env, name: &str) -> BackupStore {
    let spec: BackupStoreSpec = serde_json::from_value(json!({"backend": {"pool": "bk"}})).unwrap();
    let mut store: BackupStore = Resource::new(name, spec);
    store.status.phase = StorePhase::Ready;
    store.status.store_id = Some(store.id);
    store.status.node = Some(env.node);
    let dir = env
        .dir
        .path()
        .join("bk")
        .join("store")
        .join(store.id.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let info = StoreInfo::new(store.id, None, 1);
    std::fs::write(dir.join("store.json"), serde_json::to_vec(&info).unwrap()).unwrap();
    env.cluster.create(&store).await.unwrap();
    store
}

/// 가짜 저장 장치로 Task를 돌리고, 저장소 `st`와 실행 중인 VM `web`(디스크 하나)을 둔다.
async fn setup() -> (Env, Client, Uuid) {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    let admin = env.admin().await;
    create_pool(&env, "local", false).await;
    create_pool(&env, "bk", true).await;
    seed_store(&env, "st").await;
    let (status, task) = admin
        .post(
            "/volumes",
            json!({"name": "root", "spec": {"pool": "local", "size_bytes": (CHUNKS * CHUNK) as u64, "format": "qcow2"}}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    let mut req = vm_request("web");
    req["spec"]["disks"] = json!([{ "volume": "root", "bus": "virtio-blk" }]);
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let vm: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
    succeeded(&admin.act("web", "start").await);
    (env, admin, vm)
}

fn succeeded(task: &Value) {
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

/// 잘 눌리는 청크(글자 되풀이) — `tag`마다 내용이 다르다.
fn text_chunk(tag: &str) -> Vec<u8> {
    tag.bytes().cycle().take(CHUNK).collect()
}

/// 눌리지 않는 청크(xorshift)
fn random_chunk(seed: u64) -> Vec<u8> {
    let mut x = (seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut out = Vec::with_capacity(CHUNK);
    while out.len() < CHUNK {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

/// 디스크: 청크마다 [`text_chunk`]. `changed`개의 앞 청크는 `round`마다 다르다(평소 바뀌는 양).
fn calm_disk(round: u32, changed: usize) -> Vec<u8> {
    (0..CHUNKS)
        .flat_map(|n| {
            let tag = if n < changed {
                format!("round {round} chunk {n} ")
            } else {
                format!("steady chunk {n} ")
            };
            text_chunk(&tag)
        })
        .collect()
}

/// 디스크 대부분(마지막 둘 빼고)을 무작위 데이터로 덮어쓴 것
fn encrypted_disk(seed: u64) -> Vec<u8> {
    (0..CHUNKS)
        .flat_map(|n| {
            if n < CHUNKS - 2 {
                random_chunk(seed * 100 + n as u64)
            } else {
                text_chunk(&format!("steady chunk {n} "))
            }
        })
        .collect()
}

/// 원래 안 눌리는 디스크(바뀌는 앞 청크도 무작위)
fn media_disk(round: u64, changed: usize) -> Vec<u8> {
    (0..CHUNKS)
        .flat_map(|n| {
            if n < changed {
                random_chunk(round * 1000 + n as u64)
            } else {
                random_chunk(7_000_000 + n as u64)
            }
        })
        .collect()
}

/// VM `vm`의 디스크를 `image`로 두고 저장소 백업 `name`을 만든다. 끝난 Task.
async fn store_backup(env: &Env, admin: &Client, vm: Uuid, image: Vec<u8>, name: &str) -> Value {
    env.hv.set_fleece_images(vm, vec![image]);
    let v = env
        .cluster
        .get::<orbivisor_types::vm::VmSpec>(vm)
        .unwrap()
        .unwrap();
    let b: Backup = Resource::new(
        name,
        BackupSpec {
            vm: v.id,
            vm_name: v.name.clone(),
            pool: String::new(),
            store: Some("st".into()),
            source: None,
            vm_spec: v.spec.clone(),
            job: None,
            origin: None,
            incremental: false,
            max_chain: None,
        },
    );
    env.cluster.create(&b).await.unwrap();
    let mut t: orbivisor_types::task::Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::VmBackup { backup: b.id },
            target: v.id,
            node: env.node,
        },
    );
    t.name = t.id.to_string();
    env.cluster.create(&t).await.unwrap();
    let task = admin.wait_task(&json!({"id": t.id})).await;
    succeeded(&task);
    task
}

fn backup(env: &Env, name: &str) -> Backup {
    env.cluster
        .get_by_name::<BackupSpec>(name)
        .unwrap()
        .unwrap()
}

/// 평범한 백업 넷(첫째는 전체 — 모두 새 청크) 뒤 무작위로 덮어쓴 백업은 의심이다: 판정·까닭이 `ready` 상태에 들고, 앞
/// 백업(마지막 깨끗한 것)이 14일 자동 잠금, Task 경고에 까닭과 잠금. 오탐으로 표시하면(관리자만) 다음 판정의 기준에 든다 —
/// 그래서 같은 정도로 바뀐 다음 백업은 깨끗하다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_encrypted_disk_is_suspicious_and_locks_the_last_clean_backup() {
    let (env, admin, vm) = setup().await;
    for round in 1..=4 {
        let t = store_backup(&env, &admin, vm, calm_disk(round, 1), &format!("b{round}")).await;
        assert!(t["status"]["error"].is_null(), "{t}");
        let b = backup(&env, &format!("b{round}"));
        assert_eq!(b.status.suspicion, None, "{b:?}");
        let stats = b.status.store_stats.unwrap();
        assert!(
            stats.new_raw_bytes > 0 && stats.new_raw_bytes <= stats.logical_bytes,
            "{stats:?}"
        );
        assert!(stats.new_bytes < stats.new_raw_bytes / 10, "{stats:?}");
    }
    assert_eq!(
        backup(&env, "b2").status.store_stats.unwrap().new_raw_bytes,
        CHUNK as u64
    );
    let before = now();
    let t = store_backup(&env, &admin, vm, encrypted_disk(1), "x1").await;
    let x1 = backup(&env, "x1");
    assert_eq!(x1.status.phase, BackupPhase::Ready);
    let s = x1.status.suspicion.clone().expect("suspicious");
    assert!(s.change > 0.8 && s.ratio >= 0.9, "{s:?}");
    assert!(
        (s.baseline_change - 1.0 / CHUNKS as f64).abs() < 1e-9,
        "{s:?}"
    );
    assert!(
        s.reason.contains("88% of the disk changed (usual 6%)"),
        "{}",
        s.reason
    );
    assert_eq!(s.dismissed_at, None);
    let warning = t["status"]["error"].as_str().unwrap();
    assert!(
        warning.contains("suspicious backup: 88% of the disk"),
        "{warning}"
    );
    assert!(
        warning.contains("the last clean backup b4 is locked until"),
        "{warning}"
    );
    // 마지막 깨끗한 백업 b4가 14일 잠김
    let b4 = backup(&env, "b4");
    let until = b4.status.locked_until.unwrap();
    assert!(
        until >= before + 14 * DAY_SECS && until <= now() + 14 * DAY_SECS,
        "{until}"
    );
    assert_eq!(
        b4.status.lock_reason.as_deref(),
        Some(auto_reason("x1").as_str())
    );
    assert_eq!(backup(&env, "b3").status.locked_until, None);
    let (status, got) = admin.delete("/backups/b4").await;
    assert_eq!(status, StatusCode::CONFLICT, "{got}");
    assert_eq!(got["code"], "backup_locked");
    assert!(
        got["message"]
            .as_str()
            .unwrap()
            .contains("last clean backup before suspicious x1"),
        "{got}"
    );
    let (_, view) = admin.get("/backups/b4").await;
    assert_eq!(view["status"]["lock"]["source"], "auto", "{view}");
    let (_, view) = admin.get("/backups/x1").await;
    assert_eq!(
        view["status"]["suspicion"]["reason"],
        s.reason.as_str(),
        "{view}"
    );

    // 둘째 공격도 의심 — 기준은 여전히 b1~b4(x1은 빠짐), 마지막 깨끗한 것도 b4(이미 잠김 — 그대로 늘림)
    store_backup(&env, &admin, vm, encrypted_disk(2), "x2").await;
    assert!(backup(&env, "x2").status.suspicion.is_some());
    assert!(backup(&env, "b4").status.locked_until.unwrap() >= until);

    // 오탐 표시: 관리자만, 판정이 없으면 409, 표시하면 dismissed_by·dismissed_at(다시 해도 200)
    let user = env.user("ops", "operator").await;
    let (status, got) = user
        .post("/backups/x1/actions/dismiss-suspicion", Value::Null)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{got}");
    let (status, got) = admin
        .post("/backups/b1/actions/dismiss-suspicion", Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{got}");
    assert_eq!(got["code"], "backup_not_suspicious");
    for id in ["x1", "x2"] {
        let (status, got) = admin
            .post(
                &format!("/backups/{id}/actions/dismiss-suspicion"),
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{got}");
        assert_eq!(got["status"]["suspicion"]["dismissed_by"], "admin", "{got}");
        assert!(got["status"]["suspicion"]["dismissed_at"].is_u64(), "{got}");
    }
    let at = backup(&env, "x1").status.suspicion.unwrap().dismissed_at;
    let (status, _) = admin
        .post("/backups/x1/actions/dismiss-suspicion", Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        backup(&env, "x1").status.suspicion.unwrap().dismissed_at,
        at
    );
    // 감사
    env.audit_written().await;
    let (_, audit) = admin.get("/audit?since=0").await;
    assert!(
        audit.to_string().contains("backup dismiss-suspicion x1"),
        "{audit}"
    );

    // 무시한 x1·x2가 기준에 든다: 기준 10개 중 바뀐 비율 중앙값이 오르지만(b1 1.0, b2~b4 1/16, x1·x2 ~0.9) 압축률
    // 중앙값도 1을 향한다 — 여섯 개(b1 0.0x, b2~b4 0.0x, x1·x2 1.0)의 압축률 중앙값은 여전히 작아 판정하고, 바뀐 비율
    // 중앙값 (1/16 + 0.875)/2 ≈ 0.47의 3배는 1을 넘으므로 같은 공격은 이제 깨끗하다.
    let t = store_backup(&env, &admin, vm, encrypted_disk(3), "x3").await;
    assert_eq!(backup(&env, "x3").status.suspicion, None, "{t}");
    assert!(t["status"]["error"].is_null(), "{t}");
}

/// 앞선 깨끗한 백업이 셋보다 적으면 판정하지 않는다(무작위로 덮어써도 의심이 아니고 잠그지 않는다).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn too_little_history_is_not_assessed() {
    let (env, admin, vm) = setup().await;
    for round in 1..=2 {
        store_backup(&env, &admin, vm, calm_disk(round, 1), &format!("b{round}")).await;
    }
    let t = store_backup(&env, &admin, vm, encrypted_disk(1), "x1").await;
    assert!(t["status"]["error"].is_null(), "{t}");
    assert_eq!(backup(&env, "x1").status.suspicion, None);
    assert_eq!(backup(&env, "b2").status.locked_until, None);
}

/// 원래 잘 안 눌리는 VM(미디어·암호화된 DB)은 판정하지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn incompressible_vms_are_not_assessed() {
    let (env, admin, vm) = setup().await;
    for round in 1..=4 {
        store_backup(&env, &admin, vm, media_disk(round, 1), &format!("b{round}")).await;
        let s = backup(&env, &format!("b{round}"))
            .status
            .store_stats
            .unwrap();
        assert!(s.new_bytes as f64 >= 0.9 * s.new_raw_bytes as f64, "{s:?}");
    }
    store_backup(&env, &admin, vm, encrypted_disk(1), "x1").await;
    assert_eq!(backup(&env, "x1").status.suspicion, None);
    assert_eq!(backup(&env, "b4").status.locked_until, None);
}

/// 자동 잠금은 이미 더 긴 손 잠금을 줄이지 않는다(끝·까닭 그대로). 옛 노드가 있으면 판정하지 않고 오탐 표시도 409.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_locks_never_shorten_and_wait_for_every_node() {
    let (env, admin, vm) = setup().await;
    for round in 1..=4 {
        store_backup(&env, &admin, vm, calm_disk(round, 1), &format!("b{round}")).await;
    }
    let (status, got) = admin
        .post("/backups/b4/actions/lock", json!({"days": 60}))
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let manual = backup(&env, "b4").status.locked_until.unwrap();
    store_backup(&env, &admin, vm, encrypted_disk(1), "x1").await;
    assert!(backup(&env, "x1").status.suspicion.is_some());
    let b4 = backup(&env, "b4");
    assert_eq!(b4.status.locked_until, Some(manual));
    assert_eq!(b4.status.lock_reason.as_deref(), Some("manual by admin"));

    // 옛 노드(기능을 알리지 않음): 판정·자동 잠금 없음, 오탐 표시 409
    drop_feature(&env.cluster, env.node, BACKUP_SUSPICION).await;
    store_backup(&env, &admin, vm, encrypted_disk(2), "x2").await;
    assert_eq!(backup(&env, "x2").status.suspicion, None);
    let (status, got) = admin
        .post("/backups/x1/actions/dismiss-suspicion", Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{got}");
    assert_eq!(got["code"], "cluster_upgrading");
}
