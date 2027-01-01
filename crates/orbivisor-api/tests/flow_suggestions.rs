//! 계획 89-6: 흐름 제안(`/flow-suggestions`) — 만들기 → 셈 Task → ready, `PATCH`(VM 옮기기·규칙 빼기 → 다시 셈), stale,
//! 버리기·지우기, 권한(`network.flows` 없는 사용자 403·볼 수 없는 제안 404·볼 수 없는 상대 VM 가림), 관측 없음 409, 상한 409,
//! 섞인 판 409, 흐름 출처 없는 노드의 실패. 흐름은 가짜 출처([`FakeFlows`])가 준다 — 한 번은 실제 출처([`RecordedFlows`] —
//! `gather_flows`·노드 답의 날 비트)로 가짜 노드 보관([`common::flows::FakeFlows`])을 읽는다.

mod common;

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::{Client, Env, vm_request};
use orbivisor_api::{RecordedFlows, SuggestSource};
use orbivisor_types::flow::{FlowDir, FlowKey, FlowRecord, PeerKind, PeerRef, RuleRef, Verdict};
use orbivisor_types::flow_suggest::{SuggestQuery, SuggestRow, SuggestRows};
use orbivisor_types::flow_suggestion::{
    FlowSuggestion, FlowSuggestionSpec, MAX_ACTIVE_SUGGESTIONS, SuggestionState,
};
use orbivisor_types::flow_watch::FlowWatchSpec;
use orbivisor_types::node::{BridgeInfo, FLOW_SUGGESTIONS, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const DAY: u64 = 86_400;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn code(body: &Value) -> &str {
    body["code"].as_str().unwrap_or_default()
}

/// 가짜 흐름 출처: 시험이 채운 줄 가운데 물은 VM의 것만, 물음은 적어 둔다.
#[derive(Default)]
struct FakeFlows {
    rows: Mutex<Vec<SuggestRow>>,
    queries: Mutex<Vec<SuggestQuery>>,
}

#[async_trait]
impl SuggestSource for FakeFlows {
    async fn read(
        &self,
        _state: &orbivisor_api::AppState,
        query: SuggestQuery,
    ) -> Result<SuggestRows, String> {
        let rows = self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|r| query.vms.contains(&r.record.key.vm))
            .cloned()
            .collect();
        self.queries.lock().unwrap().push(query);
        Ok(SuggestRows {
            rows,
            ..SuggestRows::default()
        })
    }
}

async fn env_with(flows: &Arc<FakeFlows>) -> Env {
    let source: Arc<dyn SuggestSource> = flows.clone();
    Env::start_with_state(move |s| s.flow_source = Some(source)).await
}

