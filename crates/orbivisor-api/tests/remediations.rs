//! 승인형 AI 운영(계획 204)을 가짜 Anthropic 서버로 본다: 경보 → 조사 → 제안 → 사람의 승인 → 실행 → 경보가 풀렸는지 확인.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::anthropic::{FakeAnthropic, Message};
use common::openai::{FakeOpenAi, MODEL, Reply};
use common::{ADMIN_PASSWORD, Client, Env, FakeStorage, WAIT, vm_request};
use orbivisor_api::{RemediationRunner, RemediationRunnerConfig};
use orbivisor_types::alert::{ActiveAlert, AlertRule, AlertRuleSpec, AlertRuleStatus};
use orbivisor_types::authz::Privilege;
use orbivisor_types::node::AI_REMEDIATION;
use orbivisor_types::remediation::{
    CLEAR_SECS, Remediation, RemediationSpec, RemediationState, RemediationStatus,
};
use orbivisor_types::resource::Resource;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 켜진 도우미, 꺼져 있는 VM `web`과 그 경보, 조사 계정 `bot`
struct Rig {
    env: Env,
    admin: Client,
    /// 브라우저로 로그인한 `admin`(API 토큰으로는 승인하지 못한다)
    boss: Client,
    fake: FakeAnthropic,
    rule: Uuid,
    vm: Uuid,
    _runner: RemediationRunner,
}

impl Rig {
    async fn start() -> Self {
        let mut env = Env::start().await;
        env.stop_runner().await;
        env.start_runner_with(Arc::new(FakeStorage::default()))
            .await;
        let admin = env.admin().await;
        let fake = FakeAnthropic::start().await;
        let settings = json!({
            "enabled": true, "api_key": "sk-ant-api03-test", "base_url": fake.base_url, "ca_pem": fake.ca_pem,
            "redaction": { "ip": false, "mac": false, "users": false, "names": false, "free_text": "keep" },
        });
        let (status, view) = admin.put("/ai/settings", settings, None).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        let (status, vm) = admin.post("/vms", vm_request("web")).await;
        assert_eq!(status, StatusCode::CREATED, "{vm}");
        let vm = vm["id"].as_str().unwrap().parse().unwrap();
        env.user("bot", "operator").await;

        let spec =
            json!({ "condition": { "kind": "vm_failed" }, "severity": "critical", "targets": [] });
        let rule: AlertRule = Resource::new("vm-down", serde_json::from_value(spec).unwrap());
        env.cluster.create(&rule).await.unwrap();
        let config = RemediationRunnerConfig {
            tick: Duration::from_millis(30),
            lead_every: 1,
        };
        let _runner = RemediationRunner::spawn(env.state.clone(), config);
        let rig = Self {
            rule: rule.id,
            boss: session(&env, "admin", ADMIN_PASSWORD).await,
            env,
            admin,
            fake,
            vm,
            _runner,
        };
        rig.fire(true).await;
        rig
    }

    /// VM `web`의 경보를 켜거나 푼다. 켜면 10분 전부터 울린 것이다.
    async fn fire(&self, on: bool) {
        let web = on.then_some((self.vm, "web", "firing"));
        self.alerts(web.as_slice()).await;
    }

    /// 지금 있는 경보를 `vms`(id, 이름, 상태)의 것으로 바꾼다.
    async fn alerts(&self, vms: &[(Uuid, &str, &str)]) {
        let since = (now() - 600) * 1000;
        let alert = |(id, name, state): &(Uuid, &str, &str)| -> ActiveAlert {
            serde_json::from_value(json!({
                "rule": self.rule, "state": state, "since": since,
                "subject": { "kind": "vm", "id": id, "name": name },
            }))
            .unwrap()
        };
        let mut status = AlertRuleStatus::default();
        status.active.extend(vms.iter().map(alert));
        (self.env.cluster)
            .update_status::<AlertRuleSpec>(self.rule, &status)
            .await
            .unwrap();
    }

    /// 모델이 `input`을 제안하고 `text`로 답하게 해 두고, 정책을 만든다.
    async fn policy(&self, input: Value, text: &str, extra: Value) -> Value {
        self.fake
            .push(Message::default().tool_use("toolu_1", "propose_change", input));
        self.fake.push(Message::text(text));
        self.make_policy(extra).await
    }

