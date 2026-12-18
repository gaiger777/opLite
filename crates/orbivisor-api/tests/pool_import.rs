//! 풀 가져오기 폴더(계획 97): 노드가 알린 `import/` 목록, 그 파일로 볼륨 만들기(같은 풀·같은 형식은 옮기기만, 다른 풀은
//! 변환하고 원본을 지움, 실패하면 돌려놓음), 검사. 실행기는 파일 없는 스토리지(`FakeStorage`)다.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{Env, FakeStorage, set_pool_state};
use orbivisor_types::node::{ImportFileFormat, PoolImportFile, PoolState};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// 디렉터리 풀 `name`(디렉터리와 `import/`도 만든다)
async fn pool(env: &Env, name: &str) -> PathBuf {
    let dir = env.dir.path().join(name);
    std::fs::create_dir_all(dir.join("import")).unwrap();
    let pool = Resource::new(
        name,
        StoragePoolSpec {
            backend: PoolBackend::Dir { path: dir.clone() },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    env.pool_ready(name).await;
    dir
}

/// 노드가 `import/`를 읽어 알린 것처럼 상태를 쓴다(파일도 놓는다).
async fn put_file(
    env: &Env,
    pool: &str,
    dir: &Path,
    name: &str,
    bytes: &[u8],
    format: ImportFileFormat,
) {
    std::fs::write(dir.join("import").join(name), bytes).unwrap();
    let mut files = env
        .cluster
        .get::<orbivisor_types::node::NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status
        .pools
        .get(pool)
        .map(|s| s.import_files.clone())
        .unwrap_or_default();
    files.retain(|f| f.name != name);
    files.push(PoolImportFile {
        name: name.into(),
        size_bytes: bytes.len() as u64,
        modified_ms: 1,
        format,
    });
    set_pool_state(
        &env.cluster,
        env.node,
        pool,
        PoolState {
            ready: true,
            import_files: files,
            ..Default::default()
        },
    )
    .await;
}

async fn fake(env: &mut Env) -> Arc<FakeStorage> {
    let storage = Arc::new(FakeStorage::default());
    env.stop_runner().await;
    env.start_runner_with(storage.clone()).await;
    storage
}

fn import_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("import"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn the_folder_is_listed_and_a_same_format_file_becomes_the_volume_without_a_copy() {
    let mut env = Env::start().await;
    let storage = fake(&mut env).await;
    let admin = env.admin().await;
    let dir = pool(&env, "local").await;
    put_file(
        &env,
        "local",
        &dir,
        "noble.qcow2",
        b"QFI\xfbdisk",
        ImportFileFormat::Qcow2,
    )
    .await;
    put_file(
        &env,
        "local",
        &dir,
        "notes.bin",
        b"??",
        ImportFileFormat::Unknown,
    )
    .await;

    let (status, list) = admin.get("/storage-pools/local/import-files").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[0]["name"], "noble.qcow2");
    assert_eq!(list[0]["format"], "qcow2");
    assert_eq!(list[0]["size_bytes"], 8);
    assert_eq!(list[0]["nodes"], json!(["node1"]));

    let (status, task) = admin
        .post(
            "/volumes/import/pool-file",
            json!({ "name": "noble", "pool": "local", "source_pool": "local", "file": "noble.qcow2" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(
        task["spec"]["op"]["kind"], "volume-import-pool-file",
        "{task}"
    );
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (_, volume) = admin.get("/volumes/noble").await;
    assert_eq!(volume["status"]["phase"], "ready");
    assert_eq!(volume["spec"]["format"], "qcow2");
    let file = dir.join(format!("{}.qcow2", volume["id"].as_str().unwrap()));
    assert_eq!(std::fs::read(&file).unwrap(), b"QFI\xfbdisk");
    // 옮겼다(변환을 부르지 않음)
    assert_eq!(import_names(&dir), ["notes.bin"]);
    assert!(storage.import_formats().is_empty());

    // 알아보지 못한 형식은 원본 형식을 적어야 한다
    let (status, body) = admin
        .post(
            "/volumes/import/pool-file",
            json!({ "name": "notes", "pool": "local", "source_pool": "local", "file": "notes.bin" }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("source_format"),
        "{body}"
    );
    let (status, task) = admin
        .post(
            "/volumes/import/pool-file",
            json!({ "name": "notes", "pool": "local", "source_pool": "local", "file": "notes.bin",
                    "source_format": "raw", "format": "raw" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(admin.wait_task(&task).await["status"]["state"], "succeeded");
    assert!(import_names(&dir).is_empty());
}

#[tokio::test]
async fn another_pool_converts_and_removes_the_original() {
    let mut env = Env::start().await;
    let storage = fake(&mut env).await;
    let admin = env.admin().await;
    let src = pool(&env, "local").await;
    pool(&env, "fast").await;
    put_file(
        &env,
        "local",
        &src,
        "win.vmdk",
        b"KDMV....",
        ImportFileFormat::Vmdk,
    )
    .await;
    let (status, task) = admin
        .post(
            "/volumes/import/pool-file",
            json!({ "name": "win", "pool": "fast", "source_pool": "local", "file": "win.vmdk" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (_, volume) = admin.get("/volumes/win").await;
    assert_eq!(volume["spec"]["pool"], "fast");
    // 변환했고(qcow2 — 파일 풀의 기본) 원본은 폴더에서 빠졌다
    assert_eq!(storage.import_formats().len(), 1);
    assert!(import_names(&src).is_empty());
}

#[tokio::test]
async fn a_failed_move_gives_the_file_back() {
    let mut env = Env::start().await;
    fake(&mut env).await;
    let admin = env.admin().await;
    let dir = pool(&env, "local").await;
    // ISO가 아닌 내용을 ISO로 가져오면 실행기가 거절한다 — 옮긴 파일은 폴더로 돌아온다
    put_file(
        &env,
        "local",
        &dir,
        "fake.iso",
        b"junk",
        ImportFileFormat::Iso,
    )
    .await;
    let (status, task) = admin
        .post(
            "/volumes/import/pool-file",
            json!({ "name": "fake", "pool": "local", "source_pool": "local", "file": "fake.iso",
                    "content": "iso" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert_eq!(
        task["status"]["failure"]["code"], "image_unsupported",
        "{task}"
    );
    assert_eq!(admin.get("/volumes/fake").await.0, StatusCode::NOT_FOUND);
    assert_eq!(import_names(&dir), ["fake.iso"]);
    assert_eq!(std::fs::read(dir.join("import/fake.iso")).unwrap(), b"junk");

    // 진짜 ISO는 옮겨져 볼륨이 된다
    let iso = orbivisor_qemu::iso9660::build("TEST", &[("readme.txt", b"install me")]).unwrap();
    put_file(
        &env,
        "local",
        &dir,
        "media.iso",
        &iso,
        ImportFileFormat::Iso,
    )
    .await;
    let (_, task) = admin
        .post(
            "/volumes/import/pool-file",
            json!({ "name": "media", "pool": "local", "source_pool": "local", "file": "media.iso",
                    "content": "iso" }),
        )
        .await;
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(import_names(&dir), ["fake.iso"]);
}

#[tokio::test]
async fn imports_are_checked() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let dir = pool(&env, "local").await;
    put_file(
        &env,
        "local",
        &dir,
        "a.qcow2",
        b"QFI\xfb",
        ImportFileFormat::Qcow2,
    )
    .await;
    let post = |body: Value| {
        let admin = &admin;
        async move { admin.post("/volumes/import/pool-file", body).await }
    };
    // 없는 파일·없는 노드는 404
    let (status, body) =
        post(json!({ "name": "x", "pool": "local", "source_pool": "local", "file": "b.qcow2" }))
            .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], "import_file_not_found");
    let (status, _) = post(
        json!({ "name": "x", "pool": "local", "source_pool": "local",
                                   "file": "a.qcow2", "node": "elsewhere" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // 없는 풀·이미 있는 이름은 업로드와 같다
    let (status, _) =
        post(json!({ "name": "x", "pool": "nope", "source_pool": "local", "file": "a.qcow2" }))
            .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = admin
        .post("/volumes", json!({ "name": "taken", "spec": { "pool": "local", "size_bytes": 1048576, "format": "qcow2" } }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let (status, body) = post(
        json!({ "name": "taken", "pool": "local", "source_pool": "local", "file": "a.qcow2" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "name_taken");
    // ISO로 가져오기는 qcow2 원본을 받지 않는다
    let (status, body) = post(
        json!({ "name": "y", "pool": "local", "source_pool": "local",
                                      "file": "a.qcow2", "content": "iso" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // 권한: 보기만 하는 사용자는 목록도 가져오기도 못 한다
    let viewer = env.user("viewer", "viewer").await;
    assert_eq!(
        viewer.get("/storage-pools/local/import-files").await.0,
        StatusCode::FORBIDDEN
    );
    let (status, _) = viewer
        .post(
            "/volumes/import/pool-file",
            json!({ "name": "z", "pool": "local", "source_pool": "local", "file": "a.qcow2" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
