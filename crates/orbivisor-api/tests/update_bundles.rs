//! 계획 152: 업데이트 묶음 — 서명·꼴 확인, 권한, 섞인 판, 준비, 업그레이드 점검, 설치, 지우기.

mod common;

use std::sync::Arc;
use std::time::Instant;

use common::bundle::{self, RPM, VERSION, head, manifest, package};
use common::fake_apt::FakeApt;
use common::ustar::{Header, Tar};
use common::{Client, Env, MOUNT_ROOT, WAIT};
use orbivisor_driver::DirStorage;
use orbivisor_types::advisory::{ADVISORIES_NAME, AdvisoriesSpec};
use orbivisor_types::node::{NodeSpec, UPDATE_BUNDLES, UPGRADE_ROLLBACK};
use orbivisor_types::update_bundle::UpdateBundleSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};

async fn env(apt: &FakeApt) -> Env {
    let mut env = Env::start_with_state(|s| s.advisory_key = Some(bundle::public())).await;
    env.stop_runner().await;
    restart_runner(&mut env, apt).await;
    env
}

async fn restart_runner(env: &mut Env, apt: &FakeApt) {
    let installer = bundle::installer(apt, env.state.update_bundles.clone(), None);
    env.start_runner_config(Arc::new(DirStorage::new("qemu-img", MOUNT_ROOT)), |c| {
        c.bundles = Some(installer)
    })
    .await;
}

