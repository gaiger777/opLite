//! AI 도우미의 대화 루프·저장·흐름(계획 84-4)을 가짜 Anthropic 서버(`common/anthropic.rs`)로 본다 — 진짜 API는 부르지
//! 않는다. 질문 → tool_use 둘(동시) → 답, 생각 블록이 바이트 그대로 되돌아감, 인용 검사, `sent` 보기, 도구·호출 한도 →
//! `tool_choice: none` 마무리, 예산 429 `ai_budget`·동시 429 `ai_busy`, 취소·거절·오류·잘림 뒤 API 기록 끝 잘림과 다음
//! 질문 정상, 세션 로그아웃·사용자 지움 뒤 다음 도구 실패, SSE 다시 잇기(`Last-Event-ID`), 가리기, 보존 청소, 남의 대화
//! 404·admin 메타만, 꺼짐 404·기능 없음 409. 집 아닌 노드 경유·egress 넘기기는 `two_nodes.rs`(진짜 gRPC 두 노드)에 있다.

mod common;

use std::time::{Duration, Instant, SystemTime};

use common::anthropic::{FakeAnthropic, Message, Reply};
use common::{Client, Env, WAIT};
use futures_util::StreamExt;
use orbivisor_api::ai::prompt::{LIMIT_NOTE, SYSTEM_PROMPT};
use orbivisor_types::audit::{AuditEntry, AuditQuery};
use orbivisor_types::node::{AI_ASSISTANT, NodeSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

const KEY: &str = "sk-ant-api03-T0P-s3cret";

fn settings(fake: &FakeAnthropic, more: Value) -> Value {
    let mut body = json!({
        "enabled": true, "api_key": KEY, "base_url": fake.base_url, "ca_pem": fake.ca_pem,
        // 글자 그대로 견주는 시험은 가리기를 끈다(가리기는 따로 본다).
        "redaction": { "ip": false, "mac": false, "users": false, "names": false, "free_text": "keep" },
    });
    for (key, value) in more.as_object().unwrap() {
        body[key] = value.clone();
    }
    body
}

async fn configure(admin: &Client, fake: &FakeAnthropic, more: Value) {
    let (status, view) = admin.put("/ai/settings", settings(fake, more), None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
}

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

/// 새 대화를 시작하고 대화 id를 돌려준다.
async fn ask(client: &Client, question: &str) -> String {
    let (status, got) = client
        .post("/ai/conversations", json!({ "question": question }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    assert_eq!(got["turn"], 1, "{got}");
    got["id"].as_str().unwrap().to_string()
}

async fn follow_up(client: &Client, id: &str, text: &str) -> u64 {
    let (status, got) = client
        .post(
            &format!("/ai/conversations/{id}/messages"),
            json!({ "text": text }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    got["turn"].as_u64().unwrap()
}

/// 차례가 끝날 때까지 기다려 화면 기록을 돌려준다.
async fn finished(client: &Client, id: &str) -> Value {
    let start = Instant::now();
    loop {
        let (status, view) = client.get(&format!("/ai/conversations/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        if view["running"] == false {
            return view;
        }
        assert!(start.elapsed() < WAIT, "the turn did not finish: {view}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 화면 기록의 이벤트들(`type`과 내용)
fn events(view: &Value) -> Vec<Value> {
    view["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event"].clone())
        .collect()
}

fn kinds(view: &Value) -> Vec<String> {
    events(view)
        .iter()
        .map(|e| e["type"].as_str().unwrap().to_string())
        .collect()
}

/// 마지막 차례의 이벤트들
fn last_turn(view: &Value) -> Vec<Value> {
    let all = events(view);
    let start = all
        .iter()
        .rposition(|e| e["type"] == "turn_start")
        .unwrap_or(0);
    all[start..].to_vec()
}

fn of_type(events: &[Value], kind: &str) -> Vec<Value> {
    events
        .iter()
        .filter(|e| e["type"] == kind)
        .cloned()
        .collect()
}

/// `stream_reset` 규칙대로 이은 답 글(마지막 차례)
fn answer(view: &Value) -> String {
    let mut text = String::new();
    for e in last_turn(view) {
        match e["type"].as_str().unwrap() {
            "text" => text.push_str(e["text"].as_str().unwrap()),
            "usage" => {}
            "notice" if e["code"] == "stream_reset" => text.clear(),
            _ => {}
        }
    }
    text
}

fn stop_reason(view: &Value) -> String {
    last_turn(view)
        .last()
        .map(|e| e["stop_reason"].as_str().unwrap_or("").to_string())
        .unwrap_or_default()
}

/// 가짜 서버가 받은 `n`번째 요청의 `messages`
fn messages(fake: &FakeAnthropic, n: usize) -> Vec<Value> {
    fake.requests()[n].body["messages"]
        .as_array()
        .unwrap()
        .clone()
}

/// 가짜 서버가 요청을 `n`개 받을 때까지 기다린다.
async fn received(fake: &FakeAnthropic, n: usize) {
    let start = Instant::now();
    while fake.requests().len() < n {
        assert!(start.elapsed() < WAIT, "the provider got no request {n}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn audit_lines(env: &Env, action: &str, at_least: usize) -> Vec<AuditEntry> {
    let start = Instant::now();
    loop {
        let entries = env
            .state
            .audit
            .read(AuditQuery {
                since: 0,
                until: u64::MAX,
                user: None,
                action: Some(action.into()),
                limit: 1000,
                folders: None,
                folder_paths: Vec::new(),
            })
            .await
            .unwrap();
        if entries.len() >= at_least {
            return entries;
        }
        assert!(
            start.elapsed() < WAIT,
            "audit {action}: {} line(s), want {at_least}",
            entries.len()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 질문 → tool_use 둘(한 응답 — 함께 돈다) → 답. 생각 블록은 바이트 그대로 되돌아가고, tools·system은 요청 사이에 같고,
/// 변하는 값(사용자·시각)은 user 메시지 앞머리에만 있다. 없는 근거 id는 지워진다. `sent`는 실제로 보낸 몸 그대로다.
#[tokio::test]
async fn a_question_runs_tools_and_answers_with_evidence() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;

    fake.push(
        Message::default()
            .thinking("Look at the cluster first.", "sig-9f3a==")
            .tool_use("toolu_a", "cluster_overview", json!({}))
            .tool_use("toolu_b", "find_objects", json!({ "query": "node" })),
    );
    fake.push(Message::text(
        "The cluster has one node [e1]. It is healthy [e2]. Disk latency is unknown [e9].",
    ));
    let id = ask(&admin, "왜 클러스터가 느려?").await;
    let view = finished(&admin, &id).await;
    assert_eq!(stop_reason(&view), "end_turn", "{view}");
    assert_eq!(fake.left(), 0);

    // 화면 이벤트의 차례
    let seen = kinds(&view);
    let order = |kind: &str| seen.iter().position(|k| k == kind).unwrap_or(usize::MAX);
    assert_eq!(seen[0], "turn_start");
    assert_eq!(seen[1], "user");
    assert!(order("progress") < order("tool_call"), "{seen:?}");
    assert!(order("tool_call") < order("tool_result"), "{seen:?}");
    assert!(order("tool_result") < order("text"), "{seen:?}");
    assert_eq!(seen.last().unwrap(), "turn_end");
    let all = events(&view);
    assert_eq!(all[1]["text"], "왜 클러스터가 느려?");
    let calls = of_type(&all, "tool_call");
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0]["tool"], "cluster_overview");
    assert_eq!(calls[1]["id"], "toolu_b");
    let results = of_type(&all, "tool_result");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["status"], "ok", "{results:?}");
    // 근거 번호는 끝난 차례대로 붙는다(둘이 함께 돈다).
    let mut ids = vec![
        results[0]["evidence"].as_str().unwrap(),
        results[1]["evidence"].as_str().unwrap(),
    ];
    ids.sort();
    assert_eq!(ids, ["e1", "e2"]);
    let evidence = of_type(&all, "evidence");
    assert_eq!(evidence.len(), 2);
    assert!(
        evidence[0]["evidence"]["href"]
            .as_str()
            .unwrap()
            .starts_with('/'),
        "{evidence:?}"
    );
    // 인용 검사: 없는 근거 id는 지워지고 알림이 간다.
    assert_eq!(
        answer(&view),
        "The cluster has one node [e1]. It is healthy [e2]. Disk latency is unknown."
    );
    let notices = of_type(&all, "notice");
    assert!(
        notices.iter().any(|n| n["code"] == "citations_removed"),
        "{notices:?}"
    );
    assert!(!notices.iter().any(|n| n["code"] == "no_evidence"));
    // seq는 늘어난다.
    let seqs: Vec<u64> = view["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
    assert_eq!(view["last_seq"].as_u64().unwrap(), *seqs.last().unwrap());
    assert_eq!(view["meta"]["title"], "왜 클러스터가 느려?");
    assert_eq!(view["meta"]["owner"], "admin");
    assert_eq!(view["meta"]["home_node"], "node1");
    assert_eq!(view["meta"]["tool_calls"], 2);
    assert_eq!(view["meta"]["tokens"], 240);

    // 공급자가 받은 몸
    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    for r in &requests {
        assert_eq!(r.header("x-api-key"), Some(KEY));
        assert!(!String::from_utf8_lossy(&r.raw).contains("s3cret"));
        assert_eq!(r.body["system"][0]["text"], SYSTEM_PROMPT);
        assert_eq!(r.body["tool_choice"], json!({ "type": "auto" }));
    }
    assert_eq!(requests[0].body["tools"], requests[1].body["tools"]);
    assert_eq!(
        serde_json::to_string(&requests[0].body["tools"]).unwrap(),
        serde_json::to_string(&requests[1].body["tools"]).unwrap()
    );
    assert!(!SYSTEM_PROMPT.contains("admin"));
    let first = messages(&fake, 0);
    assert_eq!(first.len(), 1);
    let question = first[0]["content"].as_str().unwrap();
    assert!(
        question.starts_with("[context]\nasked by: admin (role: admin)\ntime: 20"),
        "{question}"
    );
    assert!(question.contains("cluster: test, 1 node(s)"), "{question}");
    assert!(question.ends_with("[/context]\n\n왜 클러스터가 느려?"));
    let second = messages(&fake, 1);
    assert_eq!(second.len(), 3);
    assert_eq!(second[0], first[0]);
    // 생각 블록은 받은 그대로(서명 포함), tool_use도 그대로
    assert_eq!(
        second[1],
        json!({ "role": "assistant", "content": [
            { "type": "thinking", "thinking": "Look at the cluster first.", "signature": "sig-9f3a==" },
            { "type": "tool_use", "id": "toolu_a", "name": "cluster_overview", "input": {} },
            { "type": "tool_use", "id": "toolu_b", "name": "find_objects", "input": { "query": "node" } },
        ] })
    );
    // tool_result 둘이 한 user 메시지에, 부른 차례대로
    let results = second[2]["content"].as_array().unwrap();
    assert_eq!(second[2]["role"], "user");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["tool_use_id"], "toolu_a");
    assert_eq!(results[1]["tool_use_id"], "toolu_b");
    assert!(results.iter().all(|r| r.get("is_error").is_none()));
    let content: Value = serde_json::from_str(results[0]["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        content["evidence"],
        of_type(&all, "tool_result")[0]["evidence"]
    );

    // 보낸 자료 보기 = 실제로 보낸 몸(키 없음)
    let (status, sent) = admin.get(&format!("/ai/conversations/{id}/sent")).await;
    assert_eq!(status, StatusCode::OK, "{sent}");
    assert_eq!(sent["truncated"], false);
    assert_eq!(
        sent["requests"],
        json!([requests[0].body, requests[1].body])
    );
    assert!(!sent.to_string().contains("s3cret"));

    // 대화 파일: 집 노드의 `ai/conversations/{user}/{id}.jsonl`, 0600, 키 없음
    let (_, me) = admin.get("/auth/whoami").await;
    let path = env
        .dir
        .path()
        .join("ai/conversations")
        .join(me["user"].as_str().unwrap())
        .join(format!("{id}.jsonl"));
    let file = std::fs::read_to_string(&path).unwrap();
    assert!(!file.contains("s3cret") && file.contains("sig-9f3a=="));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // 이어 묻기: API 기록이 그대로 이어진다.
    fake.push(Message::text("Nothing else [e1]."));
    assert_eq!(follow_up(&admin, &id, "더 있어?").await, 2);
    let view = finished(&admin, &id).await;
    assert_eq!(answer(&view), "Nothing else [e1].");
    let third = messages(&fake, 2);
    assert_eq!(third.len(), 5);
    assert_eq!(third[..3], second[..]);
    assert_eq!(third[3]["role"], "assistant");
    assert!(third[4]["content"].as_str().unwrap().ends_with("더 있어?"));

    // 사용량: 호출 셋 × (입력 100 + 출력 20)
    let (status, usage) = admin.get("/ai/usage").await;
    assert_eq!(status, StatusCode::OK, "{usage}");
    assert_eq!(usage["tokens"], 360);
    assert_eq!(usage["cluster_tokens"], 360);
    assert_eq!(usage["daily_tokens_per_user"], 2_000_000);
    assert_eq!(usage["users"][0]["name"], "admin");
    assert_eq!(usage["users"][0]["nodes"]["node1"], 360);

    // 목록
    let (status, list) = admin.get("/ai/conversations").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["conversations"].as_array().unwrap().len(), 1);
    assert_eq!(list["conversations"][0]["id"], id.as_str());

    // 감사: 도구 호출마다 한 줄, 차례마다 한 줄 — 질문 원문·키는 없다.
    let tools = audit_lines(&env, "ai.tool", 2).await;
    assert_eq!(tools.len(), 2, "{tools:#?}");
    assert!(tools.iter().all(|e| e.user.as_deref() == Some("admin")));
    let details: Vec<String> = tools.iter().map(|e| e.detail.clone().unwrap()).collect();
    assert!(
        details
            .iter()
            .any(|d| d.contains("call=toolu_a tool=cluster_overview status=ok")),
        "{details:?}"
    );
    assert!(
        details.iter().any(|d| d.contains("tool=find_objects")
            && d.contains("input={\"query\":\"node\"}")
            && d.contains("api=GET /inventory/search")),
        "{details:?}"
    );
    assert_eq!(tools[0].target.as_ref().unwrap().key, id);
    let turns = audit_lines(&env, "ai.message", 2).await;
    // 차례마다 시작 줄(`start`)과 끝 줄(`stop=`)이 남는다.
    let details: Vec<&str> = turns.iter().filter_map(|t| t.detail.as_deref()).collect();
    assert!(
        details.iter().any(|d| d.contains("stop=end_turn"))
            && details.iter().any(|d| d.ends_with("start")),
        "{turns:#?}"
    );
    let created = audit_lines(&env, "POST /ai/conversations", 2).await;
    assert!(
        created.iter().any(|e| e
            .detail
            .as_deref()
            .is_some_and(|d| d.starts_with("ai.conversation.create"))),
        "{created:#?}"
    );
    let everything = audit_lines(&env, "", 1).await;
    let text = serde_json::to_string(&everything).unwrap();
    assert!(!text.contains("느려") && !text.contains("s3cret"), "{text}");

    // 지우기: 바로 없어진다.
    let (status, _) = admin.delete(&format!("/ai/conversations/{id}")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!path.exists());
    assert_error(
        &admin.get(&format!("/ai/conversations/{id}")).await,
        StatusCode::NOT_FOUND,
        "not_found",
    );
}

/// 도구 한도·호출 한도에 이르면 마지막 `tool_result` 메시지 끝에 글 블록을 붙이고 `tool_choice: none`으로 한 번 더 부른다.
/// 한도를 넘은 도구·깨진 입력·아직 없는 `propose_change`는 돌리지 않고 `is_error`로 답한다.
#[tokio::test]
async fn limits_finish_the_turn_with_tool_choice_none() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({ "limits": { "max_tool_calls": 2 } })).await;

    // 도구 셋을 불렀는데 둘까지만
    fake.push(
        Message::default()
            .tool_use("t1", "cluster_overview", json!({}))
            .tool_use("t2", "find_objects", json!({}))
            .tool_use("t3", "find_objects", json!({ "query": "x" })),
    );
    fake.push(Message::text("Here is what I found [e1]."));
    let id = ask(&admin, "status?").await;
    let view = finished(&admin, &id).await;
    assert_eq!(stop_reason(&view), "end_turn", "{view}");
    let last = &fake.requests()[1].body;
    assert_eq!(last["tool_choice"], json!({ "type": "none" }));
    let blocks = last["messages"][2]["content"].as_array().unwrap();
    assert_eq!(blocks.len(), 4, "{blocks:?}");
    assert!(blocks[0].get("is_error").is_none() && blocks[1].get("is_error").is_none());
    assert_eq!(blocks[2]["is_error"], true);
    assert!(
        blocks[2]["content"]
            .as_str()
            .unwrap()
            .contains("tool limit"),
        "{blocks:?}"
    );
    assert_eq!(blocks[3], json!({ "type": "text", "text": LIMIT_NOTE }));
    assert!(
        of_type(&events(&view), "notice")
            .iter()
            .any(|n| n["code"] == "tool_limit")
    );
    // tools는 그대로 간다(캐시 앞부분이 같다).
    assert_eq!(fake.requests()[0].body["tools"], last["tools"]);

    // 호출 한도: 첫 호출이 도구를 부르면 다음이 마무리다.
    configure(&admin, &fake, json!({ "limits": { "max_calls": 1 } })).await;
    fake.push(
        Message::default()
            // 깨진 입력과, 아직 없는 제안(84-5)은 돌리지 않고 오류로 답한다.
            .tool_use_raw("b1", "find_objects", "{\"query\": ")
            .tool_use(
                "b2",
                "propose_change",
                json!({ "kind": "vm_action", "vm": "web", "action": "stop" }),
            )
            .tool_use("b3", "cluster_overview", json!({}))
            .stop("tool_use"),
    );
    fake.push(Message::text("Done."));
    let id = ask(&admin, "again?").await;
    let view = finished(&admin, &id).await;
    assert_eq!(stop_reason(&view), "end_turn", "{view}");
    let last = &fake.requests()[3].body;
    assert_eq!(last["tool_choice"], json!({ "type": "none" }));
    let blocks = last["messages"][2]["content"].as_array().unwrap();
    assert_eq!(blocks[0]["is_error"], true);
    assert!(
        blocks[0]["content"]
            .as_str()
            .unwrap()
            .contains("invalid tool input"),
        "{blocks:?}"
    );
    assert_eq!(blocks[1]["is_error"], true, "{blocks:?}");
    assert!(blocks[2].get("is_error").is_none(), "{blocks:?}");
    let results = of_type(&events(&view), "tool_result");
    assert_eq!(results[0]["status"], "error");
    assert_eq!(results[2]["status"], "ok");
    // 근거 없는 답에는 알림이 붙는다.
    assert!(
        of_type(&events(&view), "notice")
            .iter()
            .any(|n| n["code"] == "no_evidence")
    );
    assert_eq!(fake.left(), 0);
}

/// 하루 예산을 넘으면 429 `ai_budget`, 도는 차례가 있으면 429 `ai_busy`(대화당 하나·사용자당 둘). 취소하면 그 차례는 API
/// 기록에서 빠진다.
#[tokio::test]
async fn budgets_and_busy_limits_answer_429_and_cancel_stops_a_turn() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;

    // 도는 차례: 답이 늦는 대화 둘
    let slow = || Message::text("late").delay(Duration::from_secs(30));
    fake.push(slow());
    fake.push(slow());
    let first = ask(&admin, "one").await;
    let second = ask(&admin, "two").await;
    let busy = admin
        .post(
            &format!("/ai/conversations/{first}/messages"),
            json!({ "text": "again" }),
        )
        .await;
    assert_error(&busy, StatusCode::TOO_MANY_REQUESTS, "ai_busy");
    let busy = admin
        .post("/ai/conversations", json!({ "question": "three" }))
        .await;
    assert_error(&busy, StatusCode::TOO_MANY_REQUESTS, "ai_busy");
    // 다른 사용자는 된다(노드 한도는 여덟).
    received(&fake, 2).await;
    let bob = env.user("bob", "operator").await;
    fake.push(Message::text("hi bob"));
    let bobs = ask(&bob, "hello").await;
    assert_eq!(stop_reason(&finished(&bob, &bobs).await), "end_turn");
    let (_, view) = admin.get(&format!("/ai/conversations/{first}")).await;
    assert_eq!(view["running"], true);

    // 취소
    for id in [&first, &second] {
        let (status, got) = admin
            .post(&format!("/ai/conversations/{id}/cancel"), json!({}))
            .await;
        assert_eq!(status, StatusCode::OK, "{got}");
        assert_eq!(got["cancelled"], true);
        let view = finished(&admin, id).await;
        assert_eq!(stop_reason(&view), "cancelled", "{view}");
    }
    let (_, got) = admin
        .post(&format!("/ai/conversations/{first}/cancel"), json!({}))
        .await;
    assert_eq!(got["cancelled"], false);
    // 취소한 차례는 API 기록에 없다: 다음 질문은 깨끗한 user 메시지 하나로 간다.
    fake.push(Message::text("fresh"));
    follow_up(&admin, &first, "after cancel").await;
    let view = finished(&admin, &first).await;
    assert_eq!(answer(&view), "fresh");
    let sent = fake.requests().last().unwrap().body["messages"].clone();
    assert_eq!(sent.as_array().unwrap().len(), 1, "{sent}");
    assert!(
        sent[0]["content"]
            .as_str()
            .unwrap()
            .ends_with("after cancel")
    );
    // 화면 기록에는 취소한 질문도 남는다.
    assert_eq!(of_type(&events(&view), "user").len(), 2);

    // 예산: admin은 120을 썼다(취소된 두 호출은 공급자가 답을 시작하기 전이라 알려진 사용량이 없다 — 답을 시작한 뒤에
    // 끊긴 호출은 `interrupted_calls_are_charged_…`가 본다).
    let (_, usage) = admin.get("/ai/usage").await;
    assert_eq!(usage["tokens"], 120, "{usage}");
    configure(
        &admin,
        &fake,
        json!({ "limits": { "daily_tokens_per_user": 100 } }),
    )
    .await;
    let before = fake.requests().len();
    let over = admin
        .post("/ai/conversations", json!({ "question": "more" }))
        .await;
    assert_error(&over, StatusCode::TOO_MANY_REQUESTS, "ai_budget");
    let over = admin
        .post(
            &format!("/ai/conversations/{first}/messages"),
            json!({ "text": "more" }),
        )
        .await;
    assert_error(&over, StatusCode::TOO_MANY_REQUESTS, "ai_budget");
    // 클러스터 예산은 모두의 합(admin 120 + bob 120)
    configure(
        &admin,
        &fake,
        json!({ "limits": { "daily_tokens_cluster": 240 } }),
    )
    .await;
    let over = bob
        .post("/ai/conversations", json!({ "question": "more" }))
        .await;
    assert_error(&over, StatusCode::TOO_MANY_REQUESTS, "ai_budget");
    assert_eq!(fake.requests().len(), before);
    // 사용량 표: admin만 사용자별 표를 받는다.
    let (_, usage) = bob.get("/ai/usage").await;
    assert_eq!(usage["tokens"], 120);
    assert_eq!(usage["cluster_tokens"], 240);
    assert!(usage.get("users").is_none(), "{usage}");

    // 빈 질문·너무 긴 질문·잘못된 맥락은 400
    configure(&admin, &fake, json!({})).await;
    for body in [
        json!({ "question": "  " }),
        json!({ "question": "x".repeat(8001) }),
        json!({ "question": "q", "context": { "kind": "VM!", "name": "a" } }),
    ] {
        let (status, got) = admin.post("/ai/conversations", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{got}");
    }
}

/// 거절·공급자 오류·잘린 tool_use: 도구를 돌리지 않고, 이 차례의 메시지를 API 기록에서 잘라 내어 답 없는 `tool_use`가
/// 남지 않는다. 다음 질문은 정상이다. 공급자 문구는 관리자에게만 보인다.
#[tokio::test]
async fn refusals_errors_and_cut_answers_truncate_the_api_history() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;
    // 물러남을 기다리지 않게
    env.state
        .ai
        .set_client_config(orbivisor_api::ai::client::ClientConfig {
            retries: 0,
            ..Default::default()
        });

    fake.push(Message::text("First answer."));
    let id = ask(&admin, "q1").await;
    finished(&admin, &id).await;
    let kept = messages(&fake, 0);

    // 도구를 돌린 뒤 거절: user·assistant(tool_use)·user(tool_result) 모두 잘린다.
    fake.push(Message::default().tool_use("t1", "cluster_overview", json!({})));
    fake.push(Message::text("I should not say this").refusal(Some("cyber")));
    follow_up(&admin, &id, "q2 (refused)").await;
    let view = finished(&admin, &id).await;
    assert_eq!(stop_reason(&view), "refusal", "{view}");
    assert_eq!(answer(&view), "", "the refused text is discarded");
    let notices = of_type(&last_turn(&view), "notice");
    assert!(
        notices
            .iter()
            .any(|n| n["code"] == "refusal" && n["message"].as_str().unwrap().contains("cyber")),
        "{notices:?}"
    );
    let refused = audit_lines(&env, "ai.refusal", 1).await;
    assert!(
        refused[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("category=cyber")
    );

    // 잘린 tool_use(max_tokens): 돌리지 않는다.
    fake.push(
        Message::text("Let me look.")
            .tool_use_raw("t2", "get_object", "{\"kind\": \"vm\", \"na")
            .stop("max_tokens"),
    );
    follow_up(&admin, &id, "q3 (cut)").await;
    let view = finished(&admin, &id).await;
    assert_eq!(stop_reason(&view), "max_tokens", "{view}");
    let turn = last_turn(&view);
    assert!(of_type(&turn, "tool_call").is_empty(), "{turn:?}");
    assert!(
        of_type(&turn, "notice")
            .iter()
            .any(|n| n["code"] == "truncated")
    );

    // 공급자 오류: 관리자에게는 공급자 문구
    fake.push(Reply::error(401));
    follow_up(&admin, &id, "q4 (error)").await;
    let view = finished(&admin, &id).await;
    assert_eq!(stop_reason(&view), "error", "{view}");
    let error = &of_type(&last_turn(&view), "error")[0];
    assert_eq!(error["code"], "ai_provider_auth");
    assert!(
        error["message"].as_str().unwrap().starts_with("HTTP 401"),
        "{error}"
    );
    let errors = audit_lines(&env, "ai.provider_error", 1).await;
    let detail = errors[0].detail.clone().unwrap();
    assert!(
        detail.contains("status=401") && !detail.contains("s3cret"),
        "{detail}"
    );

    // 다음 질문은 정상: API 기록은 첫 차례(user·assistant) + 새 질문뿐이다.
    fake.push(Message::text("Fine again."));
    follow_up(&admin, &id, "q5").await;
    let view = finished(&admin, &id).await;
    assert_eq!(answer(&view), "Fine again.");
    let sent = fake.requests().last().unwrap().body["messages"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_eq!(sent[0], kept[0]);
    assert_eq!(sent[1]["role"], "assistant");
    assert!(sent[2]["content"].as_str().unwrap().ends_with("q5"));
    let text = serde_json::to_string(&sent).unwrap();
    assert!(!text.contains("tool_use") && !text.contains("q2") && !text.contains("q4"));
    // 화면 기록에는 다 남는다.
    assert_eq!(of_type(&events(&view), "user").len(), 5);

    // admin이 아닌 사용자에게는 공급자 문구를 보이지 않는다.
    let bob = env.user("bob", "operator").await;
    fake.push(Reply::error(529));
    let bobs = ask(&bob, "hello").await;
    let view = finished(&bob, &bobs).await;
    let error = &of_type(&events(&view), "error")[0];
    assert_eq!(error["code"], "ai_provider_unavailable");
    assert!(
        !error["message"].as_str().unwrap().contains("HTTP")
            && error["message"].as_str().unwrap().contains("administrator"),
        "{error}"
    );
    // 실패한 첫 차례 뒤에도 대화는 이어진다.
    fake.push(Message::text("Hi."));
    follow_up(&bob, &bobs, "again").await;
    let view = finished(&bob, &bobs).await;
    assert_eq!(answer(&view), "Hi.");
    assert_eq!(
        fake.requests().last().unwrap().body["messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// 흐름 도중 오류로 다시 부르면(`Reset`) `stream_reset` 알림이 가고, 대체 모델이 답하면 알림과 메타에 남는다.
#[tokio::test]
async fn resets_and_fallbacks_are_told() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;
    fake.push(
        Message::text("half an answer that will be thrown away").then_error(1, "overloaded_error"),
    );
    fake.push(
        Message::default()
            .fallback("claude-opus-5-5", "claude-opus-4-8")
            .with(common::anthropic::Block::Text("The whole answer.".into()))
            .model("claude-opus-4-8"),
    );
    let id = ask(&admin, "q").await;
    let view = finished(&admin, &id).await;
    assert_eq!(stop_reason(&view), "end_turn", "{view}");
    assert_eq!(answer(&view), "The whole answer.");
    let notices = of_type(&events(&view), "notice");
    assert!(notices.iter().any(|n| n["code"] == "stream_reset"));
    assert!(
        notices.iter().any(|n| n["code"] == "fallback"
            && n["message"].as_str().unwrap().contains("claude-opus-4-8")),
        "{notices:?}"
    );
    assert_eq!(view["meta"]["fallback_used"], true);
}

async fn cookie_login(env: &Env, user: &str) -> String {
    let login = reqwest::Client::new()
        .post(format!("{}/api/v1/auth/login", env.base))
        .json(&json!({ "username": user, "password": "password-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    login.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

/// 세션 쿠키로 부르는 클라이언트
fn cookie_client(env: &Env, cookie: &str) -> Client {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("cookie", cookie.parse().unwrap());
    Client {
        base: env.base.clone(),
        http: reqwest::Client::builder()
            .default_headers(headers)
            .build()
            .unwrap(),
        token: None,
    }
}

/// 차례를 시작한 세션이 로그아웃하거나 사용자가 지워지면 다음 도구가 실패하고 차례가 끝난다(모델을 더 부르지 않는다).
#[tokio::test]
async fn a_turn_ends_when_its_session_or_user_is_gone() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;
    let carol = env.user("carol", "operator").await;
    let cookie = cookie_login(&env, "carol").await;
    let http = reqwest::Client::new();

    // 세션으로 묻는다. 모델이 답하기 전에 로그아웃한다.
    fake.push(
        Message::default()
            .tool_use("t1", "cluster_overview", json!({}))
            .delay(Duration::from_millis(800)),
    );
    let response = http
        .post(format!("{}/api/v1/ai/conversations", env.base))
        .header("cookie", &cookie)
        .json(&json!({ "question": "status?" }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let accepted: Value = response.json().await.unwrap();
    let id = accepted["id"].as_str().unwrap().to_string();
    let logout = http
        .post(format!("{}/api/v1/auth/logout", env.base))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert!(logout.status().is_success());
    // 그 사용자의 토큰은 세션이 만든 대화를 보지 못한다(토큰은 그 토큰이 만든 대화만) — 새 세션으로 본다.
    assert_error(
        &carol.get(&format!("/ai/conversations/{id}")).await,
        StatusCode::NOT_FOUND,
        "not_found",
    );
    let carol = cookie_client(&env, &cookie_login(&env, "carol").await);
    let view = finished(&carol, &id).await;
    assert_eq!(view["meta"]["created_by"], "session", "{view}");
    assert_eq!(stop_reason(&view), "session_ended", "{view}");
    let results = of_type(&events(&view), "tool_result");
    assert_eq!(results[0]["status"], "forbidden", "{results:?}");
    assert_eq!(
        of_type(&events(&view), "error")[0]["code"],
        "ai_session_ended"
    );
    assert_eq!(fake.requests().len(), 1, "no second model call");

    // 토큰으로 묻고, 사용자가 지워진다.
    let dave = env.user("dave", "operator").await;
    fake.push(
        Message::default()
            .tool_use("t1", "cluster_overview", json!({}))
            .delay(Duration::from_millis(800)),
    );
    let id = ask(&dave, "status?").await;
    let (status, got) = admin.delete("/users/dave").await;
    assert!(status.is_success(), "{got}");
    let _ = id;
    let ended = audit_lines(&env, "ai.message", 4).await;
    assert!(
        ended.iter().any(|e| e.user.as_deref() == Some("dave")
            && e.detail.as_deref().unwrap().contains("stop=session_ended")),
        "{ended:#?}"
    );
    assert_eq!(
        fake.requests().len(),
        2,
        "no model call after the tool failed"
    );
}

/// SSE 한 번 읽기: `turn_end`를 `ends`번 볼 때까지(또는 흐름이 끝날 때까지). (id, 이벤트 이름, data)
async fn read_sse(
    client: &Client,
    path: &str,
    last_event_id: Option<u64>,
    ends: usize,
) -> Vec<(u64, String, Value)> {
    let mut request = client
        .http
        .get(format!("{}/api/v1{path}", client.base))
        .bearer_auth(client.token.as_ref().unwrap());
    if let Some(id) = last_event_id {
        request = request.header("last-event-id", id.to_string());
    }
    let response = request.send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut out = Vec::new();
    let read = async {
        while let Some(chunk) = stream.next().await {
            buffer.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
            while let Some(end) = buffer.find("\n\n") {
                let block: String = buffer.drain(..end + 2).collect();
                let field = |name: &str| {
                    block
                        .lines()
                        .find_map(|l| l.strip_prefix(name))
                        .map(|v| v.trim().to_string())
                };
                let (Some(id), Some(event), Some(data)) =
                    (field("id:"), field("event:"), field("data:"))
                else {
                    continue;
                };
                out.push((
                    id.parse().unwrap(),
                    event,
                    serde_json::from_str(&data).unwrap(),
                ));
                if out.iter().filter(|e| e.1 == "turn_end").count() >= ends {
                    return;
                }
            }
        }
    };
    tokio::time::timeout(WAIT, read)
        .await
        .expect("the stream did not reach turn_end");
    out
}

/// 흐름(SSE): 기록을 다시 보낸 뒤 실시간, `Last-Event-ID`·`?after=`로 다시 잇는다. 이벤트 이름은 `type`, `id`는 `seq`.
#[tokio::test]
async fn the_stream_replays_then_follows_and_resumes_by_last_event_id() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;

    // 실시간: 답이 오기 전에 붙는다.
    fake.push(
        Message::default()
            .thinking("thinking it over", "sig")
            .with(common::anthropic::Block::Text("A streamed answer.".into()))
            .delay(Duration::from_millis(300)),
    );
    let id = ask(&admin, "q1").await;
    let path = format!("/ai/conversations/{id}/stream");
    let live = read_sse(&admin, &path, None, 1).await;
    let names: Vec<&str> = live.iter().map(|e| e.1.as_str()).collect();
    assert_eq!(names[0], "turn_start");
    assert_eq!(names[1], "user");
    assert!(names.contains(&"progress") && names.contains(&"text") && names.contains(&"usage"));
    assert_eq!(*names.last().unwrap(), "turn_end");
    for (_, name, data) in &live {
        assert_eq!(data["type"], name.as_str());
    }
    assert!(live.windows(2).all(|w| w[0].0 < w[1].0));
    let text: String = live
        .iter()
        .filter(|e| e.1 == "text")
        .map(|e| e.2["text"].as_str().unwrap())
        .collect();
    assert_eq!(text, "A streamed answer.");
    let view = finished(&admin, &id).await;
    // 흐름과 화면 기록은 같은 이벤트열이다.
    let recorded: Vec<(u64, Value)> = view["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["seq"].as_u64().unwrap(), e["event"].clone()))
        .collect();
    assert_eq!(
        live.iter().map(|e| (e.0, e.2.clone())).collect::<Vec<_>>(),
        recorded
    );

    // 다시 잇기: 본 곳 다음부터
    fake.push(Message::text("Second."));
    follow_up(&admin, &id, "q2").await;
    finished(&admin, &id).await;
    let seen = live[2].0;
    let resumed = read_sse(&admin, &path, Some(seen), 2).await;
    assert_eq!(resumed[0].0, live[3].0, "{resumed:?}");
    assert_eq!(resumed.iter().filter(|e| e.1 == "turn_end").count(), 2);
    let last = live.last().unwrap().0;
    let after = read_sse(&admin, &format!("{path}?after={last}"), None, 1).await;
    assert_eq!(after[0].1, "turn_start");
    assert_eq!(after[0].2["turn"], 2);
    assert!(after.iter().all(|e| e.0 > last));
    // 머리가 있으면 머리가 이긴다.
    let both = read_sse(&admin, &format!("{path}?after=0"), Some(last), 1).await;
    assert_eq!(both, after);
}

/// 가리기(기본 — IP·MAC·사용자 이름): 공급자가 받은 몸 어디에도 진짜 값이 없고, 화면의 답은 진짜 이름이다.
#[tokio::test]
async fn redaction_hides_values_from_the_provider_and_restores_them_for_the_user() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(
        &admin,
        &fake,
        json!({ "redaction": { "ip": true, "mac": true, "users": true } }),
    )
    .await;
    let erin = env.user("erin-ops", "operator").await;
    fake.push(
        Message::default()
            .thinking("USER_1 asks about IP_1", "sig")
            .with(common::anthropic::Block::Text(
                "IP_1 belongs to USER_1; MAC_1 is its NIC. IP_9 is unknown.".into(),
            )),
    );
    let id = ask(
        &erin,
        "Who uses 10.20.30.40 and 52:54:00:aa:bb:cc? I am erin-ops.",
    )
    .await;
    let view = finished(&erin, &id).await;
    for r in fake.requests() {
        let raw = String::from_utf8_lossy(&r.raw).to_string();
        for secret in ["10.20.30.40", "52:54:00:aa:bb:cc", "erin-ops"] {
            assert!(!raw.contains(secret), "{secret} went out: {raw}");
        }
    }
    let question = messages(&fake, 0)[0]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        question.contains("asked by: USER_1")
            && question.contains("IP_1")
            && question.contains("MAC_1"),
        "{question}"
    );
    assert_eq!(
        answer(&view),
        "10.20.30.40 belongs to erin-ops; 52:54:00:aa:bb:cc is its NIC. IP_9 is unknown."
    );
    let all = events(&view);
    assert_eq!(
        of_type(&all, "progress")
            .iter()
            .map(|e| e["text"].as_str().unwrap())
            .collect::<String>(),
        "erin-ops asks about 10.20.30.40"
    );
    assert!(all[1]["text"].as_str().unwrap().contains("10.20.30.40"));
    // 보낸 자료 보기에는 가명만 있다.
    let (_, sent) = erin.get(&format!("/ai/conversations/{id}/sent")).await;
    let text = sent.to_string();
    assert!(text.contains("IP_1") && !text.contains("10.20.30.40") && !text.contains("erin-ops"));
    // 가명 표는 다시 읽어도 이어진다(메모리에서 내린 뒤): 같은 값은 같은 가명
    env.state.ai.evict(Duration::ZERO);
    fake.push(Message::text("Still IP_1."));
    follow_up(&erin, &id, "And 10.20.30.40 again, plus 10.9.9.9?").await;
    let view = finished(&erin, &id).await;
    assert_eq!(answer(&view), "Still 10.20.30.40.");
    let question = messages(&fake, 1)[2]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        question.contains("And IP_1 again, plus IP_2?"),
        "{question}"
    );
}

/// 남의 대화는 없는 것처럼 404, admin은 메타만(`admin_transcripts`를 켜면 내용도). `assistant.use`가 없으면 403.
#[tokio::test]
async fn conversations_belong_to_their_owner() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;
    let alice = env.user("alice", "operator").await;
    let bob = env.user("bob", "operator").await;
    let vera = env.user("vera", "viewer").await;
    fake.push(Message::text("alice's secret answer"));
    let id = ask(&alice, "alice's secret question").await;
    finished(&alice, &id).await;
    let path = format!("/ai/conversations/{id}");

    // 남의 대화: 어느 길로도 404
    for got in [
        bob.get(&path).await,
        bob.get(&format!("{path}/sent")).await,
        bob.get(&format!("{path}/stream")).await,
        bob.delete(&path).await,
        bob.post(&format!("{path}/messages"), json!({ "text": "hi" }))
            .await,
        bob.post(&format!("{path}/cancel"), json!({})).await,
    ] {
        assert_error(&got, StatusCode::NOT_FOUND, "not_found");
        assert!(!got.1.to_string().contains("secret"), "{}", got.1);
    }
    let (_, list) = bob.get("/ai/conversations").await;
    assert_eq!(list["conversations"], json!([]));
    for query in ["?all=true", "?user=alice"] {
        let (status, _) = bob.get(&format!("/ai/conversations{query}")).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{query}");
    }

    // admin: 메타만
    let (status, view) = admin.get(&path).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["meta_only"], true);
    assert_eq!(view["events"], json!([]));
    assert_eq!(view["meta"]["owner"], "alice");
    // "메타만"에는 질문 글(제목)도 없다.
    assert_eq!(view["meta"]["title"], "");
    assert!(!view.to_string().contains("secret"), "{view}");
    assert_eq!(
        admin.get(&format!("{path}/sent")).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        admin.get(&format!("{path}/stream")).await.0,
        StatusCode::FORBIDDEN
    );
    // admin도 남의 대화에 묻거나 지우지 못한다.
    assert_eq!(admin.delete(&path).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        admin
            .post(&format!("{path}/messages"), json!({ "text": "hi" }))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (_, list) = admin.get("/ai/conversations").await;
    assert_eq!(list["conversations"], json!([]), "own list only");
    for query in ["?all=true", "?user=alice"] {
        let (status, list) = admin.get(&format!("/ai/conversations{query}")).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["conversations"][0]["id"], id.as_str(), "{query}");
        assert_eq!(list["conversations"][0]["owner"], "alice", "{query}");
        assert!(!list.to_string().contains("secret"), "{list}");
    }
    assert_eq!(
        admin.get("/ai/conversations?user=nobody").await.0,
        StatusCode::NOT_FOUND
    );

    // `admin_transcripts`를 켜면 admin이 내용도 읽는다.
    configure(&admin, &fake, json!({ "admin_transcripts": true })).await;
    let (_, view) = admin.get(&path).await;
    assert_eq!(view["meta_only"], false);
    assert_eq!(view["meta"]["title"], "alice's secret question");
    let (_, list) = admin.get("/ai/conversations?all=true").await;
    assert_eq!(list["conversations"][0]["title"], "alice's secret question");
    assert_eq!(answer(&view), "alice's secret answer");
    assert_eq!(admin.get(&format!("{path}/sent")).await.0, StatusCode::OK);
    let streamed = read_sse(&admin, &format!("{path}/stream"), None, 1).await;
    assert_eq!(streamed.last().unwrap().1, "turn_end");
    let (_, disclosure) = alice.get("/ai/disclosure").await;
    assert_eq!(disclosure["admin_transcripts"], true);

    // viewer는 `assistant.use`가 없다.
    for got in [
        vera.get("/ai/conversations").await,
        vera.post("/ai/conversations", json!({ "question": "q" }))
            .await,
        vera.get(&path).await,
        vera.get(&format!("{path}/stream")).await,
        vera.get("/ai/usage").await,
    ] {
        assert_eq!(got.0, StatusCode::FORBIDDEN, "{}", got.1);
    }
    assert_eq!(env.anonymous().get(&path).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(fake.requests().len(), 1);
}

/// 꺼져 있으면 `/ai/*`(설정 밖)는 404 `ai_disabled`이고 바깥 연결이 없다. 기능을 모르는 노드가 섞이면 409. 키가 없으면
/// 409 `ai_not_configured`.
#[tokio::test]
async fn nothing_runs_while_disabled_or_upgrading() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    let id = uuid::Uuid::now_v7();
    let calls = |client: &Client| {
        let client = Client {
            base: client.base.clone(),
            http: client.http.clone(),
            token: client.token.clone(),
        };
        async move {
            vec![
                client.get("/ai/conversations").await,
                client
                    .post("/ai/conversations", json!({ "question": "q" }))
                    .await,
                client.get(&format!("/ai/conversations/{id}")).await,
                client.delete(&format!("/ai/conversations/{id}")).await,
                client.get(&format!("/ai/conversations/{id}/sent")).await,
                client
                    .post(
                        &format!("/ai/conversations/{id}/messages"),
                        json!({ "text": "q" }),
                    )
                    .await,
                client.get(&format!("/ai/conversations/{id}/stream")).await,
                client
                    .post(&format!("/ai/conversations/{id}/cancel"), json!({}))
                    .await,
                client.get("/ai/usage").await,
                client
                    .get(&format!("/ai/proposals/p-{}-1", id.simple()))
                    .await,
                client
                    .post(
                        &format!("/ai/proposals/p-{}-1/approve", id.simple()),
                        json!({ "preview_hash": "x" }),
                    )
                    .await,
                client
                    .post(
                        &format!("/ai/proposals/p-{}-1/reject", id.simple()),
                        json!({}),
                    )
                    .await,
            ]
        }
    };
    // 둔 적 없음(꺼짐 기본), 꺼 둠. 목록(0)과 지우기(3)만은 꺼져 있어도 된다 — 사용자가 자기 기록을 찾아 지운다.
    let disabled = |all: Vec<(StatusCode, Value)>| {
        for (i, got) in all.iter().enumerate() {
            match i {
                0 => assert_eq!(got, &(StatusCode::OK, json!({ "conversations": [] }))),
                3 => assert_error(got, StatusCode::NOT_FOUND, "not_found"),
                _ => assert_error(got, StatusCode::NOT_FOUND, "ai_disabled"),
            }
        }
    };
    disabled(calls(&admin).await);
    configure(&admin, &fake, json!({ "enabled": false })).await;
    disabled(calls(&admin).await);
    assert!(fake.requests().is_empty());
    assert!(!env.dir.path().join("ai/conversations").exists());

    // 켰지만 키가 없다(PUT은 빈 키면 저장된 키를 두므로, 키를 둔 적 없는 클러스터에서 본다).
    let other = Env::start().await;
    let other_admin = other.admin().await;
    let (status, view) = other_admin
        .put(
            "/ai/settings",
            json!({ "enabled": true, "base_url": fake.base_url }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_error(
        &other_admin
            .post("/ai/conversations", json!({ "question": "q" }))
            .await,
        StatusCode::CONFLICT,
        "ai_not_configured",
    );

    // 없는 대화는 404
    configure(&admin, &fake, json!({})).await;
    assert_error(
        &admin.get(&format!("/ai/conversations/{id}")).await,
        StatusCode::NOT_FOUND,
        "not_found",
    );
    assert_eq!(
        admin.get("/ai/conversations/not-a-uuid").await.0,
        StatusCode::BAD_REQUEST
    );

    // 기능을 모르는 노드가 섞이면 409
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != AI_ASSISTANT);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    for got in calls(&admin).await {
        assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    }
    assert!(fake.requests().is_empty());
}

/// 보존: `retention_days`보다 오래된 대화와 지워진 사용자의 대화를 치운다. 대화가 크기 한도에 이르면 새 대화를 권한다.
#[tokio::test]
async fn retention_and_the_conversation_size_limit() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({ "retention_days": 7 })).await;
    let gone = env.user("gone", "operator").await;
    fake.push(Message::text("one"));
    fake.push(Message::text("two"));
    let mine = ask(&admin, "mine").await;
    finished(&admin, &mine).await;
    let theirs = ask(&gone, "theirs").await;
    finished(&gone, &theirs).await;

    // 지금 청소: 아무것도 지우지 않는다.
    env.state.ai.sweep(&env.state);
    assert_eq!(
        admin.get(&format!("/ai/conversations/{mine}")).await.0,
        StatusCode::OK
    );
    // 사용자를 지우면 그 사용자의 대화가 없어진다.
    let (status, got) = admin.delete("/users/gone").await;
    assert!(status.is_success(), "{got}");
    env.state.ai.sweep(&env.state);
    let (_, list) = admin.get("/ai/conversations?all=true").await;
    assert_eq!(list["conversations"].as_array().unwrap().len(), 1, "{list}");
    // 6일 뒤에는 남고 8일 뒤에는 없어진다.
    let day = Duration::from_secs(86_400);
    env.state
        .ai
        .sweep_at(&env.state, SystemTime::now() + 6 * day);
    assert_eq!(
        admin.get(&format!("/ai/conversations/{mine}")).await.0,
        StatusCode::OK
    );
    env.state
        .ai
        .sweep_at(&env.state, SystemTime::now() + 8 * day);
    assert_error(
        &admin.get(&format!("/ai/conversations/{mine}")).await,
        StatusCode::NOT_FOUND,
        "not_found",
    );

    // 대화 크기 한도: 마지막 호출의 입력이 한도에 이르면 알리고, 다음 질문은 409
    configure(
        &admin,
        &fake,
        json!({ "limits": { "max_context_tokens": 100 } }),
    )
    .await;
    fake.push(Message::text("big"));
    let big = ask(&admin, "big").await;
    let view = finished(&admin, &big).await;
    assert!(
        of_type(&events(&view), "notice")
            .iter()
            .any(|n| n["code"] == "conversation_full"),
        "{view}"
    );
    assert_error(
        &admin
            .post(
                &format!("/ai/conversations/{big}/messages"),
                json!({ "text": "more" }),
            )
            .await,
        StatusCode::CONFLICT,
        "ai_conversation_full",
    );
}

async fn used(client: &Client) -> u64 {
    let (status, usage) = client.get("/ai/usage").await;
    assert_eq!(status, StatusCode::OK, "{usage}");
    usage["tokens"].as_u64().unwrap()
}

/// 리뷰 1 I2: 공급자가 답을 시작한 뒤(`message_start`)에 끊긴 호출 — 취소·시한·흐름 오류 — 도 사용량에 든다(입력은
/// 알려진 값, 출력은 받은 글로 어림). 예산은 차례마다가 아니라 **모델 호출마다** 다시 본다.
#[tokio::test]
async fn interrupted_calls_are_charged_and_the_budget_is_checked_before_every_call() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;
    assert_eq!(used(&admin).await, 0);

    // 흐름 도중 취소: 입력 100 + 받은 글의 어림
    fake.push(Message::text("a long answer that will never finish").then_stall(1));
    let id = ask(&admin, "one").await;
    let start = Instant::now();
    loop {
        let (_, view) = admin.get(&format!("/ai/conversations/{id}")).await;
        if !of_type(&events(&view), "text").is_empty() {
            break;
        }
        assert!(start.elapsed() < WAIT, "no text arrived: {view}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (_, got) = admin
        .post(&format!("/ai/conversations/{id}/cancel"), json!({}))
        .await;
    assert_eq!(got["cancelled"], true);
    assert_eq!(stop_reason(&finished(&admin, &id).await), "cancelled");
    let cancelled = used(&admin).await;
    assert!((101..120).contains(&cancelled), "{cancelled}");
    let lines = audit_lines(&env, "ai.message", 2).await;
    assert!(
        lines.iter().any(|l| {
            let d = l.detail.as_deref().unwrap_or_default();
            d.contains("stop=cancelled") && d.contains(&format!("tokens={cancelled}"))
        }),
        "{lines:#?}"
    );

    // 답을 시작한 뒤의 흐름 오류(한 번 다시 부른다 — 두 시도 모두 셈한다)
    env.state
        .ai
        .set_client_config(orbivisor_api::ai::client::ClientConfig {
            retries: 0,
            backoff: Duration::from_millis(1),
            ..Default::default()
        });
    for _ in 0..2 {
        fake.push(Message::text("partial").then_error(1, "overloaded_error"));
    }
    let id = ask(&admin, "two").await;
    assert_eq!(stop_reason(&finished(&admin, &id).await), "error");
    assert_eq!(fake.left(), 0);
    let errored = used(&admin).await;
    assert!(errored >= cancelled + 200, "{cancelled} -> {errored}");

    // 시한: 답을 시작하고 멈춘 공급자
    env.state
        .ai
        .set_client_config(orbivisor_api::ai::client::ClientConfig {
            retries: 0,
            total: Duration::from_millis(400),
            backoff: Duration::from_millis(1),
            ..Default::default()
        });
    // 시한은 다시 부르지 않는다(대본 하나).
    fake.push(Message::text("stuck").then_stall(1));
    let id = ask(&admin, "three").await;
    assert_eq!(stop_reason(&finished(&admin, &id).await), "error");
    let timed_out = used(&admin).await;
    assert!(timed_out >= errored + 100, "{errored} -> {timed_out}");
    assert_eq!(fake.left(), 0);

    // 예산은 모델 호출마다 본다: 첫 호출(도구)이 한도를 넘기면 둘째 호출은 나가지 않는다.
    env.state.ai.set_client_config(Default::default());
    let bob = env.user("bob", "operator").await;
    configure(
        &admin,
        &fake,
        json!({ "limits": { "daily_tokens_per_user": 100 } }),
    )
    .await;
    let before = fake.requests().len();
    fake.push(Message::default().tool_use("t1", "cluster_overview", json!({})));
    let id = ask(&bob, "status?").await;
    let view = finished(&bob, &id).await;
    assert_eq!(stop_reason(&view), "budget", "{view}");
    assert_eq!(of_type(&events(&view), "error")[0]["code"], "ai_budget");
    assert_eq!(fake.requests().len(), before + 1, "no second model call");
    assert_eq!(used(&bob).await, 120);
}

/// 대화 파일을 `n`개 베껴 둔다(만들기 빠르기 한도를 거치지 않고 많은 대화를 만든다). 새 id들을 돌려준다.
fn clone_conversations(env: &Env, id: &str, n: usize) -> Vec<String> {
    let file = conversation_file(env, id);
    let text = std::fs::read_to_string(&file).unwrap();
    (0..n)
        .map(|_| {
            let new = uuid::Uuid::now_v7().to_string();
            std::fs::write(
                file.with_file_name(format!("{new}.jsonl")),
                text.replace(id, &new),
            )
            .unwrap();
            new
        })
        .collect()
}

/// 대화 파일의 경로(`{data_dir}/ai/conversations/{user}/{id}.jsonl`)
fn conversation_file(env: &Env, id: &str) -> std::path::PathBuf {
    std::fs::read_dir(env.dir.path().join("ai/conversations"))
        .unwrap()
        .flatten()
        .map(|user| user.path().join(format!("{id}.jsonl")))
        .find(|file| file.is_file())
        .expect("the conversation file")
}

/// 리뷰 1 I4: 목록은 대화를 메모리에 올리지도 파일을 열어 두지도 않는다. 메모리의 대화 수에는 상한이 있고, 쉬는 대화는
/// 파일 손잡이를 쥐지 않는다. 사용자당 대화 수와 만들기 빠르기에 한도가 있다. 꺼져 있어도 자기 대화는 보고 지운다.
#[tokio::test]
async fn many_conversations_stay_bounded_and_can_be_deleted_while_disabled() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;
    fake.push(Message::text("hello"));
    let id = ask(&admin, "the first question").await;
    finished(&admin, &id).await;
    let copies = clone_conversations(&env, &id, 150);
    env.state.ai.evict(Duration::ZERO);
    assert_eq!(env.state.ai.loaded(), 0);

    // 목록: 151개가 다 나오고, 아무것도 메모리에 올라오지 않는다.
    for _ in 0..2 {
        let (status, list) = admin.get("/ai/conversations").await;
        assert_eq!(status, StatusCode::OK, "{list}");
        let rows = list["conversations"].as_array().unwrap();
        assert_eq!(rows.len(), 151);
        assert!(rows.iter().all(|r| r["title"] == "the first question"
            && r["tokens"] == 120
            && r["created_by"].as_str().unwrap().starts_with("token:")));
        assert_eq!(env.state.ai.loaded(), 0);
        assert_eq!(env.state.ai.open_files(), 0);
    }
    // 하나씩 읽어도 메모리의 대화 수는 상한 안이고, 쉬는 대화는 파일을 열어 두지 않는다.
    for copy in &copies {
        let (status, view) = admin.get(&format!("/ai/conversations/{copy}")).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(answer(&view), "hello");
    }
    assert!(env.state.ai.loaded() <= orbivisor_api::ai::service::MAX_LOADED);
    assert_eq!(env.state.ai.open_files(), 0);

    // 사용자당 대화 수: 기본 200 — 151개에서 한도를 100으로 내리면 새 대화는 409, 이어 묻기는 된다.
    configure(
        &admin,
        &fake,
        json!({ "limits": { "max_conversations_per_user": 100 } }),
    )
    .await;
    let full = admin
        .post("/ai/conversations", json!({ "question": "one more" }))
        .await;
    assert_error(&full, StatusCode::CONFLICT, "ai_too_many_conversations");
    fake.push(Message::text("still here"));
    follow_up(&admin, &id, "again").await;
    assert_eq!(answer(&finished(&admin, &id).await), "still here");
    assert_eq!(env.state.ai.open_files(), 0, "the turn released its file");

    // 만들기 빠르기: 1분에 10개
    let bob = env.user("bob", "operator").await;
    for i in 0..10 {
        fake.push(Message::text("ok"));
        let id = ask(&bob, &format!("q{i}")).await;
        finished(&bob, &id).await;
    }
    let fast = bob
        .post("/ai/conversations", json!({ "question": "q10" }))
        .await;
    assert_error(&fast, StatusCode::TOO_MANY_REQUESTS, "ai_busy");

    // 꺼져 있어도 자기 대화는 보고 지운다(읽기·묻기는 404 `ai_disabled`).
    configure(&admin, &fake, json!({ "enabled": false })).await;
    let (status, list) = bob.get("/ai/conversations").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let mine = list["conversations"].as_array().unwrap().clone();
    assert_eq!(mine.len(), 10);
    let one = mine[0]["id"].as_str().unwrap();
    assert_error(
        &bob.get(&format!("/ai/conversations/{one}")).await,
        StatusCode::NOT_FOUND,
        "ai_disabled",
    );
    // 남의 것은 꺼져 있어도 못 지운다.
    assert_error(
        &bob.delete(&format!("/ai/conversations/{id}")).await,
        StatusCode::NOT_FOUND,
        "not_found",
    );
    for row in &mine {
        let (status, got) = bob
            .delete(&format!(
                "/ai/conversations/{}",
                row["id"].as_str().unwrap()
            ))
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{got}");
    }
    let (_, list) = bob.get("/ai/conversations").await;
    assert_eq!(list["conversations"], json!([]));
}

/// 리뷰 1 I1: API 토큰은 그 토큰이 만든 대화만 다룬다 — 같은 사용자의 다른 토큰·세션이 만든 대화는 어느 길로도 없는
/// 것처럼 404다. 세션은 그 사용자의 대화를 모두 본다(사용자가 자기 토큰의 주인이다). 칸이 없는 옛 파일은 세션이 만든 것.
#[tokio::test]
async fn a_token_only_reaches_the_conversations_it_created() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;
    let first = env.user("alice", "operator").await;
    let second = env.login("alice", "password-1").await;
    let session = cookie_client(&env, &cookie_login(&env, "alice").await);

    fake.push(Message::text("for the first token"));
    let by_first = ask(&first, "asked with the first token").await;
    finished(&first, &by_first).await;
    fake.push(Message::text("for the session"));
    let by_session = ask(&session, "asked in the browser").await;
    finished(&session, &by_session).await;

    // 둘째 토큰: 둘 다 없다.
    for id in [&by_first, &by_session] {
        let path = format!("/ai/conversations/{id}");
        for got in [
            second.get(&path).await,
            second.get(&format!("{path}/sent")).await,
            second.get(&format!("{path}/stream")).await,
            second
                .post(&format!("{path}/messages"), json!({ "text": "hi" }))
                .await,
            second.post(&format!("{path}/cancel"), json!({})).await,
            second.delete(&path).await,
        ] {
            assert_error(&got, StatusCode::NOT_FOUND, "not_found");
        }
    }
    let (_, list) = second.get("/ai/conversations").await;
    assert_eq!(list["conversations"], json!([]));
    // 첫 토큰: 제 것만.
    let (_, list) = first.get("/ai/conversations").await;
    let rows = list["conversations"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{list}");
    assert_eq!(rows[0]["id"], by_first.as_str());
    assert!(
        rows[0]["created_by"]
            .as_str()
            .unwrap()
            .starts_with("token:")
    );
    assert_error(
        &first.get(&format!("/ai/conversations/{by_session}")).await,
        StatusCode::NOT_FOUND,
        "not_found",
    );
    // 세션: 둘 다 보고, 토큰이 만든 대화에 이어 묻고 지울 수 있다.
    let (_, list) = session.get("/ai/conversations").await;
    assert_eq!(list["conversations"].as_array().unwrap().len(), 2, "{list}");
    let (status, view) = session.get(&format!("/ai/conversations/{by_first}")).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(answer(&view), "for the first token");
    fake.push(Message::text("continued in the browser"));
    follow_up(&session, &by_first, "and then?").await;
    finished(&session, &by_first).await;

    // 칸이 없는 옛 파일(`token` 없는 meta 줄)은 세션이 만든 것으로 본다: 토큰에는 없고 세션에는 있다.
    env.state.ai.evict(Duration::ZERO);
    let file = conversation_file(&env, &by_first);
    let text = std::fs::read_to_string(&file).unwrap();
    let (meta, rest) = text.split_once('\n').unwrap();
    let mut meta: Value = serde_json::from_str(meta).unwrap();
    assert!(meta["token"].is_string(), "{meta}");
    meta.as_object_mut().unwrap().remove("token");
    std::fs::write(&file, format!("{meta}\n{rest}")).unwrap();
    assert_error(
        &first.get(&format!("/ai/conversations/{by_first}")).await,
        StatusCode::NOT_FOUND,
        "not_found",
    );
    let (status, view) = session.get(&format!("/ai/conversations/{by_first}")).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["meta"]["created_by"], "session");
    assert_eq!(
        session
            .delete(&format!("/ai/conversations/{by_first}"))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
}

/// 열린 흐름: 사용자당 수에 한도가 있고, 차례가 시작할 때 권한을 다시 본다 — `admin_transcripts`가 꺼지면 남의 대화를
/// 보던 admin의 흐름이 닫힌다.
#[tokio::test]
async fn open_streams_are_capped_and_reauthorised() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({ "admin_transcripts": true })).await;
    let alice = env.user("alice", "operator").await;
    fake.push(Message::text("first answer"));
    let id = ask(&alice, "q1").await;
    finished(&alice, &id).await;
    let path = format!("/ai/conversations/{id}/stream");

    // admin이 alice의 흐름을 듣는다(기록 재생 뒤 실시간).
    let watcher = {
        let (admin, path) = (admin.clone(), path.clone());
        tokio::spawn(async move { read_sse(&admin, &path, None, 5).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    configure(&admin, &fake, json!({ "admin_transcripts": false })).await;
    fake.push(Message::text("second answer, not for admin"));
    follow_up(&alice, &id, "q2").await;
    finished(&alice, &id).await;
    let seen = tokio::time::timeout(WAIT, watcher).await.unwrap().unwrap();
    // 둘째 차례는 하나도 오지 않고 흐름이 닫혔다.
    assert_eq!(
        seen.iter().filter(|e| e.1 == "turn_start").count(),
        1,
        "{seen:?}"
    );
    assert!(!format!("{seen:?}").contains("not for admin"));

    // 사용자당 여덟: 아홉째는 429
    let open = |client: &Client| {
        let r = client
            .http
            .get(format!("{}/api/v1{path}", client.base))
            .bearer_auth(client.token.as_ref().unwrap());
        async move { r.send().await.unwrap() }
    };
    let mut held = Vec::new();
    for _ in 0..8 {
        let response = open(&alice).await;
        assert_eq!(response.status(), StatusCode::OK);
        held.push(response);
    }
    assert_eq!(open(&alice).await.status(), StatusCode::TOO_MANY_REQUESTS);
    // 닫으면 자리가 난다.
    held.clear();
    let start = Instant::now();
    loop {
        let response = open(&alice).await;
        if response.status() == StatusCode::OK {
            break;
        }
        assert!(start.elapsed() < WAIT, "stream slots were not released");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 한 번 패닉하는 모델 클라이언트(리뷰 2 I1)
struct PanicsOnce(std::sync::atomic::AtomicBool);

#[async_trait::async_trait]
impl orbivisor_api::ai::client::ModelClient for PanicsOnce {
    async fn call(
        &self,
        _request: &orbivisor_api::ai::client::ModelRequest,
        _sink: &mut (dyn FnMut(orbivisor_api::ai::client::ModelDelta) + Send),
    ) -> Result<orbivisor_api::ai::client::ModelResponse, orbivisor_api::ai::client::ModelError>
    {
        assert!(
            self.0.swap(true, std::sync::atomic::Ordering::SeqCst),
            "the model client blew up (on purpose)"
        );
        unreachable!("the second call goes to the real client")
    }
}

/// 차례 도중의 패닉은 그 차례만 끝낸다(리뷰 2 I1): 화면에는 `error internal`과 `turn_end`, 감사에는 끝 줄(`stop=error`)이
/// 남고, **같은 대화**에 다시 물으면 된다 — 패닉이 대화나 서비스의 잠금을 못 쓰게 만들지 않는다.
#[tokio::test]
async fn a_panic_inside_a_turn_ends_only_that_turn() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;
    env.state
        .ai
        .set_model_client(Some(std::sync::Arc::new(PanicsOnce(Default::default()))));
    let id = ask(&admin, "첫 질문").await;
    let view = finished(&admin, &id).await;
    let turn = last_turn(&view);
    let errors = of_type(&turn, "error");
    assert_eq!(errors.len(), 1, "{turn:?}");
    assert_eq!(errors[0]["code"], "internal", "{turn:?}");
    assert_eq!(turn.last().unwrap()["type"], "turn_end", "{turn:?}");
    assert_eq!(stop_reason(&view), "error");
    assert!(fake.requests().is_empty());
    // 감사: 시작 줄과 끝 줄 둘 다
    let lines = audit_lines(&env, "ai.message", 2).await;
    let details: Vec<&str> = lines.iter().filter_map(|l| l.detail.as_deref()).collect();
    assert!(details.iter().any(|d| d.ends_with("start")), "{details:?}");
    assert!(
        details.iter().any(|d| d.contains("stop=error")),
        "{details:?}"
    );
    // 같은 대화에 다시 묻는다(진짜 클라이언트로) — 목록·흐름·지우기도 된다.
    env.state.ai.set_model_client(None);
    fake.push(Message::text("이번에는 됩니다."));
    assert_eq!(follow_up(&admin, &id, "다시 물어요").await, 2);
    let view = finished(&admin, &id).await;
    assert_eq!(answer(&view), "이번에는 됩니다.");
    // 끊긴 차례의 메시지는 API 기록에서 잘렸다: 공급자가 받은 것은 둘째 질문 하나다.
    assert_eq!(messages(&fake, 0).len(), 1, "{:?}", messages(&fake, 0));
    let (status, list) = admin.get("/ai/conversations").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["conversations"].as_array().unwrap().len(), 1);
    let (status, _) = admin.delete(&format!("/ai/conversations/{id}")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

/// 설정이 바뀌면 옛 대화에는 더 묻지 못한다(리뷰 2 I2): 관리자가 도구 묶음·가리기를 바꾼 뒤에도 옛 대화가 옛 설정으로
/// 계속 가지 않게 409 `ai_settings_changed`. 한도만 바꾼 것은 이어 물을 수 있고, 새 대화는 새 설정으로 간다.
#[tokio::test]
async fn changed_settings_close_old_conversations_to_new_questions() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;
    fake.push(Message::text("one"));
    let id = ask(&admin, "first").await;
    finished(&admin, &id).await;
    // 한도만 바뀜: 이어 묻는다.
    configure(&admin, &fake, json!({ "limits": { "max_calls": 5 } })).await;
    fake.push(Message::text("two"));
    follow_up(&admin, &id, "second").await;
    finished(&admin, &id).await;
    // 도구 묶음이 바뀜: 옛 대화는 409, 읽기는 된다.
    configure(&admin, &fake, json!({ "tools": ["inventory"] })).await;
    let got = admin
        .post(
            &format!("/ai/conversations/{id}/messages"),
            json!({ "text": "third" }),
        )
        .await;
    assert_error(&got, StatusCode::CONFLICT, "ai_settings_changed");
    let (status, view) = admin.get(&format!("/ai/conversations/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(fake.requests().len(), 2);
    // 새 대화는 새 설정(도구 묶음 하나)으로 간다.
    fake.push(Message::text("three"));
    let fresh = ask(&admin, "third").await;
    finished(&admin, &fresh).await;
    let tools: Vec<String> = fake.requests()[2].body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(tools, ["cluster_overview", "find_objects", "get_object"]);
}

/// 한국어 질문(리뷰 2): 조사가 붙은 사용자 이름·주소·이메일도 가명으로 나가고, 같은 이메일은 조사가 달라도 한 가명이며,
/// 답에서는 조사가 붙은 가명이 진짜 값으로 돌아온다.
#[tokio::test]
async fn a_korean_question_is_redacted_and_restored_with_particles() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(
        &admin,
        &fake,
        json!({ "redaction": { "ip": true, "mac": true, "users": true } }),
    )
    .await;
    let erin = env.user("erin-ops", "operator").await;
    fake.push(Message::text(
        "IP_1은 USER_1의 것입니다. USER_2에게 알렸습니다(MAC_1).",
    ));
    let id = ask(
        &erin,
        "erin-ops가 10.20.30.40의 주인인가요? 52:54:00:aa:bb:cc도요. admin@example.com으로 알려 줘, admin@example.com이 맞나요?",
    )
    .await;
    let view = finished(&erin, &id).await;
    assert_eq!(stop_reason(&view), "end_turn", "{view}");
    for r in fake.requests() {
        let raw = String::from_utf8_lossy(&r.raw).to_string();
        for secret in [
            "10.20.30.40",
            "52:54:00:aa:bb:cc",
            "erin-ops",
            "admin@example.com",
        ] {
            assert!(!raw.contains(secret), "{secret} went out: {raw}");
        }
    }
    let question = messages(&fake, 0)[0]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        question.ends_with(
            "USER_1가 IP_1의 주인인가요? MAC_1도요. USER_2으로 알려 줘, USER_2이 맞나요?"
        ),
        "{question}"
    );
    assert_eq!(
        answer(&view),
        "10.20.30.40은 erin-ops의 것입니다. admin@example.com에게 알렸습니다(52:54:00:aa:bb:cc)."
    );
}

/// 리뷰 2: 공급자(게이트웨이)가 사용량을 알리지 않아도 예산이 센다 — 보낸 몸과 받은 글의 크기로 어림한다. 답 글 전에
/// 실패해 다시 부른 호출은 두 시도의 입력을 모두 센다(앞 시도의 `message_start`가 알린 입력을 잃지 않는다).
#[tokio::test]
async fn usage_is_estimated_when_unreported_and_early_retries_are_charged() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    configure(&admin, &fake, json!({})).await;
    env.state
        .ai
        .set_client_config(orbivisor_api::ai::client::ClientConfig {
            backoff: Duration::from_millis(1),
            ..Default::default()
        });
    // 사용량이 모두 0인 답
    let mut silent = Message::text("an answer from a gateway that reports no usage");
    silent.usage = json!({ "input_tokens": 0, "cache_creation_input_tokens": 0,
                           "cache_read_input_tokens": 0, "output_tokens": 0 });
    silent.output_tokens = 0;
    fake.push(silent);
    let id = ask(&admin, "one").await;
    assert_eq!(stop_reason(&finished(&admin, &id).await), "end_turn");
    let sent = fake.requests()[0].raw.len() as u64;
    let estimated = used(&admin).await;
    assert!(
        estimated >= sent / 3 && estimated <= sent / 3 + 40,
        "{estimated} for a {sent}-byte request"
    );
    // 답 글 전의 오류(`message_start`가 입력 100 + 출력 1을 알렸다) → 다시 불러 끝난다(입력 100 + 출력 20): 221을 센다.
    fake.push(Message::text("never shown").then_error(0, "overloaded_error"));
    fake.push(Message::text("fine"));
    let id = ask(&admin, "two").await;
    let view = finished(&admin, &id).await;
    assert_eq!(answer(&view), "fine");
    assert_eq!(used(&admin).await, estimated + 221);
}
