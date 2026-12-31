//! 템플릿에 게스트 에이전트 넣기(계획 96-8, 가짜 하이퍼바이저의 도우미 — 진짜 에이전트 몸통이 임시 디렉터리를 게스트 루트로 쓴다):
//! 넣고 템플릿으로 바꾸기, 넣지 못하면 그대로 두기, 막는 조건(도우미·ISO 없음, 켜진 VM, Windows, 공유 디스크, 섞인 판),
//! 도는 동안 켜기·고치기 막기.

mod common;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::file_restore::{node_state, report, reported, sessions};
use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::guest_tools::NodeGuestTools;
use orbivisor_types::node::{GUEST_TOOLS_INJECT, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, VolumePhase, VolumeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

const MIB: u64 = 1 << 20;
const PATH: &str = "/vms/web/template?guest_tools=true";
const AGENT: &str = "usr/local/sbin/orbivisor-agent";

/// 머리만 있는 aarch64 ELF
fn elf() -> Vec<u8> {
    let mut v = b"\x7fELF\x02\x01\x01".to_vec();
    v.resize(18, 0);
    v.extend([183, 0]);
    v.resize(64, 0);
    v
}

/// 두 아키텍처의 에이전트가 든 도구 ISO(내용은 둘 다 [`elf`] — 가짜 노드의 아키텍처는 시험을 돌리는 기계의 것이다)
fn tools_iso(dir: &Path) -> PathBuf {
    let gz: &[u8] =
        include_bytes!("../../orbivisor-driver/tests/fixtures/guest-tools/linux.iso.gz");
    let mut iso = Vec::new();
    flate2::read::GzDecoder::new(gz)
        .read_to_end(&mut iso)
        .unwrap();
    let path = dir.join("tools.iso");
    std::fs::write(&path, iso).unwrap();
    path
}

/// 게스트 루트로 쓸 디렉터리(systemd Linux)
fn guest_root(dir: &Path) -> PathBuf {
    let root = dir.join("guest");
    for (p, data) in [
        ("etc/os-release", b"PRETTY_NAME=\"Test Linux 1\"\n".to_vec()),
        ("bin/sh", elf()),
        ("usr/lib/systemd/systemd", b"x".to_vec()),
    ] {
        let p = root.join(p);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
    root
}

struct Tools {
    env: Env,
    admin: Client,
    storage: Arc<FakeStorage>,
    root: PathBuf,
    volume: Uuid,
    iso: PathBuf,
    _dir: TempDir,
}

/// 도우미 이미지와 도구 ISO가 있는 노드 하나와 디스크 하나인 꺼진 VM `web`
async fn start() -> Tools {
    let dir = tempfile::Builder::new()
        .prefix("tt")
        .tempdir_in("/tmp")
        .unwrap();
    let hour = Duration::from_secs(3600);
    let reg = sessions(dir.path(), Some(node_state(dir.path(), 1, hour, hour)));
    let mut env = Env::start_with_state(move |s| s.file_restore = reg).await;
    let root = guest_root(dir.path());
    env.hv.set_restore_root(&root);
    let iso = tools_iso(dir.path());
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
    let mut volume = Resource::new(
        "root",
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
    env.cluster.create(&volume).await.unwrap();
    volume.status.phase = VolumePhase::Ready;
    volume.status.node = Some(env.node);
    env.cluster
        .update_status::<VolumeSpec>(volume.id, &volume.status)
        .await
        .unwrap();
    let storage = Arc::new(FakeStorage::default());
    storage.enable_sources();
    storage.set_size(volume.id, MIB);
    env.stop_runner().await;
    let tools = iso.clone();
    env.start_runner_config(storage.clone(), |c| c.guest_tools = Some(tools))
        .await;
    report(&env.cluster, env.node, Some(reported(0, 1))).await;
    report_tools(&env, true).await;
    let admin = env.admin().await;
    let mut req = vm_request("web");
    req["spec"]["disks"] = json!([{ "volume": "root", "bus": "virtio-blk" }]);
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    Tools {
        env,
        admin,
        storage,
        root,
        volume: volume.id,
        iso,
        _dir: dir,
    }
}

/// 노드 상태의 도구 ISO(opld의 알림 대신)
async fn report_tools(env: &Env, present: bool) {
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.guest_tools = present.then(|| NodeGuestTools {
        version: "0.1.0".into(),
        sha256: "0".repeat(64),
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
}

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

impl Tools {
    fn vm(&self) -> orbivisor_types::vm::Vm {
        self.env
            .cluster
            .get_by_name::<VmSpec>("web")
            .unwrap()
            .unwrap()
    }
}

#[tokio::test]
async fn the_agent_is_added_before_the_vm_becomes_a_template() {
    let t = start().await;
    let (status, task) = t.admin.post(PATH, Value::Null).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["op"]["kind"], "vm-template-tools");
    let done = t.admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(std::fs::read(t.root.join(AGENT)).unwrap(), elf());
    let link = t
        .root
        .join("etc/systemd/system/multi-user.target.wants/orbivisor-agent.service");
    assert!(link.symlink_metadata().is_ok());
    let (_, vm) = t.admin.get("/vms/web").await;
    assert_eq!(vm["spec"]["template"], true, "{vm}");
    assert_eq!(vm["spec"]["guest_agent"]["kind"], "orbivisor", "{vm}");
    // 쓰기로 연 디스크는 하나이고, 세션 디렉터리는 남지 않는다.
    assert_eq!(t.storage.opened_targets(t.volume), 1);
    let run = &t.env.state.file_restore.run_dir;
    let left = std::fs::read_dir(run.join("fr")).map_or(0, |d| d.count());
    assert_eq!(left, 0);
    // 이미 템플릿이면 넣지 않는다.
    let got = t.admin.post(PATH, Value::Null).await;
    assert_error(&got, StatusCode::CONFLICT, "vm_is_template");
}

/// 넣지 못하면(알 수 없는 init) VM은 템플릿이 되지 않고 디스크에 에이전트가 없다. ISO가 깨졌어도 같다.
#[tokio::test]
async fn a_disk_that_cannot_take_the_agent_stays_a_vm() {
    let t = start().await;
    std::fs::remove_file(t.root.join("usr/lib/systemd/systemd")).unwrap();
    let (_, task) = t.admin.post(PATH, Value::Null).await;
    let done = t.admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    let error = done["status"]["error"].as_str().unwrap();
    assert!(error.starts_with("cannot add the guest tools: "), "{error}");
    std::fs::write(&t.iso, b"not an iso").unwrap();
    let (_, task) = t.admin.post(PATH, Value::Null).await;
    let done = t.admin.wait_task(&task).await;
    let error = done["status"]["error"].as_str().unwrap();
    assert!(
        error.starts_with("cannot read the guest tools ISO: "),
        "{error}"
    );
    assert!(!t.root.join(AGENT).exists());
    assert!(!t.vm().spec.template);
}

#[tokio::test]
async fn refused_before_a_task_is_made() {
    let mut t = start().await;
    let post = || t.admin.post(PATH, Value::Null);
    report_tools(&t.env, false).await;
    assert_error(&post().await, StatusCode::CONFLICT, "guest_tools_missing");
    report_tools(&t.env, true).await;
    report(&t.env.cluster, t.env.node, None).await;
    assert_error(
        &post().await,
        StatusCode::CONFLICT,
        "file_restore_unavailable",
    );
    report(&t.env.cluster, t.env.node, Some(reported(0, 1))).await;

    let vm = t.vm();
    let set = async |change: &dyn Fn(&mut VmSpec)| {
        let mut spec = vm.spec.clone();
        change(&mut spec);
        t.env
            .cluster
            .update_spec(vm.id, None, vm.labels.clone(), &spec)
            .await
            .unwrap();
    };
    set(&|s| s.guest_os = Some(orbivisor_types::vm::VmGuestOs::Windows)).await;
    assert_error(&post().await, StatusCode::BAD_REQUEST, "invalid_request");
    set(&|s| s.disks[0].shared = true).await;
    assert_error(&post().await, StatusCode::CONFLICT, "shared_disk");
    set(&|_| {}).await;

    let started = t.admin.act("web", "start").await;
    assert_eq!(started["status"]["state"], "succeeded", "{started}");
    assert_error(&post().await, StatusCode::CONFLICT, "vm_running");
    let stopped = t.admin.act("web", "stop").await;
    assert_eq!(stopped["status"]["state"], "succeeded", "{stopped}");

    // 끝나지 않은 동안 켜기·고치기·지우기·스냅샷·다시 하기를 막는다.
    t.env.stop_runner().await;
    // 디스크에 끝나지 않은 Task가 있으면(백업 API 쓰기 세션은 다른 노드에서 돌 수 있다) 시작하지 않는다.
    let mut other: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::VolumeResize {
                size_bytes: 2 * MIB,
            },
            target: t.volume,
            node: t.env.node,
        },
    );
    other.name = other.id.to_string();
    t.env.cluster.create(&other).await.unwrap();
    let got = t.admin.post(PATH, Value::Null).await;
    assert_error(&got, StatusCode::CONFLICT, "vm_busy");
    t.env
        .cluster
        .delete::<TaskSpec>(other.id, None)
        .await
        .unwrap();
    let post = || t.admin.post(PATH, Value::Null);
    let (status, task) = post().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let (_, vm) = t.admin.get("/vms/web").await;
    for got in [
        t.admin.post("/vms/web/actions/start", Value::Null).await,
        t.admin.delete("/vms/web").await,
        t.admin
            .put("/vms/web", json!({ "spec": vm["spec"] }), None)
            .await,
        t.admin
            .post("/vms/web/snapshots", json!({ "name": "s1" }))
            .await,
        t.admin.post("/vms/web/template", Value::Null).await,
        post().await,
    ] {
        assert_error(&got, StatusCode::CONFLICT, "vm_busy");
    }
    let (_, tasks) = t.env.cluster.list::<TaskSpec>().unwrap();
    let made = tasks
        .iter()
        .filter(|t| t.spec.op == TaskOp::VmTemplateTools)
        .count();
    assert_eq!(made, 1);
}

/// 섞인 판: 옛 노드는 새 Task를 풀지 못한다. 그냥 바꾸기는 된다.
#[tokio::test]
async fn needs_every_node_to_know_it() {
    let t = start().await;
    t.env.without_feature(GUEST_TOOLS_INJECT).await;
    let got = t.admin.post(PATH, Value::Null).await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    let (status, _) = t.admin.post("/vms/web/template", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
}

/// 받은 볼륨은 에이전트를 넣고 템플릿을 만들 때까지 준비된 채 주인이 없다: 그동안 다른 VM에 붙이지 못한다.
#[tokio::test]
async fn a_downloaded_volume_is_not_attached_while_the_agent_is_added() {
    let mut t = start().await;
    let (status, _) = t.admin.delete("/vms/web").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    t.env.stop_runner().await;
    let op: TaskOp = serde_json::from_value(json!({
        "kind": "volume-download", "url": "http://127.0.0.1/x.qcow2", "source_format": "qcow2",
        "template": { "name": "tmpl", "network": "user", "guest_tools": true },
    }))
    .unwrap();
    assert!(op.needs_guest_tools_inject());
    let mut task: Task = Resource::new(
        "",
        TaskSpec {
            op,
            target: t.volume,
            node: t.env.node,
        },
    );
    task.name = task.id.to_string();
    t.env.cluster.create(&task).await.unwrap();
    let mut req = vm_request("thief");
    req["spec"]["disks"] = json!([{ "volume": "root", "bus": "virtio-blk" }]);
    let got = t.admin.post("/vms", req).await;
    assert_error(&got, StatusCode::CONFLICT, "volume_in_use");
}
