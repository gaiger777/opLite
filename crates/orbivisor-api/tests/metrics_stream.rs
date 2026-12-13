//! 지표를 watch 연결에 싣기(계획 100-3): `metrics=true` 연결의 `metrics-subscribe`, 이 노드 저장소 방송의 `metrics` 메시지,
//! 없거나 읽을 수 없는 대상·상한의 `metrics-denied`, 밀어 주지 않는 소스는 묻기로, `metrics=true`가 없으면 구독을 모른다.

mod common;

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Client, Env, login_at, vm_request};
use futures_util::{SinkExt, StreamExt};
use orbivisor_api::AppState;
use orbivisor_peer::{MetricsReply, MetricsSource, MetricsTick};
use orbivisor_types::metrics::{MetricsQuery, MetricsScope, NodeSample, NodeSeries, VmSample};
use orbivisor_types::vm::{VmPhase, VmSpec};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use uuid::Uuid;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(client: &Client, path: &str) -> Socket {
    let url = format!("{}/api/v1{path}", client.base.replace("http://", "ws://"));
    let mut req = url.into_client_request().unwrap();
    let token = client.token.as_ref().unwrap();
    req.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    tokio_tungstenite::connect_async(req).await.unwrap().0
}

/// 하트비트가 아닌 다음 메시지(`wait` 안에 없으면 `None`)
async fn next_json(ws: &mut Socket, wait: Duration) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next()).await.ok()?;
        if let Message::Text(text) = msg.unwrap().unwrap() {
            return Some(serde_json::from_str(&text).unwrap());
        }
    }
}

async fn subscribe(ws: &mut Socket, targets: Value) {
    let msg = json!({ "type": "metrics-subscribe", "targets": targets });
    ws.send(Message::text(msg.to_string())).await.unwrap();
}

fn node_sample(t: i64) -> NodeSample {
    serde_json::from_value(json!({ "t": t, "cpu": 12.5 })).unwrap()
}

fn vm_sample(t: i64) -> VmSample {
    serde_json::from_value(json!({ "t": t, "cpu": 50.0 })).unwrap()
}

/// 틱을 방송하는 지표
struct Ticking {
    ticks: broadcast::Sender<Arc<MetricsTick>>,
}

impl MetricsSource for Ticking {
    fn read(&self, _: &MetricsQuery) -> MetricsReply {
        MetricsReply {
            node: None,
            vms: vec![],
        }
    }

    fn subscribe(&self) -> Option<broadcast::Receiver<Arc<MetricsTick>>> {
        Some(self.ticks.subscribe())
    }
}

/// 밀어 주지 않는 지표: 물을 때마다 노드 점 하나가 늘어난다(`t` 1000, 2000, …). 받은 조건을 적는다.
#[derive(Default)]
struct Growing {
    last: AtomicI64,
    queries: Mutex<Vec<MetricsQuery>>,
}

impl MetricsSource for Growing {
    fn read(&self, q: &MetricsQuery) -> MetricsReply {
        self.queries.lock().unwrap().push(q.clone());
        let last = self.last.fetch_add(1_000, Ordering::SeqCst) + 1_000;
        let samples = (1..=last / 1_000)
            .map(|i| i * 1_000)
            .filter(|t| q.since.is_none_or(|since| *t > since))
            .map(node_sample)
            .collect();
        MetricsReply {
            node: matches!(q.scope, MetricsScope::Nodes).then(|| NodeSeries {
                node: Uuid::nil(),
                samples,
            }),
            vms: vec![],
        }
    }
}

