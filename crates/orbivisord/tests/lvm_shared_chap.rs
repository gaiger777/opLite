//! 실제 iSCSI CHAP(계획 91-1): opld가 CHAP·상호 CHAP을 요구하는 타깃에 정적 노드 기록으로 로그인한다. 틀린 비밀이면 풀이
//! 인증 실패 글로 준비되지 않고, PATCH로 고치면 준비된다. 포털을 둘로 늘리면 세션이 둘이 되고, VG가 multipath 장치 위에
//! 있지 않으므로 준비되지 않는다. 비밀은 API 응답·풀 오류 글·opld 로그 어디에도 없다.
//! `sudo -E env "PATH=$PATH" ORBIVISOR_TEST_LVM_SHARED=oplshared ORBIVISOR_TEST_ISCSI_CHAP=127.0.0.1:3260,127.0.0.2:3260,iqn.2003-01.org.linux-iscsi.opl:chap,oplnode,Opl-Node-Chap-1,opltarget,Opl-Target-Chap-1 cargo test -p orbivisord --features lvm-shared-it --test lvm_shared_chap`
//! Linux에서 root, open-iscsi, lvm2-lockd와 sanlock이 필요하다. 타깃(LIO 데모 모드 ACL + TPG 인증)은 CI 탐침 `linux-kvm`이
//! 만든다. 풀의 VG는 `ORBIVISOR_TEST_LVM_SHARED`(다른 타깃의 LUN 위 — CHAP 타깃의 LUN에는 VG가 없다)이고, 시험은 끝에 CHAP
//! 타깃에서 로그아웃하고 노드 기록을 지운다. `ORBIVISOR_TEST_ISCSI_CHAP`이 없으면 아무것도 하지 않는다.
#![cfg(all(feature = "lvm-shared-it", target_os = "linux"))]

mod common;

use std::future::Future;
use std::process::Command;
use std::time::{Duration, Instant};

use common::Daemon;
use orbivisorctl::Client;
use serde_json::{Value, json};

/// 잠금 시작(sanlock 임대)과 iSCSI 로그인을 기다리는 시간
const WAIT: Duration = Duration::from_secs(180);

struct Chap {
    portal: String,
    second_portal: String,
    target: String,
    user: String,
    secret: String,
    mutual_user: String,
    mutual_secret: String,
}

/// `ORBIVISOR_TEST_ISCSI_CHAP`(`PORTAL,PORTAL2,TARGET,USER,SECRET,MUTUAL_USER,MUTUAL_SECRET`)
fn chap() -> Option<Chap> {
    let value = std::env::var("ORBIVISOR_TEST_ISCSI_CHAP").ok()?;
    let parts: Vec<&str> = value.split(',').collect();
    let [
        portal,
        second_portal,
        target,
        user,
        secret,
        mutual_user,
        mutual_secret,
    ] = parts[..]
    else {
        panic!(
            "ORBIVISOR_TEST_ISCSI_CHAP must look like PORTAL,PORTAL2,TARGET,USER,SECRET,MUTUAL_USER,MUTUAL_SECRET"
        );
    };
    Some(Chap {
        portal: portal.into(),
        second_portal: second_portal.into(),
        target: target.into(),
        user: user.into(),
        secret: secret.into(),
        mutual_user: mutual_user.into(),
        mutual_secret: mutual_secret.into(),
    })
}

fn vg() -> String {
    std::env::var("ORBIVISOR_TEST_LVM_SHARED")
        .expect("ORBIVISOR_TEST_LVM_SHARED must name a shared VG")
}

fn client(d: &Daemon) -> Client {
    let config: Value =
        serde_json::from_slice(&std::fs::read(d.path("oplctl.json")).unwrap()).unwrap();
    Client::new(
        config["server"].as_str().unwrap(),
        config["token"].as_str().map(str::to_string),
        config["ca_pem"].as_str().map(str::to_string),
    )
    .unwrap()
}

fn output(program: &str, args: &[&str]) -> std::process::Output {
    Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .unwrap_or_else(|e| panic!("run {program}: {e}"))
}

/// 타깃 `target`의 iSCSI 세션 수
fn sessions(target: &str) -> usize {
    let out = output("iscsiadm", &["-m", "session"]);
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.split_whitespace().any(|w| w == target))
        .count()
}

