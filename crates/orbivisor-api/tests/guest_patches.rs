//! 게스트 OS의 보안 패치(계획 199 4단계): 확인·설치 Task(가짜 게스트 에이전트), 패치 디스크 붙이고 떼기, 스냅샷과 재부팅, 여러 VM의
//! 차례, 저절로 하는 확인, 권한과 거절.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use common::{Client, Env, FakeStorage, MOUNT_ROOT, WAIT, vm_request};
use orbivisor_api::{GuestPatchAgent, GuestPatchConfig, GuestPatches, OsPackageNames, PatchFiles};
use orbivisor_driver::{GuestAnswer, HotplugCall, MockGuestFs, MockGuestPatch};
use orbivisor_peer::{GuestAgentError, GuestAgentSource, OsPackagesReply, OsPackagesSource};
use orbivisor_types::guest::{GuestInfoResponse, GuestInfoState};
use orbivisor_types::os_patch::{OsPatchProblem, OsPatchReport};
use orbivisor_types::resource::Resource;
use orbivisor_types::snapshot::{Snapshot, SnapshotSpec};
use orbivisor_types::storage::{StoragePoolSpec, Volume, VolumePhase};
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const INFO: &str = include_str!("../../orbivisor-types/tests/fixtures/os-patch/dnf-info.txt");
const LIST: &str = include_str!("../../orbivisor-types/tests/fixtures/os-patch/dnf-list.txt");
const PATCH: &str = "/os-patches/vms";

/// orbivisord의 게스트 정보 캐시 자리: 공지의 목록과 패키지 이름만 답한다.
#[derive(Default)]
struct Guests(OnceLock<Arc<GuestPatches>>);

#[async_trait::async_trait]
impl GuestAgentSource for Guests {
    async fn info(&self, _vm: Uuid, _refresh: bool) -> GuestInfoResponse {
        GuestInfoResponse {
            state: GuestInfoState::NoAgent,
            info: None,
        }
    }
    async fn set_password(&self, _: Uuid, _: &str, _: &str) -> Result<(), GuestAgentError> {
        Err(GuestAgentError::Unsupported)
    }
    async fn os_patches(&self, vm: Uuid) -> Option<OsPatchReport> {
        self.0.get()?.report(vm)
    }
}

#[async_trait::async_trait]
impl OsPackagesSource for Guests {
    async fn names(&self, os: &str) -> Result<OsPackagesReply, String> {
        let guests = self.0.get().cloned();
        let last = Default::default();
        let names = OsPackageNames {
            host: None,
            guests,
            last,
        };
        names.names(os).await
    }
}

fn quick() -> GuestPatchConfig {
    GuestPatchConfig {
        poll: Duration::from_millis(10),
        silence: Duration::from_millis(300),
        check: Duration::from_secs(20),
        limit: Duration::from_secs(20),
        boot: Duration::from_secs(10),
        unplug: Duration::from_millis(50),
        tick: Duration::from_millis(20),
        first_check: Duration::ZERO,
        check_interval: Duration::from_secs(3600),
        retry: Duration::from_secs(3600),
    }
}

async fn env() -> (Env, Client, Arc<GuestPatches>) {
    let guests = Arc::new(Guests::default());
    let (agent, names) = (guests.clone(), guests.clone());
    let mut env = Env::start_with_state(|s| {
        s.guest = Some(agent);
        s.os_packages = Some(names);
    })
    .await;
    env.stop_runner().await;
    let files = PatchFiles {
        cluster: env.cluster.clone(),
        node: env.node,
        mount_root: MOUNT_ROOT.into(),
        dir: env.dir.path().join("os-patch-guests"),
        peers: None,
        mount: "false".into(),
        umount: "false".into(),
        keys: "/nonexistent".into(),
    };
    let patches = Arc::new(GuestPatches::new(env.hv.clone(), files, quick()));
    assert!(guests.0.set(patches.clone()).is_ok());
    let runner = patches.clone();
    env.start_runner_config(Arc::new(FakeStorage::default()), |c| {
        c.guest_patches = Some(runner);
        c.guest_patch_poll = Duration::from_millis(20);
    })
    .await;
    let admin = env.admin().await;
    (env, admin, patches)
}

