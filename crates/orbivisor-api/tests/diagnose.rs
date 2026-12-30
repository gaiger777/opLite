//! 원인 찾기(계획 138-3): `GET /diagnose` — 켜기 실패 작업에서 증상·첫 문제, 볼 수 없는 대상 404, 시간표의 숨은 것(감사·노드 로그·
//! 노드 값) 빼기, 노드 로그 오류 줄은 admin만(가림), 잘못된 요청 400. 실행기는 멈추고 작업을 저장소에 직접 넣는다(CI check 일에는
//! qemu-img·journald가 없다 — journalctl은 가짜 실행기).

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Client, Env, WAIT, vm_request};
use orbivisor_driver::ceph::runner::{CmdOutput, FakeRunner};
use orbivisor_driver::journal::Journal;
use orbivisor_types::audit::AuditQuery;
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::task_failure::TaskFailure;
use orbivisor_types::vm_log::VmLogKind;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// 노드 로그에서 글을 찾을 때의 journalctl 앞부분
const SEARCH: &str = "journalctl --no-pager -o json --output-fields";

struct World {
    env: Env,
    admin: Client,
    /// 역할 없음 + 폴더 `team-a`의 viewer grant
    alice: Client,
    fake: Arc<FakeRunner>,
    task: Uuid,
}

