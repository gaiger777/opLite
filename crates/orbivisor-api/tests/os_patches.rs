//! 노드 OS의 보안 패치(계획 199): 확인 Task(가짜 dnf), 닿지 못한 저장소, 업그레이드 `packages: os`의 사전 점검과 계획, 패치 Task의
//! 명령, 예약 시작.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::fake_apt::{FakeApt, write_script};
use common::{Env, MOUNT_ROOT};
use orbivisor_api::{OsPatchConfig, OsPatches, Updates, UpgradeManager, UpgradeManagerConfig};
use orbivisor_driver::DirStorage;
use orbivisor_types::node::{NodeSpec, NodeStatus};
use orbivisor_types::os_patch::{OsPatchReport, OsPatchScope, PackageManager};
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, now_ms};
use reqwest::StatusCode;
use serde_json::{Value, json};

const INFO: &str = include_str!("../../orbivisor-types/tests/fixtures/os-patch/dnf-info.txt");
const LIST: &str = include_str!("../../orbivisor-types/tests/fixtures/os-patch/dnf-list.txt");

/// `updateinfo list`·`info`, `repoquery`, `needs-restarting`에 파일의 글로 답한다. `dnf.fail`이 있으면 그 글을 내고 실패한다
/// (`needs-restarting`은 저장소에 닿지 않으므로 답한다).
const DNF: &str = r#"#!/bin/sh
d=$(dirname "$0")
echo "LANG=$LANG $*" >> "$d/dnf.calls"
case "$*" in
*needs-restarting*) cat "$d/reboot.txt"; exit 1 ;;
esac
if [ -f "$d/dnf.fail" ]; then cat "$d/dnf.fail" >&2; exit 1; fi
case "$*" in
*"updateinfo list"*) cat "$d/list.txt" ;;
*"updateinfo info"*) cat "$d/info.txt" ;;
*repoquery*) cat "$d/all.txt" ;;
esac
"#;

/// `rpm -q --last kernel-core`: 가장 나중에 설치한 커널이 첫 줄이다.
const RPM: &str = "#!/bin/sh\ncat \"$(dirname \"$0\")/kernels.txt\"\n";

fn fake_dnf() -> FakeApt {
    let f = FakeApt::new();
    write_script(&f.path("dnf"), DNF);
    write_script(&f.path("rpm"), RPM);
    f.set("list.txt", LIST);
    f.set("info.txt", INFO);
    f.set("all.txt", "kernel\nkernel-core\nvim\norbivisor\n");
    f.set("reboot.txt", "Reboot should not be necessary.\n");
    f.set("running", "6.12.0-1.el10.aarch64\n");
    f.set(
        "kernels.txt",
        "kernel-core-6.12.0-1.el10.aarch64  Tue Dec\n",
    );
    f
}

fn config(f: &FakeApt) -> OsPatchConfig {
    OsPatchConfig {
        dnf: f.path("dnf"),
        apt_get: f.path("no-apt-get"),
        rpm: f.path("rpm"),
        running_kernel: f.path("running"),
        reboot_flag: f.path("reboot-required"),
        kernel_links: vec![],
        first_check: Duration::from_secs(3600),
        check_interval: Duration::from_secs(3600),
    }
}

async fn set_status(env: &Env, change: impl FnOnce(&mut NodeStatus)) {
    let node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    let mut status = node.status;
    change(&mut status);
    (env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await)
        .unwrap();
}

fn report(env: &Env) -> OsPatchReport {
    let node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.os_patches.unwrap()
}

/// 등록하고 막 켠 노드(패키지 관리자만 안다)와 가짜 dnf를 쓰는 실행기
async fn env_with(f: &FakeApt) -> Env {
    let mut env = Env::start().await;
    set_status(&env, |s| {
        s.os_patches = Some(OsPatchReport {
            manager: Some(PackageManager::Dnf),
            ..Default::default()
        });
    })
    .await;
    env.stop_runner().await;
    let units = Arc::new(Updates::new(f.config()));
    let patches = Arc::new(OsPatches::new(config(f), units));
    env.start_runner_config(Arc::new(DirStorage::new("qemu-img", MOUNT_ROOT)), |c| {
        c.os_patches = Some(patches)
    })
    .await;
    env
}

fn blocking(plan: &Value) -> Vec<&str> {
    let checks = plan["checks"].as_array().unwrap().iter();
    checks
        .filter(|c| c["level"] == "blocking")
        .map(|c| c["code"].as_str().unwrap())
        .collect()
}

const OS: &str = "/cluster-upgrades/preview";

fn os_options() -> Value {
    json!({ "packages": "os", "allow_no_quorum_margin": true })
}