fn refused(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

fn stored(env: &Env) -> usize {
    env.cluster.list::<UpdateBundleSpec>().unwrap().1.len()
}

/// 묶음 디렉터리들(`.part-…` 포함)
fn dirs(env: &Env) -> Vec<String> {
    std::fs::read_dir(env.dir.path().join("updates"))
        .map(|d| {
            d.map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default()
}

/// 노드의 준비가 `state`가 될 때까지 기다린 첫 묶음
async fn node_state(admin: &Client, state: &str) -> Value {
    let deadline = Instant::now() + WAIT;
    loop {
        let (_, list) = admin.get("/update-bundles").await;
        if list["items"][0]["nodes"][0]["state"] == state {
            return list["items"][0].clone();
        }
        assert!(Instant::now() < deadline, "never {state}: {list}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_signed_bundle_is_stored_prepared_and_deleted() {
    let apt = FakeApt::new();
    let env = env(&apt).await;
    let admin = env.admin().await;
    let (status, b) = admin
        .upload("/update-bundles", bundle::bundle(VERSION, b"package"))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{b}");
    assert_eq!(b["version"], VERSION);
    assert_eq!(b["notes"], "test build");
    assert_eq!(b["size"], 7);
    let b = node_state(&admin, "ready").await;
    assert_eq!(b["nodes"][0]["files"], json!([RPM]));
    let id = b["id"].as_str().unwrap().to_string();
    let file = env.dir.path().join("updates").join(&id).join(RPM);
    assert_eq!(std::fs::read(&file).unwrap(), b"package");
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(file.parent().unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    // 준비는 시험만 한다(깔지 않는다).
    assert_eq!(
        apt.lines("rpm.calls"),
        [format!("-U --test --replacepkgs {}", file.display())]
    );
    assert!(apt.lines("systemd-run.args").is_empty());

    refused(
        &admin
            .upload("/update-bundles", bundle::bundle(VERSION, b"package"))
            .await,
        StatusCode::CONFLICT,
        "name_taken",
    );
    let (status, _) = admin.delete(&format!("/update-bundles/{VERSION}")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(stored(&env), 0);
    assert!(dirs(&env).is_empty(), "{:?}", dirs(&env));

    env.state.audit.shutdown().await;
    let log = std::fs::read_to_string(env.dir.path().join("audit/audit.log")).unwrap();
    assert!(log.contains("update-bundle upload 9.9.9 sha256="), "{log}");
    assert!(log.contains("update-bundle delete 9.9.9 sha256="), "{log}");
}

#[tokio::test]
async fn broken_or_unsigned_bundles_leave_nothing_behind() {
    let apt = FakeApt::new();
    let env = env(&apt).await;
    let admin = env.admin().await;
    let good = manifest(VERSION, vec![package(RPM, b"package")]);
    let raw = |typeflag, size| Header {
        name: RPM,
        prefix: "",
        typeflag,
        size,
        base256: false,
    };
    let unsigned = Tar::new()
        .file("manifest.json", good.as_bytes())
        .file("manifest.sig", &[0; 64])
        .file(RPM, b"package")
        .finish();
    let edited = Tar::new()
        .file("manifest.json", good.replace(VERSION, "9.9.8").as_bytes())
        .file("manifest.sig", &bundle::sign(&good))
        .file(RPM, b"package")
        .finish();
    let whole = bundle::bundle(VERSION, b"package");
    let mut trailing = whole.clone();
    trailing.extend_from_slice(b"more");
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("unsigned", unsigned, "bad_signature"),
        ("edited manifest", edited, "bad_signature"),
        ("not a tar", vec![b'x'; 4096], "invalid_bundle"),
        ("empty", vec![], "invalid_bundle"),
        (
            "cut",
            whole[..whole.len() - 1500].to_vec(),
            "invalid_bundle",
        ),
        ("trailing data", trailing, "invalid_bundle"),
        (
            "changed package",
            head(&good).file(RPM, b"PACKAGE").finish(),
            "invalid_bundle",
        ),
        (
            "other size",
            head(&good).file(RPM, b"package and more").finish(),
            "invalid_bundle",
        ),
        (
            "other name",
            head(&good).file("../evil.rpm", b"package").finish(),
            "invalid_bundle",
        ),
        (
            "symlink",
            head(&good).raw(raw(b'2', 7), b"package").finish(),
            "invalid_bundle",
        ),
        (
            "extra package",
            head(&good)
                .file(RPM, b"package")
                .file("b.rpm", b"b")
                .finish(),
            "invalid_bundle",
        ),
        ("missing package", head(&good).finish(), "invalid_bundle"),
        (
            "manifest not first",
            Tar::new().file(RPM, b"package").finish(),
            "invalid_bundle",
        ),
    ];
    for (what, body, code) in cases {
        let got = admin.upload("/update-bundles", body).await;
        assert_eq!(got.0, StatusCode::BAD_REQUEST, "{what}: {}", got.1);
        assert_eq!(got.1["code"], code, "{what}: {}", got.1);
    }
    assert_eq!(stored(&env), 0);
    // 쓰다 만 것은 뒤에서 지운다.
    let deadline = Instant::now() + WAIT;
    while !dirs(&env).is_empty() {
        assert!(Instant::now() < deadline, "{:?}", dirs(&env));
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn only_administrators_upload_and_mixed_or_keyless_clusters_refuse() {
    let apt = FakeApt::new();
    let env = env(&apt).await;
    let body = || bundle::bundle(VERSION, b"package");
    for role in ["operator", "viewer"] {
        let user = env.user(role, role).await;
        let (status, _) = user.upload("/update-bundles", body()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{role}");
        let (status, _) = user.delete("/update-bundles/x").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{role}");
    }
    let (status, _) = env.anonymous().upload("/update-bundles", body()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    env.without_feature(UPDATE_BUNDLES).await;
    let admin = env.admin().await;
    refused(
        &admin.upload("/update-bundles", body()).await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    assert_eq!(stored(&env), 0);

    let keyless = Env::start_with_state(|s| s.advisory_key = None).await;
    let admin = keyless.admin().await;
    refused(
        &admin.upload("/update-bundles", body()).await,
        StatusCode::CONFLICT,
        "no_release_key",
    );
    assert_eq!(admin.get("/update-bundles").await.1["key"], false);
}

#[tokio::test]
async fn a_node_that_cannot_install_says_why_and_can_prepare_again() {
    let apt = FakeApt::new();
    let env = env(&apt).await;
    apt.set(
        "rpm.stderr",
        "error: Failed dependencies:\n\tlibfoo.so.1 is needed by orbivisor-9.9.9-1.el10\n",
    );
    let admin = env.admin().await;
    let (status, b) = admin
        .upload("/update-bundles", bundle::bundle(VERSION, b"package"))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{b}");
    let b = node_state(&admin, "failed").await;
    let error = b["nodes"][0]["error"].as_str().unwrap();
    assert!(error.contains("libfoo.so.1 is needed"), "{error}");
    // 준비되지 않은 노드가 있으면 시작하지 못한다.
    let opts = json!({"packages": "file", "bundle": VERSION, "allow_no_quorum_margin": true});
    let (_, plan) = admin.post("/cluster-upgrades/preview", opts.clone()).await;
    assert_eq!(plan["can_start"], false, "{plan}");
    let check = plan["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == "bundle_not_ready")
        .unwrap_or_else(|| panic!("{plan}"));
    assert!(
        check["nodes"][0].as_str().unwrap().contains("libfoo.so.1"),
        "{check}"
    );

    std::fs::remove_file(apt.path("rpm.stderr")).unwrap();
    let (status, _) = admin
        .post(
            &format!("/update-bundles/{VERSION}/actions/prepare"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    node_state(&admin, "ready").await;
    let (_, plan) = admin.post("/cluster-upgrades/preview", opts).await;
    assert_eq!(plan["can_start"], true, "{plan}");
    assert_eq!(plan["to_version"], VERSION);
    assert_eq!(plan["nodes"][0]["candidate"], VERSION);
}

#[tokio::test]
async fn a_bundle_for_another_os_does_not_fit() {
    let apt = FakeApt::new();
    let env = env(&apt).await;
    apt.set("os-release", "ID=debian\nVERSION_ID=\"13\"\n");
    let admin = env.admin().await;
    admin
        .upload("/update-bundles", bundle::bundle(VERSION, b"package"))
        .await;
    let b = node_state(&admin, "failed").await;
    let error = b["nodes"][0]["error"].as_str().unwrap();
    assert!(
        error.contains("no package for this node (debian:13"),
        "{error}"
    );
}

async fn node_version(env: &Env, version: &str) {
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.version = Some(version.into());
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
}

#[tokio::test]
async fn older_and_equal_bundles_do_not_start_an_upgrade() {
    let apt = FakeApt::new();
    let env = env(&apt).await;
    let admin = env.admin().await;
    // 노드의 바이너리보다 낮은 묶음은 준비에서도 거절한다.
    let (status, b) = admin
        .upload("/update-bundles", bundle::bundle("0.0.1", b"old"))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{b}");
    let b = node_state(&admin, "failed").await;
    let error = b["nodes"][0]["error"].as_str().unwrap();
    assert!(error.contains("cannot go back below"), "{error}");
    let preview = async |opts: Value| admin.post("/cluster-upgrades/preview", opts).await;
    let codes = |plan: &Value| -> Vec<String> {
        plan["checks"]
            .as_array()
            .unwrap_or_else(|| panic!("{plan}"))
            .iter()
            .filter(|c| c["level"] == "blocking")
            .map(|c| c["code"].as_str().unwrap().to_string())
            .collect()
    };
    let file = |v: &str| json!({"packages": "file", "bundle": v, "allow_no_quorum_margin": true});
    let (_, plan) = preview(file("0.0.1")).await;
    assert_eq!(codes(&plan), ["bundle_older"], "{plan}");
    admin
        .upload("/update-bundles", bundle::bundle(VERSION, b"package"))
        .await;
    node_version(&env, VERSION).await;
    let (_, plan) = preview(file(VERSION)).await;
    assert_eq!(codes(&plan), ["bundle_same"], "{plan}");
    assert_eq!(plan["nodes"][0]["skip"], "already runs 9.9.9", "{plan}");

    // 묶음과 꾸러미 단계는 함께여야 한다.
    for opts in [
        json!({"packages": "file"}),
        json!({"packages": "apt", "bundle": VERSION}),
    ] {
        assert_eq!(preview(opts.clone()).await.0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(preview(file("7.7.7")).await.0, StatusCode::NOT_FOUND);
}

/// 업그레이드가 만드는 설치 Task: 다시 확인하고 일시 유닛에서 rpm을 돌린다. 그사이 바뀐 파일은 깔지 않는다.
#[tokio::test]
async fn the_install_task_rechecks_the_files_and_runs_rpm_in_a_unit() {
    use orbivisor_types::resource::Resource;
    use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
    let apt = FakeApt::new();
    let mut env = env(&apt).await;
    let admin = env.admin().await;
    admin
        .upload("/update-bundles", bundle::bundle(VERSION, b"package"))
        .await;
    let b = node_state(&admin, "ready").await;
    let id: uuid::Uuid = b["id"].as_str().unwrap().parse().unwrap();
    let file = env
        .dir
        .path()
        .join("updates")
        .join(id.to_string())
        .join(RPM);
    let start = async |env: &Env, name: &str| {
        let mut task: Task = Resource::new(
            name,
            TaskSpec {
                op: TaskOp::NodePackageInstall {
                    bundle: id,
                    accept_loss: false,
                    rollback: false,
                },
                target: env.node,
                node: env.node,
            },
        );
        task.status.state = TaskState::Pending;
        env.cluster.create(&task).await.unwrap();
        json!({ "id": task.id.to_string() })
    };
    std::fs::write(&file, b"PACKAGE").unwrap();
    let done = admin.wait_task(&start(&env, "changed").await).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    let error = done["status"]["error"].as_str().unwrap();
    assert!(
        error.contains("does not match the signed manifest"),
        "{error}"
    );
    assert!(apt.lines("systemd-run.args").is_empty());

    // 준비됨이 거둬져 다시 준비할 수 있다(이 노드가 받은 노드라 파일은 손으로 되돌린다).
    node_state(&admin, "failed").await;
    std::fs::write(&file, b"package").unwrap();
    let (status, _) = admin
        .post(
            &format!("/update-bundles/{VERSION}/actions/prepare"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    node_state(&admin, "ready").await;
    let task = start(&env, "install").await;
    let deadline = Instant::now() + WAIT;
    while apt.lines("systemctl.calls").is_empty() {
        assert!(Instant::now() < deadline, "the unit never started");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let args = apt.lines("systemd-run.args");
    let script = args.last().unwrap();
    assert!(
        script.contains(&format!("rpm' -U --replacepkgs '{}'; s=$?", file.display())),
        "{script}"
    );
    // 설치가 데몬을 다시 켠다: 새 실행기가 같은 유닛을 이어 보고, 설치 시험을 다시 하지 않는다.
    env.stop_runner().await;
    let calls = apt.lines("rpm.calls").len();
    apt.set("unit.state", "success");
    restart_runner(&mut env, &apt).await;
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(apt.lines("rpm.calls").len(), calls);
}

/// 계획 169: 앞 판이 실어 온 RPM 서명 키가 있으면 그 키만 든 빈 rpm DB로 확인하고, 틀리면 시험도 설치도 하지 않는다. 키가 없는
/// 판(서명 전)에서는 묻지 않는다.
#[tokio::test]
async fn a_package_that_the_installed_key_did_not_sign_is_refused() {
    let apt = FakeApt::new();
    // 준비를 다시 시키는 것은 실패한 노드뿐이라 실패로 시작한다.
    apt.set("rpm.stderr", "error: Failed dependencies\n");
    let env = env(&apt).await;
    let admin = env.admin().await;
    admin
        .upload("/update-bundles", bundle::bundle(VERSION, b"package"))
        .await;
    let b = node_state(&admin, "failed").await;
    assert!(apt.lines("rpmkeys.calls").is_empty());
    std::fs::remove_file(apt.path("rpm.stderr")).unwrap();
    let dir = env
        .dir
        .path()
        .join("updates")
        .join(b["id"].as_str().unwrap());
    let prepare = async || {
        let (status, _) = admin
            .post(
                &format!("/update-bundles/{VERSION}/actions/prepare"),
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::ACCEPTED);
    };

    apt.set("RPM-GPG-KEY-orbivisor", "key");
    apt.set("rpmkeys.bad", "Header SHA256 digest: OK\nno signature\n");
    let tests = apt.lines("rpm.calls").len();
    prepare().await;
    let b = node_state(&admin, "failed").await;
    let error = b["nodes"][0]["error"].as_str().unwrap();
    assert!(
        error.contains("is not signed with the package key") && error.contains("no signature"),
        "{error}"
    );
    assert_eq!(apt.lines("rpm.calls").len(), tests);

    std::fs::remove_file(apt.path("rpmkeys.bad")).unwrap();
    prepare().await;
    node_state(&admin, "ready").await;
    let calls = apt.lines("rpmkeys.calls");
    let [import, check] = &calls[calls.len() - 2..] else {
        panic!("{calls:?}")
    };
    let key = apt.path("RPM-GPG-KEY-orbivisor");
    assert!(
        import.starts_with("--dbpath ")
            && import.ends_with(&format!(" --import {}", key.display())),
        "{import}"
    );
    assert!(
        check.ends_with(&format!(
            " --define _pkgverify_level all -Kv {}",
            dir.join(RPM).display()
        )),
        "{check}"
    );
    // 임시 rpm DB를 남기지 않는다.
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, [RPM]);
}

/// RPM 서명 키가 있는 노드는 묶음 목록이 deb라고 적은 것으로 서명 확인을 피하게 두지 않는다.
#[tokio::test]
async fn a_node_with_a_package_key_takes_no_deb() {
    let apt = FakeApt::new();
    apt.set("RPM-GPG-KEY-orbivisor", "key");
    let env = env(&apt).await;
    let admin = env.admin().await;
    let deb = "orbivisor_9.9.9.deb";
    let file = bundle::head(&bundle::manifest(
        VERSION,
        vec![bundle::package(deb, b"package")],
    ))
    .file(deb, b"package")
    .finish();
    admin.upload("/update-bundles", file).await;
    let b = node_state(&admin, "failed").await;
    let error = b["nodes"][0]["error"].as_str().unwrap();
    assert!(error.contains("only signed rpm packages"), "{error}");
}

/// 도는 업그레이드가 쓰는 묶음은 지우지 못한다. 넷째 묶음은 받지 않는다.
#[tokio::test]
async fn bundles_in_use_stay_and_the_cluster_keeps_three() {
    let apt = FakeApt::new();
    let env = env(&apt).await;
    let admin = env.admin().await;
    admin
        .upload("/update-bundles", bundle::bundle(VERSION, b"package"))
        .await;
    node_state(&admin, "ready").await;
    let opts = json!({"packages": "file", "bundle": VERSION, "allow_no_quorum_margin": true});
    let (status, up) = admin.post("/cluster-upgrades", opts).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{up}");
    refused(
        &admin.delete(&format!("/update-bundles/{VERSION}")).await,
        StatusCode::CONFLICT,
        "bundle_in_use",
    );
    for v in ["9.9.10", "9.9.11"] {
        let (status, b) = admin
            .upload("/update-bundles", bundle::bundle(v, b"package"))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{b}");
    }
    refused(
        &admin
            .upload("/update-bundles", bundle::bundle("9.9.12", b"package"))
            .await,
        StatusCode::CONFLICT,
        "too_many_bundles",
    );
}

// ---- 계획 179: 앞 판으로 내려갈 수 있는지 ----

/// 노드가 도는 새 판
const NEWER: &str = "9.9.10";

/// 노드가 [`NEWER`]를 도는 클러스터
async fn newer_env(apt: &FakeApt) -> Env {
    let mut env = Env::start_with_state(|s| s.advisory_key = Some(bundle::public())).await;
    env.stop_runner().await;
    let installer = bundle::installer_running(apt, env.state.update_bundles.clone(), None, NEWER);
    env.start_runner_config(Arc::new(DirStorage::new("qemu-img", MOUNT_ROOT)), |c| {
        c.bundles = Some(installer)
    })
    .await;
    node_version(&env, NEWER).await;
    env
}

fn problem(level: &str, name: &str, paths: Value) -> Value {
    json!({"level": level, "what": "vm", "name": name, "paths": paths})
}

/// 묶음을 올려 준비가 끝난 뒤의 노드 줄
async fn prepared(admin: &Client, version: &str, data: &[u8]) -> Value {
    let (status, b) = admin
        .upload("/update-bundles", bundle::bundle(version, data))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{b}");
    node_state(admin, "ready").await["nodes"][0].clone()
}

/// 확인을 시키고 끝난 뒤의 노드 줄
async fn checked(admin: &Client, before: &Value) -> Value {
    let (status, b) = admin
        .post(
            &format!("/update-bundles/{VERSION}/actions/check-rollback"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{b}");
    assert_eq!(b["nodes"][0]["checking"], true, "{b}");
    let deadline = Instant::now() + WAIT;
    loop {
        let (_, list) = admin.get("/update-bundles").await;
        let node = &list["items"][0]["nodes"][0];
        if node["checking"] == false && node["rollback"] != *before {
            return node.clone();
        }
        assert!(Instant::now() < deadline, "never checked: {list}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

fn no_leftovers(env: &Env) {
    for d in dirs(env) {
        let left: Vec<_> = std::fs::read_dir(env.dir.path().join("updates").join(d))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

/// 낮은 묶음은 내려 깔 수 있는지까지 시험하고, 앞 판의 답에서 지금 판도 똑같이 잃는 것을 뺀다.
#[tokio::test]
async fn an_older_bundle_is_prepared_and_checked_with_its_own_binary() {
    let apt = FakeApt::new();
    let known = problem("lossy", "both", json!(["spec.x"]));
    let now = bundle::daemon(&bundle::report(NEWER, json!([known])));
    common::fake_apt::write_script(&apt.path("self"), std::str::from_utf8(&now).unwrap());
    let env = newer_env(&apt).await;
    let admin = env.admin().await;
    let new = problem("unreadable", "web", json!([]));
    let old = bundle::daemon(&bundle::report(VERSION, json!([known, new])));
    let node = prepared(&admin, VERSION, &old).await;
    let calls = apt.lines("rpm.calls");
    assert!(
        calls[0].starts_with("-U --test --replacepkgs --oldpackage "),
        "{calls:?}"
    );
    let seen = &node["rollback"];
    assert_eq!(seen["from"], NEWER, "{node}");
    assert_eq!(seen["report"]["version"], VERSION);
    let problems = seen["report"]["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 1, "{seen}");
    assert_eq!(problems[0]["name"], "web");
    no_leftovers(&env);

    // 지금 판이 받은 입력(앞 판의 것은 폴더와 함께 지웠다): 머리, 리소스, 남은 로그
    let input = std::fs::read_to_string(apt.path("self.input")).unwrap();
    let lines: Vec<Value> = input
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["head"]["data_format"], 1, "{}", lines[0]);
    let has = |f: &dyn Fn(&Value) -> bool| lines.iter().any(f);
    assert!(has(&|l| l["object"]["kind"] == "node"));
    assert!(has(
        &|l| l["object"]["kind"] == "update-bundle" && l["object"]["resource"]["name"] == VERSION
    ));
    // 확인 앞의 로그는 치운다: 그때 만든 것(묶음의 "test build")이 로그 줄에 남지 않는다.
    assert!(!has(&|l| l["log"].to_string().contains("test build")));

    let again = checked(&admin, &json!(null)).await;
    assert_eq!(again["rollback"]["report"]["problems"][0]["name"], "web");
    env.state.audit.shutdown().await;
    let log = std::fs::read_to_string(env.dir.path().join("audit/audit.log")).unwrap();
    assert!(log.contains("update-bundle check-rollback 9.9.9"), "{log}");
}

#[tokio::test]
async fn an_older_deb_is_tested_as_a_downgrade() {
    let apt = FakeApt::new();
    apt.set("simulate.txt", "");
    let env = newer_env(&apt).await;
    apt.set("os-release", "ID=debian\nVERSION_ID=\"13\"\n");
    let admin = env.admin().await;
    let deb = "orbivisor_9.9.9.deb";
    let mut line = package(deb, b"package");
    line["os"] = json!(["debian:13"]);
    let file = head(&manifest(VERSION, vec![line]))
        .file(deb, b"package")
        .finish();
    admin.upload("/update-bundles", file).await;
    node_state(&admin, "ready").await;
    let calls = apt.lines("apt-get.calls");
    assert!(
        calls[0].contains(" install --allow-downgrades "),
        "{calls:?}"
    );
}

#[tokio::test]
async fn a_bundle_below_the_floor_is_refused() {
    let apt = FakeApt::new();
    let env = newer_env(&apt).await;
    let admin = env.admin().await;
    admin
        .upload("/update-bundles", bundle::bundle("0.1.23", b"old"))
        .await;
    let b = node_state(&admin, "failed").await;
    let error = b["nodes"][0]["error"].as_str().unwrap();
    assert!(error.contains("cannot go back below 0.1.24"), "{error}");
    assert!(apt.lines("rpm.calls").is_empty());
}

/// 확인하지 못한 까닭이 남는다: 명령을 모르는 판, 다른 판이 든 패키지, 끝나지 못한 확인. 어느 쪽도 바이너리를 남기지 않는다.
#[tokio::test]
async fn a_version_that_cannot_answer_says_so() {
    let wrong = bundle::daemon(&bundle::report("9.9.8", json!([])));
    let with = |key: &str, n: u64| {
        let mut answer = bundle::report(VERSION, json!([]));
        answer[key] = json!(n);
        bundle::daemon(&answer)
    };
    let (short, long) = (with("checked", 1), with("more", 1));
    for (data, want) in [
        (
            b"#!/bin/sh\nexit 2\n".to_vec(),
            "Orbivisor 9.9.9 cannot check the current state, so it cannot be a rollback target",
        ),
        (wrong, "the packages of 9.9.9 hold Orbivisor 9.9.8"),
        (short, "Orbivisor 9.9.9 checked 1 of "),
        (long, "Orbivisor 9.9.9 found too many problems to list"),
        (
            b"#!/bin/sh\necho hunter2 >&2\nexit 1\n".to_vec(),
            "Orbivisor 9.9.9 could not check the state (exit status: 1)",
        ),
        (
            b"#!/bin/sh\necho hunter2\n".to_vec(),
            "Orbivisor 9.9.9 gave an unreadable answer",
        ),
    ] {
        let apt = FakeApt::new();
        let env = newer_env(&apt).await;
        let admin = env.admin().await;
        let node = prepared(&admin, VERSION, &data).await;
        let error = node["rollback"]["error"].as_str().unwrap();
        assert!(error.starts_with(want), "{error}");
        assert!(node["rollback"].get("report").is_none(), "{node}");
        no_leftovers(&env);
    }
}

#[tokio::test]
async fn only_newer_nodes_that_know_rollback_are_checked_and_only_by_administrators() {
    let apt = FakeApt::new();
    let env = newer_env(&apt).await;
    let admin = env.admin().await;
    let old = bundle::daemon(&bundle::report(VERSION, json!([])));
    prepared(&admin, VERSION, &old).await;
    let path = format!("/update-bundles/{VERSION}/actions/check-rollback");
    let user = env.user("op", "operator").await;
    assert_eq!(user.post(&path, json!({})).await.0, StatusCode::FORBIDDEN);
    node_version(&env, VERSION).await;
    refused(
        &admin.post(&path, json!({})).await,
        StatusCode::CONFLICT,
        "rollback_not_older",
    );
    node_version(&env, NEWER).await;
    env.without_feature(UPGRADE_ROLLBACK).await;
    refused(
        &admin.post(&path, json!({})).await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
}

/// 설치 Task를 바로 만든다(업그레이드 실행기가 하는 것처럼).
async fn install_task(env: &Env, bundle: &Value, accept_loss: bool) -> Value {
    install(env, bundle, accept_loss, true).await
}

async fn install(env: &Env, bundle: &Value, accept_loss: bool, rollback: bool) -> Value {
    use orbivisor_types::resource::Resource;
    use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
    let mut task: Task = Resource::new(
        format!("install-{}", uuid::Uuid::new_v4()),
        TaskSpec {
            op: TaskOp::NodePackageInstall {
                bundle: bundle["id"].as_str().unwrap().parse().unwrap(),
                accept_loss,
                rollback,
            },
            target: env.node,
            node: env.node,
        },
    );
    task.status.state = TaskState::Pending;
    env.cluster.create(&task).await.unwrap();
    json!({ "id": task.id.to_string() })
}

async fn unit_started(apt: &FakeApt) -> String {
    let deadline = Instant::now() + WAIT;
    while apt.lines("systemctl.calls").is_empty() {
        assert!(Instant::now() < deadline, "the unit never started");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    apt.lines("systemd-run.args").last().unwrap().clone()
}

/// 내려 깔기 직전에 다시 확인한다: 읽지 못하는 기록은 알고도 넘어갈 수 없고, 잃는 칸은 알고 하겠다고 한 때만 깐다. 막히면 유닛을 띄우지
/// 않는다. 내려간 데몬이 이어 볼 때는 확인을 다시 하지 않는다.
#[tokio::test]
async fn going_back_is_checked_again_right_before_the_install() {
    let cases = [
        (
            problem("unreadable", "web", json!([])),
            true,
            "Orbivisor 9.9.9 cannot read the current state: 1 vm",
        ),
        (
            problem("lossy", "db", json!(["spec.new"])),
            false,
            "Orbivisor 9.9.9 would lose settings: 1 vm",
        ),
    ];
    for (found, accept, want) in cases {
        let apt = FakeApt::new();
        let env = newer_env(&apt).await;
        let admin = env.admin().await;
        let old = bundle::daemon(&bundle::report(VERSION, json!([found])));
        prepared(&admin, VERSION, &old).await;
        let b = admin.get("/update-bundles").await.1["items"][0].clone();
        let done = admin.wait_task(&install_task(&env, &b, accept).await).await;
        assert_eq!(done["status"]["state"], "failed", "{done}");
        let error = done["status"]["error"].as_str().unwrap();
        assert!(error.contains(want), "{error}");
        assert!(apt.lines("systemd-run.args").is_empty());
    }

    let apt = FakeApt::new();
    let mut env = newer_env(&apt).await;
    let admin = env.admin().await;
    let lossy = problem("lossy", "db", json!(["spec.new"]));
    let old = bundle::daemon(&bundle::report(VERSION, json!([lossy])));
    prepared(&admin, VERSION, &old).await;
    let b = admin.get("/update-bundles").await.1["items"][0].clone();
    let task = install_task(&env, &b, true).await;
    let script = unit_started(&apt).await;
    assert!(
        script.contains("rpm' -U --replacepkgs --oldpackage '"),
        "{script}"
    );
    no_leftovers(&env);
    // 앞 판의 데몬이 떠서 같은 유닛을 이어 본다.
    env.stop_runner().await;
    apt.set("unit.state", "success");
    std::fs::remove_file(apt.path("self.input")).unwrap();
    restart_runner(&mut env, &apt).await;
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert!(!apt.path("self.input").exists());
}

/// 업그레이드를 만든 뒤 이 노드만 더 올라갔으면, 롤백이 아닌 설치 Task는 내려 깔지 않는다.
#[tokio::test]
async fn a_plain_upgrade_never_downgrades() {
    let apt = FakeApt::new();
    let env = newer_env(&apt).await;
    let admin = env.admin().await;
    let old = bundle::daemon(&bundle::report(VERSION, json!([])));
    prepared(&admin, VERSION, &old).await;
    let b = admin.get("/update-bundles").await.1["items"][0].clone();
    let done = admin.wait_task(&install(&env, &b, true, false).await).await;
    let error = done["status"]["error"].as_str().unwrap();
    assert!(error.contains("start a rollback to go back"), "{error}");
    assert!(apt.lines("systemd-run.args").is_empty());
}

/// 앞 판이 모르는 종류의 Task와 조치 제안(계획 204): 끝났으면 잃는 것이고, 받아들이면 깔기 직전에 지운다. 끝나지 않았으면 막는다.
#[tokio::test]
async fn finished_tasks_that_the_older_version_cannot_read_are_dropped() {
    use orbivisor_types::remediation::{Remediation, RemediationSpec};
    use orbivisor_types::resource::Resource;
    use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
    let apt = FakeApt::new();
    let env = newer_env(&apt).await;
    let admin = env.admin().await;
    let mut task: Task = Resource::new(
        "past",
        TaskSpec {
            op: TaskOp::NodeDrain,
            target: env.node,
            node: env.node,
        },
    );
    task.status.state = TaskState::Succeeded;
    env.cluster.create(&task).await.unwrap();
    let mut fix: Remediation = serde_json::from_value(json!({
        "id": uuid::Uuid::now_v7(), "name": "fix-1", "revision": 0, "labels": {},
        "spec": { "policy": env.node, "policy_name": "ops", "account": env.node, "node": env.node,
            "alert": { "rule": env.node, "rule_name": "down", "severity": "warning", "condition": "vm_failed",
                "subject": { "kind": "vm", "id": env.node, "name": "web" }, "since": 1 },
            "opened": 1, "approvals": 1, "verify_minutes": 10, "language": "ko" },
        "status": { "state": "no-action", "closed_at": 2 },
    }))
    .unwrap();
    fix.revision = env.cluster.create(&fix).await.unwrap();
    let found = json!([
        {"level": "unreadable", "what": "task", "name": "past", "id": task.id,
            "reason": "unknown variant `future-op`"},
        {"level": "unreadable", "what": "remediation", "name": "fix-1", "id": fix.id,
            "reason": "unknown variant `remediation`"},
    ]);
    let old = bundle::daemon(&bundle::report(VERSION, found));
    let node = prepared(&admin, VERSION, &old).await;
    for problem in node["rollback"]["report"]["problems"].as_array().unwrap() {
        assert_eq!(problem["level"], "lossy", "{node}");
    }
    let b = admin.get("/update-bundles").await.1["items"][0].clone();
    let done = admin.wait_task(&install_task(&env, &b, false).await).await;
    let error = done["status"]["error"].as_str().unwrap();
    assert!(error.contains("would lose settings: "), "{error}");
    assert!(
        error.contains("1 task") && error.contains("1 remediation"),
        "{error}"
    );
    let left = || env.cluster.get::<TaskSpec>(task.id).unwrap();
    assert!(left().is_some());

    let mut open = left().unwrap().status;
    open.state = TaskState::Running;
    let update = env.cluster.update_status::<TaskSpec>(task.id, &open);
    update.await.unwrap();
    let done = admin.wait_task(&install_task(&env, &b, true).await).await;
    let error = done["status"]["error"].as_str().unwrap();
    assert!(
        error.contains("cannot read the current state: 1 task"),
        "{error}"
    );
    assert!(left().is_some());

    open.state = TaskState::Succeeded;
    let update = env.cluster.update_status::<TaskSpec>(task.id, &open);
    update.await.unwrap();
    install_task(&env, &b, true).await;
    unit_started(&apt).await;
    assert!(left().is_none());
    assert!((env.cluster.get::<RemediationSpec>(fix.id).unwrap()).is_none());
}

fn blocking(plan: &Value) -> Vec<(String, Vec<String>)> {
    plan["checks"]
        .as_array()
        .unwrap_or_else(|| panic!("{plan}"))
        .iter()
        .filter(|c| c["level"] == "blocking")
        .map(|c| {
            let nodes = c["nodes"].as_array().cloned().unwrap_or_default();
            let nodes = nodes.iter().map(|n| n.as_str().unwrap().to_string());
            (c["code"].as_str().unwrap().to_string(), nodes.collect())
        })
        .collect()
}

fn back_to(version: &str) -> Value {
    json!({"packages": "file", "bundle": version, "rollback": true, "allow_no_quorum_margin": true})
}

/// 이 노드의 확인 결과를 그대로 적는다.
async fn set_seen(env: &Env, change: impl Fn(&mut orbivisor_types::update_bundle::RollbackSeen)) {
    let mut b = env.cluster.list::<UpdateBundleSpec>().unwrap().1.remove(0);
    let node = b.status.nodes.get_mut(&env.node).unwrap();
    change(node.rollback.as_mut().unwrap());
    env.cluster
        .update_status::<UpdateBundleSpec>(b.id, &b.status)
        .await
        .unwrap();
}

/// 롤백의 점검마다 막고, 무엇 때문인지 노드와 기록의 이름을 말한다.
#[tokio::test]
async fn each_rollback_check_blocks_and_names_the_record() {
    let apt = FakeApt::new();
    let env = newer_env(&apt).await;
    let admin = env.admin().await;
    let old = bundle::daemon(&bundle::report(VERSION, json!([])));
    prepared(&admin, VERSION, &old).await;
    let preview = async |opts: Value| {
        let (status, plan) = admin.post("/cluster-upgrades/preview", opts).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        plan
    };
    let plan = preview(back_to(VERSION)).await;
    assert_eq!(blocking(&plan), [], "{plan}");
    assert_eq!(
        (&plan["from_version"], &plan["to_version"]),
        (&json!(NEWER), &json!(VERSION))
    );
    // 롤백이라고 하지 않은 낮은 판은 지금처럼 막는다.
    let mut plain = back_to(VERSION);
    plain["rollback"] = json!(false);
    assert_eq!(blocking(&preview(plain).await)[0].0, "bundle_older");
    // 가져온 권고에 그 판의 취약점이 있으면 알리되 막지 않는다.
    let known = json!({"generated_at": "2026-12-20T00:00:00Z", "items": [{"id": "CVE-2026-0009",
        "component": "orbivisord", "affected": format!("<={VERSION}"), "severity": "high", "summary": "x"}]});
    let known = AdvisoriesSpec {
        json: known.to_string(),
        signature: String::new(),
        imported_at: 1,
        count: 1,
    };
    let known = orbivisor_types::resource::Resource::new(ADVISORIES_NAME, known);
    env.cluster.create(&known).await.unwrap();
    let plan = preview(back_to(VERSION)).await;
    assert_eq!(blocking(&plan), [], "{plan}");
    let checks = plan["checks"].as_array().unwrap();
    let found = checks.iter().find(|c| c["code"] == "rollback_vulnerable");
    assert_eq!(found.unwrap()["params"]["ids"], "CVE-2026-0009 (high)");
    // 상태 백업이 없음은 주의다.
    let warned = plan["checks"].as_array().unwrap();
    let backup = warned.iter().find(|c| c["code"] == "state_backup").unwrap();
    assert_eq!(
        (&backup["level"], &backup["params"]["hours"]),
        (&json!("warning"), &json!("1"))
    );

    let expect = async |code: &str, node: &str| {
        let plan = preview(back_to(VERSION)).await;
        assert_eq!(
            blocking(&plan),
            [(code.to_string(), vec![node.to_string()])],
            "{plan}"
        );
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    set_seen(&env, |s| s.at = now - 3601).await;
    expect("rollback_unchecked", "node1").await;
    set_seen(&env, |s| {
        s.at = now;
        s.from = "9.9.11".into();
    })
    .await;
    expect("rollback_unchecked", "node1").await;
    set_seen(&env, |s| {
        s.from = NEWER.into();
        s.error = Some("no space".into());
    })
    .await;
    expect("rollback_failed", "node1 (no space)").await;
    let found = |v: Value| serde_json::from_value(v).unwrap();
    set_seen(&env, |s| {
        s.error = None;
        s.report.as_mut().unwrap().problems = vec![found(problem("unreadable", "web", json!([])))];
    })
    .await;
    expect("rollback_unreadable", "node1 (vm \"web\")").await;
    // 관리자가 아니면 기록의 이름을 보지 못한다.
    let viewer = env.user("viewer1", "viewer").await;
    let (_, plan) = viewer
        .post("/cluster-upgrades/preview", back_to(VERSION))
        .await;
    let hidden = vec![("rollback_unreadable".to_string(), vec!["node1".to_string()])];
    assert_eq!(blocking(&plan), hidden, "{plan}");
    let (_, list) = viewer.get("/update-bundles").await;
    let report = &list["items"][0]["nodes"][0]["rollback"]["report"];
    assert_eq!(
        (&report["problems"], &report["more"]),
        (&json!([]), &json!(1))
    );
    set_seen(&env, |s| {
        s.report.as_mut().unwrap().problems =
            vec![found(problem("lossy", "db", json!(["spec.new"])))];
    })
    .await;
    expect("rollback_lossy", "node1 (vm \"db\")").await;
    let mut accepted = back_to(VERSION);
    accepted["accept_loss"] = json!(true);
    let plan = preview(accepted).await;
    assert_eq!(blocking(&plan), [], "{plan}");

    node_version(&env, VERSION).await;
    expect_code(&preview(back_to(VERSION)).await, "rollback_not_older");
    node_version(&env, "9.9.8").await;
    expect_code(&preview(back_to(VERSION)).await, "rollback_not_older");
    // 묶음 없이는 내려가지 못한다.
    for packages in ["apt", "skip"] {
        let opts = json!({"packages": packages, "rollback": true});
        let (status, body) = admin.post("/cluster-upgrades/preview", opts).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
}

fn expect_code(plan: &Value, code: &str) {
    assert_eq!(blocking(plan)[0].0, code, "{plan}");
}

/// 롤백을 만든 순간부터(내려간 노드가 없어도) 앞 판이 모르는 기능은 409다. 끝나면 다시 된다.
#[tokio::test]
async fn new_feature_writes_are_refused_from_the_start_of_a_rollback() {
    use orbivisor_types::node::FEATURES;
    use orbivisor_types::upgrade::{ClusterUpgradeSpec, UpgradeState};
    let apt = FakeApt::new();
    let env = newer_env(&apt).await;
    let admin = env.admin().await;
    // 앞 판은 이 판의 기능 가운데 `update-bundles`만 모른다.
    let mut answer = bundle::report(VERSION, json!([]));
    let known: Vec<&str> = FEATURES
        .iter()
        .copied()
        .filter(|f| *f != UPDATE_BUNDLES)
        .collect();
    answer["features"] = json!(known);
    prepared(&admin, VERSION, &bundle::daemon(&answer)).await;
    let shown = async || {
        let (_, body) = admin.get("/cluster/features").await;
        let all = body["features"].as_array().unwrap().clone();
        all.contains(&json!(UPDATE_BUNDLES))
    };
    assert!(shown().await);
    let (status, up) = admin.post("/cluster-upgrades", back_to(VERSION)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{up}");
    assert_eq!(up["spec"]["rollback"]["features"], json!(known), "{up}");
    let upload = async || {
        admin
            .upload("/update-bundles", bundle::bundle("9.9.11", b"package"))
            .await
    };
    refused(&upload().await, StatusCode::CONFLICT, "cluster_upgrading");
    assert!(!shown().await);
    let mut u = env
        .cluster
        .list::<ClusterUpgradeSpec>()
        .unwrap()
        .1
        .remove(0);
    u.status.state = UpgradeState::Aborted;
    env.cluster
        .update_status::<ClusterUpgradeSpec>(u.id, &u.status)
        .await
        .unwrap();
    assert!(shown().await);
    assert_eq!(upload().await.0, StatusCode::CREATED);

    env.state.audit.shutdown().await;
    let log = std::fs::read_to_string(env.dir.path().join("audit/audit.log")).unwrap();
    assert!(log.contains("(rollback to update-bundle 9.9.9 "), "{log}");
}

/// 멈춘 노드(`rollback-local`): 온전한 앞 판 가운데 가장 높은 것을 고르고, `yes` 없이는 바꾸지 않으며, 읽지 못하는 기록이 있으면 멈춘다.
#[tokio::test]
async fn a_stopped_node_goes_back_with_the_highest_intact_bundle() {
    let apt = FakeApt::new();
    let env = newer_env(&apt).await;
    let admin = env.admin().await;
    let good = bundle::daemon(&bundle::report(VERSION, json!([])));
    prepared(&admin, VERSION, &good).await;
    let newer = bundle::daemon(&bundle::report("9.9.9.1", json!([])));
    prepared(&admin, "9.9.9.1", &newer).await;
    let snapshot = || {
        let (_, state) = env.cluster.export_state().unwrap();
        (state, env.cluster.raw_log().unwrap())
    };
    let files = env.state.update_bundles.clone();
    let node = bundle::installer_running(&apt, files.clone(), None, NEWER);
    let stopped: Result<(), String> = Ok(());
    let run = async |yes: bool| {
        let mut out = Vec::new();
        let went = node
            .tools
            .go_back(snapshot(), yes, false, || stopped.clone(), &mut out)
            .await;
        (went, String::from_utf8(out).unwrap())
    };
    let (went, out) = run(false).await;
    assert_eq!(went, Ok(None), "{out}");
    assert!(
        out.contains("going back to 9.9.9.1") && out.contains("--oldpackage"),
        "{out}"
    );

    // 가장 높은 것의 패키지가 깨졌으면 그다음 것
    let bundles = env.cluster.list::<UpdateBundleSpec>().unwrap().1;
    let id = |v: &str| bundles.iter().find(|b| b.name == v).unwrap().id.to_string();
    std::fs::write(files.root().join(id("9.9.9.1")).join(bundle::RPM), "junk").unwrap();
    let installs = || {
        let calls = apt.lines("rpm.calls");
        calls.iter().filter(|l| !l.contains("--test")).count()
    };
    let before = installs();
    assert_eq!(run(false).await.0, Ok(None));
    assert_eq!(installs(), before);
    let (went, out) = run(true).await;
    assert_eq!(went, Ok(Some(VERSION.to_string())), "{out}");
    assert_eq!(installs(), before + 1);

    let bad = json!([problem("unreadable", "web", json!([]))]);
    let answer = bundle::daemon(&bundle::report(VERSION, bad));
    let older = bundles.iter().find(|b| b.name == VERSION).unwrap();
    admin.delete(&format!("/update-bundles/{}", older.id)).await;
    prepared(&admin, VERSION, &answer).await;
    let (went, out) = run(true).await;
    assert!(
        went.unwrap_err()
            .contains("cannot read the current state: 1 vm")
    );
    assert!(out.contains("unreadable: vm \"web\""), "{out}");
    assert_eq!(installs(), before + 1);
}