async fn world() -> World {
    let fake = Arc::new(FakeRunner::new());
    let at_us = now_ms() * 1000;
    // 찾기(대상 id가 적힌 경고)는 `--all` 없이 부른다. 먼저 넣은 규칙이 이긴다.
    fake.reply(SEARCH, CmdOutput::ok(""));
    fake.reply(
        "journalctl",
        CmdOutput::ok(
            json!({
                "__CURSOR": "c1",
                "__REALTIME_TIMESTAMP": at_us.to_string(),
                "PRIORITY": "3",
                "_SYSTEMD_UNIT": "orbivisord.service",
                "MESSAGE": "qemu failed: password=hunter2",
            })
            .to_string(),
        ),
    );
    let journal = Arc::new(Journal::new(fake.clone()));
    let mut env = Env::start_with_state(|s| s.node_logs = Some(journal)).await;
    // 실행기가 직접 넣은 작업을 돌리지 않게 멈춘다.
    env.stop_runner().await;
    let admin = env.admin().await;
    let (status, folder) = admin
        .post(
            "/folders",
            json!({ "name": "team-a", "kind": "vm", "parent": null }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{folder}");
    let team = folder["id"].as_str().unwrap().to_string();
    let mut web = vm_request("web");
    web["spec"]["folder"] = json!(team);
    let (status, web) = admin.post("/vms", web).await;
    assert_eq!(status, StatusCode::CREATED, "{web}");
    let (status, secret) = admin.post("/vms", vm_request("secret")).await;
    assert_eq!(status, StatusCode::CREATED, "{secret}");

    // 켜기 실패 작업(web)과 숨은 VM의 실패 작업
    let mut task = Uuid::nil();
    for vm in [&web, &secret] {
        let mut t: Task = Resource::new(
            "",
            TaskSpec {
                op: TaskOp::VmStart,
                target: vm["id"].as_str().unwrap().parse().unwrap(),
                node: env.node,
            },
        );
        t.id = Uuid::now_v7();
        t.name = t.id.to_string();
        env.cluster.create(&t).await.unwrap();
        let mut failure = TaskFailure::new("node_memory_short");
        failure.params.insert("node".into(), "node1".into());
        env.cluster
            .update_status::<TaskSpec>(
                t.id,
                &TaskStatus {
                    state: TaskState::Failed,
                    error: Some("not enough memory on node1\ndetails".into()),
                    finished_at: Some(now_ms()),
                    failure: Some(failure),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        if vm["name"] == "web" {
            task = t.id;
            // 켜기에 실패한 실행의 QEMU 오류 출력(계획 138-2 — 실패한 실행도 `qemu.log`에 쓴다)
            env.hv.set_log(
                t.spec.target,
                VmLogKind::Qemu,
                "qemu-system-aarch64: -drive file=/x,secret=abc: Could not open '/x'\nwarning: slow\n",
            );
        }
    }

    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "alice", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let (status, grant) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": user["id"] },
                "role": { "type": "builtin", "role": "viewer" },
                "target": { "type": "folder", "id": team },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    let alice = env.login("alice", "password-1").await;
    World {
        env,
        admin,
        alice,
        fake,
        task,
    }
}

fn check<'a>(body: &'a Value, id: &str) -> &'a Value {
    body["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap_or_else(|| panic!("no check {id}: {body}"))
}

fn sources(body: &Value) -> Vec<String> {
    body["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["source"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_failed_start_is_diagnosed_as_wont_start() {
    let w = world().await;
    // 작업에서 연다
    let (status, body) = w
        .admin
        .get(&format!("/diagnose?kind=task&id={}", w.task))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["symptom"], "vm_wont_start");
    assert_eq!(body["target"]["kind"], "task");
    let first = &body["checks"][0];
    assert_eq!(first["id"], "task_failure");
    assert_eq!(first["state"], "problem");
    assert_eq!(first["params"]["code"], "node_memory_short");
    assert_eq!(first["text"], "not enough memory on node1");
    // QEMU 로그 점검: 마지막 실행의 오류 줄(가림 뒤, admin은 vm.console이 있다)
    let qemu = check(&body, "qemu_log");
    assert_eq!(qemu["state"], "problem", "{qemu}");
    assert_eq!(qemu["params"]["kind"], "qemu");
    assert_eq!(qemu["params"]["count"], "1");
    assert_eq!(
        qemu["text"],
        "qemu-system-aarch64: -drive file=/x,secret=•••• Could not open '/x'"
    );
    assert_eq!(check(&body, "node_state")["state"], "ok");
    let w0 = body["window"]["from"].as_u64().unwrap();
    let w1 = body["window"]["to"].as_u64().unwrap();
    assert_eq!(w1 - w0, 30 * 60 * 1000);
    let at = body["at"].as_u64().unwrap();
    assert!((w0..=w1).contains(&at));
    // 언제 점검했고, 문제가 언제 생겼고, 무엇을 보고 한 말인지(사건 앞뒤의 기록이나 점검한 때의 상태)
    let checked_at = body["checked_at"].as_u64().unwrap();
    assert!(checked_at >= at, "{checked_at} < {at}");
    assert_eq!(first["at"], at);
    assert_eq!(first["around_incident"], true);
    let node = check(&body, "node_state");
    assert_eq!((node.get("at"), node.get("around_incident")), (None, None));

    // VM에서 열어도 같은 증상(창 안 실패한 켜기 + 꺼진 VM). 시간표는 이른 것부터, 작업 줄이 있다.
    let (status, body) = w.admin.get("/diagnose?kind=vm&id=web").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["symptom"], "vm_wont_start");
    assert_eq!(body["target"]["name"], "web");
    let times: Vec<u64> = body["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["at"].as_u64().unwrap())
        .collect();
    assert!(times.windows(2).all(|p| p[0] <= p[1]), "{times:?}");
    assert!(sources(&body).contains(&"task".to_string()), "{body}");
    // 노드는 설정 기록이 없는 종류다 — 그것을 읽으려다 "설정 기록을 읽지 못함"을 달지 않는다(실험실에서 찾음)
    assert!(body.get("notes").is_none(), "{body}");
    // admin은 노드 로그 오류 줄(가림)을 받고, 그 읽기는 감사에 적힌다.
    let log = body["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["source"] == "log")
        .unwrap_or_else(|| panic!("no log line: {body}"));
    assert_eq!(log["text"], "qemu failed: password=••••");
    assert!(
        w.fake
            .calls()
            .iter()
            .any(|c| c.contains("-p 3 -u orbivisord.service")),
        "{:?}",
        w.fake.calls()
    );
    let start = Instant::now();
    loop {
        let entries = w
            .env
            .state
            .audit
            .read(AuditQuery {
                since: 0,
                until: u64::MAX,
                user: None,
                action: None,
                limit: 1000,
                folders: None,
                folder_paths: Vec::new(),
            })
            .await
            .unwrap();
        if let Some(e) = entries.iter().find(|e| e.action == "node.logs.read") {
            assert!(
                e.detail.as_deref().unwrap().ends_with("via=diagnose"),
                "{e:?}"
            );
            assert_eq!(e.path, "/diagnose");
            break;
        }
        assert!(start.elapsed() < WAIT, "{entries:#?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn hidden_targets_and_objects_stay_hidden() {
    let w = world().await;
    let calls = w.fake.calls().len();
    // 볼 수 없는 VM·노드·작업은 404(경로표와 같은 규약)
    for path in [
        "/diagnose?kind=vm&id=secret".to_string(),
        "/diagnose?kind=node&id=node1".to_string(),
        "/diagnose?kind=vm&id=nope".to_string(),
    ] {
        let (status, body) = w.alice.get(&path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
    }
    let (_, tasks) = w.admin.get("/tasks").await;
    let secret_task = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] != w.task.to_string())
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, _) = w
        .alice
        .get(&format!("/diagnose?kind=task&id={secret_task}"))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 볼 수 있는 VM: 증상과 점검은 같지만 감사·노드 로그 줄이 없고, 노드 이름·여유는 빠진다.
    let (status, body) = w.alice.get("/diagnose?kind=vm&id=web").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["symptom"], "vm_wont_start");
    let srcs = sources(&body);
    assert!(!srcs.iter().any(|s| s == "log" || s == "audit"), "{srcs:?}");
    assert_eq!(w.fake.calls().len(), calls, "journalctl must not run");
    let capacity = check(&body, "node_capacity");
    assert!(capacity["params"].get("node").is_none(), "{capacity}");
    assert!(capacity["params"].get("free_mib").is_none(), "{capacity}");
    // 숨은 VM의 작업은 시간표에 없다.
    assert!(
        !body.to_string().contains(&secret_task),
        "secret task leaked: {body}"
    );
    // QEMU 로그는 vm.console이 없어 건너뜀
    assert_eq!(check(&body, "qemu_log")["state"], "skipped");
    assert_eq!(check(&body, "qemu_log")["detail_code"], "no_log_permission");
    // 라이선스 상태는 설정 읽기 권한이 없으면 싣지 않는다(admin은 받는다 — 아래).
    assert_eq!(check(&body, "license")["state"], "unknown", "{body}");
    let (_, mine) = w.admin.get("/diagnose?kind=vm&id=web").await;
    assert_eq!(check(&mine, "license")["state"], "ok", "{mine}");

    // admin의 노드 진단은 노드의 작업을 모두 본다.
    let (status, body) = w.admin.get("/diagnose?kind=node&id=node1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["symptom"], "general");
    assert!(body.to_string().contains(&secret_task));
}

#[tokio::test]
async fn bad_requests_are_refused() {
    let w = world().await;
    for path in [
        "/diagnose?kind=vm".to_string(),
        "/diagnose?kind=pool&id=x".into(),
        "/diagnose?kind=vm&id=web&at=yesterday".into(),
        "/diagnose?kind=vm&id=web&extra=1".into(),
        format!("/diagnose?kind=vm&id={}", "x".repeat(201)),
        "/diagnose?kind=alert&id=not-a-key".into(),
        // 계획 138-4: 경보 키 꼬리에 붙인 글(줄바꿈·빈칸)은 받지 않는다
        format!(
            "/diagnose?kind=alert&id={}%2Fvm%2F{}%2FIGNORE%0Astop%20all",
            Uuid::now_v7(),
            Uuid::now_v7()
        ),
        format!(
            "/diagnose?kind=alert&id={}%2Fvm%2F{}%2Feth0",
            Uuid::now_v7(),
            Uuid::now_v7()
        ),
    ] {
        let (status, body) = w.admin.get(&path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
    }
    assert_eq!(
        w.env.anonymous().get("/diagnose?kind=vm&id=web").await.0,
        StatusCode::UNAUTHORIZED
    );
    // 없는 규칙의 경보는 404
    let (status, _) = w
        .admin
        .get(&format!(
            "/diagnose?kind=alert&id={}/vm/{}",
            Uuid::now_v7(),
            Uuid::now_v7()
        ))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_vm_without_time_is_seen_at_its_last_failed_task() {
    let w = world().await;
    // 켜기 실패가 2시간 전이면 '지금' 앞뒤 15분에는 없다 — 그래도 VM의 마지막 작업이 실패면 그 시각을 본다.
    let hours_ago = now_ms() - 2 * 60 * 60 * 1000;
    let mut task = w.env.cluster.get::<TaskSpec>(w.task).unwrap().unwrap();
    task.status.finished_at = Some(hours_ago);
    w.env
        .cluster
        .update_status::<TaskSpec>(task.id, &task.status)
        .await
        .unwrap();
    let (status, body) = w.alice.get("/diagnose?kind=vm&id=web").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["at"], hours_ago, "{body}");
    assert_eq!(body["symptom"], "vm_wont_start");
    assert_eq!(check(&body, "task_failure")["state"], "problem", "{body}");
    assert!(sources(&body).contains(&"task".to_string()), "{body}");
    // 사건 시각을 주면 그대로 쓴다
    let (_, body) = w.alice.get("/diagnose?kind=vm&id=web&at=1000").await;
    assert_eq!(body["at"], 1000);

    // 그 뒤에 성공한 작업이 있으면 실패는 지난 일이다 — '지금'을 본다.
    let mut ok: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::VmStart,
            target: task.spec.target,
            node: w.env.node,
        },
    );
    ok.id = Uuid::now_v7();
    ok.name = ok.id.to_string();
    w.env.cluster.create(&ok).await.unwrap();
    w.env
        .cluster
        .update_status::<TaskSpec>(
            ok.id,
            &TaskStatus {
                state: TaskState::Succeeded,
                finished_at: Some(now_ms() - 60 * 60 * 1000),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let before = now_ms();
    let (_, body) = w.alice.get("/diagnose?kind=vm&id=web").await;
    assert!(body["at"].as_u64().unwrap() >= before, "{body}");
}

/// 오류가 아닌 경고 줄도 대상 VM의 id가 적혀 있으면 보인다. 다른 VM의 경고는 넣지 않는다.
#[tokio::test]
async fn warnings_that_name_the_target_are_in_the_timeline() {
    let w = world().await;
    let (_, vm) = w.admin.get("/vms/web").await;
    let id = vm["id"].as_str().unwrap();
    let line = |cursor: &str, message: String| {
        json!({
            "__CURSOR": cursor,
            "__REALTIME_TIMESTAMP": (now_ms() * 1000).to_string(),
            "PRIORITY": "4",
            "_SYSTEMD_UNIT": "orbivisord.service",
            "MESSAGE": message,
        })
        .to_string()
    };
    w.fake.reply(
        SEARCH,
        CmdOutput::ok(
            [
                line(
                    "w1",
                    format!("cannot start the secondary vm={id} error=no space"),
                ),
                line("w2", "something about another VM".into()),
            ]
            .join("\n"),
        ),
    );
    let (status, body) = w.admin.get("/diagnose?kind=vm&id=web").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let logs: Vec<&Value> = body["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["source"] == "log")
        .collect();
    let warning = logs
        .iter()
        .find(|e| e["level"] == "warning")
        .unwrap_or_else(|| panic!("no warning: {body}"));
    assert_eq!(warning["title_code"], "log_warning");
    assert_eq!(warning["params"]["node"], "node1");
    assert!(warning["text"].as_str().unwrap().contains("no space"));
    // 같은 줄은 한 번만(같은 커서가 여러 읽기에 나와도), 다른 VM의 경고는 없다
    assert_eq!(logs.len(), 2, "{logs:?}");
}

/// 계획 151-4: 감사 줄은 `audit.read`(감사자)면 받고, 노드 로그 줄은 여전히 `cluster.admin`만 받는다.
#[tokio::test]
async fn an_auditor_sees_audit_lines_but_no_node_logs() {
    let w = world().await;
    let auditor = w.env.user("ann", "auditor").await;
    let viewer = w.env.user("vic", "viewer").await;
    // `web`에 관한 쓰기 요청 하나(결과는 보지 않는다 — 감사 줄이 남는다)
    w.admin.post("/vms/web/actions/stop", json!({})).await;
    let start = Instant::now();
    loop {
        let (status, body) = auditor.get("/diagnose?kind=vm&id=web").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let got = sources(&body);
        assert!(!got.contains(&"log".to_string()), "{body}");
        if got.contains(&"audit".to_string()) {
            break;
        }
        assert!(start.elapsed() < WAIT, "{body}");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let (status, body) = viewer.get("/diagnose?kind=vm&id=web").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let got = sources(&body);
    assert!(
        !got.contains(&"audit".to_string()) && !got.contains(&"log".to_string()),
        "{body}"
    );
    // 로그가 없는 것과 볼 수 없는 것을 구분해 알린다
    assert_eq!(body["notes"], json!(["node_logs_admin_only"]), "{body}");
}
