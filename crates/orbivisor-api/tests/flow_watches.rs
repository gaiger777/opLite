//! 계획 89-2: 흐름 관측 범위(`/flow-watches`) — 만들기·목록·늘리기·지우기, 상한 409 `flow_watch_limit`, 권한
//! `network.flows`(없는 사용자·토큰 403, 폴더 grant, 울타리 밖 403), 섞인 판 409 `cluster_upgrading`, 리더 정리(끝남·지움).

mod common;

use std::time::{Duration, Instant};

use common::{Client, Env, WAIT, vm_request};
use orbivisor_api::{ClusterJanitor, ClusterJanitorConfig};
use orbivisor_types::flow_watch::{EXPIRED_KEEP_SECS, FlowWatchSpec, MAX_FLOW_WATCHES};
use orbivisor_types::node::{BridgeInfo, FLOW_OBSERVE, NodeSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

const DAY: u64 = 86_400;
const CLUSTER: &str = "k8s.orbivisor.io/cluster";

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn code(body: &Value) -> &str {
    body["code"].as_str().unwrap_or_default()
}

fn names(list: &Value) -> Vec<String> {
    let mut v: Vec<String> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["name"].as_str().unwrap().to_string())
        .collect();
    v.sort();
    v
}

/// 브리지 네트워크 `lan`, VM 폴더 `a`·`b`, VM `a1`·`a2`(폴더 a, NIC lan 둘·하나 + 사용자 NAT), `b1`(폴더 b), `r1`(루트).
/// 폴더 id(a, b)를 돌려준다.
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
    for (name, folder, lans, labels) in [
        ("a1", Some(&folders[0]), 2, json!({ CLUSTER: "x" })),
        ("a2", Some(&folders[0]), 1, json!({})),
        ("b1", Some(&folders[1]), 1, json!({})),
        ("r1", None, 1, json!({ CLUSTER: "y" })),
    ] {
        let mut req = vm_request(name);
        for _ in 0..lans {
            req["spec"]["nics"]
                .as_array_mut()
                .unwrap()
                .push(json!({ "network": "lan", "model": "virtio" }));
        }
        req["spec"]["folder"] = json!(folder);
        req["labels"] = labels;
        let (status, body) = admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    (folders[0].clone(), folders[1].clone())
}