#[tokio::test]
async fn the_check_task_records_the_advisories() {
    let f = fake_dnf();
    let env = env_with(&f).await;
    let admin = env.admin().await;
    // 아직 확인하지 않았으면 시작하지 못하고 확인하라고 알린다.
    let (_, plan) = admin.post(OS, os_options()).await;
    assert_eq!(blocking(&plan), ["os_patches_unchecked"], "{plan}");

    let (status, task) = admin.post("/nodes/node1/os-patches/check", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let r = report(&env);
    assert_eq!((r.counts.critical, r.counts.total()), (1, 3));
    // Orbivisor 자신은 OS 패치에서 세지 않는다.
    assert_eq!(r.updates, 3);
    assert_eq!(r.advisories[0].id, "RLSA-2026:105695");
    assert!(!r.reboot_required && r.expects_reboot(OsPatchScope::Security));
    let mut calls = f.lines("dnf.calls");
    calls.retain(|c| !c.is_empty()); // `--qf`의 줄바꿈
    assert!(
        calls.iter().all(|c| c.starts_with("LANG=C -q ")),
        "{calls:?}"
    );
    assert!(calls[0].contains("--refresh") && !calls[1].contains("--refresh"));

    // 계획: 커널 공지가 있으니 재부팅하고, Orbivisor의 버전은 바뀌지 않는다.
    let (_, plan) = admin.post(OS, os_options()).await;
    assert_eq!(plan["can_start"], true, "{plan}");
    let node = &plan["nodes"][0];
    assert_eq!(node["reboot"], true, "{plan}");
    assert_eq!(node["packages"], r.security_packages, "{plan}");
    assert!(plan.get("to_version").is_none() && plan.get("from_version").is_none());

    // 모두 설치했으면 할 일이 없다.
    f.set("list.txt", "");
    f.set("info.txt", "");
    f.set("all.txt", "vim\n");
    let (_, task) = admin.post("/nodes/node1/os-patches/check", json!({})).await;
    admin.wait_task(&task).await;
    let (_, plan) = admin.post(OS, os_options()).await;
    assert_eq!(blocking(&plan), ["os_patches_none"], "{plan}");
    // 보안이 아닌 것까지면 있다.
    let mut all = os_options();
    all["os_scope"] = "all".into();
    let (_, plan) = admin.post(OS, all).await;
    assert_eq!(plan["can_start"], true, "{plan}");
    assert_eq!(plan["nodes"][0]["reboot"], false, "{plan}");
}

/// 폐쇄망: 저장소에 닿지 못하면 지난 공지를 남기고 까닭의 갈래를 알린다.
#[tokio::test]
async fn an_unreachable_repository_keeps_the_last_advisories() {
    let f = fake_dnf();
    let env = env_with(&f).await;
    let admin = env.admin().await;
    let check = "/nodes/node1/os-patches/check";
    let (_, task) = admin.post(check, json!({})).await;
    admin.wait_task(&task).await;
    f.set(
        "dnf.fail",
        "Error: Failed to download metadata for repo 'baseos': Cannot prepare internal mirrorlist\n",
    );
    f.set(
        "reboot.txt",
        "Reboot is required to fully utilize these updates.\n",
    );
    let (_, task) = admin.post(check, json!({})).await;
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    let r = report(&env);
    assert_eq!(serde_json::to_value(r.problem).unwrap(), "unreachable");
    assert_eq!(r.counts.total(), 3);
    assert!(r.reboot_required && r.error.is_some());
    let (_, plan) = admin.post(OS, os_options()).await;
    assert_eq!(blocking(&plan), ["os_patches_unreachable"], "{plan}");
}

/// 패치 Task: 서명을 늘 확인하는 명령을 일시 유닛에서 돌리고, 끝나면 재부팅이 필요한지 알린다.
#[tokio::test]
async fn the_patch_task_runs_dnf_in_a_unit_and_reports_a_new_kernel() {
    let f = fake_dnf();
    let env = env_with(&f).await;
    let admin = env.admin().await;
    let mut task: Task = Resource::new(
        "patch",
        TaskSpec {
            op: TaskOp::NodeOsPatch {
                scope: OsPatchScope::Security,
            },
            target: env.node,
            node: env.node,
        },
    );
    task.status.state = TaskState::Pending;
    env.cluster.create(&task).await.unwrap();
    let deadline = std::time::Instant::now() + common::WAIT;
    while f.lines("systemctl.calls").is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the unit never started"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (status, body) = admin.post("/nodes/node1/os-patches/check", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "upgrade_in_progress");
    let script = f.lines("systemd-run.args").pop().unwrap();
    let dnf = f.path("dnf").display().to_string();
    assert!(
        script.contains(&format!(
            "'{dnf}' -y --setopt=gpgcheck=1 --setopt='*.gpgcheck=1' --setopt=localpkg_gpgcheck=1 \
             --exclude='orbivisor*' upgrade --security"
        )),
        "{script}"
    );
    // 새 커널을 설치했고, 심각·중요 공지 둘은 남았다.
    f.set(
        "kernels.txt",
        "kernel-core-6.12.0-264.22.1.el10_3.aarch64  Wed Dec\n",
    );
    f.set("unit.state", "success");
    let done = admin.wait_task(&json!({ "id": task.id.to_string() })).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let text = done["status"].to_string();
    assert!(text.contains("2 critical or important"), "{text}");
    assert!(report(&env).reboot_required);
}

#[tokio::test]
async fn options_that_do_not_fit_are_refused() {
    let f = fake_dnf();
    let env = env_with(&f).await;
    let admin = env.admin().await;
    let hour = 3_600_000;
    for bad in [
        json!({ "packages": "skip", "os_scope": "all" }),
        json!({ "packages": "os", "os_scope": "everything" }),
        json!({ "packages": "os", "bundle": "x" }),
        json!({ "packages": "os", "start_at": now_ms() - 1 }),
        json!({ "packages": "os", "start_at": now_ms() + 91 * 24 * hour }),
    ] {
        let (status, body) = admin.post(OS, bad.clone()).await;
        assert!(status.is_client_error(), "{bad}: {body}");
    }
    // 노드의 저장소에 묻는 일은 관리자만
    let user = env.user("operator", "operator").await;
    let (status, _) = user.post("/nodes/node1/os-patches/check", json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // dnf도 apt도 없는 노드
    set_status(&env, |s| s.os_patches = None).await;
    let (status, body) = admin.post("/nodes/node1/os-patches/check", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "os_patches_unsupported");
    let (_, plan) = admin.post(OS, os_options()).await;
    assert_eq!(blocking(&plan), ["os_patches_unsupported"], "{plan}");
}

/// 예약: 때가 되면 사전 점검을 다시 하고, 막히면 까닭을 적은 채 기다리다가 풀리면 시작한다.
#[tokio::test]
async fn a_scheduled_upgrade_checks_again_and_starts() {
    let mut env = Env::start().await;
    env.stop_runner().await;
    let admin = env.admin().await;
    let at = now_ms() + 1500;
    let opts = json!({
        "packages": "skip", "restart": "daemon", "allow_no_quorum_margin": true, "start_at": at
    });
    let (status, up) = admin.post("/cluster-upgrades", opts).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{up}");
    assert_eq!(up["status"]["state"], "scheduled", "{up}");
    assert!(up["status"].get("started_at").is_none(), "{up}");
    let path = format!("/cluster-upgrades/{}", up["name"].as_str().unwrap());
    // 예약한 것이 있어도 하나뿐이다.
    let (status, _) = admin
        .post(
            "/cluster-upgrades",
            json!({ "packages": "skip", "allow_no_quorum_margin": true }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // 그사이 막는 일이 생긴다.
    let mut busy: Task = Resource::new(
        "busy",
        TaskSpec {
            op: TaskOp::NodeDrain,
            target: env.node,
            node: env.node,
        },
    );
    busy.status.state = TaskState::Running;
    env.cluster.create(&busy).await.unwrap();
    let tick = Duration::from_millis(50);
    let manager = UpgradeManager::spawn(env.state.clone(), UpgradeManagerConfig { tick });
    let wait = async |what: &str, ok: &dyn Fn(&Value) -> bool| {
        let deadline = std::time::Instant::now() + common::WAIT;
        loop {
            let (_, up) = admin.get(&path).await;
            if ok(&up) {
                return up;
            }
            assert!(std::time::Instant::now() < deadline, "{what}: {up}");
            tokio::time::sleep(tick).await;
        }
    };
    let up = wait("refused", &|up| up["status"]["start_error"].is_string()).await;
    assert_eq!(up["status"]["state"], "scheduled", "{up}");
    assert!(now_ms() >= at);
    busy.status.state = TaskState::Succeeded;
    let done = busy.status.clone();
    (env.cluster.update_status::<TaskSpec>(busy.id, &done).await).unwrap();
    let up = wait("started", &|up| up["status"]["state"] == "running").await;
    assert!(up["status"].get("start_error").is_none(), "{up}");
    assert!(up["status"]["started_at"].as_u64().unwrap() >= at, "{up}");
    wait("maintenance", &|up| {
        up["status"]["nodes"][0]["state"] == "running"
    })
    .await;
    manager.shutdown().await;
}