/// 브리지 네트워크 `lan`, 폴더 `a`(web-1·web-2 `tier=web`, db-1 `tier=db`)·`b`(cli-1), 폴더 a를 8일 전부터 관측. 폴더 id(a, b)
async fn setup(env: &Env, admin: &Client) -> (String, String) {
    let (status, body) = admin
        .post(
            "/networks",
            json!({ "name": "lan", "spec": { "bridge": "vmbr0" } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    let mut status = node.status.clone();
    status.bridges = vec![BridgeInfo {
        name: "vmbr0".into(),
        vlan_filtering: false,
    }];
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let mut folders = vec![];
    for name in ["a", "b"] {
        let (status, f) = admin
            .post(
                "/folders",
                json!({ "name": name, "kind": "vm", "parent": null }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{f}");
        folders.push(f["id"].as_str().unwrap().to_string());
    }
    for (name, folder, tier) in [
        ("web-1", &folders[0], "web"),
        ("web-2", &folders[0], "web"),
        ("db-1", &folders[0], "db"),
        ("cli-1", &folders[1], "cli"),
    ] {
        let mut req = vm_request(name);
        req["spec"]["nics"] = json!([{ "network": "lan", "model": "virtio" }]);
        req["spec"]["folder"] = json!(folder);
        req["labels"] = json!({ "tier": tier });
        let (status, body) = admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    watch_folder(env, &folders[0], 8).await;
    (folders[0].clone(), folders[1].clone())
}

/// 폴더를 `days`일 전부터 관측한 것으로(관측 id의 UUIDv7 시각이 관측 시작)
async fn watch_folder(env: &Env, folder: &str, days: u64) {
    let spec: FlowWatchSpec =
        serde_json::from_value(json!({ "scope": { "folder": folder }, "until": now() + DAY }))
            .unwrap();
    let mut w = Resource::new(format!("w-{}", &folder[folder.len() - 8..]), spec);
    w.id = Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        now() - days * DAY,
        0,
    ));
    env.cluster.create(&w).await.unwrap();
}

fn vm_of(env: &Env, name: &str) -> Uuid {
    env.cluster.get_by_name::<VmSpec>(name).unwrap().unwrap().id
}

fn flow(vm: Uuid, peer: &str, peer_ref: PeerRef, port: u16, count: u64) -> SuggestRow {
    let ip: IpAddr = peer.parse().unwrap();
    SuggestRow {
        record: FlowRecord {
            key: FlowKey {
                vm,
                nic: 0,
                dir: FlowDir::In,
                peer: Some(format!("{ip}/32").parse().unwrap()),
                proto: 6,
                port,
                verdict: Verdict::Observe,
                rule: RuleRef::Observe,
            },
            count,
            first_ms: 1,
            last_ms: 2,
            peer_ref: Some(peer_ref),
            sampled: false,
            folded: false,
        },
        days: 7,
    }
}

/// web 둘은 바깥(같은 /24)과 cli-1에서 443, db-1은 web-1에서 5432
fn fill(env: &Env, flows: &FakeFlows) {
    let (w1, w2, db, cli) = (
        vm_of(env, "web-1"),
        vm_of(env, "web-2"),
        vm_of(env, "db-1"),
        vm_of(env, "cli-1"),
    );
    let ext = PeerRef {
        kind: PeerKind::External,
        id: None,
        nic: None,
    };
    let vm = |id| PeerRef {
        kind: PeerKind::Vm,
        id: Some(id),
        nic: Some(0),
    };
    *flows.rows.lock().unwrap() = vec![
        flow(w1, "203.0.113.10", ext.clone(), 443, 800),
        flow(w2, "203.0.113.11", ext, 443, 800),
        flow(w1, "192.168.20.1", vm(cli), 443, 10),
        flow(db, "192.168.10.1", vm(w1), 5432, 3000),
    ];
}

async fn suggestion(client: &Client, key: &str) -> Value {
    let (status, s) = client.get(&format!("/flow-suggestions/{key}")).await;
    assert_eq!(status, StatusCode::OK, "{s}");
    s
}

fn rule_keys(s: &Value) -> Vec<String> {
    let mut v: Vec<String> = s["status"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["key"].as_str().unwrap().to_string())
        .collect();
    v.sort();
    v
}

fn members(s: &Value, group: &str) -> Vec<String> {
    s["status"]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["security_group"] == group)
        .unwrap_or_else(|| panic!("no {group}: {s}"))["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap().to_string())
        .collect()
}

/// 만들기 → 셈 → ready, 고치기(옮기기·빼기) → 다시 셈, stale → 다시 셈, 버리기 → 닫힘 409 → 지우기
#[tokio::test]
async fn a_suggestion_is_computed_edited_and_dismissed() {
    let flows = Arc::new(FakeFlows::default());
    let env = env_with(&flows).await;
    let admin = env.admin().await;
    let (a, _) = setup(&env, &admin).await;
    fill(&env, &flows);

    let (status, task) = admin
        .post(
            "/flow-suggestions",
            json!({ "name": "shop", "scope": { "folder": a }, "group_by": "label:tier" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["op"]["kind"], "flow-suggest");
    assert_eq!(task["labels"]["target-name"], "shop", "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let s = suggestion(&admin, "shop").await;
    assert_eq!(s["status"]["state"], "ready", "{s}");
    assert_eq!(s["status"]["task"], task["id"]);
    assert_eq!(s["status"]["group_by"], "label:tier");
    // 기본 기간: 지금까지 7일(관측은 8일 전부터)
    let window = &s["spec"]["window"];
    let span = window["to"].as_u64().unwrap() - window["from"].as_u64().unwrap();
    assert_eq!(span, 7 * DAY, "{window}");
    // 범위 VM만 물었다
    let q = flows.queries.lock().unwrap()[0].clone();
    let mut asked = q.vms.clone();
    asked.sort();
    let mut want = vec![
        vm_of(&env, "web-1"),
        vm_of(&env, "web-2"),
        vm_of(&env, "db-1"),
    ];
    want.sort();
    assert_eq!(asked, want);
    assert_eq!(members(&s, "sg-web"), vec!["web-1", "web-2"]);
    assert_eq!(members(&s, "sg-db"), vec!["db-1"]);
    // 단순 NIC 구성원 → 원격 그룹 대신 주소
    assert_eq!(
        rule_keys(&s),
        vec![
            "sg-db/in/tcp/5432/192.168.10.1/32",
            "sg-web/in/tcp/443/192.168.20.1/32",
            "sg-web/in/tcp/443/203.0.113.0/24",
        ]
    );
    let codes: Vec<&str> = s["status"]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, vec!["simple_members", "simple_members"], "{s}");
    let (_, list) = admin.get("/flow-suggestions").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    // 고치기: web-2를 db 묶음으로, cli-1 규칙 빼기 → 다시 셈
    let web2 = vm_of(&env, "web-2");
    let (status, task) = admin
        .patch(
            "/flow-suggestions/shop",
            json!({ "edits": { "moves": { web2.to_string(): "db" },
                               "drop": ["sg-web/in/tcp/443/192.168.20.1/32"] } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    let s = suggestion(&admin, "shop").await;
    assert_eq!(s["status"]["state"], "ready", "{s}");
    assert_eq!(members(&s, "sg-db"), vec!["db-1", "web-2"]);
    assert_eq!(members(&s, "sg-web"), vec!["web-1"]);
    assert_eq!(
        rule_keys(&s),
        vec![
            "sg-db/in/tcp/443/203.0.113.11/32",
            "sg-db/in/tcp/5432/192.168.10.1/32",
            "sg-web/in/tcp/443/203.0.113.10/32",
        ]
    );
    let (status, body) = admin.patch("/flow-suggestions/shop", json!({}), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 범위 VM의 레이블이 바뀌면 stale(읽을 때 바로), 되돌리면 다시 ready, 다시 셈하면 ready
    let db = env.cluster.get_by_name::<VmSpec>("db-1").unwrap().unwrap();
    for tier in ["data", "db", "data"] {
        let mut labels = db.labels.clone();
        labels.insert("tier".into(), tier.into());
        env.cluster
            .update_spec(db.id, None, labels, &db.spec)
            .await
            .unwrap();
        let want = if tier == "db" { "ready" } else { "stale" };
        assert_eq!(suggestion(&admin, "shop").await["status"]["state"], want);
    }
    let (status, task) = admin
        .patch("/flow-suggestions/shop", json!({ "recompute": true }), None)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    let s = suggestion(&admin, "shop").await;
    assert_eq!(s["status"]["state"], "ready", "{s}");
    // 고친 것은 이어받고(web-2는 data 묶음이 아니라 이름이 db인 묶음으로 — 이제 없으므로 새 묶음)
    assert_eq!(members(&s, "sg-data"), vec!["db-1"]);
    assert_eq!(members(&s, "sg-db"), vec!["web-2"]);

    // 버리기 → 닫힘(고치기 409) → 다시 지우면 없어짐
    let (status, _) = admin.delete("/flow-suggestions/shop").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        suggestion(&admin, "shop").await["status"]["state"],
        "dismissed"
    );
    let (status, body) = admin
        .patch("/flow-suggestions/shop", json!({ "recompute": true }), None)
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "suggestion_closed"),
        "{body}"
    );
    let (status, _) = admin.delete("/flow-suggestions/shop").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        admin.get("/flow-suggestions/shop").await.0,
        StatusCode::NOT_FOUND
    );
}

/// 권한: viewer는 403·빈 목록, 폴더 a operator는 폴더 a 제안만 보고 폴더 b 상대 VM은 가려짐. 관측 없는 범위 409, 열린 제안
/// 16개면 409, 섞인 판 409.
#[tokio::test]
async fn suggestions_follow_permissions_and_limits() {
    let flows = Arc::new(FakeFlows::default());
    let env = env_with(&flows).await;
    let admin = env.admin().await;
    let (a, b) = setup(&env, &admin).await;
    fill(&env, &flows);

    let viewer = env.user("viewer", "viewer").await;
    let (status, body) = viewer
        .post("/flow-suggestions", json!({ "scope": { "folder": a } }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(
        viewer.get("/flow-suggestions").await.1["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // 관측이 없는 범위(폴더 b)는 409
    let (status, body) = admin
        .post("/flow-suggestions", json!({ "scope": { "folder": b } }))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "flows_not_observed"),
        "{body}"
    );
    watch_folder(&env, &b, 2).await;
    let (status, task) = admin
        .post(
            "/flow-suggestions",
            json!({ "name": "other", "scope": { "folder": b } }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    // 관측이 2일 전에 시작 → 기간도 그때부터, 짧은 기간 경고
    let other = suggestion(&admin, "other").await;
    let w = &other["spec"]["window"];
    assert!(w["to"].as_u64().unwrap() - w["from"].as_u64().unwrap() <= 2 * DAY + 5);
    assert_eq!(other["status"]["warnings"][0]["code"], "short_window");

    // 폴더 a에만 operator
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
                "role": { "type": "builtin", "role": "operator" },
                "target": { "type": "folder", "id": a },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    let alice = env.login("alice", "password-1").await;
    let (status, body) = alice
        .post("/flow-suggestions", json!({ "scope": { "folder": b } }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // watch 사건도 목록처럼: 폴더 b의 제안(다시 셈)은 오지 않고, 폴더 a의 제안은 오며 근거의 상대 VM은 가림
    let since = alice.get("/flow-suggestions").await.1["revision"]
        .as_u64()
        .unwrap();
    let mut ws = watch(
        &alice,
        &format!("/watch?kinds=flow-suggestion&since={since}"),
    )
    .await;
    let (status, task) = admin
        .patch(
            "/flow-suggestions/other",
            json!({ "recompute": true }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    let (status, task) = alice
        .post(
            "/flow-suggestions",
            json!({ "name": "mine", "scope": { "folder": a }, "group_by": "label:tier" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    loop {
        let ev = next_event(&mut ws).await;
        assert_eq!(
            (&ev["kind"], &ev["resource"]["name"]),
            (&json!("flow-suggestion"), &json!("mine")),
            "{ev}"
        );
        if ev["resource"]["status"]["state"] == "ready" {
            let hidden = ev["resource"]["status"]["rules"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["key"] == "sg-web/in/tcp/443/192.168.20.1/32")
                .unwrap()["evidence"][0]["peer_ref"]
                .clone();
            assert_eq!(hidden, json!({ "kind": "vm_hidden" }), "{ev}");
            break;
        }
    }
    let names: Vec<String> = alice.get("/flow-suggestions").await.1["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, vec!["mine"]);
    assert_eq!(
        alice.get("/flow-suggestions/other").await.0,
        StatusCode::NOT_FOUND
    );
    // cli-1(폴더 b)에서 온 근거: alice에게는 주소만, admin에게는 VM
    let peer_of = |s: &Value| -> Value {
        s["status"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["key"] == "sg-web/in/tcp/443/192.168.20.1/32")
            .unwrap()["evidence"][0]["peer_ref"]
            .clone()
    };
    assert_eq!(
        peer_of(&suggestion(&alice, "mine").await),
        json!({ "kind": "vm_hidden" })
    );
    assert_eq!(peer_of(&suggestion(&admin, "mine").await)["kind"], "vm");

    // 열린 제안 16개면 409
    let (_, existing) = env.cluster.list::<FlowSuggestionSpec>().unwrap();
    for i in existing.len()..MAX_ACTIVE_SUGGESTIONS {
        let spec: FlowSuggestionSpec = serde_json::from_value(json!({
            "scope": { "folder": a }, "window": { "from": 1, "to": 2 }
        }))
        .unwrap();
        let mut s: FlowSuggestion = Resource::new(format!("filler-{i}"), spec);
        s.status.state = SuggestionState::Ready;
        env.cluster.create(&s).await.unwrap();
    }
    let (status, body) = admin
        .post("/flow-suggestions", json!({ "scope": { "folder": a } }))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "flow_suggestion_limit"),
        "{body}"
    );

    // 섞인 판: 쓰기 409, 읽기는 된다
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != FLOW_SUGGESTIONS);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    for (s, b) in [
        admin
            .post("/flow-suggestions", json!({ "scope": { "folder": a } }))
            .await,
        admin
            .patch("/flow-suggestions/mine", json!({ "recompute": true }), None)
            .await,
        admin.delete("/flow-suggestions/mine").await,
    ] {
        assert_eq!(
            (s, code(&b)),
            (StatusCode::CONFLICT, "cluster_upgrading"),
            "{b}"
        );
    }
    assert_eq!(admin.get("/flow-suggestions/mine").await.0, StatusCode::OK);
}

/// 흐름 출처가 없는 노드: 셈 Task가 실패하고 제안은 `failed`(까닭과 함께), 실패한 제안은 한 번에 지운다.
#[tokio::test]
async fn without_a_flow_source_the_suggestion_fails() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (a, _) = setup(&env, &admin).await;
    let (status, task) = admin
        .post(
            "/flow-suggestions",
            json!({ "name": "s", "scope": { "folder": a },
                    "window": { "from": now() - 3 * DAY, "to": now() } }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    let s = suggestion(&admin, "s").await;
    assert_eq!(s["status"]["state"], "failed");
    assert!(
        s["status"]["error"]
            .as_str()
            .unwrap()
            .starts_with("flow_source_missing"),
        "{s}"
    );
    // 기간 검사
    for (window, msg) in [
        (json!({ "from": 5, "to": 5 }), "before"),
        (json!({ "from": now() - DAY, "to": now() + DAY }), "future"),
        (json!({ "from": 0, "to": 91 * DAY }), "90 days"),
    ] {
        let (status, body) = admin
            .post(
                "/flow-suggestions",
                json!({ "scope": { "folder": a }, "window": window }),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["message"].as_str().unwrap().contains(msg), "{body}");
    }
    let (status, _) = admin.delete("/flow-suggestions/s").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        admin.get("/flow-suggestions/s").await.0,
        StatusCode::NOT_FOUND
    );
}

/// 실제 출처(`RecordedFlows`): 노드 보관의 기록을 `gather_flows`로 읽어 열쇠마다 합치고, 본 날 수는 노드가 센 날 비트(같은 날
/// 두 번은 한 날). 답한 노드가 없으면 셈이 실패한다(`flows_unavailable`).
#[tokio::test]
async fn recorded_flows_feed_the_suggestion() {
    let node = Arc::new(common::flows::FakeFlows::default());
    let n = node.clone();
    let env = Env::start_with_state(move |s| {
        s.flows = Some(n);
        s.flow_source = Some(Arc::new(RecordedFlows));
    })
    .await;
    let admin = env.admin().await;
    let (a, _) = setup(&env, &admin).await;
    let fake = FakeFlows::default();
    fill(&env, &fake);
    let now_ms = now() as i64 * 1000;
    for row in fake.rows.lock().unwrap().iter() {
        // cli-1 → web-1은 하루(두 번), 나머지는 7일 동안 날마다
        let days: Vec<i64> = if row.record.count == 10 {
            vec![1, 1]
        } else {
            (0..7).collect()
        };
        for d in &days {
            let at = now_ms - d * DAY as i64 * 1000 - 60_000;
            node.push(FlowRecord {
                count: row.record.count / days.len() as u64,
                first_ms: at,
                last_ms: at,
                ..row.record.clone()
            });
        }
    }
    let (status, task) = admin
        .post(
            "/flow-suggestions",
            json!({ "name": "shop", "scope": { "folder": a }, "group_by": "label:tier" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    let s = suggestion(&admin, "shop").await;
    assert_eq!(s["status"]["state"], "ready", "{s}");
    assert_eq!(
        rule_keys(&s),
        vec![
            "sg-db/in/tcp/5432/192.168.10.1/32",
            "sg-web/in/tcp/443/192.168.20.1/32",
            "sg-web/in/tcp/443/203.0.113.0/24",
        ]
    );
    let days: BTreeMap<&str, u64> = s["status"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["key"].as_str().unwrap(), r["days"].as_u64().unwrap()))
        .collect();
    assert_eq!(days["sg-web/in/tcp/443/192.168.20.1/32"], 1, "{s}");
    assert_eq!(days["sg-db/in/tcp/5432/192.168.10.1/32"], 7, "{s}");
    assert_eq!(days["sg-web/in/tcp/443/203.0.113.0/24"], 7, "{s}");
    let connections: u64 = s["status"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["connections"].as_u64().unwrap())
        .sum();
    assert_eq!(connections, 798 * 2 + 10 + 2996, "{s}");
    let codes: Vec<&str> = s["status"]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, vec!["simple_members", "simple_members"], "{s}");

    // 노드가 읽지 못하면 답한 노드가 없어 셈이 실패한다.
    node.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let (status, task) = admin
        .patch("/flow-suggestions/shop", json!({ "recompute": true }), None)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    let s = suggestion(&admin, "shop").await;
    assert_eq!(s["status"]["state"], "failed", "{s}");
    assert!(
        s["status"]["error"]
            .as_str()
            .unwrap()
            .starts_with("flows_unavailable"),
        "{s}"
    );
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn watch(client: &Client, path: &str) -> Socket {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let url = format!("{}/api/v1{path}", client.base.replace("http://", "ws://"));
    let mut req = url.into_client_request().unwrap();
    let token = client.token.as_ref().unwrap();
    req.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    tokio_tungstenite::connect_async(req).await.unwrap().0
}

async fn next_event(ws: &mut Socket) -> Value {
    use futures_util::StreamExt;
    loop {
        let msg = tokio::time::timeout(std::time::Duration::from_secs(10), ws.next())
            .await
            .expect("no message")
            .unwrap()
            .unwrap();
        if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------- 89-7

/// `name` 보안 그룹(없으면 None)
async fn group(client: &Client, name: &str) -> Option<Value> {
    let (status, g) = client.get(&format!("/security-groups/{name}")).await;
    (status == StatusCode::OK).then_some(g)
}

async fn nic_groups(client: &Client, vm: &str) -> Value {
    let (status, v) = client.get(&format!("/vms/{vm}")).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    // 빈 목록은 빠진다
    match &v["spec"]["nics"][0]["security_groups"] {
        Value::Null => json!([]),
        g => g.clone(),
    }
}

async fn computed(env: &Env, admin: &Client, flows: &FakeFlows, name: &str) -> String {
    let (a, _) = setup(env, admin).await;
    fill(env, flows);
    let (status, task) = admin
        .post(
            "/flow-suggestions",
            json!({ "name": name, "scope": { "folder": a }, "group_by": "label:tier" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    assert_eq!(suggestion(admin, name).await["status"]["state"], "ready");
    a
}

/// 돌려 보기(제안은 제 흐름을 막지 않음, 고른 묶음만) → 내보내기 → 적용(기록만, 14일 막힘 관측) → 닫힘 409 → 집행(되풀이 200).
/// 손 고침 돌려 보기는 막힐 흐름을 그룹마다.
#[tokio::test]
async fn a_suggestion_is_simulated_applied_and_enforced() {
    let flows = Arc::new(FakeFlows::default());
    let env = env_with(&flows).await;
    let admin = env.admin().await;
    computed(&env, &admin, &flows, "shop").await;

    let (status, sim) = admin
        .post("/flow-suggestions/shop/simulate", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{sim}");
    assert_eq!(
        (&sim["nics"], &sim["unobserved_nics"], &sim["flows"]),
        (&json!(3), &json!(0), &json!(4)),
        "{sim}"
    );
    assert_eq!(sim["connections"], 4610, "{sim}");
    assert_eq!(
        (&sim["would_block"], &sim["newly_allowed"]),
        (&json!(0), &json!(0)),
        "{sim}"
    );
    let (status, sim) = admin
        .post(
            "/flow-suggestions/shop/simulate",
            json!({ "groups": ["web"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sim}");
    assert_eq!(
        (&sim["nics"], &sim["flows"]),
        (&json!(2), &json!(3)),
        "{sim}"
    );
    let (status, body) = admin
        .post(
            "/flow-suggestions/shop/simulate",
            json!({ "groups": ["nope"] }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 손 고침: 빈 그룹을 web-1에 걸면 web-1의 흐름 둘(810 연결)이 막힘
    let w1 = vm_of(&env, "web-1");
    let (status, sim) = admin
        .post(
            "/security-groups/-simulate",
            json!({
                "groups": [{ "name": "sg-empty", "spec": { "rules": [] } }],
                "nics": [{ "vm": w1, "nic": 0, "security_groups": ["sg-empty"] }],
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sim}");
    assert_eq!(
        (&sim["nics"], &sim["would_block"]),
        (&json!(1), &json!(2)),
        "{sim}"
    );
    assert_eq!(sim["groups"][0]["group"], "sg-empty", "{sim}");
    assert_eq!(sim["groups"][0]["would_block_connections"], 810, "{sim}");
    assert_eq!(sim["groups"][0]["would_block"][0]["count"], 800, "{sim}");
    assert_eq!(sim["partly_observed_nics"], 0, "{sim}");
    // 관측은 8일 전에 시작했다: 열흘을 물으면 앞의 이틀은 모른다.
    let (status, sim) = admin
        .post(
            "/security-groups/-simulate",
            json!({
                "window": { "from": now() - 10 * DAY, "to": now() },
                "nics": [{ "vm": w1, "nic": 0, "security_groups": ["sg-empty"] }],
                "groups": [{ "name": "sg-empty", "spec": { "rules": [] } }],
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sim}");
    assert_eq!(
        (&sim["unobserved_nics"], &sim["partly_observed_nics"]),
        (&json!(0), &json!(1)),
        "{sim}"
    );
    let (status, body) = admin
        .post(
            "/security-groups/-simulate",
            json!({ "nics": [{ "vm": w1, "nic": 0, "security_groups": ["nope"] }] }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 내보내기: 새 그룹 둘(기록만)과 NIC 셋
    let (status, m) = admin.get("/flow-suggestions/shop/manifest").await;
    assert_eq!(status, StatusCode::OK, "{m}");
    let names: Vec<&str> = m["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["metadata"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["sg-db", "sg-web"], "{m}");
    assert_eq!(m["documents"][0]["kind"], "SecurityGroup");
    assert_eq!(m["documents"][0]["spec"]["mode"], "audit");
    assert_eq!(m["nics"].as_array().unwrap().len(), 3, "{m}");
    let (_, m) = admin
        .get("/flow-suggestions/shop/manifest?mode=enforce")
        .await;
    assert!(m["documents"][0]["spec"].get("mode").is_none(), "{m}");

    // 적용(기록만)
    let (status, task) = admin.post("/flow-suggestions/shop/apply", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["op"]["kind"], "flow-suggestion-apply");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let s = suggestion(&admin, "shop").await;
    assert_eq!(s["status"]["state"], "applied", "{s}");
    let applied = &s["status"]["applied"];
    assert_eq!(applied["task"], task["id"]);
    assert_eq!(applied["mode"], "audit");
    assert_eq!(applied["groups"].as_array().unwrap().len(), 2, "{s}");
    assert_eq!(applied["nics"].as_array().unwrap().len(), 3, "{s}");
    let until = applied["monitor_until"].as_u64().unwrap();
    assert!(until.abs_diff(now() + 14 * DAY) < 60, "{s}");
    for g in ["sg-web", "sg-db"] {
        let g = group(&admin, g).await.expect("group made");
        assert_eq!(g["spec"]["mode"], "audit", "{g}");
        assert!(!g["spec"]["rules"].as_array().unwrap().is_empty(), "{g}");
    }
    assert_eq!(nic_groups(&admin, "web-1").await, json!(["sg-web"]));
    assert_eq!(nic_groups(&admin, "db-1").await, json!(["sg-db"]));
    assert_eq!(nic_groups(&admin, "cli-1").await, json!([]));
    let watch_id = applied["watch"].as_str().unwrap();
    let (_, w) = admin.get(&format!("/flow-watches/{watch_id}")).await;
    assert_eq!(
        w["spec"]["log"],
        json!({ "allowed": false, "denied": true }),
        "{w}"
    );
    assert_eq!(
        w["spec"]["scope"]["vms"].as_array().unwrap().len(),
        3,
        "{w}"
    );
    assert_eq!(w["spec"]["note"], "suggestion shop");
    // 적용한 제안의 내보내기는 지금 그룹·NIC
    let (_, m) = admin.get("/flow-suggestions/shop/manifest").await;
    assert_eq!(m["documents"].as_array().unwrap().len(), 2, "{m}");
    assert!(
        m["nics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["vm_name"] == "web-2" && n["security_groups"] == json!(["sg-web"])),
        "{m}"
    );
    // 닫힘: 다시 적용·돌려 보기·고치기 409
    for (status, body) in [
        admin.post("/flow-suggestions/shop/apply", json!({})).await,
        admin
            .post("/flow-suggestions/shop/simulate", json!({}))
            .await,
    ] {
        assert_eq!(
            (status, code(&body)),
            (StatusCode::CONFLICT, "suggestion_closed"),
            "{body}"
        );
    }

    // 집행(사람이) → 그룹이 enforce, 되풀이해도 200
    for _ in 0..2 {
        let (status, s) = admin
            .post("/flow-suggestions/shop/enforce", json!({}))
            .await;
        assert_eq!(status, StatusCode::OK, "{s}");
        assert_eq!(s["status"]["state"], "enforced", "{s}");
        assert!(s["status"]["applied"]["enforced_at"].is_u64(), "{s}");
    }
    let g = group(&admin, "sg-web").await.unwrap();
    assert!(g["spec"].get("mode").is_none(), "{g}");
}

/// 셋째 VM(이름 차례 web-2)이 그 사이 바뀌면(If-Match 412) 앞의 두 VM의 NIC를 되돌리고 만든 그룹을 지운다 — 제안은 ready로,
/// 까닭과 함께. 다시 셈하면 다시 적용할 수 있다.
#[tokio::test]
async fn a_failed_apply_is_undone() {
    let flows = Arc::new(FakeFlows::default());
    // 바꿀 VM(훅이 그 VM의 차례에 레이블을 바꿈)
    type Target = Option<(Arc<orbivisor_cluster::Cluster>, Uuid)>;
    let target: Arc<Mutex<Target>> = Arc::default();
    let (source, hooked): (Arc<dyn SuggestSource>, _) = (flows.clone(), target.clone());
    let env = Env::start_with_state(move |s| {
        s.flow_source = Some(source);
        s.flow_apply_hook = Some(Arc::new(move |vm: Uuid| {
            let t = hooked.lock().unwrap().clone();
            let f: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
                Box::pin(async move {
                    if let Some((cluster, id)) = t
                        && id == vm
                    {
                        let v = cluster.get::<VmSpec>(id).unwrap().unwrap();
                        let mut labels = v.labels.clone();
                        labels.insert("touched".into(), "yes".into());
                        cluster
                            .update_spec(id, Some(v.revision), labels, &v.spec)
                            .await
                            .unwrap();
                    }
                });
            f
        }));
    })
    .await;
    let admin = env.admin().await;
    computed(&env, &admin, &flows, "shop").await;
    *target.lock().unwrap() = Some((env.cluster.clone(), vm_of(&env, "web-2")));

    let (status, task) = admin
        .post("/flow-suggestions/shop/apply", json!({ "monitor_days": 3 }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    let error = done["status"]["error"].as_str().unwrap_or_default();
    assert!(error.contains("revision_mismatch"), "{done}");
    assert!(error.contains("was undone"), "{done}");
    for vm in ["db-1", "web-1", "web-2"] {
        assert_eq!(nic_groups(&admin, vm).await, json!([]), "{vm}");
    }
    assert!(group(&admin, "sg-web").await.is_none());
    assert!(group(&admin, "sg-db").await.is_none());
    let s = suggestion(&admin, "shop").await;
    // web-2의 레이블이 바뀌어 지문이 달라졌으므로 stale(까닭은 남음)
    assert_eq!(s["status"]["state"], "stale", "{s}");
    assert!(
        s["status"]["error"]
            .as_str()
            .unwrap()
            .contains("revision_mismatch"),
        "{s}"
    );
    assert!(s["status"].get("applied").is_none(), "{s}");
    // stale이면 적용 409, 다시 셈하면 적용된다
    *target.lock().unwrap() = None;
    let (status, body) = admin.post("/flow-suggestions/shop/apply", json!({})).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "suggestion_stale"),
        "{body}"
    );
    let (_, task) = admin
        .patch("/flow-suggestions/shop", json!({ "recompute": true }), None)
        .await;
    admin.wait_task(&task).await;
    let (status, task) = admin
        .post(
            "/flow-suggestions/shop/apply",
            json!({ "mode": "enforce", "monitor_days": 0 }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let s = suggestion(&admin, "shop").await;
    assert_eq!(s["status"]["state"], "enforced", "{s}");
    assert!(s["status"]["applied"].get("watch").is_none(), "{s}");
    assert!(
        group(&admin, "sg-web").await.unwrap()["spec"]
            .get("mode")
            .is_none()
    );
}

/// 권한: 폴더 a operator(`network.flows`·`vm.config`는 있고 루트 `network.config`는 없음)는 돌려 보기는 되고 적용 403,
/// viewer는 손 고침 돌려 보기 403. 섞인 판이면 돌려 보기·적용·집행 409.
#[tokio::test]
async fn apply_needs_group_and_vm_rights() {
    let flows = Arc::new(FakeFlows::default());
    let env = env_with(&flows).await;
    let admin = env.admin().await;
    let a = computed(&env, &admin, &flows, "shop").await;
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
                "role": { "type": "builtin", "role": "operator" },
                "target": { "type": "folder", "id": a },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    let alice = env.login("alice", "password-1").await;
    let (status, sim) = alice
        .post("/flow-suggestions/shop/simulate", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{sim}");
    // 손 고침 돌려 보기: 볼 수 없는 VM(cli-1, 폴더 b)의 NIC는 세지도 보이지도 않는다
    let cli = vm_of(&env, "cli-1");
    let (status, sim) = alice
        .post(
            "/security-groups/-simulate",
            json!({
                "groups": [{ "name": "sg-x", "spec": { "rules": [] } }],
                "nics": [{ "vm": cli, "nic": 0, "security_groups": ["sg-x"] }],
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sim}");
    assert_eq!(
        (&sim["nics"], &sim["unobserved_nics"]),
        (&json!(0), &json!(0)),
        "{sim}"
    );
    assert!(!sim.to_string().contains(&cli.to_string()), "{sim}");
    let (status, body) = alice.post("/flow-suggestions/shop/apply", json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(suggestion(&admin, "shop").await["status"]["state"], "ready");
    let (status, body) = admin
        .post(
            "/flow-suggestions/shop/apply",
            json!({ "monitor_days": 31 }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .post("/flow-suggestions/shop/enforce", json!({}))
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "suggestion_not_applied"),
        "{body}"
    );
    let viewer = env.user("viewer", "viewer").await;
    let (status, body) = viewer.post("/security-groups/-simulate", json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != FLOW_SUGGESTIONS);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    for path in ["simulate", "apply", "enforce"] {
        let (s, b) = admin
            .post(&format!("/flow-suggestions/shop/{path}"), json!({}))
            .await;
        assert_eq!(
            (s, code(&b)),
            (StatusCode::CONFLICT, "cluster_upgrading"),
            "{path} {b}"
        );
    }
}
