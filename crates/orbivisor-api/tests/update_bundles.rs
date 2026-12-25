//! 계획 152: 업데이트 묶음 — 서명·꼴 확인, 권한, 섞인 판, 준비, 업그레이드 점검, 설치, 지우기.

mod common;

use std::sync::Arc;
use std::time::Instant;

use common::bundle::{self, RPM, VERSION, head, manifest, package};
use common::fake_apt::FakeApt;
use common::ustar::{Header, Tar};
use common::{Client, Env, MOUNT_ROOT, WAIT};
use orbivisor_driver::DirStorage;
use orbivisor_types::node::{NodeSpec, UPDATE_BUNDLES};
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
    assert!(error.contains("newer than the bundle"), "{error}");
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
                op: TaskOp::NodePackageInstall { bundle: id },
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