    async fn make_policy(&self, extra: Value) -> Value {
        let (_, users) = self.admin.get("/users").await;
        let bot = (users["items"].as_array().unwrap().iter())
            .find(|u| u["name"] == "bot")
            .unwrap();
        let mut spec = json!({ "enabled": true, "account": bot["id"], "min_severity": "warning" });
        let more = extra.as_object().unwrap().clone();
        spec.as_object_mut().unwrap().extend(more);
        let body = json!({ "name": "ops", "spec": spec });
        let (status, made) = self.admin.post("/remediation-policies", body).await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        made
    }

    fn all(&self) -> Vec<Remediation> {
        self.env.cluster.list::<RemediationSpec>().unwrap().1
    }

    async fn reach(&self, state: RemediationState) -> Remediation {
        let start = Instant::now();
        loop {
            let all = self.all();
            if let Some(r) = all.iter().find(|r| r.status.state == state) {
                assert_eq!(all.len(), 1);
                return r.clone();
            }
            assert!(start.elapsed() < WAIT, "not {state:?}: {all:#?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// 상태를 고쳐 쓴다(시간이 지난 것처럼).
    async fn edit(&self, id: Uuid, change: impl Fn(&mut RemediationStatus)) {
        loop {
            let r = (self.env.cluster.get::<RemediationSpec>(id))
                .unwrap()
                .unwrap();
            let mut status = r.status.clone();
            change(&mut status);
            let wrote = (self.env.cluster)
                .update_status_checked::<RemediationSpec>(id, r.revision, &status)
                .await;
            if wrote.is_ok() {
                return;
            }
        }
    }

    /// 공급자를 로컬 모델로 바꾼다.
    async fn local_model(&self) -> FakeOpenAi {
        let fake = FakeOpenAi::start().await;
        let settings = json!({
            "enabled": true, "provider": "openai_compatible", "base_url": fake.base_url,
            "allow_http": true, "model": MODEL,
            "redaction": { "ip": false, "mac": false, "users": false, "names": false, "free_text": "keep" },
        });
        let (status, view) = self.admin.put("/ai/settings", settings, None).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        fake
    }

    async fn power(&self) -> Value {
        self.admin.get("/vms/web").await.1["spec"]["power"].clone()
    }
}

/// 세션 쿠키로 부르는 클라이언트
async fn session(env: &Env, user: &str, password: &str) -> Client {
    let login = reqwest::Client::new()
        .post(format!("{}/api/v1/auth/login", env.base))
        .json(&json!({ "username": user, "password": password }))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login.headers()["set-cookie"].to_str().unwrap();
    let cookie = cookie.split(';').next().unwrap().parse().unwrap();
    let headers = [(reqwest::header::COOKIE, cookie)].into_iter().collect();
    let http = reqwest::Client::builder().default_headers(headers);
    Client {
        http: http.build().unwrap(),
        ..env.anonymous()
    }
}

fn user_id(users: &Value, name: &str) -> String {
    let all = users["items"].as_array().unwrap();
    let user = all.iter().find(|u| u["name"] == name).unwrap();
    user["id"].as_str().unwrap().to_string()
}

async fn person(env: &Env, user: &str) -> Client {
    session(env, user, "password-1").await
}

fn now() -> u64 {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    d.unwrap().as_secs()
}

fn start_web() -> Value {
    json!({ "kind": "vm_action", "vm": "web", "action": "start" })
}

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

async fn preview(client: &Client, name: &str) -> (StatusCode, Value) {
    client.get(&format!("/remediations/{name}/preview")).await
}

/// 지금의 미리 보기를 보고 승인한다.
async fn approve(client: &Client, name: &str) -> (StatusCode, Value) {
    let (_, seen) = preview(client, name).await;
    let hash = seen["preview_hash"].as_str().unwrap_or("unseen");
    approve_seen(client, name, hash).await
}

async fn approve_seen(client: &Client, name: &str, hash: &str) -> (StatusCode, Value) {
    let path = format!("/remediations/{name}/approve");
    client.post(&path, json!({ "preview_hash": hash })).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_alert_becomes_a_proposal_that_a_person_applies_and_the_cluster_checks() {
    let rig = Rig::start().await;
    let (env, admin) = (&rig.env, &rig.admin);
    let made = rig.policy(start_web(), "The VM is off.", json!({})).await;
    let r = rig.reach(RemediationState::Proposed).await;
    assert_eq!(r.spec.alert.subject.name, "web");
    assert_eq!(r.status.summary, "The VM is off.");
    let p = r.status.proposal.as_ref().unwrap();
    assert_eq!((p.action.as_str(), p.target.as_str()), ("vm-start", "web"));
    // 승인 전에는 아무것도 바뀌지 않고, 조사한 대화는 남지 않는다.
    assert_eq!(rig.power().await, "stopped");
    let bot = person(env, "bot").await;
    let (_, talks) = bot.get("/ai/conversations").await;
    assert_eq!(talks["conversations"], json!([]), "{talks}");
    // 질문에는 경보의 키와 허용한 조치가 있다.
    let asked = rig.fake.requests()[0].body["messages"].to_string();
    let key = format!("{}", rig.vm);
    assert!(
        asked.contains(&key) && asked.contains("action=start"),
        "{asked}"
    );
    assert!(!asked.contains("action=stop"), "{asked}");

    // 볼 수 있는 사람도 그 조치를 할 수 없으면 승인하지 못한다. API 토큰과 조사 계정도 못 한다.
    let viewer = env.user("vera", "viewer").await;
    assert_eq!(viewer.get("/remediations").await.0, StatusCode::OK);
    assert_eq!(preview(&viewer, &r.name).await.0, StatusCode::FORBIDDEN);
    let got = approve_seen(&viewer, &r.name, "x").await;
    assert_eq!(got.0, StatusCode::FORBIDDEN);
    let path = format!("/remediations/{}/reject", r.name);
    let got = viewer.post(&path, json!({})).await;
    assert_eq!(got.0, StatusCode::FORBIDDEN);
    let got = approve(&bot, &r.name).await;
    assert_error(&got, StatusCode::FORBIDDEN, "person_required");
    let token = env.user("ci", "operator").await;
    let got = approve(&token, &r.name).await;
    assert_error(&got, StatusCode::FORBIDDEN, "person_required");

    // 본 것과 다르면 새 미리 보기를 돌려주고 멈춘다.
    env.user("olga", "operator").await;
    let olga = person(env, "olga").await;
    let got = approve_seen(&olga, &r.name, "old").await;
    assert_error(&got, StatusCode::CONFLICT, "proposal_stale");
    let (_, seen) = preview(&olga, &r.name).await;
    assert_eq!(got.1["details"], seen);
    assert_eq!(rig.power().await, "stopped");

    let (status, done) = approve(&olga, &r.name).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["status"]["state"], "verifying", "{done}");
    let task = admin
        .wait_task(&json!({ "id": done["status"]["task"] }))
        .await;
    assert_eq!(task["labels"]["requested-by-name"], "olga", "{task}");
    assert_eq!(rig.power().await, "running");
    let got = approve_seen(&rig.boss, &r.name, "x").await;
    assert_error(&got, StatusCode::CONFLICT, "remediation_not_waiting");

    // `for_secs`를 다시 세는 것은 풀린 것이 아니다.
    rig.alerts(&[(rig.vm, "web", "pending")]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.all()[0].status.clear_since, None);
    // 경보가 풀리고 다시 울리지 않으면 해결이다.
    rig.fire(false).await;
    let start = Instant::now();
    while rig.all()[0].status.clear_since.is_none() {
        assert!(start.elapsed() < WAIT, "{:#?}", rig.all());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let past = now() - CLEAR_SECS;
    rig.edit(r.id, |s| s.clear_since = Some(past)).await;
    rig.reach(RemediationState::Resolved).await;
    // 끝난 것의 요청 본문과 근거는 목록에 싣지 않는다.
    let (_, list) = admin.get("/remediations").await;
    assert_eq!(list["items"][0]["status"]["summary"], "The VM is off.");
    // 조사가 남긴 감사 줄은 `bot`이 한 일이 아님을 알 수 있다.
    let (_, log) = admin.get("/audit?user=bot&limit=200").await;
    let lines = log["entries"].as_array().unwrap();
    let by_alert = |l: &Value| {
        let detail = l["detail"].as_str().unwrap_or_default();
        detail.contains(&format!("remediation={}", r.name))
    };
    let ai = (lines.iter()).filter(|l| l["action"].as_str().unwrap().starts_with("ai."));
    let ai: Vec<_> = ai.collect();
    assert!(!ai.is_empty() && ai.iter().all(|l| by_alert(l)), "{log}");

    // 정책은 관리자만 바꾸고, 모든 노드가 알 때만 만든다.
    let policy = format!("/remediation-policies/{}", made["name"].as_str().unwrap());
    let got = olga.delete(&policy).await;
    assert_eq!(got.0, StatusCode::FORBIDDEN);
    env.without_feature(AI_REMEDIATION).await;
    let body = json!({ "name": "b", "spec": made["spec"] });
    let got = admin.post("/remediation-policies", body).await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_people_must_approve_and_a_lost_permission_does_not_count() {
    let rig = Rig::start().await;
    (rig.policy(start_web(), "off", json!({ "approvals": 2 }))).await;
    let r = rig.reach(RemediationState::Proposed).await;
    rig.env.user("olga", "operator").await;
    let olga = person(&rig.env, "olga").await;
    let (status, got) = approve(&olga, &r.name).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["status"]["state"], "proposed", "{got}");
    let again = approve(&olga, &r.name).await;
    assert_error(&again, StatusCode::CONFLICT, "already_approved");
    // olga가 권한을 잃으면 olga의 승인은 치지 않는다.
    let (_, users) = rig.admin.get("/users").await;
    let user = (users["items"].as_array().unwrap().iter())
        .find(|u| u["name"] == "olga")
        .unwrap();
    let (status, got) = rig
        .admin
        .put(
            &format!("/users/{}", user["id"].as_str().unwrap()),
            json!({ "role": "viewer" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (status, got) = approve(&rig.boss, &r.name).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["status"]["state"], "proposed", "{got}");
    assert_eq!(rig.power().await, "stopped");
    rig.env.user("omar", "operator").await;
    let omar = person(&rig.env, "omar").await;
    let (_, got) = approve(&omar, &r.name).await;
    assert_eq!(got["status"]["state"], "verifying", "{got}");
    assert_eq!(got["status"]["approvals"].as_array().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_target_stops_the_approval_and_a_person_can_reject() {
    let rig = Rig::start().await;
    rig.policy(start_web(), "off", json!({})).await;
    let r = rig.reach(RemediationState::Proposed).await;
    let (_, seen) = preview(&rig.admin, &r.name).await;
    rig.admin.act("web", "start").await;
    let hash = seen["preview_hash"].as_str().unwrap();
    let got = approve_seen(&rig.boss, &r.name, hash).await;
    assert_error(&got, StatusCode::CONFLICT, "proposal_stale");
    let path = format!("/remediations/{}/reject", r.name);
    let (status, got) = (rig.admin)
        .post(&path, json!({ "note": "already started" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["status"]["rejected_by"], "admin", "{got}");
    assert_eq!(got["status"]["detail"], "already started", "{got}");
    // 같은 대상은 쉰다.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.all().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_action_the_policy_does_not_allow_is_not_proposed() {
    let rig = Rig::start().await;
    (rig.policy(
        start_web(),
        "Look at it.",
        json!({ "actions": ["node-drain"] }),
    ))
    .await;
    let r = rig.reach(RemediationState::NoAction).await;
    assert_eq!(r.status.summary, "Look at it.");
    assert!(r.status.proposal.is_none());
    let sent = rig.fake.requests().last().unwrap().body["messages"].to_string();
    assert!(sent.contains("does not allow that action"), "{sent}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_cannot_see_the_alert_investigates_nothing() {
    let rig = Rig::start().await;
    rig.env.user("nobody", "none").await;
    let (_, users) = rig.admin.get("/users").await;
    let nobody = (users["items"].as_array().unwrap().iter())
        .find(|u| u["name"] == "nobody")
        .unwrap();
    let mut made = rig
        .policy(start_web(), "x", json!({ "account": nobody["id"] }))
        .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(rig.all().is_empty());
    // 볼 수 있는 계정으로 바꾸면 조사한다.
    let bot = (users["items"].as_array().unwrap().iter())
        .find(|u| u["name"] == "bot")
        .unwrap();
    made["spec"]["account"] = bot["id"].clone();
    let body = json!({ "spec": made["spec"] });
    let (status, got) = (rig.admin)
        .put("/remediation-policies/ops", body, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    rig.reach(RemediationState::Proposed).await;
}

/// 앞 승인자가 권한을 잃으면, 경로가 아니라 대상이 권한을 정하는 조치에서도 그 승인을 치지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_permission_does_not_count_for_a_history_restore_either() {
    let rig = Rig::start().await;
    let (_, vm) = rig.admin.get("/vms/web").await;
    let mut spec = vm["spec"].clone();
    spec["memory_mib"] = json!(512);
    let (status, got) = rig
        .admin
        .put("/vms/web", json!({ "spec": spec }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let back = json!({ "kind": "history_restore", "object_kind": "vm", "name": "web",
        "revision": vm["revision"] });
    (rig.policy(back, "Memory was cut.", json!({ "approvals": 2 }))).await;
    let r = rig.reach(RemediationState::Proposed).await;
    rig.env.user("olga", "operator").await;
    let olga = person(&rig.env, "olga").await;
    let (status, got) = approve(&olga, &r.name).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (_, users) = rig.admin.get("/users").await;
    let id = user_id(&users, "olga");
    let (status, got) = (rig.admin)
        .put(&format!("/users/{id}"), json!({ "role": "viewer" }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (status, got) = approve(&rig.boss, &r.name).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["status"]["state"], "proposed", "{got}");
    assert_eq!(got["status"]["approvals"].as_array().unwrap().len(), 1);
}

/// 사용자마다 한 번에 둘까지만 묻는다. 셋째는 실패가 아니라 차례를 기다린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn investigations_over_the_limit_wait_for_their_turn() {
    let rig = Rig::start().await;
    let mut ids = vec![(rig.vm, "web", "firing")];
    for name in ["db", "app", "log"] {
        let (status, vm) = rig.admin.post("/vms", vm_request(name)).await;
        assert_eq!(status, StatusCode::CREATED, "{vm}");
        ids.push((vm["id"].as_str().unwrap().parse().unwrap(), name, "firing"));
    }
    rig.alerts(&ids).await;
    // 자리가 날 때까지 여러 번 다시 시도한다. 그 시도는 새 대화의 빠르기 한도에 들지 않는다.
    for _ in &ids {
        let answer = Message::text("Nothing to do.");
        rig.fake.push(answer.delay(Duration::from_secs(1)));
    }
    rig.make_policy(json!({})).await;
    let start = Instant::now();
    loop {
        let all = rig.all();
        assert!(
            all.iter()
                .all(|r| r.status.state != RemediationState::Failed),
            "{all:#?}"
        );
        let done = |r: &&Remediation| r.status.state == RemediationState::NoAction;
        if all.iter().filter(done).count() == ids.len() {
            break;
        }
        assert!(start.elapsed() < WAIT, "{all:#?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 조사 계정이 로그를 읽고 쓴 요약은 그 권한이 없는 사람에게 보이지 않는다. 경보와 상관없는 대상은 승인할 때 알린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_summary_from_logs_is_only_for_those_who_may_read_them() {
    let rig = Rig::start().await;
    let (_, view) = rig.admin.get("/ai/settings").await;
    let mut groups = view["tools"].as_array().unwrap().clone();
    groups.push(json!("logs"));
    let settings = json!({ "enabled": true, "tools": groups, "base_url": rig.fake.base_url,
        "ca_pem": rig.fake.ca_pem, "redaction": view["redaction"] });
    let (status, view) = rig.admin.put("/ai/settings", settings, None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let (status, vm) = rig.admin.post("/vms", vm_request("db")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let look = json!({ "kind": "vm", "id": "web" });
    let first = Message::default().tool_use("toolu_0", "diagnose", look);
    rig.fake.push(first);
    let other = json!({ "kind": "vm_action", "vm": "db", "action": "start" });
    rig.policy(other, "QEMU said: secret line [e1].", json!({}))
        .await;
    let r = rig.reach(RemediationState::Proposed).await;
    assert_eq!(r.status.needs, [Privilege::VmConsole]);
    assert_eq!(r.status.evidence.len(), 1);
    let asked = rig.fake.requests()[0].body["messages"].to_string();
    assert!(asked.contains("Call diagnose"), "{asked}");

    let viewer = rig.env.user("vera", "viewer").await;
    let one = format!("/remediations/{}", r.name);
    for (who, sees) in [(&viewer, false), (&rig.admin, true)] {
        let (_, got) = who.get(&one).await;
        let summary = got["status"]["summary"].as_str().unwrap_or_default();
        assert_eq!(summary.contains("secret"), sees, "{got}");
        assert_eq!(got["status"]["evidence"].is_array(), sees, "{got}");
        assert_eq!(got["status"]["needs"], json!(["vm.console"]));
        let (_, list) = who.get("/remediations").await;
        assert_eq!(list.to_string().contains("secret"), sees, "{list}");
        assert!(list["items"][0]["status"]["evidence"].is_null(), "{list}");
    }
    let (_, seen) = preview(&rig.boss, &r.name).await;
    assert_eq!(
        seen["warnings"][0]["code"], "target_without_alert",
        "{seen}"
    );
}

/// 로컬 모델에는 분석 뒤에 조치를 따로 묻는다: JSON 글로 답하면 서버가 제안으로 돌리고, 막히면 까닭과 함께 한 번 더 묻는다. 요약은
/// 분석한 글이다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_model_is_asked_for_the_action_after_its_analysis() {
    let rig = Rig::start().await;
    let fake = rig.local_model().await;
    let look = json!({ "kind": "vm", "name": "web" });
    fake.push(Reply::tools(&[("call_1", "get_object", look)]));
    fake.push(Reply::text("web이 꺼져 있습니다."));
    // 꺼진 VM은 재부팅할 수 없다.
    fake.push(Reply::text(
        r#"{"kind":"vm_action","vm":"web","action":"reboot"}"#,
    ));
    let start = r#"{"kind":"vm_action","vm":"web","action":"start"}"#;
    fake.push(Reply::text(&format!("```json\n{start}\n```")));
    rig.make_policy(json!({})).await;

    let r = rig.reach(RemediationState::Proposed).await;
    assert_eq!(r.status.summary, "web이 꺼져 있습니다.");
    let p = r.status.proposal.as_ref().unwrap();
    assert_eq!((p.action.as_str(), p.target.as_str()), ("vm-start", "web"));
    let asked: Vec<String> = (fake.requests().iter())
        .map(|r| {
            let last = r.body["messages"].as_array().unwrap().last().unwrap();
            last["content"].as_str().unwrap().to_string()
        })
        .collect();
    assert_eq!(asked.len(), 4, "{asked:#?}");
    assert!(!asked[0].contains("propose_change로"), "{}", asked[0]);
    assert!(asked[2].starts_with("Now choose") && asked[2].contains(start));
    // 변경 기록을 읽지 않았으므로 되돌리기는 보이지 않는다.
    assert!(!asked[2].contains("history_restore"), "{}", asked[2]);
    assert!(
        asked[3].contains("vm_not_running") && asked[3].contains(start),
        "{}",
        asked[3]
    );
}

/// 읽지도 않은 변경 기록으로 되돌리자는 답은 제안이 되지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_model_cannot_make_up_a_revision_to_restore() {
    let rig = Rig::start().await;
    let fake = rig.local_model().await;
    let look = json!({ "kind": "vm", "name": "web" });
    fake.push(Reply::tools(&[("call_1", "get_object", look)]));
    fake.push(Reply::text("web이 꺼져 있습니다."));
    fake.push(Reply::text(
        r#"{"kind":"history_restore","object_kind":"Vm","name":"web","revision":1}"#,
    ));
    rig.make_policy(json!({})).await;
    let r = rig.reach(RemediationState::NoAction).await;
    assert_eq!(r.status.summary, "web이 꺼져 있습니다.");
    assert_eq!(fake.requests().len(), 3);
}

/// 모델이 답하지 않아도 까닭과 함께 남고, 끈 정책은 새로 조사하지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_declined_investigation_is_kept_with_the_reason() {
    let rig = Rig::start().await;
    rig.fake.push(Message::default().refusal(None));
    rig.policy(start_web(), "x", json!({})).await;
    let r = rig.reach(RemediationState::Failed).await;
    assert!(r.status.detail.contains("declined"), "{}", r.status.detail);
    assert!(r.status.closed_at.is_some());
}