/// 공지가 있는 dnf 게스트. 설치하면 공지가 없어지고 새 커널이 재부팅을 기다린다.
fn rocky() -> MockGuestPatch {
    let texts = |list: &str, info: &str, upgrades: &str| {
        BTreeMap::from([
            ("list".to_string(), list.to_string()),
            ("info".into(), info.into()),
            ("upgrades".into(), upgrades.into()),
            ("names".into(), "bash\nkernel-core\n$(reboot)\n".into()),
        ])
    };
    let mut patch = MockGuestPatch::default();
    patch.status.manager = Some("dnf".into());
    patch.status.os = Some("rocky-10-x86_64".into());
    patch.texts = texts(LIST, INFO, "kernel-core\nvim\n");
    patch.after = texts("", "", "");
    patch.new_kernel = true;
    patch
}

async fn script_of(admin: &Client, os: &str) -> String {
    let url = format!("{}/api/v1/os-patches/script?os={os}", admin.base);
    let get = (admin.http.get(url)).bearer_auth(admin.token.as_ref().unwrap());
    get.send().await.unwrap().text().await.unwrap()
}

fn give(env: &Env, vm: Uuid, patch: Option<MockGuestPatch>) {
    let mut fs = MockGuestFs::linux(&[]);
    fs.patch = patch;
    env.hv.set_guest_fs(vm, fs);
}

async fn running_vm(env: &Env, admin: &Client, name: &str) -> Uuid {
    let mut req = vm_request(name);
    req["spec"]["guest_agent"] = json!({});
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act(name, "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let id: Uuid = body["id"].as_str().unwrap().parse().unwrap();
    env.hv.set_guest_agent(id, GuestAnswer::Ok);
    give(env, id, Some(rocky()));
    id
}

fn vm(env: &Env, id: Uuid) -> Vm {
    env.cluster.get::<VmSpec>(id).unwrap().unwrap()
}

fn brief(env: &Env, id: Uuid) -> OsPatchReport {
    vm(env, id).status.os_patches.unwrap_or_default()
}

fn snapshots(env: &Env) -> Vec<Snapshot> {
    env.cluster.list::<SnapshotSpec>().unwrap().1
}

/// 이 노드의 풀에 있는 ISO 볼륨
async fn iso(env: &Env) -> Uuid {
    let root = env.dir.path().join("isos");
    std::fs::create_dir_all(&root).unwrap();
    let backend = json!({ "kind": "dir", "path": root });
    let pool = serde_json::from_value(json!({ "backend": backend })).unwrap();
    (env.cluster
        .create::<StoragePoolSpec>(&Resource::new("isos", pool))
        .await)
        .unwrap();
    let spec = json!({ "pool": "isos", "size_bytes": 4096, "format": "raw", "content": "iso" });
    let mut volume: Volume = Resource::new("patch.iso", serde_json::from_value(spec).unwrap());
    volume.status.phase = VolumePhase::Ready;
    env.cluster.create(&volume).await.unwrap();
    std::fs::write(root.join(format!("{}.raw", volume.id)), [0u8; 4096]).unwrap();
    volume.id
}

/// 패치 디스크(번호 200)를 붙이고 뗀 차례
fn disk_calls(env: &Env) -> Vec<&'static str> {
    let calls = env.hv.hotplug_calls();
    let named = calls.iter().filter_map(|c| match c {
        HotplugCall::AddDisk { index: 200, .. } => Some("add"),
        HotplugCall::RemoveDisk { index: 200, .. } => Some("remove"),
        _ => None,
    });
    named.collect()
}