async fn vm_id(client: &Client, name: &str) -> String {
    client.get(&format!("/vms/{name}")).await.1["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn token_client(env: &Env, body: &Value) -> Client {
    Client {
        base: env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(body["secret"].as_str().unwrap().into()),
    }
}

/// 만들기(기본 7일·이름)·목록·하나 읽기·늘리기(메모·30일 넘음 400)·지우기, 범위 검사 400
#[tokio::test]
async fn a_flow_watch_is_created_extended_and_deleted() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (a, _) = setup(&env, &admin).await;

    let before = now();
    let (status, w) = admin
        .post(
            "/flow-watches",
            json!({ "scope": { "folder": a }, "note": "prod" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{w}");
    let name = w["name"].as_str().unwrap().to_string();
    assert!(name.starts_with("watch-"), "{w}");
    let until = w["spec"]["until"].as_u64().unwrap();
    assert!((before + 7 * DAY..=now() + 7 * DAY).contains(&until), "{w}");
    // a1의 lan 둘 + a2의 lan 하나(사용자 NAT는 빠짐), 노드 줄 없음(배치 전)
    assert_eq!(w["status"]["nics"], 3, "{w}");
    assert_eq!(w["spec"]["log"], json!({ "allowed": true, "denied": true }));
    let (status, got) = admin.get(&format!("/flow-watches/{name}")).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["note"], "prod");
    let (_, list) = admin.get("/flow-watches").await;
    assert_eq!(names(&list), vec![name.clone()]);

    // 이름을 주고, 막힘만 기록하는 VM 범위
    let a1 = vm_id(&admin, "a1").await;
    let (status, w2) = admin
        .post(
            "/flow-watches",
            json!({ "name": "web", "scope": { "vms": [a1] }, "until": now() + DAY,
                    "log": { "allowed": false, "denied": true } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{w2}");
    assert_eq!(w2["status"]["nics"], 2, "{w2}");

    // 늘리기·메모 지우기, 30일 넘으면 400, 지난 시각 400
    let (status, p) = admin
        .patch(
            "/flow-watches/web",
            json!({ "until": now() + 30 * DAY - 5, "note": "" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{p}");
    assert!(p["spec"]["until"].as_u64().unwrap() > now() + 29 * DAY);
    let (status, p) = admin
        .patch(
            "/flow-watches/web",
            json!({ "until": now() + 31 * DAY }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{p}");
    let (status, p) = admin
        .patch("/flow-watches/web", json!({ "until": 5 }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{p}");
    let (status, p) = admin
        .patch("/flow-watches/web", json!({ "scope": {} }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{p}");

    // 범위 검사: 칸 둘, 칸 없음, 없는 폴더·VM, 기록 없음, 31일, 같은 이름
    for (body, want) in [
        (
            json!({ "scope": { "folder": a, "vms": [a1] } }),
            StatusCode::BAD_REQUEST,
        ),
        (json!({ "scope": {} }), StatusCode::BAD_REQUEST),
        (
            json!({ "scope": { "folder": "019a0f3c-0000-7000-8000-000000000001" } }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "scope": { "vms": ["019a0f3c-0000-7000-8000-000000000001"] } }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "scope": { "folder": a }, "log": { "allowed": false, "denied": false } }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "scope": { "folder": a }, "until": now() + 31 * DAY }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "name": "web", "scope": { "folder": a } }),
            StatusCode::CONFLICT,
        ),
    ] {
        let (status, body2) = admin.post("/flow-watches", body.clone()).await;
        assert_eq!(status, want, "{body} → {body2}");
    }

    let (status, _) = admin.delete("/flow-watches/web").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = admin.get("/flow-watches/web").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(
        env.cluster
            .get_by_name::<FlowWatchSpec>("web")
            .unwrap()
            .is_none()
    );
}

/// 끝나지 않은 관측은 64개까지(409 `flow_watch_limit`), 끝난 관측은 세지 않는다.
#[tokio::test]
async fn flow_watches_are_limited() {
    let env = Env::start().await;
    let admin = env.admin().await;
    setup(&env, &admin).await;
    for i in 0..MAX_FLOW_WATCHES {
        let (status, body) = admin
            .post(
                "/flow-watches",
                json!({ "name": format!("w{i}"), "scope": { "labels": { "n": i.to_string() } } }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = admin
        .post(
            "/flow-watches",
            json!({ "scope": { "labels": { "n": "x" } } }),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "flow_watch_limit"),
        "{body}"
    );
    // 하나를 끝낸다(저장소에서 바로) → 새로 만들 수 있고, 끝난 것을 다시 켜려면 상한을 다시 본다.
    let mut w = env
        .cluster
        .get_by_name::<FlowWatchSpec>("w0")
        .unwrap()
        .unwrap();
    w.spec.until = now() - 1;
    env.cluster
        .update_spec(w.id, None, w.labels.clone(), &w.spec)
        .await
        .unwrap();
    let (status, body) = admin
        .post(
            "/flow-watches",
            json!({ "name": "late", "scope": { "labels": { "n": "x" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .patch("/flow-watches/w0", json!({ "until": now() + DAY }), None)
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "flow_watch_limit"),
        "{body}"
    );
}

/// 권한: viewer(내장, `network.flows` 없음)는 403·빈 목록, operator는 된다. `network.flows` 없는 토큰 403. 폴더 a에만
/// operator인 사용자는 폴더 a·그 VM만 관측하고 보며(b는 404), 루트 범위 관측은 보이지 않는다.
#[tokio::test]
async fn network_flows_is_required_per_vm() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (a, b) = setup(&env, &admin).await;
    let (status, body) = admin
        .post(
            "/flow-watches",
            json!({ "name": "all-lan", "scope": { "labels": { CLUSTER: "y" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let viewer = env.user("viewer", "viewer").await;
    let (status, body) = viewer
        .post("/flow-watches", json!({ "scope": { "folder": a } }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, list) = viewer.get("/flow-watches").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(names(&list).is_empty(), "{list}");
    assert_eq!(
        viewer.get("/flow-watches/all-lan").await.0,
        StatusCode::NOT_FOUND
    );

    let operator = env.user("operator", "operator").await;
    let (status, body) = operator
        .post(
            "/flow-watches",
            json!({ "name": "op", "scope": { "folder": b } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        names(&operator.get("/flow-watches").await.1),
        ["all-lan", "op"]
    );

    // network.flows 없는 토큰
    let (status, token) = admin
        .post(
            "/tokens",
            json!({ "name": "nf", "scope": { "privileges": ["system.read", "network.config"], "targets": [{ "type": "root" }] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{token}");
    let nf = token_client(&env, &token);
    let (status, body) = nf
        .post("/flow-watches", json!({ "scope": { "folder": a } }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(nf.delete("/flow-watches/op").await.0, StatusCode::NOT_FOUND);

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
    // watch 사건도 목록처럼: 폴더 b의 관측은 오지 않고 폴더 a의 관측이 온다.
    let since = alice.get("/flow-watches").await.1["revision"]
        .as_u64()
        .unwrap();
    let mut ws = watch(&alice, &format!("/watch?kinds=flow-watch&since={since}")).await;
    let (status, body) = admin
        .post(
            "/flow-watches",
            json!({ "name": "hidden", "scope": { "folder": b } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = alice
        .post(
            "/flow-watches",
            json!({ "name": "mine", "scope": { "folder": a } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let ev = next_event(&mut ws).await;
    assert_eq!(
        (&ev["kind"], &ev["resource"]["name"]),
        (&json!("flow-watch"), &json!("mine")),
        "{ev}"
    );
    let a2 = vm_id(&admin, "a2").await;
    let (status, body) = alice
        .post(
            "/flow-watches",
            json!({ "name": "one", "scope": { "vms": [a2] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let b1 = vm_id(&admin, "b1").await;
    let (status, body) = alice
        .post("/flow-watches", json!({ "scope": { "vms": [b1] } }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = alice
        .post("/flow-watches", json!({ "scope": { "folder": b } }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // 레이블 범위가 폴더 밖 VM(r1)을 덮으면 그 VM에서 막힌다.
    let (status, body) = alice
        .post(
            "/flow-watches",
            json!({ "scope": { "labels": { CLUSTER: "y" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(names(&alice.get("/flow-watches").await.1), ["mine", "one"]);
    assert_eq!(alice.get("/flow-watches/op").await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        alice.delete("/flow-watches/all-lan").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        alice.delete("/flow-watches/one").await.0,
        StatusCode::NO_CONTENT
    );
}

/// 울타리 토큰(계획 88): 울타리 안 VM의 `vms`·울타리 레이블을 담은 `labels`만, 폴더 범위·울타리 밖 VM은 403
/// `fence_violation`. 만든 관측에 울타리 레이블이 붙고 울타리 밖 관측은 바꾸지 못한다.
#[tokio::test]
async fn a_fenced_token_watches_only_inside_its_fence() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (a, _) = setup(&env, &admin).await;
    let (status, body) = admin
        .post(
            "/flow-watches",
            json!({ "name": "free", "scope": { "folder": a } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, token) = admin
        .post(
            "/tokens",
            json!({
                "name": "fenced",
                "expires_at": now() + DAY,
                "scope": {
                    "privileges": ["system.read", "network.flows"],
                    "targets": [{ "type": "root" }],
                    "fence": { CLUSTER: "x" },
                },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{token}");
    let fenced = token_client(&env, &token);
    let a1 = vm_id(&admin, "a1").await;
    let r1 = vm_id(&admin, "r1").await;
    let violation = |s: StatusCode, b: &Value| {
        assert_eq!(
            (s, code(b)),
            (StatusCode::FORBIDDEN, "fence_violation"),
            "{b}"
        );
    };
    let (s, b) = fenced
        .post("/flow-watches", json!({ "scope": { "vms": [r1] } }))
        .await;
    violation(s, &b);
    let (s, b) = fenced
        .post("/flow-watches", json!({ "scope": { "folder": a } }))
        .await;
    violation(s, &b);
    let (s, b) = fenced
        .post(
            "/flow-watches",
            json!({ "scope": { "labels": { "role": "web" } } }),
        )
        .await;
    violation(s, &b);
    let (s, b) = fenced.delete("/flow-watches/free").await;
    violation(s, &b);

    let (s, b) = fenced
        .post(
            "/flow-watches",
            json!({ "name": "in", "scope": { "vms": [a1] } }),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    assert_eq!(b["labels"][CLUSTER], "x", "{b}");
    let (s, b) = fenced
        .post(
            "/flow-watches",
            json!({ "scope": { "labels": { CLUSTER: "x" } } }),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    let (s, b) = fenced
        .patch("/flow-watches/in", json!({ "note": "k8s" }), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        fenced.delete("/flow-watches/in").await.0,
        StatusCode::NO_CONTENT
    );
}

/// 섞인 판(어느 노드가 `flow-observe`를 모름): 만들기·늘리기·지우기와 `network.flows`를 담은 역할은 409
/// `cluster_upgrading`. 읽기는 된다.
#[tokio::test]
async fn mixed_version_clusters_refuse_flow_watches() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (a, _) = setup(&env, &admin).await;
    let (status, body) = admin
        .post(
            "/flow-watches",
            json!({ "name": "w", "scope": { "folder": a } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != FLOW_OBSERVE);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let upgrading = |s: StatusCode, b: &Value| {
        assert_eq!(
            (s, code(b)),
            (StatusCode::CONFLICT, "cluster_upgrading"),
            "{b}"
        );
    };
    let (s, b) = admin
        .post("/flow-watches", json!({ "scope": { "folder": a } }))
        .await;
    upgrading(s, &b);
    let (s, b) = admin
        .patch("/flow-watches/w", json!({ "note": "x" }), None)
        .await;
    upgrading(s, &b);
    let (s, b) = admin.delete("/flow-watches/w").await;
    upgrading(s, &b);
    let (s, b) = admin
        .post(
            "/access-roles",
            json!({ "name": "flows", "privileges": ["network.flows"] }),
        )
        .await;
    upgrading(s, &b);
    assert_eq!(admin.get("/flow-watches/w").await.0, StatusCode::OK);
}

/// 리더 정리: 상태를 다시 셈하고(폴더에 새로 든 VM), 끝난 관측은 `expired`, 끝난 지 7일 지난 것은 지운다.
#[tokio::test]
async fn the_janitor_keeps_flow_watch_status() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (a, b) = setup(&env, &admin).await;
    for (name, folder) in [("live", &a), ("ended", &a), ("old", &b)] {
        let (status, body) = admin
            .post(
                "/flow-watches",
                json!({ "name": name, "scope": { "folder": folder } }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    for (name, until) in [("ended", now() - 1), ("old", now() - EXPIRED_KEEP_SECS - 1)] {
        let mut w = env
            .cluster
            .get_by_name::<FlowWatchSpec>(name)
            .unwrap()
            .unwrap();
        w.spec.until = until;
        env.cluster
            .update_spec(w.id, None, w.labels.clone(), &w.spec)
            .await
            .unwrap();
    }
    // b1이 폴더 a로 옮겨 온다(저장소에서 바로 — 관측은 늘 다시 셈한다).
    let mut b1 = env
        .cluster
        .get_by_name::<orbivisor_types::vm::VmSpec>("b1")
        .unwrap()
        .unwrap();
    b1.spec.folder = Some(a.parse().unwrap());
    env.cluster
        .update_spec(b1.id, None, b1.labels.clone(), &b1.spec)
        .await
        .unwrap();
    let janitor = ClusterJanitor::spawn(
        env.state.clone(),
        ClusterJanitorConfig {
            tick: Duration::from_millis(50),
            ..ClusterJanitorConfig::default()
        },
    );
    let deadline = Instant::now() + WAIT;
    loop {
        let live = env
            .cluster
            .get_by_name::<FlowWatchSpec>("live")
            .unwrap()
            .unwrap();
        let ended = env
            .cluster
            .get_by_name::<FlowWatchSpec>("ended")
            .unwrap()
            .unwrap();
        let old = env.cluster.get_by_name::<FlowWatchSpec>("old").unwrap();
        if live.status.nics == 4 && ended.status.expired && old.is_none() {
            assert!(!live.status.expired);
            break;
        }
        assert!(Instant::now() < deadline, "{live:?} {ended:?} {old:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    janitor.shutdown().await;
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
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("no message")
            .unwrap()
            .unwrap();
        if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
}
