//! S3 저장소의 시점 되돌리기(계획 78-3 — 설계 §4): 버전 관리 가짜 S3에 백업 둘 → 공격자가 Orbivisor의 S3 키로 매니페스트·
//! 청크를 지우고 매니페스트 하나와 `store.json`을 덮어씀(공격 뒤에 백업 하나 더, 공격자의 쓰레기 스냅샷 하나) → 미리 보기 수
//! → 되돌림 → 지운 백업의 Backup이 다시 생기고 디스크가 그대로이며 검증을 지남, 공격 뒤의 백업(Raft에 있음)은 그대로이고
//! 쓰레기만 가려짐 → 다시 되돌려도 복사 0(멱등). 리뷰 1: 잠긴 백업은 이른 시점으로 되돌려도 `ready`·잠김(지우기 409),
//! 매니페스트가 없어진 잠긴 백업은 `ready`에 오류만, `failed`였던 백업은 되살아남, `owner.json`은 그대로(넘겨받은 뒤
//! 되돌리기 → GC 성공), 버전이 쪽에 갈리고 `Version`·`DeleteMarker`가 묶여 오는 나열. 버킷 보호 상태(초기화·연결 확인),
//! 409(버전 관리 꺼짐·읽지 못함·S3 아님·읽기 전용·저장소를 쓰는 Task·쓰는 중인 백업), 403(`backup.lock` 없음), 400(앞으로의
//! 시각), 별칭 저장소 409 `store_duplicate`. 가짜 S3라 qemu 도구가 필요 없다.

mod common;

use std::sync::Arc;