async fn run(admin: &Client, path: &str, body: Value) -> Value {
    let (status, task) = admin.post(path, body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await
}

#[tokio::test]
async fn a_check_records_the_counts_and_keeps_the_list_on_the_node() {
    let (env, admin, _) = env().await;
    let id = running_vm(&env, &admin, "web").await;
    let (_, none) = admin.get("/vms/web/os-patches").await;
    assert_eq!(none["checked_at"], Value::Null, "{none}");

    let done = run(&admin, "/vms/web/os-patches/check", json!({})).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let r = brief(&env, id);
    assert!(r.counts.urgent() > 0, "{r:?}");
    assert!(r.advisories.is_empty() && r.truncated && r.source.is_none());
    assert_eq!(r.updates, 2);
    let (status, full) = admin.get("/vms/web/os-patches").await;
    assert_eq!(status, StatusCode::OK, "{full}");
    assert!(!full["advisories"].as_array().unwrap().is_empty(), "{full}");
    assert_eq!(full["counts"], serde_json::to_value(r.counts).unwrap());
    let flaw = &full["advisories"][0]["flaws"][0]["summary"];
    assert!(flaw.as_str().unwrap().starts_with("kernel: "), "{full}");
    assert!(disk_calls(&env).is_empty());

    // 폐쇄망에 가져갈 스크립트에 게스트의 패키지도 든다(이상한 이름은 뺀다).
    let text = script_of(&admin, "rocky-10-x86_64").await;
    assert!(
        text.contains("<<'NAMES'\n- bash\n- kernel-core\nNAMES\n"),
        "{text}"
    );
    assert!(text.contains("GUESTS='1'") && text.contains("SERVERS='0'"));

    // 읽기만 하는 사용자는 목록은 보지만 확인을 시키지 못한다.
    let viewer = env.user("v", "viewer").await;
    let (status, _) = viewer.get("/vms/web/os-patches").await;
    assert_eq!(status, StatusCode::OK);
    // 보안 패치는 관리자만 한다: VM을 만들고 켜는 운영자도 확인과 설치를 시키지 못한다.
    let operator = env.user("o", "operator").await;
    for user in [&viewer, &operator] {
        let (status, _) = user.post("/vms/web/os-patches/check", json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = user.post(PATCH, json!({ "vms": ["web"] })).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
}

/// 폐쇄망: 패치 파일을 읽기 전용 디스크로 붙이고, 끝나면 뗀다. VM 스펙에는 남지 않는다.
#[tokio::test]
async fn a_patch_file_is_attached_only_while_it_is_used() {
    let (env, admin, _) = env().await;
    let id = running_vm(&env, &admin, "web").await;
    let file = iso(&env).await;
    let before = vm(&env, id).spec;
    let done = run(
        &admin,
        "/vms/web/os-patches/check",
        json!({ "source": "patch.iso" }),
    )
    .await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(brief(&env, id).source, Some(file));
    assert_eq!(disk_calls(&env), ["remove", "add", "remove"]);
    assert_eq!(vm(&env, id).spec, before);
    let ops = env.hv.guest_fs(id).unwrap().ops;
    assert!(
        ops.contains(&r#"orbivisor-patch-check {"disk":true}"#.to_string()),
        "{ops:?}"
    );

    // 실패해도 뗀다.
    let mut broken = rocky();
    broken.fail = BTreeMap::from([(
        "check".into(),
        "this patch file is for debian 13 x86_64, not rocky 10 x86_64".into(),
    )]);
    give(&env, id, Some(broken));
    let body = json!({ "source": file.to_string() });
    let done = run(&admin, "/vms/web/os-patches/check", body).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    assert_eq!(disk_calls(&env).last(), Some(&"remove"));
    let r = brief(&env, id);
    assert_eq!(r.problem, Some(OsPatchProblem::Source));
    // 지난 확인의 수는 남는다.
    assert!(r.counts.urgent() > 0);

    let body = json!({ "source": "no-such.iso" });
    let (status, _) = admin.post("/vms/web/os-patches/check", body).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_install_takes_a_snapshot_patches_and_restarts() {
    let (env, admin, _) = env().await;
    let id = running_vm(&env, &admin, "web").await;
    let pid = env.pid(id).await;
    let done = run(&admin, PATCH, json!({ "vms": ["web"], "reboot": true })).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(done["spec"]["op"]["kind"], "vm-os-patch");
    assert_eq!(done["status"]["error"], Value::Null, "{done}");
    assert_ne!(env.pid(id).await, pid);
    let r = brief(&env, id);
    assert!(!r.reboot_required && r.counts.urgent() == 0, "{r:?}");
    let [s] = &snapshots(&env)[..] else {
        panic!("one snapshot");
    };
    assert!(s.spec.name.starts_with("before-patch-") && !s.spec.memory);
    let at: u64 = s.labels["orbivisor.io/delete-after"].parse().unwrap();
    let days = (at - r.checked_at.unwrap()) / 86_400;
    assert!((6..=7).contains(&days), "{days}");

    // 재부팅을 고르지 않으면 할 일을 알린다. 스냅샷은 끌 수 있다.
    let id = running_vm(&env, &admin, "db").await;
    let pid = env.pid(id).await;
    let done = run(&admin, PATCH, json!({ "vms": ["db"], "snapshot_days": 0 })).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let note = done["status"]["error"].as_str().unwrap();
    assert!(note.contains("restart the VM"), "{note}");
    assert_eq!(env.pid(id).await, pid);
    assert!(brief(&env, id).reboot_required);
    assert_eq!(snapshots(&env).len(), 1);
}

#[tokio::test]
async fn a_failed_install_keeps_the_snapshot_and_names_it() {
    let (env, admin, _) = env().await;
    let id = running_vm(&env, &admin, "web").await;
    let mut broken = rocky();
    broken.fail = BTreeMap::from([("apply".into(), "Error: GPG check FAILED".into())]);
    give(&env, id, Some(broken));
    iso(&env).await;
    let body = json!({ "vms": ["web"], "source": "patch.iso", "reboot": true });
    let done = run(&admin, PATCH, body).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    let [s] = &snapshots(&env)[..] else {
        panic!("one snapshot");
    };
    let error = done["status"]["error"].as_str().unwrap();
    assert!(
        error.contains("GPG check FAILED") && error.contains(&s.spec.name),
        "{error}"
    );
    assert!(!s.labels.contains_key("orbivisor.io/delete-after"));
    assert_eq!(disk_calls(&env).last(), Some(&"remove"));
}

/// 되돌린 디스크에는 패치가 없다: 지난 "최신"을 남기지 않는다. 패치 파일로 확인한 게스트는 스스로 다시 확인하지 못한다.
#[tokio::test]
async fn reverting_a_snapshot_forgets_the_last_check() {
    let (env, admin, _) = env().await;
    let id = running_vm(&env, &admin, "web").await;
    iso(&env).await;
    let body = json!({ "vms": ["web"], "source": "patch.iso", "reboot": true });
    let done = run(&admin, PATCH, body).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(brief(&env, id).counts.urgent(), 0);
    let name = snapshots(&env)[0].spec.name.clone();
    let path = format!("/vms/web/snapshots/{name}/revert");
    let done = run(&admin, &path, json!({})).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let (_, r) = admin.get("/vms/web/os-patches").await;
    assert_eq!(r["checked_at"], Value::Null, "{r}");
}

/// 폐쇄망의 첫 확인은 늘 실패한다. 그래도 OS가 남아 스크립트를 고를 수 있고, 스크립트에 이 게스트의 패키지가 든다.
#[tokio::test]
async fn a_guest_without_a_repository_still_counts_for_the_script() {
    let (env, admin, _) = env().await;
    let id = running_vm(&env, &admin, "web").await;
    let mut cut = rocky();
    cut.fail = BTreeMap::from([(
        "check".into(),
        "dnf failed (exit status: 1): Error: Failed to download metadata for repo 'baseos'".into(),
    )]);
    give(&env, id, Some(cut));
    let done = run(&admin, "/vms/web/os-patches/check", json!({})).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    let r = brief(&env, id);
    assert_eq!(r.problem, Some(OsPatchProblem::Unreachable));
    assert_eq!(r.os.as_deref(), Some("rocky-10-x86_64"));
    let text = script_of(&admin, "rocky-10-x86_64").await;
    assert!(text.contains("GUESTS='1'"), "{text}");
    assert!(text.contains("- bash\n- kernel-core\n") && text.contains("MANAGER='dnf'"));
}

/// 설치는 됐는데 다시 확인하지 못한 것은 실패가 아니다.
#[tokio::test]
async fn an_install_that_cannot_be_checked_again_still_succeeded() {
    let (env, admin, _) = env().await;
    let id = running_vm(&env, &admin, "web").await;
    let mut patch = rocky();
    patch.fail = BTreeMap::from([("check".into(), "Error: Curl error".into())]);
    give(&env, id, Some(patch));
    let body = json!({ "vms": ["web"], "snapshot_days": 0 });
    let done = run(&admin, PATCH, body).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let note = done["status"]["error"].as_str().unwrap();
    assert!(note.contains("could not be checked again"), "{note}");
    assert!(note.contains("restart the VM"), "{note}");
}

/// 설치하는 동안 orbivisord가 다시 시작하면: 게스트가 끝낼 때까지 패치 디스크를 떼지 않고 VM도 놓지 않는다.
#[tokio::test]
async fn an_interrupted_install_keeps_the_disk_until_the_guest_ends() {
    let (mut env, admin, patches) = env().await;
    let id = running_vm(&env, &admin, "web").await;
    let mut stuck = rocky();
    stuck.stuck = true;
    give(&env, id, Some(stuck));
    iso(&env).await;
    let body = json!({ "vms": ["web"], "source": "patch.iso", "snapshot_days": 0 });
    let (_, task) = admin.post(PATCH, body).await;
    let applying = |env: &Env| {
        let ops = env.hv.guest_fs(id).unwrap().ops;
        ops.iter().any(|o| o.starts_with("orbivisor-patch-apply"))
    };
    let deadline = tokio::time::Instant::now() + WAIT;
    while !applying(&env) {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // 쓰는 동안에는 파일도 지우지 못한다.
    let (status, body) = admin.delete("/volumes/patch.iso").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "volume_in_use");

    env.stop_runner().await;
    env.start_runner_config(Arc::new(FakeStorage::default()), |c| {
        c.guest_patches = Some(patches);
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(disk_calls(&env).last(), Some(&"add"));
    let (status, body) = admin.post("/vms/web/actions/stop", Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    give(&env, id, Some(rocky()));
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    assert_eq!(disk_calls(&env).last(), Some(&"remove"));
}

/// 같은 로드 밸런서의 VM은 요청을 나누어 보내도 함께 패치하지 않는다.
#[tokio::test]
async fn vms_of_one_balancer_wait_for_each_other() {
    let (env, admin, _) = env().await;
    let mut members = Vec::new();
    for name in ["a", "b"] {
        let id = running_vm(&env, &admin, name).await;
        let mut stuck = rocky();
        stuck.stuck = true;
        give(&env, id, Some(stuck));
        members.push(json!({ "vm": id, "mac": "52:54:00:00:00:01", "port": 80 }));
    }
    let spec: orbivisor_types::load_balancer::LoadBalancerSpec = serde_json::from_value(json!({
        "network": "net", "listeners": [{ "protocol": "tcp", "port": 80, "members": members }]
    }))
    .unwrap();
    env.cluster
        .create(&Resource::new("front", spec))
        .await
        .unwrap();
    let body = |vm: &str| json!({ "vms": [vm], "snapshot_days": 0 });
    let (status, task) = admin.post(PATCH, body("a")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let (status, refused) = admin.post(PATCH, body("b")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "vm_busy");
    assert!(refused.to_string().contains("load balancer"), "{refused}");
}

/// 까닭마다 상태에 남고, 에이전트가 못 하면 스냅샷도 만들지 않는다.
#[tokio::test]
async fn guests_that_cannot_be_patched_say_why() {
    let (env, admin, _) = env().await;
    let (status, body) = admin.post("/vms", vm_request("off")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for (path, body) in [
        ("/vms/off/os-patches/check", json!({})),
        (PATCH, json!({ "vms": ["off"] })),
    ] {
        let (status, body) = admin.post(path, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "vm_not_running");
    }
    let id = running_vm(&env, &admin, "web").await;
    give(&env, id, None);
    let done = run(&admin, PATCH, json!({ "vms": ["web"] })).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    let error = done["status"]["error"].as_str().unwrap();
    assert!(error.contains("update the guest agent"), "{error}");
    assert!(snapshots(&env).is_empty());
    run(&admin, "/vms/web/os-patches/check", json!({})).await;
    assert_eq!(brief(&env, id).problem, Some(OsPatchProblem::AgentOld));

    env.hv.set_guest_agent(id, GuestAnswer::Hang);
    run(&admin, "/vms/web/os-patches/check", json!({})).await;
    assert_eq!(brief(&env, id).problem, Some(OsPatchProblem::AgentMissing));

    for bad in [
        json!({ "vms": [] }),
        json!({ "vms": ["web"], "parallel": 0 }),
        json!({ "vms": ["web"], "snapshot_days": 31 }),
    ] {
        let (status, body) = admin.post(PATCH, bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
}

/// 패치하는 동안에는 끄거나 다시 패치할 수 없다. 강제로 끄기는 된다(멈춘 게스트에서 빠져나올 길).
#[tokio::test]
async fn a_vm_that_is_being_patched_is_busy() {
    let (env, admin, _) = env().await;
    let id = running_vm(&env, &admin, "web").await;
    let mut stuck = rocky();
    stuck.stuck = true;
    give(&env, id, Some(stuck));
    let body = json!({ "vms": ["web"], "snapshot_days": 0 });
    let (status, task) = admin.post(PATCH, body.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    for (path, body) in [
        ("/vms/web/actions/stop", Value::Null),
        ("/vms/web/actions/reboot", Value::Null),
        (PATCH, body),
        ("/vms/web/os-patches/check", json!({})),
    ] {
        let (status, body) = admin.post(path, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path} {body}");
        assert_eq!(body["code"], "vm_busy", "{path} {body}");
    }
    let (status, stop) = admin
        .post("/vms/web/actions/stop?mode=force", Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{stop}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    let error = done["status"]["error"].as_str().unwrap();
    assert!(error.contains("the VM was stopped"), "{error}");
}

#[tokio::test]
async fn many_vms_are_patched_in_order_and_a_failure_stops_the_rest() {
    let (env, admin, _) = env().await;
    let mut ids = Vec::new();
    for name in ["a", "b", "c"] {
        ids.push(running_vm(&env, &admin, name).await);
    }
    let all = json!({ "vms": ["a", "b", "c", "a"], "snapshot_days": 0 });
    let done = run(&admin, PATCH, all.clone()).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(done["spec"]["op"]["kind"], "vm-os-patch-many");
    let mut tasks = env.cluster.list::<TaskSpec>().unwrap().1;
    tasks.retain(|t| matches!(t.spec.op, TaskOp::VmOsPatch { .. }));
    tasks.sort_by_key(|t| t.id);
    let order: Vec<Uuid> = tasks.iter().map(|t| t.spec.target).collect();
    assert_eq!(order, ids);

    let mut broken = rocky();
    broken.fail = BTreeMap::from([("apply".into(), "Error: disk full".into())]);
    give(&env, ids[1], Some(broken));
    let done = run(&admin, PATCH, all).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    let error = done["status"]["error"].as_str().unwrap();
    assert!(error.contains("b: Error: disk full"), "{error}");
    assert!(error.contains("not started: c"), "{error}");
}

/// 저절로 하는 확인: 게스트의 저장소로 보고, 패치 파일로 확인한 게스트의 결과는 덮지 않는다.
#[tokio::test]
async fn running_guests_are_checked_by_themselves() {
    let (env, admin, patches) = env().await;
    let web = running_vm(&env, &admin, "web").await;
    let closed = running_vm(&env, &admin, "closed").await;
    let old = running_vm(&env, &admin, "old").await;
    give(&env, old, None);
    let file = iso(&env).await;
    let body = json!({ "source": "patch.iso" });
    let done = run(&admin, "/vms/closed/os-patches/check", body).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let kept = brief(&env, closed);
    let asked = env.hv.guest_fs(closed).unwrap().ops.len();

    let agent = GuestPatchAgent::spawn(patches.clone());
    let deadline = tokio::time::Instant::now() + WAIT;
    while brief(&env, web).checked_at.is_none() || brief(&env, old).problem.is_none() {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    while env.hv.guest_fs(closed).unwrap().ops.len() == asked {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    agent.shutdown().await;
    assert_eq!(brief(&env, old).problem, Some(OsPatchProblem::AgentOld));
    assert!(
        patches
            .report(web)
            .is_some_and(|r| !r.advisories.is_empty())
    );
    let after = brief(&env, closed);
    assert_eq!(
        (after.source, after.checked_at),
        (Some(file), kept.checked_at)
    );

    // 에이전트가 답하지 못해도 고른 패치 파일은 남는다.
    give(&env, closed, None);
    let agent = GuestPatchAgent::spawn(patches.clone());
    while brief(&env, closed).problem.is_none() {
        assert!(tokio::time::Instant::now() < deadline + WAIT);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    agent.shutdown().await;
    let after = brief(&env, closed);
    assert_eq!(
        (after.source, after.problem),
        (Some(file), Some(OsPatchProblem::AgentOld))
    );
}