/// 같은 노드의 API를 지표 소스 `source`로 하나 더 띄우고 그 주소를 돌려준다.
async fn serve(env: &Env, source: Arc<dyn MetricsSource>) -> String {
    let hv: Arc<dyn orbivisor_driver::Hypervisor> = env.hv.clone();
    let mut state = AppState::new(
        env.cluster.clone(),
        env.node,
        hv,
        env.dir.path().join("uploads2"),
    );
    state.metrics = Some(source);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = orbivisor_api::router(Arc::new(state));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

/// 이 노드에서 도는 것으로 적힌 VM `name`
async fn running_vm(env: &Env, admin: &Client, name: &str) -> Uuid {
    admin.post("/vms", vm_request(name)).await;
    let vm = env.cluster.get_by_name::<VmSpec>(name).unwrap().unwrap();
    let mut status = vm.status.clone();
    status.phase = VmPhase::Running;
    status.node = Some(env.node);
    env.cluster
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();
    vm.id
}

async fn revision(client: &Client) -> u64 {
    client.get("/vms").await.1["revision"].as_u64().unwrap()
}

#[tokio::test]
async fn subscribed_metrics_ride_the_watch_connection() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let web = running_vm(&env, &admin, "web").await;
    let db = running_vm(&env, &admin, "db").await;
    let ticks = broadcast::channel(4).0;
    let base = serve(
        &env,
        Arc::new(Ticking {
            ticks: ticks.clone(),
        }),
    )
    .await;
    env.user("vera", "viewer").await;
    let viewer = login_at(&base, "vera", "password-1").await;
    let since = revision(&viewer).await;
    let mut ws = connect(
        &viewer,
        &format!("/watch?kinds=vm&since={since}&metrics=true"),
    )
    .await;

    let ghost = Uuid::now_v7();
    subscribe(
        &mut ws,
        json!([
            { "kind": "node", "id": env.node },
            { "kind": "vm", "id": web },
            { "kind": "vm", "id": ghost },
        ]),
    )
    .await;
    // 없는 VM은 읽을 수 없는 것과 같게 거절한다.
    let denied = next_json(&mut ws, Duration::from_secs(10)).await.unwrap();
    assert_eq!(
        denied,
        json!({
            "type": "metrics-denied",
            "reason": "forbidden",
            "targets": [{ "kind": "vm", "id": ghost }],
        })
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while ticks.receiver_count() == 0 {
        assert!(std::time::Instant::now() < deadline, "never subscribed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    ticks
        .send(Arc::new(MetricsTick {
            at: 5_000,
            node: Some(node_sample(5_000)),
            vms: vec![(web, vm_sample(5_000)), (db, vm_sample(5_000))],
        }))
        .unwrap();
    let mut got = Vec::new();
    for _ in 0..2 {
        got.push(next_json(&mut ws, Duration::from_secs(10)).await.unwrap());
    }
    got.sort_by_key(|m| m["kind"].as_str().unwrap().to_string());
    assert_eq!(got[0]["type"], "metrics");
    assert_eq!(got[0]["kind"], "node");
    assert_eq!(got[0]["id"], json!(env.node));
    assert_eq!(got[0]["at"], 5_000);
    assert_eq!(got[0]["sample"]["cpu"], 12.5);
    // 차트가 기록 열 끝에 더하는 값(기록 칸 이름)
    assert_eq!(got[0]["values"]["cpu"], 12.5);
    assert_eq!(got[0]["values"]["mem_used"], Value::Null);
    assert_eq!(got[1]["kind"], "vm");
    assert_eq!(got[1]["id"], json!(web));
    assert_eq!(got[1]["sample"]["t"], 5_000);
    assert_eq!(got[1]["values"]["cpu"], 50.0);
    assert!(got[1]["values"].get("mem_rss").is_some(), "{}", got[1]);
    // 구독하지 않은 VM(`db`)은 오지 않는다.
    assert_eq!(next_json(&mut ws, Duration::from_millis(500)).await, None);

    // 빈 목록은 끊기: 이 노드 흐름이 닫힌다.
    subscribe(&mut ws, json!([])).await;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while ticks.receiver_count() > 0 {
        assert!(std::time::Instant::now() < deadline, "never unsubscribed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 상한을 넘은 대상은 `limit`으로 돌려준다.
    let many: Vec<Value> = (0..65)
        .map(|i| {
            if i == 64 {
                json!({ "kind": "vm", "id": db })
            } else {
                json!({ "kind": "vm", "id": Uuid::now_v7() })
            }
        })
        .collect();
    subscribe(&mut ws, Value::Array(many)).await;
    let mut reasons = Vec::new();
    for _ in 0..2 {
        let m = next_json(&mut ws, Duration::from_secs(10)).await.unwrap();
        assert_eq!(m["type"], "metrics-denied", "{m}");
        reasons.push((m["reason"].clone(), m["targets"].as_array().unwrap().len()));
    }
    assert_eq!(reasons, [(json!("forbidden"), 64), (json!("limit"), 1)]);
}

#[tokio::test]
async fn a_user_without_rights_is_denied_and_watch_ignores_subscriptions_without_the_flag() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let web = running_vm(&env, &admin, "web").await;
    let ticks = broadcast::channel(4).0;
    let base = serve(&env, Arc::new(Ticking { ticks })).await;
    // 역할이 없는 사용자는 노드도 VM도 읽지 못한다.
    env.user("nobody", "none").await;
    let nobody = login_at(&base, "nobody", "password-1").await;
    let since = revision(&nobody).await;
    let mut ws = connect(
        &nobody,
        &format!("/watch?kinds=vm&since={since}&metrics=true"),
    )
    .await;
    let targets = json!([{ "kind": "node", "id": env.node }, { "kind": "vm", "id": web }]);
    subscribe(&mut ws, targets.clone()).await;
    let denied = next_json(&mut ws, Duration::from_secs(10)).await.unwrap();
    assert_eq!(denied["reason"], "forbidden");
    assert_eq!(denied["targets"], targets);

    // `metrics=true`가 없는 연결은 구독 메시지를 버린다.
    env.user("vera", "viewer").await;
    let viewer = login_at(&base, "vera", "password-1").await;
    let since = revision(&viewer).await;
    let mut ws = connect(&viewer, &format!("/watch?kinds=vm&since={since}")).await;
    subscribe(&mut ws, json!([{ "kind": "vm", "id": Uuid::now_v7() }])).await;
    assert_eq!(next_json(&mut ws, Duration::from_millis(500)).await, None);
}

#[tokio::test]
async fn a_source_that_does_not_push_is_polled() {
    let env = Env::start().await;
    let source = Arc::new(Growing::default());
    let base = serve(&env, source.clone()).await;
    env.user("vera", "viewer").await;
    let viewer = login_at(&base, "vera", "password-1").await;
    let since = revision(&viewer).await;
    let mut ws = connect(
        &viewer,
        &format!("/watch?kinds=vm&since={since}&metrics=true"),
    )
    .await;
    subscribe(&mut ws, json!([{ "kind": "node", "id": env.node }])).await;
    // 처음 물음은 자리만 잡고(점 1000), 5초 뒤 물음의 새 점(2000)만 온다.
    let m = next_json(&mut ws, Duration::from_secs(10)).await.unwrap();
    assert_eq!(m["type"], "metrics", "{m}");
    assert_eq!(m["kind"], "node");
    assert_eq!(m["at"], 2_000);
    let queries = source.queries.lock().unwrap().clone();
    assert_eq!(queries[0].since, None);
    assert_eq!(queries[1].since, Some(1_000));
}

#[tokio::test]
async fn many_connections_share_one_stream_per_node() {
    let env = Env::start().await;
    let ticks = broadcast::channel(4).0;
    let base = serve(
        &env,
        Arc::new(Ticking {
            ticks: ticks.clone(),
        }),
    )
    .await;
    env.user("vera", "viewer").await;
    let viewer = login_at(&base, "vera", "password-1").await;
    let since = revision(&viewer).await;
    let mut sockets = Vec::new();
    for _ in 0..50 {
        let mut ws = connect(
            &viewer,
            &format!("/watch?kinds=vm&since={since}&metrics=true"),
        )
        .await;
        subscribe(&mut ws, json!([{ "kind": "node", "id": env.node }])).await;
        sockets.push(ws);
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while ticks.receiver_count() == 0 {
        assert!(std::time::Instant::now() < deadline, "never subscribed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // 구독은 연결마다 따로 처리되므로 모두 받을 때까지 틱을 보낸다. 연결 50개가 모두 받지만 노드 흐름은 하나다.
    let sender = ticks.clone();
    let pump = tokio::spawn(async move {
        let mut at = 0;
        loop {
            at += 5_000;
            let _ = sender.send(Arc::new(MetricsTick {
                at,
                node: Some(node_sample(at)),
                vms: vec![],
            }));
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    for ws in &mut sockets {
        let m = next_json(ws, Duration::from_secs(10)).await.unwrap();
        assert_eq!(m["type"], "metrics", "{m}");
    }
    pump.abort();
    assert_eq!(ticks.receiver_count(), 1);
    // 모두 닫으면 흐름도 닫힌다.
    drop(sockets);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while ticks.receiver_count() > 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the stream stayed open"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