use common::{Client, Env};
use orbivisor_store::Store;
use orbivisor_store::backend::Backend;
use orbivisor_store::backend::s3::S3Backend;
use orbivisor_store::fake_s3::FakeS3;
use orbivisor_store::format::manifest::ConfigBlob;
use orbivisor_types::backup::{Backup, BackupPhase, BackupSpec, BackupStatus, VerifyState};
use orbivisor_types::backup_store::{
    BackupStore, BackupStoreSpec, BucketVersioning, ObjectLockMode, S3Target, StorePhase,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const MIB: usize = 1 << 20;
/// 가짜 S3의 시계: 백업을 쓴 때
const T0: u64 = 1_700_000_000;
/// 되돌릴 시점(백업 뒤, 공격 앞)
const BEFORE: u64 = T0 + 50;
/// 공격
const ATTACK: u64 = T0 + 100;

fn code(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

fn vm_spec() -> VmSpec {
    serde_json::from_value(json!({
        "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt",
        "disks": [ { "volume": "web-root", "bus": "virtio-blk" } ]
    }))
    .unwrap()
}

fn image(seed: u8, chunks: usize) -> Vec<u8> {
    (0..chunks * 4 * MIB)
        .map(|i| ((i >> 12) as u8).wrapping_mul(31) ^ seed ^ (i as u8))
        .collect()
}

fn backend(target: &S3Target) -> Arc<dyn Backend> {
    Arc::new(S3Backend::new(target, 4).unwrap())
}

/// API로 평문 S3 저장소 `name`을 만들고 초기화를 기다린다.
async fn create_store(admin: &Client, name: &str, target: &S3Target) {
    let (status, created) = admin
        .post(
            "/backup-stores",
            json!({"name": name, "spec": {"backend": {"s3": serde_json::to_value(target).unwrap()}}}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let task = admin.wait_task(&created["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

/// 저장소에 디스크 하나짜리 `ready` 백업을 쓰고 리소스를 만든다(만든 시각은 2023년 — 잠금 정책은 이미 끝났다).
async fn store_backup(
    env: &Env,
    store: &str,
    target: &S3Target,
    name: &str,
    vm: Uuid,
    img: &[u8],
) -> Backup {
    store_backup_with(env, store, target, name, vm, img, |_| {}).await
}

/// [`store_backup`]에 Raft 상태를 바꿔 둔다(`change`).
async fn store_backup_with(
    env: &Env,
    store: &str,
    target: &S3Target,
    name: &str,
    vm: Uuid,
    img: &[u8],
    change: impl FnOnce(&mut BackupStatus),
) -> Backup {
    let s = Store::open(backend(target), None).await.unwrap();
    let mut b: Backup = Resource::new(
        name,
        BackupSpec {
            vm,
            vm_name: "web".into(),
            pool: String::new(),
            vm_spec: vm_spec(),
            job: None,
            origin: None,
            incremental: false,
            max_chain: None,
            source: None,
            store: Some(store.into()),
        },
    );
    let config = ConfigBlob {
        vm_name: "web".into(),
        vm_spec: vm_spec(),
        uefi_vars: false,
        tpm_state: false,
    };
    let m = orbivisor_store::testing::write_backup_with(
        &s,
        vm,
        b.id,
        &[img.to_vec()],
        &config,
        1_690_000_000,
    )
    .await
    .unwrap();
    b.status = BackupStatus {
        phase: BackupPhase::Ready,
        created_at: Some(m.created_at),
        disks: vec![orbivisor_types::backup::BackupDisk {
            name: "disk0".into(),
            file: "disk0.fidx".into(),
            virtual_bytes: img.len() as u64,
            stored_bytes: 0,
            sha256: None,
            encryption: None,
        }],
        ..Default::default()
    };
    change(&mut b.status);
    let status = b.status.clone();
    env.cluster.create(&b).await.unwrap();
    env.cluster
        .update_status::<BackupSpec>(b.id, &status)
        .await
        .unwrap();
    env.cluster.get::<BackupSpec>(b.id).unwrap().unwrap()
}

async fn read_disk(target: &S3Target, vm: Uuid, backup: Uuid) -> Vec<u8> {
    let store = Store::open(backend(target), None).await.unwrap();
    let m = store.read_manifest(vm, backup).await.unwrap();
    let ix = store.read_index(&m, &m.disks[0]).await.unwrap();
    let mut out = Vec::new();
    for (i, id) in ix.ids.iter().enumerate() {
        out.extend(store.get_chunk(id, ix.chunk_len(i) as usize).await.unwrap());
    }
    out
}

/// 저장소(접두사 `p`) 안 키 가운데 `under`로 시작하는 것
fn keys(s3: &FakeS3, p: &str, under: &str) -> Vec<String> {
    s3.objects()
        .keys()
        .into_iter()
        .filter_map(|k| k.strip_prefix(&format!("{p}/")).map(str::to_string))
        .filter(|k| k.starts_with(under))
        .collect()
}

fn store(env: &Env, name: &str) -> BackupStore {
    env.cluster
        .get_by_name::<BackupStoreSpec>(name)
        .unwrap()
        .unwrap()
}

async fn recover(admin: &Client, store: &str, body: Value) -> Value {
    let (status, task) = admin
        .post(&format!("/backup-stores/{store}/actions/recover"), body)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    task
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_versioned_store_recovers_from_deletes_and_overwrites() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = FakeS3::start("bkt", "AKID", "secret-key-123").await;
    s3.set_versioning(BucketVersioning::Enabled);
    s3.set_object_lock(Some((ObjectLockMode::Compliance, 30)));
    s3.objects().set_now(T0);
    let target = s3.target(Some("prod"));
    create_store(&admin, "st", &target).await;
    // 초기화가 버킷 보호 상태를 읽는다.
    let p = store(&env, "st").status.protection.expect("protection");
    assert_eq!(p.versioning, BucketVersioning::Enabled);
    assert_eq!(
        (p.object_lock_mode, p.object_lock_days),
        (Some(ObjectLockMode::Compliance), Some(30))
    );
    assert_eq!(p.warning, None);

    let (vm, img1, img2) = (Uuid::now_v7(), image(1, 2), image(2, 2));
    let b1 = store_backup(&env, "st", &target, "b1", vm, &img1).await;
    let b2 = store_backup(&env, "st", &target, "b2", vm, &img2).await;

    // 공격: Orbivisor의 S3 키로 b1을 지우고(리소스도 — API로 지운 것처럼), 청크를 모두 지우고, b2의 매니페스트를 덮어쓴다.
    s3.objects().set_now(ATTACK);
    let attacker = backend(&target);
    let b1_keys = keys(&s3, "prod", &format!("snapshots/{vm}/{}/", b1.id));
    let chunks = keys(&s3, "prod", "chunks/");
    assert!(
        b1_keys.len() >= 2 && chunks.len() >= 2,
        "{b1_keys:?} {chunks:?}"
    );
    for k in b1_keys.iter().chain(&chunks) {
        attacker.delete(k).await.unwrap();
    }
    let b2_manifest = format!("snapshots/{vm}/{}/index.json", b2.id);
    attacker
        .put(&b2_manifest, b"{\"encrypted\": true}".to_vec())
        .await
        .unwrap();
    env.cluster.delete::<BackupSpec>(b1.id, None).await.unwrap();
    // 공격 뒤의 백업(공격자의 데이터일 수 있다)
    s3.objects().set_now(ATTACK + 50);
    let b3 = store_backup(&env, "st", &target, "b3", vm, &image(3, 1)).await;
    let b3_keys = keys(&s3, "prod", &format!("snapshots/{vm}/{}/", b3.id));
    // 저장소 정보도 덮어쓴다 — 되돌리기는 저장소를 열지 않고 백엔드로 한다.
    attacker
        .put("store.json", b"garbage".to_vec())
        .await
        .unwrap();
    // 어떤 Backup에도 속하지 않는 쓰레기 스냅샷(가린다)
    let junk = format!("snapshots/{vm}/{}/index.json", Uuid::now_v7());
    attacker.put(&junk, b"junk".to_vec()).await.unwrap();
    s3.objects().set_now(ATTACK + 100);
    // 버전이 쪽에 갈리고 한 쪽 안에서 `Version`을 모두 보낸 뒤 `DeleteMarker`를 보내는 나열(리뷰 1 I4)
    s3.set_page_size(3);
    s3.set_split_markers(true);

    // 미리 보기: 셈만, 저장소는 그대로
    let restore = (b1_keys.len() + chunks.len() + 2) as u64;
    let hide = 1;
    let task = recover(&admin, "st", json!({"before": BEFORE, "dry_run": true})).await;
    assert!(
        task["status"]["error"]
            .as_str()
            .unwrap()
            .starts_with("dry run:"),
        "{task}"
    );
    let r = store(&env, "st").status.last_recover.expect("last_recover");
    assert!(
        r.dry_run && r.before == BEFORE && r.error.is_none(),
        "{r:?}"
    );
    assert_eq!(
        (r.summary.restore, r.summary.hide),
        (restore, hide),
        "{r:?}"
    );
    // 공격 뒤의 백업 b3은 이 클러스터의 Backup이라 가리지 않는다.
    assert_eq!(r.summary.skipped_owned, b3_keys.len() as u64, "{r:?}");
    assert!(r.summary.backups_missing.is_empty(), "{r:?}");
    let now_chunks = keys(&s3, "prod", "chunks/");
    assert!(chunks.iter().all(|c| !now_chunks.contains(c)));
    assert!(env.cluster.get::<BackupSpec>(b1.id).unwrap().is_none());

    // 되돌림
    let task = recover(&admin, "st", json!({"before": BEFORE})).await;
    let text = task["status"]["error"].as_str().unwrap();
    assert!(text.contains("metadata verification"), "{text}");
    assert!(
        text.contains("1 backup(s) came back, 0 were revived and 0 are no longer"),
        "{text}"
    );
    let st = store(&env, "st").status;
    let r = st.last_recover.clone().unwrap();
    assert!(!r.dry_run && r.error.is_none(), "{r:?}");
    assert_eq!((r.summary.restore, r.summary.hide), (restore, hide));
    assert_eq!(r.summary.skipped_owned, b3_keys.len() as u64);
    assert_eq!((r.backups_created, r.backups_failed), (1, 0));
    // 잠금을 놓았다.
    assert!(st.gc.is_none() && !st.sweeping, "{st:?}");
    // 지운 백업이 다시 생기고(같은 id, 이 클러스터의 것) 디스크가 그대로다.
    let back = env.cluster.get::<BackupSpec>(b1.id).unwrap().unwrap();
    assert_eq!(back.status.phase, BackupPhase::Ready);
    assert!(back.spec.origin.is_none());
    assert_eq!(back.spec.store.as_deref(), Some("st"));
    assert_eq!(read_disk(&target, vm, b1.id).await, img1);
    assert_eq!(read_disk(&target, vm, b2.id).await, img2);
    // 공격 뒤의 백업(Raft에 있음)은 그대로이고 쓰레기만 가려졌다.
    let b3 = env.cluster.get::<BackupSpec>(b3.id).unwrap().unwrap();
    assert_eq!(b3.status.phase, BackupPhase::Ready);
    assert_eq!(
        keys(&s3, "prod", &format!("snapshots/{vm}/{}/", b3.id)),
        b3_keys
    );
    assert!(!keys(&s3, "prod", "snapshots/").contains(&junk));

    // 다시 해도 복사하지 않는다(리뷰 1 I1).
    let copies = s3.count("copy");
    recover(&admin, "st", json!({"before": BEFORE})).await;
    let r = store(&env, "st").status.last_recover.unwrap();
    assert_eq!((r.summary.restore, r.summary.hide), (0, 0), "{r:?}");
    assert_eq!(s3.count("copy"), copies);
    // 되돌리기가 안내하는 "저장소 검증"은 예약 검증을 켜지 않은 저장소에서도 검증하지 않은 백업을 고른다.
    assert!(store(&env, "st").spec.verify.is_none());
    let (status, t) = admin
        .post("/backup-stores/st/actions/verify", json!({}))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{t}");
    let t = admin.wait_task(&t).await;
    assert_eq!(t["status"]["state"], "succeeded", "{t}");
    assert_eq!(
        store(&env, "st").status.last_verify.unwrap().snapshots,
        3,
        "b1, b2, b3"
    );
    // 되살린 백업이 검증을 지난다.
    let (status, t) = admin
        .post(
            "/backup-stores/st/actions/verify",
            json!({"backups": [b1.id, b2.id]}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{t}");
    let t = admin.wait_task(&t).await;
    assert_eq!(t["status"]["state"], "succeeded", "{t}");
    for id in [b1.id, b2.id] {
        let b = env.cluster.get::<BackupSpec>(id).unwrap().unwrap();
        assert_eq!(b.status.verify.unwrap().state, VerifyState::Ok);
    }
    // 연결 확인도 보호 상태를 돌려준다.
    let (status, check) = admin
        .post("/backup-stores/st/actions/check", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{check}");
    assert_eq!(check["protection"]["versioning"], "enabled", "{check}");
    assert_eq!(check["protection"]["object_lock_mode"], "compliance");
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// 리뷰 1 C1·I2·S2: 잠금 정책(30일)이 있는 저장소를 백업 앞 시점으로 되돌려도 잠긴 백업은 `ready`·잠김 그대로이고 키도
/// 남는다(지우기 409). 매니페스트를 공격자가 지운(옛 버전 없음) 잠긴 백업은 `ready`에 오류만, 잠기지 않은 백업은 `failed`,
/// `failed`였던 백업은 매니페스트가 있으니 `ready`로 되살아난다. 미리 보기도 없어질 백업을 센다. `owner.json`은 되돌리지
/// 않아 넘겨받은 뒤 되돌려도 GC가 돈다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn locked_backups_survive_an_early_recover() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = FakeS3::start("bkt", "AKID", "secret-key-123").await;
    s3.set_versioning(BucketVersioning::Enabled);
    s3.objects().set_now(T0);
    let target = s3.target(Some("prod"));
    let (status, created) = admin
        .post(
            "/backup-stores",
            json!({"name": "st", "spec": {"backend": {"s3": serde_json::to_value(&target).unwrap()},
                   "immutability": {"days": 30}}}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let task = admin.wait_task(&created["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    // 넘겨받기 흉내: 되돌릴 시점의 `owner.json`은 다른 클러스터의 것, 지금은 이 클러스터의 것
    let raw = backend(&target);
    let ours = raw.get("owner.json").await.unwrap();
    s3.objects().set_now(T0 + 10);
    let mut theirs: Value = serde_json::from_slice(&ours).unwrap();
    theirs["cluster"] = json!("old-cluster");
    theirs["ca_fingerprint"] = json!(format!("sha256:{}", "cd".repeat(32)));
    raw.put("owner.json", serde_json::to_vec(&theirs).unwrap())
        .await
        .unwrap();

    // 되돌릴 시점(BEFORE) 뒤의 백업들: 잠긴 b1·b2(지금 만든 것), 잠금이 끝난 b3(2023년), `failed`로 둔 b4
    s3.objects().set_now(ATTACK);
    raw.put("owner.json", ours.clone()).await.unwrap();
    let vm = Uuid::now_v7();
    let now = unix_now();
    let fresh = |s: &mut BackupStatus| s.created_at = Some(now);
    let b1 = store_backup_with(&env, "st", &target, "b1", vm, &image(1, 1), fresh).await;
    let b2 = store_backup_with(&env, "st", &target, "b2", vm, &image(2, 1), fresh).await;
    let b3 = store_backup(&env, "st", &target, "b3", vm, &image(3, 1)).await;
    let b4 = store_backup_with(&env, "st", &target, "b4", vm, &image(4, 1), |s| {
        s.phase = BackupPhase::Failed;
        s.error = Some("snapshot is gone from the store".into());
    })
    .await;
    // 공격자가 b2·b3의 매니페스트를 지운다(그 시점 뒤에 생긴 키라 되살릴 옛 버전이 없다).
    s3.objects().set_now(ATTACK + 50);
    for b in [&b2, &b3] {
        raw.delete(&format!("snapshots/{vm}/{}/index.json", b.id))
            .await
            .unwrap();
    }
    let b1_keys = keys(&s3, "prod", &format!("snapshots/{vm}/{}/", b1.id));

    // 미리 보기: 가릴 것이 없고(모두 Raft의 Backup) 없어질 백업은 b2·b3
    let task = recover(&admin, "st", json!({"before": BEFORE, "dry_run": true})).await;
    let text = task["status"]["error"].as_str().unwrap();
    assert!(text.contains("2 backup(s) would be missing"), "{text}");
    let r = store(&env, "st").status.last_recover.unwrap();
    assert_eq!(r.summary.hide, 0, "{r:?}");
    assert!(r.summary.skipped_owned > 0, "{r:?}");
    let mut missing = r.summary.backups_missing.clone();
    missing.sort();
    assert_eq!(missing, ["b2", "b3"]);

    let task = recover(&admin, "st", json!({"before": BEFORE})).await;
    let text = task["status"]["error"].as_str().unwrap();
    assert!(
        text.contains("1 were revived and 1 are no longer in the store; 1 locked backup(s)"),
        "{text}"
    );
    let r = store(&env, "st").status.last_recover.unwrap();
    assert_eq!(r.summary.backups_revived, ["b4"]);
    let mut missing = r.summary.backups_missing.clone();
    missing.sort();
    assert_eq!(missing, ["b2", "b3"]);
    let get = |id: Uuid| env.cluster.get::<BackupSpec>(id).unwrap().unwrap();
    // 잠긴 b1은 그대로(키도), 지우기는 409
    assert_eq!(get(b1.id).status.phase, BackupPhase::Ready);
    assert_eq!(
        keys(&s3, "prod", &format!("snapshots/{vm}/{}/", b1.id)),
        b1_keys
    );
    let (status, body) = admin.delete(&format!("/backups/{}", b1.id)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "backup_locked");
    // 잠긴 b2는 매니페스트가 없어도 `ready`(잠금 그대로), 오류만 적는다.
    let b2 = get(b2.id);
    assert_eq!(b2.status.phase, BackupPhase::Ready);
    assert!(
        b2.status
            .error
            .as_deref()
            .unwrap()
            .starts_with("missing from the store after recover to"),
        "{:?}",
        b2.status
    );
    let (status, body) = admin.delete(&format!("/backups/{}", b2.id)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // 잠금이 끝난 b3은 `failed`, `failed`였던 b4는 되살아났다.
    assert_eq!(get(b3.id).status.phase, BackupPhase::Failed);
    let b4 = get(b4.id);
    assert_eq!(b4.status.phase, BackupPhase::Ready);
    assert_eq!(b4.status.error, None);
    // `owner.json`은 되돌리지 않았다 — GC가 "넘겨받음"으로 멈추지 않는다.
    assert_eq!(raw.get("owner.json").await.unwrap(), ours);
    let (status, t) = admin.post("/backup-stores/st/actions/gc", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{t}");
    let t = admin.wait_task(&t).await;
    assert_eq!(t["status"]["state"], "succeeded", "{t}");
    assert_eq!(store(&env, "st").status.phase, StorePhase::Ready);
}

/// 리뷰 1 A I2: 같은 버킷·접두사를 다른 주소(별칭)로 붙이면 409 `store_duplicate` — 저장소 이름 기준의 보호를 비켜 가지
/// 못한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_alias_of_a_store_is_refused() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = FakeS3::start("bkt", "AKID", "secret-key-123").await;
    let target = s3.target(Some("prod"));
    create_store(&admin, "st", &target).await;
    let mut alias = target.clone();
    alias.endpoint = alias.endpoint.replace("127.0.0.1", "localhost");
    let (status, body) = admin
        .post(
            "/backup-stores",
            json!({"name": "evil", "spec": {"backend": {"s3": serde_json::to_value(&alias).unwrap()},
                   "read_only": true}}),
        )
        .await;
    code(&(status, body), StatusCode::CONFLICT, "store_duplicate");
}

/// 저장소가 그 시점에 없었으면(`store.json`을 가리게 됨) 되돌리지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_point_before_the_store_existed_is_refused() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = FakeS3::start("bkt", "AKID", "secret-key-123").await;
    s3.set_versioning(BucketVersioning::Enabled);
    s3.objects().set_now(T0);
    let target = s3.target(Some("prod"));
    create_store(&admin, "st", &target).await;
    let (status, task) = admin
        .post(
            "/backup-stores/st/actions/recover",
            json!({"before": T0 - 10, "dry_run": true}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert!(
        task["status"]["error"]
            .as_str()
            .unwrap()
            .contains("did not exist at"),
        "{task}"
    );
    let r = store(&env, "st").status.last_recover.unwrap();
    assert!(r.error.is_some() && r.dry_run, "{r:?}");
    assert!(keys(&s3, "prod", "").contains(&"store.json".to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recover_needs_a_versioned_s3_store_of_this_cluster_with_nothing_running() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = FakeS3::start("bkt", "AKID", "secret-key-123").await;
    let target = s3.target(Some("prod"));
    create_store(&admin, "st", &target).await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let body = json!({"before": now - 60});
    let post = |path: &'static str, body: Value| {
        let admin = &admin;
        async move { admin.post(path, body).await }
    };
    // 버전 관리 꺼짐(초기화가 읽은 경고), 읽지 못함
    let p = store(&env, "st").status.protection.unwrap();
    assert_eq!(p.versioning, BucketVersioning::Disabled);
    assert!(p.warning.unwrap().contains("deletes are final"));
    code(
        &post("/backup-stores/st/actions/recover", body.clone()).await,
        StatusCode::CONFLICT,
        "store_not_versioned",
    );
    s3.deny_bucket_config(true);
    let got = post("/backup-stores/st/actions/recover", body.clone()).await;
    code(&got, StatusCode::CONFLICT, "store_not_versioned");
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("s3:GetBucketVersioning")
    );
    s3.deny_bucket_config(false);
    // 그때 다시 읽는다: 켜면 된다.
    s3.set_versioning(BucketVersioning::Enabled);
    // 앞으로의 시각
    let got = post(
        "/backup-stores/st/actions/recover",
        json!({"before": now + 3600}),
    )
    .await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);
    // 다른 저장소 Task(돌지 않는 노드에 둔 GC)
    let mut t: orbivisor_types::task::Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::BackupStoreGc,
            target: store(&env, "st").id,
            node: Uuid::now_v7(),
        },
    );
    t.name = t.id.to_string();
    env.cluster.create(&t).await.unwrap();
    code(
        &post("/backup-stores/st/actions/recover", body.clone()).await,
        StatusCode::CONFLICT,
        "store_busy",
    );
    env.cluster.delete::<TaskSpec>(t.id, None).await.unwrap();
    // 쓰는 중인 백업(리뷰 1 B S1): 만드는 중인 Backup, 이 저장소의 백업을 만드는 Task(대상은 VM)
    let vm = Uuid::now_v7();
    let mut pending: Backup = Resource::new(
        "pending",
        BackupSpec {
            vm,
            vm_name: "web".into(),
            pool: String::new(),
            vm_spec: vm_spec(),
            job: None,
            origin: None,
            incremental: false,
            max_chain: None,
            source: None,
            store: Some("st".into()),
        },
    );
    env.cluster.create(&pending).await.unwrap();
    let got = post("/backup-stores/st/actions/recover", body.clone()).await;
    code(&got, StatusCode::CONFLICT, "store_busy");
    assert!(
        got.1["message"].as_str().unwrap().contains("\"pending\""),
        "{}",
        got.1
    );
    pending.status.phase = BackupPhase::Ready;
    env.cluster
        .update_status::<BackupSpec>(pending.id, &pending.status)
        .await
        .unwrap();
    let mut t: orbivisor_types::task::Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::VmBackup { backup: pending.id },
            target: vm,
            node: Uuid::now_v7(),
        },
    );
    t.name = t.id.to_string();
    env.cluster.create(&t).await.unwrap();
    let got = post("/backup-stores/st/actions/recover", body.clone()).await;
    code(&got, StatusCode::CONFLICT, "store_busy");
    assert!(
        got.1["message"].as_str().unwrap().contains("vm-backup"),
        "{}",
        got.1
    );
    env.cluster.delete::<TaskSpec>(t.id, None).await.unwrap();
    env.cluster
        .delete::<BackupSpec>(pending.id, None)
        .await
        .unwrap();
    // 저장소를 만든 뒤의 시점이면 된다.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    recover(&admin, "st", json!({"before": now, "dry_run": true})).await;
    // 되돌리기(미리 보기도)는 루트 `backup.lock`이 든다(리뷰 1 — `storage.config`만으로는 안 된다).
    let operator = env.user("op1", "operator").await;
    let (status, _) = operator
        .post("/backup-stores/st/actions/recover", body.clone())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, role) = admin
        .post(
            "/access-roles",
            json!({"name": "storer", "privileges": ["system.read", "storage.config", "backup.delete"]}),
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
    let (status, _) = storer
        .post(
            "/backup-stores/st/actions/recover",
            json!({"before": now, "dry_run": true}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 읽기 전용으로 붙인 저장소, 백업 풀 안 저장소
    let mut ro: BackupStore = Resource::new(
        "ro",
        serde_json::from_value(json!({
            "backend": {"s3": serde_json::to_value(s3.target(Some("dr"))).unwrap()},
            "read_only": true
        }))
        .unwrap(),
    );
    ro.status.phase = StorePhase::Ready;
    env.cluster.create(&ro).await.unwrap();
    env.cluster
        .update_status::<BackupStoreSpec>(ro.id, &ro.status)
        .await
        .unwrap();
    code(
        &post("/backup-stores/ro/actions/recover", body.clone()).await,
        StatusCode::CONFLICT,
        "store_read_only",
    );
    let mut local: BackupStore = Resource::new(
        "local",
        serde_json::from_value(json!({"backend": {"pool": "bk"}})).unwrap(),
    );
    local.status.phase = StorePhase::Ready;
    env.cluster.create(&local).await.unwrap();
    env.cluster
        .update_status::<BackupStoreSpec>(local.id, &local.status)
        .await
        .unwrap();
    code(
        &post("/backup-stores/local/actions/recover", body).await,
        StatusCode::CONFLICT,
        "store_not_s3",
    );
    // 본문 검사
    let got = post(
        "/backup-stores/st/actions/recover",
        json!({"before": 5, "x": 1}),
    )
    .await;
    assert!(got.0.is_client_error(), "{}", got.1);
}

/// 리뷰 2 S1: 공격자가 저장소 S3 키로 청크마다 같은 키에 암호문을 덮어쓴다(제자리 암호화 — 키는 그대로, 내용만 바뀜).
/// 되돌리면 청크를 되살려 디스크가 원본과 같고, 다시 해도 복사하지 않는다. 되살린 Backup의 지난 검증 결과는 비운다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chunks_encrypted_in_place_are_restored() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = FakeS3::start("bkt", "AKID", "secret-key-123").await;
    s3.set_versioning(BucketVersioning::Enabled);
    s3.objects().set_now(T0);
    let target = s3.target(Some("prod"));
    create_store(&admin, "st", &target).await;
    let (vm, img) = (Uuid::now_v7(), image(7, 3));
    let b1 = store_backup(&env, "st", &target, "b1", vm, &img).await;

    s3.objects().set_now(ATTACK);
    let attacker = backend(&target);
    let chunks = keys(&s3, "prod", "chunks/");
    assert!(!chunks.is_empty());
    for k in &chunks {
        attacker
            .put(k, format!("encrypted {k}").into_bytes())
            .await
            .unwrap();
    }
    s3.objects().set_now(ATTACK + 100);

    let task = recover(&admin, "st", json!({"before": BEFORE})).await;
    let r = store(&env, "st").status.last_recover.unwrap();
    assert_eq!(
        (r.summary.restore, r.summary.hide),
        (chunks.len() as u64, 0),
        "{task}"
    );
    assert_eq!(read_disk(&target, vm, b1.id).await, img);
    // 다시 해도 복사하지 않는다(되살린 청크는 ETag가 같다).
    let copies = s3.count("copy");
    recover(&admin, "st", json!({"before": BEFORE})).await;
    let r = store(&env, "st").status.last_recover.unwrap();
    assert_eq!((r.summary.restore, r.summary.hide), (0, 0), "{r:?}");
    assert_eq!(s3.count("copy"), copies);
}

/// 되돌리기를 내고 버전 나열이 한 쪽을 받을 때까지 기다린다(쪽마다 늦춤 — 그다음 일을 끼워 넣는다). Task를 돌려준다.
async fn recover_listing(admin: &Client, s3: &FakeS3) -> Value {
    s3.set_delay(std::time::Duration::from_millis(150));
    let listed = s3.count("versions");
    let (status, task) = admin
        .post(
            "/backup-stores/st/actions/recover",
            json!({"before": BEFORE}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    while s3.count("versions") < listed + 1 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    task
}

/// 리뷰 2 I1: 나열하는 사이 끝난 GC(`sweep_epoch`가 오름)나 검증(`bad/`에 새 키)이 있으면 낡은 고름으로 적용하지 않고
/// 실패한다(다시 하라는 문구, 잠금은 놓음). 다시 하면 된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gc_or_verification_while_listing_fails_the_recover() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let s3 = FakeS3::start("bkt", "AKID", "secret-key-123").await;
    s3.set_versioning(BucketVersioning::Enabled);
    s3.objects().set_now(T0);
    let target = s3.target(Some("prod"));
    create_store(&admin, "st", &target).await;
    let vm = Uuid::now_v7();
    store_backup(&env, "st", &target, "b1", vm, &image(5, 3)).await;
    s3.objects().set_now(ATTACK);
    s3.set_page_size(1);
    let failed = |task: &Value| {
        assert_eq!(task["status"]["state"], "failed", "{task}");
        let text = task["status"]["error"].as_str().unwrap();
        assert!(
            text.contains("while recover was listing it; recover again"),
            "{task}"
        );
    };

    // GC가 쓸고 끝났다(쓸기 세대만 오름).
    let task = recover_listing(&admin, &s3).await;
    let mut st = store(&env, "st");
    st.status.sweep_epoch += 1;
    env.cluster
        .update_status::<BackupStoreSpec>(st.id, &st.status)
        .await
        .unwrap();
    failed(&admin.wait_task(&task).await);
    let st = store(&env, "st").status;
    assert!(st.gc.is_none() && !st.sweeping, "{st:?}");
    // 검증이 청크를 `bad/`로 옮겼다.
    let task = recover_listing(&admin, &s3).await;
    s3.objects()
        .put("prod/bad/x.5", b"bad".to_vec())
        .await
        .unwrap();
    failed(&admin.wait_task(&task).await);
    // 다시 하면 된다.
    s3.set_delay(std::time::Duration::ZERO);
    recover(&admin, "st", json!({"before": BEFORE})).await;
}