fn diagnostics(d: &Daemon) -> String {
    let out = output("iscsiadm", &["-m", "session"]);
    let log = d.log();
    let lines: Vec<&str> = log.lines().collect();
    let tail = lines[lines.len().saturating_sub(200)..].join("\n");
    format!(
        "\n$ iscsiadm -m session\n{}{}\n--- opld log (tail) ---\n{tail}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

async fn until<F, Fut>(what: &str, d: &Daemon, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + WAIT;
    while !check().await {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}{}",
            diagnostics(d)
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// CHAP 타깃에서 로그아웃하고 노드 기록을 지운다(실패해도 — 없을 수 있다).
fn clean(c: &Chap) {
    let _ = output("iscsiadm", &["-m", "node", "-T", &c.target, "--logout"]);
    let _ = output("iscsiadm", &["-m", "node", "-T", &c.target, "-o", "delete"]);
}

#[tokio::test]
async fn chap_login_reports_rejection_recovers_and_guards_many_paths() {
    let Some(c) = chap() else {
        eprintln!("ORBIVISOR_TEST_ISCSI_CHAP is not set; skipping");
        return;
    };
    clean(&c);
    let wrong = "Wrong-Chap-Secret-1";
    let mut d = Daemon::new("node1", "[pools]\nrefresh_secs = 2\n");
    d.start().await;
    d.init("lvm-shared-chap").await;
    d.login().await;
    let api = client(&d);

    let chap_body = |secret: &str| {
        json!({ "user": c.user, "secret": secret,
                "mutual": { "user": c.mutual_user, "secret": c.mutual_secret } })
    };
    let created = api
        .post(
            "/storage-pools",
            &json!({ "name": "chap", "spec": { "backend": { "kind": "lvm-shared", "vg": vg(),
                "iscsi": { "portal": c.portal, "target": c.target, "chap": chap_body(wrong) } } } }),
        )
        .await
        .unwrap();
    let text = created.to_string();
    assert!(
        !text.contains(wrong) && !text.contains(&c.mutual_secret),
        "{text}"
    );

    // 틀린 비밀: 인증 실패 글(이니시에이터 이름은 보인다)
    until("chap rejection", &d, || async {
        let node = api.get("/nodes/node1").await.unwrap();
        node["status"]["pools"]["chap"]["error"]
            .as_str()
            .is_some_and(|e| e.contains("CHAP authentication rejected"))
    })
    .await;
    let node = api.get("/nodes/node1").await.unwrap();
    let state = &node["status"]["pools"]["chap"];
    assert!(state["iscsi"]["initiator"].is_string(), "{node}");
    assert_eq!(sessions(&c.target), 0, "{}", diagnostics(&d));

    // PATCH로 고치면 준비된다(세션 하나).
    api.patch(
        "/storage-pools/chap",
        &json!({ "iscsi_chap": chap_body(&c.secret) }),
    )
    .await
    .unwrap();
    until("pool chap ready", &d, || async {
        let node = api.get("/nodes/node1").await.unwrap();
        node["status"]["pools"]["chap"]["ready"] == true
    })
    .await;
    let node = api.get("/nodes/node1").await.unwrap();
    assert_eq!(
        node["status"]["pools"]["chap"]["iscsi"]["sessions"], 1,
        "{node}"
    );
    assert_eq!(sessions(&c.target), 1, "{}", diagnostics(&d));

    // 포털 둘: 세션 둘, VG가 multipath 위가 아니므로 준비되지 않는다.
    api.patch(
        "/storage-pools/chap",
        &json!({ "iscsi_portals": [c.second_portal] }),
    )
    .await
    .unwrap();
    until("multipath guard", &d, || async {
        let node = api.get("/nodes/node1").await.unwrap();
        node["status"]["pools"]["chap"]["error"]
            .as_str()
            .is_some_and(|e| e.contains("not on a multipath device"))
    })
    .await;
    assert_eq!(sessions(&c.target), 2, "{}", diagnostics(&d));

    // 비밀은 응답·노드 상태·opld 로그 어디에도 없다.
    let pool = api.get("/storage-pools/chap").await.unwrap();
    let node = api.get("/nodes/node1").await.unwrap();
    for text in [pool.to_string(), node.to_string(), d.log()] {
        for secret in [wrong, c.secret.as_str(), c.mutual_secret.as_str()] {
            assert!(!text.contains(secret), "secret in {text}");
        }
    }

    api.delete("/storage-pools/chap").await.unwrap();
    d.stop();
    clean(&c);
}
