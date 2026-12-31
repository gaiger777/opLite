//! 경보 규칙·알림 대상 API와 경보 엔진(계획 60 §8·§9). 엔진은 손으로 맞추는 시계(`ManualClock`)와 짧은 tick으로 돌리고,
//! 알림은 127.0.0.1의 시험 HTTP 수신기(webhook)와 시험 SMTP 서버로 받는다.

mod common;

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode as AxumStatus, Uri};
use common::{Env, WAIT};
use orbivisor_api::{
    AlertBook, AlertEngine, AlertEngineConfig, AppState, HaManager, HaManagerConfig, SenderConfig,
};
use orbivisor_driver::Hypervisor;
use orbivisor_peer::{HistoryError, MetricsReply, MetricsSource};
use orbivisor_types::alert::RESOLVE_AFTER_MS;
use orbivisor_types::clock::{Clock, ManualClock};
use orbivisor_types::forecast::DAY_MS;
use orbivisor_types::metrics::{Cf, HistoryQuery, HistoryReply, HistoryScope, Tier};
use orbivisor_types::metrics::{MetricsQuery, MetricsScope, NodeSample, NodeSeries};
use orbivisor_types::metrics_math::bucket_window;
use orbivisor_types::node::{
    ALERT_SAFETY, CAPACITY_FORECAST, FEATURES, Fencing, NOTIFICATIONS, NodeHa, NodeSpec, NodeStatus,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{TaskOp, TaskSpec, TaskState, TaskStatus};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

const T0: i64 = 1_700_000_000_000;

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{:?}", got.1);
    assert_eq!(got.1["code"], code, "{:?}", got.1);
}

// ---- 시험 webhook 수신기 ----

#[derive(Debug, Clone)]
struct Hit {
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl Hit {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

#[derive(Clone)]
struct Hook {
    base: String,
    hits: Arc<Mutex<Vec<Hit>>>,
    /// 이만큼은 500으로 답한다.
    fail: Arc<AtomicUsize>,
}

/// 0보다 크면 하나 줄이고 true다(`fetch_update`는 새 툴체인에서 deprecated이고 `try_update`는 옛 툴체인에 없다).
fn take_one(n: &AtomicUsize) -> bool {
    let mut cur = n.load(Ordering::SeqCst);
    while cur > 0 {
        match n.compare_exchange(cur, cur - 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(now) => cur = now,
        }
    }
    false
}

impl Hook {
    async fn start() -> Self {
        let hits: Arc<Mutex<Vec<Hit>>> = Arc::default();
        let fail: Arc<AtomicUsize> = Arc::default();
        let (h, f) = (hits.clone(), fail.clone());
        let app = axum::Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
            let (h, f) = (h.clone(), f.clone());
            async move {
                if take_one(&f) {
                    return AxumStatus::INTERNAL_SERVER_ERROR;
                }
                h.lock().unwrap().push(Hit {
                    path: uri.path().to_string(),
                    headers: headers
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string()))
                        .collect(),
                    body: body.to_vec(),
                });
                AxumStatus::OK
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { base, hits, fail }
    }

    fn hits(&self) -> Vec<Hit> {
        self.hits.lock().unwrap().clone()
    }

    async fn wait(&self, n: usize) -> Vec<Hit> {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let hits = self.hits();
            if hits.len() >= n {
                return hits;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "expected {n} notifications, got {hits:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

// ---- 가짜 지표 ----

#[derive(Default)]
struct FakeMetrics {
    node: Mutex<Option<NodeSample>>,
}

impl FakeMetrics {
    fn cpu(&self, t: i64, cpu: f32) {
        let mut values = [None; 9];
        values[0] = Some(cpu);
        *self.node.lock().unwrap() = Some(NodeSample::from_values(t, &values));
    }

    /// CPU(%)와 메모리 사용률(%, 전체 1000 MiB)
    fn cpu_mem(&self, t: i64, cpu: f32, mem_percent: f32) {
        let mut values = [None; 9];
        values[0] = Some(cpu);
        values[1] = Some(mem_percent * 10.0);
        values[2] = Some(1000.0);
        *self.node.lock().unwrap() = Some(NodeSample::from_values(t, &values));
    }
}

impl MetricsSource for FakeMetrics {
    fn read(&self, q: &MetricsQuery) -> MetricsReply {
        let node = match q.scope {
            MetricsScope::Nodes => {
                let s = self.node.lock().unwrap().clone();
                Some(NodeSeries {
                    node: Uuid::nil(),
                    samples: s
                        .into_iter()
                        .filter(|s| q.since.is_none_or(|since| s.t > since))
                        .collect(),
                })
            }
            _ => None,
        };
        MetricsReply { node, vms: vec![] }
    }

    /// 용량 예측(계획 81 `capacity_runway`)용 기록: 풀 사용이 1000 MiB 가운데 500에서 하루 10씩 는다. 노드·수요 기록은 없다
    /// (자료 모자람).
    fn history(&self, q: &HistoryQuery) -> Result<HistoryReply, HistoryError> {
        let tier = Tier::Hour6;
        let (first, count) = bucket_window(tier, q.from, q.until);
        let start = first * tier.step_ms();
        let column = |f: &dyn Fn(f32) -> f32| {
            // 아직 끝나지 않은 마지막 칸은 모른다.
            let col: Vec<Option<f32>> = (0..count)
                .map(|k| {
                    let day = ((start + k as i64 * tier.step_ms() - q.from) / DAY_MS) as f32;
                    (k + 1 < count).then(|| f(day))
                })
                .collect();
            Cf {
                avg: col.clone(),
                max: col,
                min: vec![],
            }
        };
        let columns = match q.scope {
            HistoryScope::Pool { .. } => BTreeMap::from([
                ("pool_used".to_string(), column(&|d| 500.0 + 10.0 * d)),
                ("pool_total".to_string(), column(&|_| 1000.0)),
            ]),
            _ => BTreeMap::new(),
        };
        Ok(HistoryReply {
            tier,
            step_ms: tier.step_ms(),
            start,
            columns,
            stats: BTreeMap::new(),
            pct: BTreeMap::new(),
            covered_from: None,
            top: vec![],
            host_mem_mib: None,
            lb_members: vec![],
            lb_proxies: vec![],
        })
    }
}

// ---- 엔진 ----

struct Rig {
    env: Env,
    hook: Hook,
    clock: Arc<ManualClock>,
    metrics: Arc<FakeMetrics>,
    /// 장부 디렉터리
    dir: TempDir,
    book: AlertBook,
    /// 엔진이 기본 안전 규칙을 깐다(계획 79 — 다른 시험은 규칙 목록을 그대로 보려고 끈다).
    install_defaults: bool,
}

impl Rig {
    async fn start() -> Self {
        let dir = TempDir::new().unwrap();
        let book = AlertBook::open(dir.path().join("alerts"), "node1").unwrap();
        let metrics = Arc::new(FakeMetrics::default());
        let (b, m) = (book.clone(), metrics.clone());
        let env = Env::start_with_state(move |s| {
            s.alerts = Some(b);
            s.metrics = Some(m);
        })
        .await;
        Self {
            env,
            hook: Hook::start().await,
            clock: Arc::new(ManualClock::new(T0)),
            metrics,
            dir,
            book,
            install_defaults: false,
        }
    }

    /// `book`을 장부로 쓰는 엔진(API 서버와 따로 둔 상태)
    fn engine_with(&self, book: AlertBook, sender: SenderConfig) -> AlertEngine {
        self.engine_on(self.engine_state(book), sender)
    }

    /// 엔진의 상태(API 서버와 따로)
    fn engine_state(&self, book: AlertBook) -> Arc<AppState> {
        let hv: Arc<dyn Hypervisor> = self.env.hv.clone();
        let mut state = AppState::new(
            self.env.cluster.clone(),
            self.env.node,
            hv,
            self.env.dir.path().join("uploads"),
        );
        state.alerts = Some(book);
        state.metrics = Some(self.metrics.clone());
        Arc::new(state)
    }

    fn engine_on(&self, state: Arc<AppState>, sender: SenderConfig) -> AlertEngine {
        let config = AlertEngineConfig {
            tick: Duration::from_millis(20),
            resolve_after_ms: RESOLVE_AFTER_MS,
            clock: self.clock.clone(),
            sender,
            install_defaults: self.install_defaults,
        };
        AlertEngine::spawn(state, config)
    }

    fn engine(&self) -> AlertEngine {
        self.engine_with(self.book.clone(), fast_sender())
    }

    async fn target(&self, name: &str, format: &str) {
        let (status, body) = self
            .env
            .admin()
            .await
            .post(
                "/notification-targets",
                json!({"name": name, "target": {"kind": "webhook", "url": format!("{}/{name}", self.hook.base), "format": format}}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    async fn rule(&self, name: &str, spec: Value) {
        let (status, body) = self
            .env
            .admin()
            .await
            .post("/alert-rules", json!({"name": name, "spec": spec}))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    /// 시계를 `ms` 옮기고 그 시각의 CPU 점을 넣는다.
    fn step(&self, ms: i64, cpu: f32) {
        self.clock.advance(ms);
        self.metrics.cpu(self.clock.now_ms(), cpu);
    }

    /// 시계를 `ms` 옮기고 그 시각의 CPU·메모리 점을 넣는다.
    fn step_mem(&self, ms: i64, cpu: f32, mem_percent: f32) {
        self.clock.advance(ms);
        self.metrics.cpu_mem(self.clock.now_ms(), cpu, mem_percent);
    }

    async fn alerts(&self) -> Value {
        let (status, body) = self.env.admin().await.get("/alerts").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// `/alerts`가 `pred`를 만족할 때까지 기다린다.
    async fn wait_alerts(&self, pred: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let a = self.alerts().await;
            if pred(&a) {
                return a;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "alerts never matched: {a}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

fn fast_sender() -> SenderConfig {
    SenderConfig {
        timeout: Duration::from_secs(5),
        retries: vec![Duration::from_millis(50)],
        ..SenderConfig::default()
    }
}

/// 엔진이 여러 번 돌 시간
async fn settle() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

fn state_of(a: &Value) -> Vec<String> {
    a["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["state"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_metric_alert_goes_pending_firing_repeats_and_resolves() {
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    rig.rule(
        "cpu-hot",
        json!({"condition": {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90},
               "for_secs": 60, "repeat_secs": 600, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    rig.metrics.cpu(T0, 95.0);
    let engine = rig.engine();

    // 지속 시간 전에는 pending이고 알리지 않는다.
    let a = rig.wait_alerts(|a| state_of(a) == ["pending"]).await;
    assert_eq!(a["alerts"][0]["rule_name"], "cpu-hot");
    assert_eq!(a["alerts"][0]["severity"], "critical");
    assert_eq!(a["alerts"][0]["threshold"], 90.0);
    assert_eq!(a["alerts"][0]["subject"]["name"], "node1");
    assert_eq!(a["unreachable"], json!([]));
    assert_eq!(a["unsupported"], json!([]));
    rig.step(30_000, 96.0);
    settle().await;
    assert!(rig.hook.hits().is_empty());

    // 60초가 지나면 firing으로 알린다.
    rig.step(31_000, 97.0);
    let hits = rig.hook.wait(1).await;
    let v = hits[0].json();
    assert_eq!(hits[0].path, "/ops");
    assert_eq!(v["state"], "firing");
    assert_eq!(v["rule"], "cpu-hot");
    assert_eq!(v["severity"], "critical");
    assert_eq!(v["value"], 97.0);
    assert_eq!(v["threshold"], 90.0);
    assert_eq!(v["since"], T0);
    assert_eq!(v["subject"]["kind"], "node");
    rig.wait_alerts(|a| state_of(a) == ["firing"]).await;

    // `repeat_secs`(600초) 전에는 다시 보내지 않고, 지나면 다시 보낸다.
    rig.step(300_000, 98.0);
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1);
    rig.step(301_000, 98.0);
    let hits = rig.hook.wait(2).await;
    assert_eq!(hits[1].json()["state"], "firing");

    // 거짓이 되어도 60초 동안은 firing으로 남고(깜박임 막기), 지나면 해제를 알린다.
    rig.step(1_000, 50.0);
    rig.wait_alerts(|a| a["alerts"][0]["clear_since"].is_i64())
        .await;
    rig.step(30_000, 50.0);
    settle().await;
    assert_eq!(rig.hook.hits().len(), 2);
    rig.step(31_000, 40.0);
    let hits = rig.hook.wait(3).await;
    let v = hits[2].json();
    assert_eq!(v["state"], "resolved");
    assert_eq!(v["value"], 50.0);
    rig.wait_alerts(|a| a["alerts"] == json!([])).await;

    // 보낸 기록: 새 것부터
    let (status, body) = rig
        .env
        .admin()
        .await
        .get(&format!(
            "/alerts/history?since=0&until={}",
            T0 + 86_400_000
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let states: Vec<&str> = body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["resolved", "firing", "firing"]);
    assert_eq!(body["records"][0]["node"], "node1");
    assert_eq!(body["records"][0]["target"], "ops");
    assert_eq!(body["records"][0]["rule"], "cpu-hot");
    assert_eq!(body["records"][0]["ok"], true);
    assert_eq!(body["truncated"], false);
    let (_, body) = rig
        .env
        .admin()
        .await
        .get(&format!(
            "/alerts/history?since=0&until={}&limit=1",
            T0 + 86_400_000
        ))
        .await;
    assert_eq!(body["records"].as_array().unwrap().len(), 1);
    assert_eq!(body["truncated"], true);
    engine.shutdown().await;
}

/// 다시 시작한 엔진은 장부 파일에서 활성 경보와 보낸 이벤트를 되살려 같은 알림을 다시 보내지 않는다.
#[tokio::test]
async fn a_restart_does_not_resend() {
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    rig.rule(
        "cpu-hot",
        json!({"condition": {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90},
               "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "task-failed",
        json!({"condition": {"kind": "task_failed"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    rig.metrics.cpu(T0, 95.0);
    let engine = rig.engine();
    rig.hook.wait(1).await;
    let task = failed_task(&rig.env, TaskOp::VmStart).await;
    let hits = rig.hook.wait(2).await;
    let event = hits[1].json();
    assert_eq!(event["state"], "event");
    assert_eq!(event["rule"], "task-failed");
    assert_eq!(event["subject"]["kind"], "task");
    assert_eq!(event["subject"]["id"], task.to_string());
    assert!(
        event["detail"].as_str().unwrap().contains("disk on fire"),
        "{event}"
    );
    settle().await;
    engine.shutdown().await;

    // 처리한 리비전을 그 Task 앞으로 되돌려 다시 시작하면 그 Task를 다시 보지만 보내지 않는다.
    let path = rig.dir.path().join("alerts/state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["active"][0]["state"], "firing");
    let task_rev = rig
        .env
        .cluster
        .get::<TaskSpec>(task)
        .unwrap()
        .unwrap()
        .revision;
    state["revision"] = json!(task_rev - 1);
    std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    let reopened = AlertBook::open(rig.dir.path().join("alerts"), "node1").unwrap();
    let engine = rig.engine_with(reopened, fast_sender());
    rig.step(5_000, 96.0);
    settle().await;
    rig.step(5_000, 97.0);
    settle().await;
    assert_eq!(rig.hook.hits().len(), 2, "{:?}", rig.hook.hits());
    engine.shutdown().await;
}

async fn failed_task(env: &Env, op: TaskOp) -> Uuid {
    let mut task: Resource<TaskSpec, TaskStatus> = Resource::new(
        format!("t-{}", Uuid::now_v7()),
        TaskSpec {
            op,
            target: Uuid::now_v7(),
            node: env.node,
        },
    );
    task.status = TaskStatus {
        state: TaskState::Failed,
        error: Some("disk on fire".into()),
        progress: None,
        ..Default::default()
    };
    env.cluster.create(&task).await.unwrap();
    task.id
}

/// 이름이 `name`인 Node 리소스를 클러스터 멤버로 두지 않고 만든다.
async fn add_node(env: &Env, name: &str, status: NodeStatus) -> Uuid {
    let mut r: Resource<NodeSpec, NodeStatus> = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    r.status = status;
    env.cluster.create(&r).await.unwrap();
    r.id
}

/// 리더 경보(`node_offline`)는 Raft에 상태를 두므로 새 리더(메모리가 빈 다른 엔진)가 이어받아 다시 보내지 않는다.
#[tokio::test]
async fn a_leader_change_does_not_resend_leader_alerts() {
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let down = add_node(
        &rig.env,
        "node2",
        NodeStatus {
            online: false,
            features: vec![NOTIFICATIONS.into()],
            ..NodeStatus::default()
        },
    )
    .await;
    rig.rule(
        "node-down",
        json!({"condition": {"kind": "node_offline"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.starts_with("*[Orbivisor test] FIRING critical: node-down on node2*"),
        "{text}"
    );
    let admin = rig.env.admin().await;
    let (_, rule) = admin.get("/alert-rules/node-down").await;
    assert_eq!(rule["status"]["active"][0]["state"], "firing");
    assert_eq!(
        rule["status"]["active"][0]["subject"]["id"],
        down.to_string()
    );
    // 리더 경보도 `/alerts`에 보인다(node2는 꺼져 있어 묻지 않는다).
    let a = rig.alerts().await;
    assert_eq!(a["alerts"][0]["rule_name"], "node-down");
    assert_eq!(a["unreachable"], json!(["node2"]));
    engine.shutdown().await;

    let other = rig.engine_with(AlertBook::memory("node1"), fast_sender());
    settle().await;
    rig.step(20_000, 1.0);
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1);

    // 다시 켜지면 60초 뒤 새 리더가 해제를 알린다.
    let mut node = rig.env.cluster.get::<NodeSpec>(down).unwrap().unwrap();
    node.status.online = true;
    rig.env
        .cluster
        .update_status::<NodeSpec>(down, &node.status)
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/node-down").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    rig.step(RESOLVE_AFTER_MS + 1_000, 1.0);
    let hits = rig.hook.wait(2).await;
    assert!(
        hits[1].json()["text"]
            .as_str()
            .unwrap()
            .contains("RESOLVED critical: node-down on node2")
    );
    let (_, rule) = admin.get("/alert-rules/node-down").await;
    assert!(rule["status"].get("active").is_none(), "{rule}");
    other.shutdown().await;
}

/// 대상마다 분당 상한을 넘는 알림은 보내지 않고 모았다가 "N건 더" 알림 하나로 알린다. 실패한 보내기는 다시 한다.
#[tokio::test]
async fn sends_are_retried_and_rate_limited() {
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    rig.rule(
        "task-failed",
        json!({"condition": {"kind": "task_failed", "ops": ["vm-start"]}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let sender = SenderConfig {
        per_window: 2,
        // 바쁜 기계에서도 뒤의 넷이 처음 것과 같은 창에 들게 넉넉히 둔다(500ms면 가끔 새 창이 열렸다).
        window: Duration::from_secs(5),
        ..fast_sender()
    };
    let engine = rig.engine_with(rig.book.clone(), sender);
    settle().await;
    // 처음 보내기는 실패하고 50ms 뒤 다시 한다.
    rig.hook.fail.store(1, Ordering::SeqCst);
    failed_task(&rig.env, TaskOp::VmStart).await;
    rig.hook.wait(1).await;
    // 거르기에 맞지 않는 Task는 알리지 않는다.
    failed_task(&rig.env, TaskOp::VmStop).await;
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1);
    for _ in 0..4 {
        failed_task(&rig.env, TaskOp::VmStart).await;
    }
    // 창(5초)에 둘까지: 처음 것과 하나 더, 그다음 창에 "N건 더"
    let hits = rig.hook.wait(3).await;
    let last = hits.last().unwrap().json();
    assert_eq!(last["state"], "firing");
    assert!(
        last["detail"]
            .as_str()
            .unwrap()
            .contains("3 more notifications were held back"),
        "{last}"
    );
    settle().await;
    assert_eq!(rig.hook.hits().len(), 3);
    engine.shutdown().await;
}

// ---- 대상 API ----

fn target_body(name: &str, target: Value) -> Value {
    json!({"name": name, "target": target})
}

#[tokio::test]
async fn targets_are_admin_only_and_never_show_secrets() {
    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    let url = format!("{}/hook/SECRETPATH?key=SECRETQUERY", rig.hook.base);
    let (status, body) = admin
        .post(
            "/notification-targets",
            target_body(
                "ntfy",
                json!({"kind": "webhook", "url": url, "format": "ntfy", "token": "SECRETTOKEN",
                       "headers": {"X-Api-Key": "SECRETHEADER"}}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let port = rig.hook.base.rsplit(':').next().unwrap();
    assert_eq!(body["target"]["url"], format!("http://127.0.0.1:{port}/…"));
    assert_eq!(body["target"]["has_token"], true);
    assert_eq!(body["target"]["header_names"], json!(["X-Api-Key"]));
    assert_eq!(body["enabled"], true);
    let (status, body) = admin
        .post(
            "/notification-targets",
            target_body(
                "mail",
                json!({"kind": "smtp", "host": "127.0.0.1", "port": 2525, "tls": "none",
                       "user": "ops", "password": "SECRETPASSWORD", "from": "o@example.com", "to": ["a@example.com"]}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["target"]["has_password"], true);
    let (status, list) = admin.get("/notification-targets").await;
    assert_eq!(status, StatusCode::OK);
    let (_, one) = admin.get("/notification-targets/ntfy").await;
    for text in [list.to_string(), one.to_string(), body.to_string()] {
        for secret in [
            "SECRETPATH",
            "SECRETQUERY",
            "SECRETTOKEN",
            "SECRETHEADER",
            "SECRETPASSWORD",
        ] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }

    // viewer·operator는 대상을 읽지도 쓰지도 못한다. 규칙은 모두 읽고 admin만 쓴다.
    for role in ["viewer", "operator"] {
        let user = rig.env.user(&format!("u-{role}"), role).await;
        assert_eq!(
            user.get("/notification-targets").await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            user.get("/notification-targets/ntfy").await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            user.post("/notification-targets/ntfy/test", json!({}))
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(user.get("/alert-rules").await.0, StatusCode::OK);
        assert_eq!(user.get("/alerts").await.0, StatusCode::OK);
        assert_eq!(user.get("/alerts/history").await.0, StatusCode::OK);
        let got = user
            .post(
                "/alert-rules",
                json!({"name": "x", "spec": {"condition": {"kind": "vm_failed"}, "severity": "info", "targets": ["ntfy"]}}),
            )
            .await;
        assert_eq!(got.0, StatusCode::FORBIDDEN);
    }

    // 바꾸기: 줄인 URL·빈 헤더 값·빠진 토큰은 저장된 비밀을 지킨다. 시험 보내기로 확인한다.
    let (status, body) = admin
        .put(
            "/notification-targets/ntfy",
            json!({"target": {"kind": "webhook", "url": format!("http://127.0.0.1:{port}/…"), "format": "ntfy",
                              "headers": {"X-Api-Key": ""}}}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["target"]["has_token"], true);
    let (status, body) = admin
        .post("/notification-targets/ntfy/test", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"ok": true}));
    let hit = rig.hook.wait(1).await.remove(0);
    assert_eq!(hit.path, "/hook/SECRETPATH");
    assert_eq!(hit.headers["x-api-key"], "SECRETHEADER");
    assert_eq!(hit.headers["authorization"], "Bearer SECRETTOKEN");
    assert!(
        hit.headers["title"].starts_with("[Orbivisor test] TEST:"),
        "{hit:?}"
    );
    // 보낸 기록: admin이 아닌 사용자에게는 대상 이름과 오류 문구를 보이지 않는다(리뷰 1 #9).
    let (_, history) = admin.get("/alerts/history?since=0").await;
    assert_eq!(history["records"][0]["target"], "ntfy", "{history}");
    let viewer = rig.env.user("u-history", "viewer").await;
    let (status, history) = viewer.get("/alerts/history?since=0").await;
    assert_eq!(status, StatusCode::OK);
    let records = history["records"].as_array().unwrap();
    assert!(!records.is_empty(), "{history}");
    for r in records {
        assert!(r.get("target").is_none() && r.get("error").is_none(), "{r}");
    }
    // 다른 호스트나 같은 호스트의 다른 경로로 바꾸면 비밀을 다시 줘야 한다(리뷰 1 #8).
    for url in [
        "http://localhost:9/x".to_string(),
        format!("http://127.0.0.1:{port}/hook/OTHERPATH"),
    ] {
        let got = admin
            .put(
                "/notification-targets/ntfy",
                json!({"target": {"kind": "webhook", "url": url, "format": "ntfy"}}),
                None,
            )
            .await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
        assert!(
            got.1["message"].as_str().unwrap().contains("token"),
            "{:?}",
            got.1
        );
    }
    let got = admin
        .put(
            "/notification-targets/mail",
            json!({"target": {"kind": "smtp", "host": "mail.example.com", "port": 2525, "tls": "none",
                              "user": "ops", "from": "o@example.com", "to": ["a@example.com"]}}),
            None,
        )
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    // TLS 방식만 바꿔도 비밀번호를 다시 줘야 한다(리뷰 1 #4).
    let got = admin
        .put(
            "/notification-targets/mail",
            json!({"target": {"kind": "smtp", "host": "127.0.0.1", "port": 2525, "tls": "starttls",
                              "user": "ops", "from": "o@example.com", "to": ["a@example.com"]}}),
            None,
        )
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    assert!(
        got.1["message"].as_str().unwrap().contains("tls"),
        "{:?}",
        got.1
    );
    // 이름은 바꾸지 못한다.
    let got = admin
        .put(
            "/notification-targets/mail",
            json!({"name": "other", "target": {"kind": "smtp", "host": "127.0.0.1", "port": 2525, "tls": "none",
                              "from": "o@example.com", "to": ["a@example.com"]}}),
            None,
        )
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");

    // 규칙이 쓰는 대상은 지우지 못한다. 없는 대상은 규칙에 넣지 못한다.
    let got = admin
        .post(
            "/alert-rules",
            json!({"name": "r", "spec": {"condition": {"kind": "vm_failed"}, "severity": "info", "targets": ["nope"]}}),
        )
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    let got = admin
        .post(
            "/alert-rules",
            json!({"name": "r", "spec": {"condition": {"kind": "vm_failed"}, "severity": "info", "targets": ["ntfy"]}}),
        )
        .await;
    assert_eq!(got.0, StatusCode::CREATED, "{:?}", got.1);
    let got = admin.delete("/notification-targets/ntfy").await;
    assert_error(&got, StatusCode::CONFLICT, "in_use");
    assert_eq!(
        admin.delete("/alert-rules/r").await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        admin.delete("/notification-targets/ntfy").await.0,
        StatusCode::NO_CONTENT
    );

    // 감사 로그에는 설명만 있고 비밀은 없다.
    rig.env.audit_written().await;
    let (_, audit) = admin
        .get(&format!("/audit?since=0&until={}", u64::MAX / 2))
        .await;
    let details: Vec<String> = audit["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["detail"].as_str().map(str::to_string))
        .collect();
    for want in [
        "notification-target create ntfy",
        "notification-target update ntfy",
        "notification-target test ntfy",
        "notification-target delete ntfy",
        "alert-rule create r",
        "alert-rule delete r",
    ] {
        assert!(
            details.iter().any(|d| d == want),
            "{want} not in {details:?}"
        );
    }
    let log = std::fs::read_to_string(rig.env.dir.path().join("audit/audit.log")).unwrap();
    // 보낸 기록에도 비밀이 없다.
    let history = std::fs::read_to_string(rig.dir.path().join("alerts/history.log")).unwrap();
    for text in [log, history, audit.to_string()] {
        for secret in [
            "SECRETPATH",
            "SECRETTOKEN",
            "SECRETHEADER",
            "SECRETPASSWORD",
        ] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }
}

/// 시험 보내기는 다섯 webhook 형식의 본문과 헤더로 보내고, 실패는 줄인 URL만 담은 오류로 돌려준다.
#[tokio::test]
async fn test_sends_reach_the_webhook_in_each_format() {
    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    for format in ["json", "slack", "teams", "ntfy", "gotify"] {
        let mut target = json!({"kind": "webhook", "url": format!("{}/{format}", rig.hook.base), "format": format});
        if matches!(format, "ntfy" | "gotify") {
            target["token"] = json!("tok");
        }
        let (status, body) = admin
            .post("/notification-targets", target_body(format, target))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (status, body) = admin
            .post(&format!("/notification-targets/{format}/test"), json!({}))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["ok"], true, "{body}");
    }
    let hits = rig.hook.wait(5).await;
    let by = |p: &str| {
        hits.iter()
            .find(|h| h.path == format!("/{p}"))
            .unwrap()
            .clone()
    };
    let json_hit = by("json");
    assert_eq!(json_hit.headers["content-type"], "application/json");
    let v = json_hit.json();
    assert_eq!(v["version"], 1);
    assert_eq!(v["state"], "test");
    assert_eq!(v["cluster"], "test");
    assert_eq!(v["severity"], "info");
    assert_eq!(v["rule"], Value::Null);
    assert!(
        by("slack").json()["text"]
            .as_str()
            .unwrap()
            .contains("TEST")
    );
    assert_eq!(
        by("teams").json()["attachments"][0]["content"]["type"],
        "AdaptiveCard"
    );
    let ntfy = by("ntfy");
    assert!(ntfy.headers["content-type"].starts_with("text/plain"));
    assert_eq!(ntfy.headers["authorization"], "Bearer tok");
    assert_eq!(ntfy.headers["priority"], "3");
    assert_eq!(ntfy.headers["tags"], "test_tube");
    let gotify = by("gotify");
    assert_eq!(gotify.headers["x-gotify-key"], "tok");
    assert_eq!(gotify.json()["priority"], 2);

    // 닿지 않는 대상
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let (status, _) = admin
        .post(
            "/notification-targets",
            target_body(
                "dead",
                json!({"kind": "webhook", "url": format!("http://127.0.0.1:{port}/SECRET")}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = admin
        .post("/notification-targets/dead/test", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], false);
    let error = body["error"].as_str().unwrap();
    assert!(
        error.starts_with(&format!("http://127.0.0.1:{port}/…")),
        "{error}"
    );
    assert!(!error.contains("SECRET"), "{error}");

    // 시험 보내기도 보낸 기록에 남는다.
    let (_, body) = admin.get("/alerts/history").await;
    let records = body["records"].as_array().unwrap();
    assert_eq!(records.len(), 6);
    assert!(records.iter().all(|r| r["state"] == "test"));
    assert_eq!(records[0]["target"], "dead");
    assert_eq!(records[0]["ok"], false);
}

/// 시험 SMTP 서버: 대화를 적고 메일을 받는다.
async fn fake_smtp() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let lines: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = lines.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let seen = seen.clone();
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut r = BufReader::new(r);
                w.write_all(b"220 fake ESMTP\r\n").await.unwrap();
                let mut data = false;
                let mut line = String::new();
                loop {
                    line.clear();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    seen.lock().unwrap().push(line.trim_end().to_string());
                    if data {
                        if line == ".\r\n" {
                            data = false;
                            w.write_all(b"250 queued\r\n").await.unwrap();
                        }
                        continue;
                    }
                    let upper = line.to_ascii_uppercase();
                    let reply: &[u8] = if upper.starts_with("EHLO") {
                        b"250-fake\r\n250 AUTH PLAIN LOGIN\r\n"
                    } else if upper.starts_with("AUTH") {
                        b"235 ok\r\n"
                    } else if upper.starts_with("DATA") {
                        data = true;
                        b"354 go\r\n"
                    } else if upper.starts_with("QUIT") {
                        w.write_all(b"221 bye\r\n").await.unwrap();
                        return;
                    } else {
                        b"250 ok\r\n"
                    };
                    w.write_all(reply).await.unwrap();
                }
            });
        }
    });
    (port, lines)
}

#[tokio::test]
async fn test_sends_reach_an_smtp_server() {
    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    let (port, lines) = fake_smtp().await;
    let (status, body) = admin
        .post(
            "/notification-targets",
            target_body(
                "mail",
                json!({"kind": "smtp", "host": "127.0.0.1", "port": port, "tls": "none",
                       "user": "ops", "password": "pw", "from": "orbivisor@example.com",
                       "to": ["a@example.com", "b@example.com"]}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .post("/notification-targets/mail/test", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"ok": true}));
    let lines = lines.lock().unwrap().clone();
    assert!(lines.iter().any(|l| l.starts_with("AUTH ")), "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|l| l == "MAIL FROM:<orbivisor@example.com>"),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l == "RCPT TO:<b@example.com>"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Subject: [Orbivisor test] TEST:")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("test notification for target mail")),
        "{lines:?}"
    );
}

/// 쓰기는 모든 노드가 `notifications`를 알 때만 받는다. 읽기는 옛 노드를 `unsupported`로 보인다.
#[tokio::test]
async fn writes_wait_for_every_node_to_know_notifications() {
    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    add_node(
        &rig.env,
        "old",
        NodeStatus {
            online: true,
            ..NodeStatus::default()
        },
    )
    .await;
    // 기능 검사가 검증보다 먼저다.
    let got = admin
        .post(
            "/alert-rules",
            json!({"name": "r", "spec": {"condition": {"kind": "vm_failed"}, "severity": "info", "targets": []}}),
        )
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    let got = admin
        .post(
            "/notification-targets",
            target_body(
                "t2",
                json!({"kind": "webhook", "url": "http://127.0.0.1:1/"}),
            ),
        )
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    let a = rig.alerts().await;
    assert_eq!(a["unsupported"], json!(["old"]));
    let (_, h) = admin.get("/alerts/history").await;
    assert_eq!(h["unsupported"], json!(["old"]));
    // 나쁜 값
    let got = admin.get("/alerts/history?limit=0").await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    let got = admin.get("/alerts/history?since=yesterday").await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
}

#[tokio::test]
async fn rules_are_validated() {
    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    for spec in [
        // 이벤트 조건은 지속 시간이 없다.
        json!({"condition": {"kind": "task_failed"}, "for_secs": 10, "severity": "info", "targets": ["ops"]}),
        // 대상이 너무 많다(대상 없음은 화면에만 울리는 규칙 — 계획 79).
        json!({"condition": {"kind": "vm_failed"}, "severity": "info",
               "targets": (0..17).map(|i| format!("t{i}")).collect::<Vec<_>>()}),
        // 모르는 칸
        json!({"condition": {"kind": "vm_failed"}, "severity": "info", "targets": ["ops"], "bogus": 1}),
    ] {
        let got = admin
            .post("/alert-rules", json!({"name": "r", "spec": spec}))
            .await;
        assert_eq!(got.0, StatusCode::BAD_REQUEST, "{:?}", got.1);
    }
    rig.rule(
        "pool-full",
        json!({"condition": {"kind": "pool_usage", "percent": 85}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let (status, body) = admin
        .put(
            "/alert-rules/pool-full",
            json!({"spec": {"condition": {"kind": "pool_usage", "percent": 90}, "severity": "critical", "targets": ["ops"], "enabled": false}}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["enabled"], false);
    assert_eq!(body["spec"]["condition"]["percent"], 90.0);
    let (_, list) = admin.get("/alert-rules").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
}

/// 로컬 풀 사용률 경보는 그 노드가 평가하고, 유지 보수에 들어간 노드의 노드 지표 경보는 알림 없이 뺀다.
#[tokio::test]
async fn pool_usage_and_maintenance() {
    use orbivisor_types::node::PoolState;
    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    let (status, pool) = admin
        .post(
            "/storage-pools",
            json!({ "name": "local", "spec": { "backend": { "kind": "dir", "path": "/srv/pool" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{pool}");
    common::set_pool_state(
        &rig.env.cluster,
        rig.env.node,
        "local",
        PoolState {
            ready: true,
            total_bytes: 100 << 30,
            available_bytes: 10 << 30,
            ..Default::default()
        },
    )
    .await;
    rig.rule(
        "pool-full",
        json!({"condition": {"kind": "pool_usage", "percent": 85}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "cpu-hot",
        json!({"condition": {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90},
               "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    rig.metrics.cpu(T0, 99.0);
    let engine = rig.engine();
    let hits = rig.hook.wait(2).await;
    let pool_hit = hits
        .iter()
        .map(Hit::json)
        .find(|v| v["rule"] == "pool-full")
        .unwrap();
    assert_eq!(pool_hit["subject"]["kind"], "pool");
    assert_eq!(pool_hit["subject"]["name"], "local");
    assert_eq!(pool_hit["value"], 90.0);
    assert_eq!(pool_hit["threshold"], 85.0);
    let a = rig
        .wait_alerts(|a| a["alerts"].as_array().unwrap().len() == 2)
        .await;
    // 심각도 높은 것 먼저
    assert_eq!(a["alerts"][0]["rule_name"], "cpu-hot");

    // 유지 보수: 노드 지표 경보는 알림 없이 빠지고 풀 경보는 남는다.
    let mut node = rig
        .env
        .cluster
        .get::<NodeSpec>(rig.env.node)
        .unwrap()
        .unwrap();
    node.spec.maintenance = true;
    rig.env
        .cluster
        .update_spec(rig.env.node, None, node.labels.clone(), &node.spec)
        .await
        .unwrap();
    let a = rig
        .wait_alerts(|a| a["alerts"].as_array().unwrap().len() == 1)
        .await;
    assert_eq!(a["alerts"][0]["rule_name"], "pool-full");
    rig.step(5_000, 99.0);
    settle().await;
    assert_eq!(rig.hook.hits().len(), 2);

    // 규칙을 끄면 그 경보도 알림 없이 빠진다.
    let (status, body) = admin
        .put(
            "/alert-rules/pool-full",
            json!({"spec": {"condition": {"kind": "pool_usage", "percent": 85}, "severity": "warning",
                            "targets": ["ops"], "enabled": false}}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    rig.wait_alerts(|a| a["alerts"] == json!([])).await;
    settle().await;
    assert_eq!(rig.hook.hits().len(), 2);
    engine.shutdown().await;
}

/// SDN 경보(계획 67 §11): "SDN 경보 켜기"가 권하는 열두 규칙을 만들고(다시 부르면 그대로 둠), 리더 엔진이 chassis 꺼짐을
/// `for_secs` 뒤 알리고(까닭 문구), OvnSync 관찰의 게이트웨이 주인이 바뀌면 넘김 이벤트를 한 번 보낸다(같은 임기의 앞
/// 관찰과 견줌). 다른 임기의 관찰은 쓰지 않는다. chassis가 돌아오면 해제한다.
#[tokio::test]
async fn sdn_alerts_fire_from_node_state_and_observations() {
    use orbivisor_types::alert::sdn::SdnObservations;
    use orbivisor_types::node::FEATURES;
    use orbivisor_types::router::RouterSpec;
    use orbivisor_types::sdn::{
        CentralHealth, ChassisState, NodeSdn, RaftRole, SDN_NAME, SdnCentral, SdnPhase, SdnSpec,
        SdnStatus,
    };

    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    let admin = rig.env.admin().await;
    let (status, body) = admin
        .post("/alert-rules/sdn-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["created"].as_array().unwrap().len(), 12, "{body}");
    let (_, again) = admin
        .post("/alert-rules/sdn-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(again["created"], json!([]), "{again}");
    assert_eq!(again["existing"].as_array().unwrap().len(), 12, "{again}");
    let missing = admin
        .post("/alert-rules/sdn-defaults", json!({"targets": ["nobody"]}))
        .await;
    assert_error(&missing, StatusCode::BAD_REQUEST, "invalid_request");

    // SDN(중앙 = 이 노드)과 chassis가 꺼진 node2, 라우터 하나
    let mut sdn = Resource::new(SDN_NAME, SdnSpec::default());
    sdn.status = SdnStatus {
        phase: SdnPhase::Ready,
        centrals: vec![SdnCentral {
            node: rig.env.node,
            address: "127.0.0.1".parse().unwrap(),
        }],
        ..SdnStatus::default()
    };
    rig.env.cluster.create(&sdn).await.unwrap();
    // 이 노드는 건강한 중앙(정족수 경보가 뜨지 않게)
    let mut me = rig
        .env
        .cluster
        .get::<NodeSpec>(rig.env.node)
        .unwrap()
        .unwrap();
    me.status.sdn = Some(NodeSdn {
        chassis: ChassisState::Ready,
        central: Some(CentralHealth {
            nb: RaftRole::Leader,
            sb: RaftRole::Leader,
            northd_active: true,
        }),
        ..NodeSdn::default()
    });
    rig.env
        .cluster
        .update_status::<NodeSpec>(rig.env.node, &me.status)
        .await
        .unwrap();
    let node2 = add_node(
        &rig.env,
        "node2",
        NodeStatus {
            online: true,
            features: FEATURES.iter().map(|f| f.to_string()).collect(),
            sdn: Some(NodeSdn {
                chassis: ChassisState::Down,
                ..NodeSdn::default()
            }),
            ..NodeStatus::default()
        },
    )
    .await;
    let router: Resource<RouterSpec, orbivisor_types::router::RouterStatus> =
        Resource::new("r1", RouterSpec::default());
    rig.env.cluster.create(&router).await.unwrap();

    // 관찰을 나누는 OvnSync 설정을 단 엔진
    let ovn = orbivisor_api::OvnSyncConfig::new("t", orbivisor_api::OvnTransport::Tcp);
    let observations = ovn.observations.clone();
    let hv: Arc<dyn Hypervisor> = rig.env.hv.clone();
    let mut state = AppState::new(
        rig.env.cluster.clone(),
        rig.env.node,
        hv,
        rig.env.dir.path().join("uploads"),
    );
    state.alerts = Some(rig.book.clone());
    state.ovn = Some(ovn);
    let engine = AlertEngine::spawn(
        Arc::new(state),
        AlertEngineConfig {
            tick: Duration::from_millis(20),
            resolve_after_ms: RESOLVE_AFTER_MS,
            clock: rig.clock.clone(),
            sender: fast_sender(),
            install_defaults: false,
        },
    );
    // 60초 전에는 pending. 바쁜 기계에서는 엔진의 첫 평가가 늦을 수 있다.
    let mut rule = Value::Null;
    for _ in 0..200 {
        rule = admin.get("/alert-rules/sdn-chassis-down").await.1;
        if rule["status"]["active"][0]["state"] != Value::Null {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(rule["status"]["active"][0]["state"], "pending", "{rule}");
    assert_eq!(
        rule["status"]["active"][0]["subject"]["id"],
        node2.to_string()
    );
    assert!(rig.hook.hits().is_empty());
    rig.step(61_000, 1.0);
    let hits = rig.hook.wait(1).await;
    let fired = hits[0].json();
    assert_eq!(fired["rule"], "sdn-chassis-down", "{fired}");
    assert_eq!(fired["state"], "firing", "{fired}");
    assert_eq!(fired["subject"]["kind"], "node", "{fired}");
    assert!(
        fired["detail"]
            .as_str()
            .unwrap()
            .contains("OVN chassis node2 is down: ovn-controller is not running"),
        "{fired}"
    );

    // 게이트웨이 넘김: 다른 임기의 관찰은 쓰지 않고, 같은 임기의 두 관찰이 다르면 이벤트 하나
    let term = rig.env.cluster.leader_term().unwrap();
    let now = rig.clock.now_ms();
    let obs = |term: u64, at: i64, host: Uuid| SdnObservations {
        term,
        at: now + at,
        hosting: [(router.id, host.to_string())].into(),
        monitors: vec![],
    };
    observations.set(obs(term + 1, 1, rig.env.node));
    settle().await;
    observations.set(obs(term + 1, 2, node2));
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1);
    observations.set(obs(term, 3, rig.env.node));
    settle().await;
    observations.set(obs(term, 4, node2));
    let hits = rig.hook.wait(2).await;
    let moved = hits[1].json();
    assert_eq!(moved["rule"], "sdn-gateway-failover", "{moved}");
    assert_eq!(moved["subject"]["kind"], "router", "{moved}");
    assert_eq!(
        moved["detail"], "The gateway of router r1 moved from node1 to node2",
        "{moved}"
    );
    settle().await;
    assert_eq!(rig.hook.hits().len(), 2, "the failover was sent once");
    // 리뷰 2 m5: 주인이 없던 관찰을 지나 되돌아와도(node2 → 없음 → node1) 넘김으로 보고, 오가는 BFD(다시 node2 →
    // node1)는 `repeat_secs` 안에 한 번만 보낸다.
    let none = |at: i64| SdnObservations {
        term,
        at: now + at,
        hosting: Default::default(),
        monitors: vec![],
    };
    observations.set(none(5));
    settle().await;
    observations.set(obs(term, 6, rig.env.node));
    let hits = rig.hook.wait(3).await;
    assert_eq!(
        hits[2].json()["detail"],
        "The gateway of router r1 moved from node2 to node1"
    );
    for (at, host) in [(7, node2), (8, rig.env.node)] {
        observations.set(obs(term, at, host));
        settle().await;
    }
    assert_eq!(rig.hook.hits().len(), 3, "a flapping gateway is damped");

    // chassis가 돌아오면 60초 뒤 해제
    let mut n2 = rig.env.cluster.get::<NodeSpec>(node2).unwrap().unwrap();
    n2.status.sdn.as_mut().unwrap().chassis = ChassisState::Ready;
    rig.env
        .cluster
        .update_status::<NodeSpec>(node2, &n2.status)
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/sdn-chassis-down").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    rig.step(RESOLVE_AFTER_MS + 1_000, 1.0);
    let hits = rig.hook.wait(4).await;
    assert_eq!(hits[3].json()["state"], "resolved", "{:?}", hits[3].json());
    engine.shutdown().await;
}

/// 백업 경보 둘(계획 68 §10.5·§6): 검증이 실패한 저장소 백업마다 `backup_verify_failed`, 노드가 닿지 않는다고 보고한
/// 저장소마다 `backup_store_unavailable`. 다시 검증해 통과하거나 노드가 다시 닿으면 풀린다. 규칙은 API 스테이지 전이라
/// 클러스터에 바로 쓴다.
#[tokio::test]
async fn backup_verify_and_store_alerts_follow_backup_and_node_state() {
    use orbivisor_types::alert::AlertRuleSpec;
    use orbivisor_types::backup::{Backup, BackupSpec, BackupVerify, VerifyState};
    use orbivisor_types::backup_store::{BackupStoreSpec, NodeStoreState, StorePhase};

    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    for (name, kind) in [
        ("verify", "backup_verify_failed"),
        ("store", "backup_store_unavailable"),
    ] {
        let spec: AlertRuleSpec = serde_json::from_value(
            json!({"condition": {"kind": kind}, "severity": "critical", "targets": ["ops"]}),
        )
        .unwrap();
        rig.env
            .cluster
            .create(&Resource::new(name, spec))
            .await
            .unwrap();
    }
    let mut store: orbivisor_types::backup_store::BackupStore = Resource::new(
        "st",
        serde_json::from_value::<BackupStoreSpec>(json!({"backend": {"pool": "bk"}})).unwrap(),
    );
    store.status.phase = StorePhase::Ready;
    rig.env.cluster.create(&store).await.unwrap();
    let spec: BackupSpec = serde_json::from_value(json!({
        "vm": Uuid::now_v7(), "vm_name": "web", "store": "st",
        "vm_spec": {"cpu": {"cores": 1}, "memory_mib": 256, "machine": "virt"}
    }))
    .unwrap();
    let mut backup: Backup = Resource::new("web-1", spec);
    backup.status.phase = orbivisor_types::backup::BackupPhase::Ready;
    backup.status.verify = Some(BackupVerify {
        at: 1,
        state: VerifyState::Failed,
        bad_chunks: 2,
        error: None,
    });
    rig.env.cluster.create(&backup).await.unwrap();
    let mut me = rig
        .env
        .cluster
        .get::<NodeSpec>(rig.env.node)
        .unwrap()
        .unwrap();
    me.status.backup_stores = vec![NodeStoreState {
        store: store.id,
        ok: false,
        error: Some("connection refused".into()),
        checked_at: 1,
    }];
    rig.env
        .cluster
        .update_status::<NodeSpec>(rig.env.node, &me.status)
        .await
        .unwrap();
    let _engine = rig.engine();
    let hits = rig.hook.wait(2).await;
    let texts: Vec<String> = hits.iter().map(|h| h.json().to_string()).collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("web-1") && t.contains("2 bad chunks")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("connection refused")),
        "{texts:?}"
    );
    let active = |name: &str| {
        rig.env
            .cluster
            .get_by_name::<AlertRuleSpec>(name)
            .unwrap()
            .unwrap()
            .status
            .active
            .len()
    };
    assert_eq!((active("verify"), active("store")), (1, 1));
    // 다시 검증해 통과, 노드가 다시 닿음 → 풀림
    let b = rig
        .env
        .cluster
        .get::<BackupSpec>(backup.id)
        .unwrap()
        .unwrap();
    let mut status = b.status.clone();
    status.verify = Some(BackupVerify {
        at: 2,
        state: VerifyState::Ok,
        bad_chunks: 0,
        error: None,
    });
    rig.env
        .cluster
        .update_status::<BackupSpec>(backup.id, &status)
        .await
        .unwrap();
    let mut me = rig
        .env
        .cluster
        .get::<NodeSpec>(rig.env.node)
        .unwrap()
        .unwrap();
    me.status.backup_stores[0].ok = true;
    me.status.backup_stores[0].error = None;
    rig.env
        .cluster
        .update_status::<NodeSpec>(rig.env.node, &me.status)
        .await
        .unwrap();
    for _ in 0..200 {
        rig.clock.advance(RESOLVE_AFTER_MS + 1);
        if active("verify") == 0 && active("store") == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("backup alerts did not resolve");
}

/// 인증서 경보(계획 73 §11.6·§11.2): 노드가 내부 노드 인증서의 남은 날로 `certificate_expiring`을, 리더가 이어진 주문
/// 실패로 `certificate_renew_failed`를 알린다.
#[tokio::test]
async fn certificate_alerts_follow_expiry_and_renew_failures() {
    use orbivisor_types::acme::{Certificate, CertificateSpec};

    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    rig.rule(
        "expiring",
        json!({"condition": {"kind": "certificate_expiring", "days": 45}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "renewal",
        json!({"condition": {"kind": "certificate_renew_failed", "failures": 2}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    common::acme::seed_account(&rig.env.cluster, "le", "https://127.0.0.1:1/dir").await;
    let spec: CertificateSpec =
        serde_json::from_value(json!({ "account": "le", "names": ["api.example.com"],
        "scope": { "kind": "shared" }, "challenge": { "kind": "http01" } }))
        .unwrap();
    let mut cert: Certificate = Resource::new("api", spec);
    cert.status.failures = 3;
    cert.status.error = Some("the CA could not connect: refused".into());
    rig.env.cluster.create(&cert).await.unwrap();
    // 노드마다 인증서: 노드마다 센 실패 — 알림이 그 노드를 적는다(리뷰 1).
    let spec: CertificateSpec =
        serde_json::from_value(json!({ "account": "le", "names": ["{node}.example.com"],
        "challenge": { "kind": "http01" } }))
        .unwrap();
    let mut per: Certificate = Resource::new("per", spec);
    for _ in 0..2 {
        per.status.record_failure(
            Some(rig.env.node),
            "node1: no answer at port 80".into(),
            0,
            |_| 300,
        );
    }
    rig.env.cluster.create(&per).await.unwrap();
    // 30일 남은 내부 노드 인증서
    let (node_pem, _) = common::acme::TestCa::new("node CA").issue(&["node1"]);
    let hv: Arc<dyn Hypervisor> = rig.env.hv.clone();
    let mut state = AppState::new(
        rig.env.cluster.clone(),
        rig.env.node,
        hv,
        rig.env.dir.path().join("uploads"),
    );
    state.alerts = Some(rig.book.clone());
    state.acme.node_cert_pem = Some(node_pem);
    let _engine = AlertEngine::spawn(
        Arc::new(state),
        AlertEngineConfig {
            tick: Duration::from_millis(20),
            resolve_after_ms: RESOLVE_AFTER_MS,
            clock: rig.clock.clone(),
            sender: fast_sender(),
            install_defaults: false,
        },
    );
    let hits = rig.hook.wait(3).await;
    let texts: Vec<String> = hits.iter().map(|h| h.json().to_string()).collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("\"rule\":\"renewal\"") && t.contains("failed 3 ACME orders")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t.contains("on 1 node(s)")
                && t.contains("2 in a row: node1: no answer at port 80")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t.contains("\"rule\":\"expiring\"") && t.contains("node1")),
        "{texts:?}"
    );
}

/// 적용 묶음 드리프트 경보(계획 73 §12.5): 리더가 드리프트 보고에 객체가 있는 묶음마다 알린다(대상은 묶음).
#[tokio::test]
async fn apply_set_drift_alerts_name_the_set() {
    use orbivisor_types::apply_set::{ApplySet, ApplySetSpec, DriftItem, DriftReport, DriftState};

    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    rig.rule(
        "drift",
        json!({"condition": {"kind": "apply_set_drift"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let mut set: ApplySet = Resource::new("web", ApplySetSpec::default());
    set.status.drift = Some(DriftReport {
        checked_at: 1,
        revision: 1,
        items: vec![DriftItem {
            kind: orbivisor_types::resource::Kind::SecurityGroup,
            id: Uuid::now_v7(),
            name: "web-sg".into(),
            state: DriftState::Modified,
            paths: vec!["description".into()],
            by: None,
        }],
    });
    rig.env.cluster.create(&set).await.unwrap();
    let _engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json().to_string();
    assert!(text.contains("\"rule\":\"drift\""), "{text}");
    assert!(text.contains("Apply set web drifted: 1 object"), "{text}");
}

/// 링크 경보(계획 75 §3.4, 리뷰 1·2): 본딩 구성 포트 하나가 끊기면(본딩은 흐름) `bond_degraded`(warning) 하나만, 본딩이
/// 통째로 끊기면 본딩 이름으로 `node_link_down`(critical) 하나 — 새 알림이고, 저하 경보는 "해소"를 보내지 않고 그대로다.
/// 문구는 본딩과 구성 포트 상태, 영향(위 브리지·네트워크·VM). 역할 거르기(`uplink`는 쓰지 않는 포트를 보지 않음)와 포트
/// 글롭, 포트가 돌아오면 해제.
#[tokio::test]
async fn link_alerts_fire_per_port_with_the_impact_and_resolve() {
    use orbivisor_types::network::Network;
    use orbivisor_types::node::{FEATURES, NodeInterface};
    use orbivisor_types::vm::{Vm, VmPhase};

    let interfaces = |eno1_up: bool, eno2_up: bool| -> Vec<NodeInterface> {
        let st = |up: bool| if up { "up" } else { "down" };
        let bond = match (eno1_up, eno2_up) {
            (true, true) => "up",
            (false, false) => "down",
            _ => "degraded",
        };
        serde_json::from_value(json!([
            { "name": "eno1", "kind": "ethernet", "state": st(eno1_up), "carrier": eno1_up, "master": "bond0" },
            { "name": "eno2", "kind": "ethernet", "state": st(eno2_up), "carrier": eno2_up, "master": "bond0" },
            { "name": "bond0", "kind": "bond", "state": st(eno1_up || eno2_up), "carrier": eno1_up || eno2_up,
              "master": "vmbr0",
              "bond": { "mode": "active-backup", "state": bond,
                        "ports": [ { "name": "eno1", "state": st(eno1_up) }, { "name": "eno2", "state": st(eno2_up) } ] } },
            { "name": "vmbr0", "kind": "bridge", "state": "up", "carrier": true },
            { "name": "eno3", "kind": "ethernet", "state": "down", "carrier": false }
        ]))
        .unwrap()
    };
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    let svc01 = add_node(
        &rig.env,
        "svc01",
        NodeStatus {
            online: true,
            features: FEATURES.iter().map(|f| f.to_string()).collect(),
            interfaces: interfaces(true, false),
            ..NodeStatus::default()
        },
    )
    .await;
    let lan: Network = Resource::new(
        "lan",
        serde_json::from_value(json!({ "bridge": "vmbr0" })).unwrap(),
    );
    rig.env.cluster.create(&lan).await.unwrap();
    let mut spec = common::vm_request("web")["spec"].clone();
    spec["nics"] = json!([{ "network": "lan", "model": "virtio" }]);
    let mut vm: Vm = Resource::new("web", serde_json::from_value(spec).unwrap());
    vm.status.phase = VmPhase::Running;
    vm.status.node = Some(svc01);
    rig.env.cluster.create(&vm).await.unwrap();

    rig.rule(
        "uplinks",
        json!({"condition": {"kind": "node_link_down"}, "severity": "critical", "for_secs": 0, "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "bonds",
        json!({"condition": {"kind": "bond_degraded"}, "severity": "warning", "for_secs": 0, "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "spare",
        json!({"condition": {"kind": "node_link_down", "ports": "eno3", "role": "any"}, "severity": "info",
               "for_secs": 0, "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(2).await;
    settle().await;
    // 구성 포트 하나: 본딩 저하 하나뿐(critical 포트 경보는 없음)
    assert_eq!(rig.hook.hits().len(), 2, "{:?}", rig.hook.hits());
    let by_rule = |hits: &[Hit], rule: &str, state: &str| -> Value {
        hits.iter()
            .map(Hit::json)
            .find(|h| h["rule"] == rule && h["state"] == state)
            .unwrap_or_else(|| panic!("no {state} {rule} in {hits:?}"))
    };
    let bond = by_rule(&hits, "bonds", "firing");
    assert_eq!(
        bond["subject"],
        json!({ "kind": "node", "id": svc01, "name": "svc01", "node": "svc01", "port": "bond0",
                "map": "/cluster/map?focus=port:svc01/bond0" }),
        "{bond}"
    );
    assert_eq!(
        bond["detail"], "bond0 degraded on svc01 (eno2 down) — vmbr0, 1 network, 1 VM",
        "{bond}"
    );
    assert!(
        bond["title"]
            .as_str()
            .unwrap()
            .ends_with("bonds on svc01/bond0"),
        "{bond}"
    );
    // 쓰지 않는 포트는 `role: any`와 글롭으로만 본다(영향 없음).
    let spare = by_rule(&hits, "spare", "firing");
    assert_eq!(spare["subject"]["port"], "eno3", "{spare}");
    assert_eq!(spare["detail"], "eno3 down on svc01", "{spare}");

    // 본딩이 통째로 끊김: 본딩 이름으로 critical 하나(새 알림), 저하 경보는 풀리지 않는다(리뷰 2).
    let set = |eno1: bool, eno2: bool| {
        let env = &rig.env;
        async move {
            let mut n = env.cluster.get::<NodeSpec>(svc01).unwrap().unwrap();
            n.status.interfaces = interfaces(eno1, eno2);
            env.cluster
                .update_status::<NodeSpec>(svc01, &n.status)
                .await
                .unwrap();
        }
    };
    set(false, false).await;
    let hits = rig.hook.wait(3).await;
    let up = by_rule(&hits, "uplinks", "firing");
    assert_eq!(up["subject"]["port"], "bond0", "{up}");
    assert_eq!(up["severity"], "critical", "{up}");
    assert_eq!(
        up["detail"], "bond0 down on svc01 (eno1 down, eno2 down) — vmbr0, 1 network, 1 VM",
        "{up}"
    );
    settle().await;
    rig.step(RESOLVE_AFTER_MS + 1_000, 1.0);
    settle().await;
    let a = rig.alerts().await;
    assert!(
        a["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["clear_since"].is_null()),
        "{a}"
    );
    assert_eq!(rig.hook.hits().len(), 3, "{:?}", rig.hook.hits());
    // 경보 목록도 포트마다
    let a = rig.alerts().await;
    let mut ports: Vec<(String, String)> = a["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["rule_name"].as_str().unwrap_or_default().to_string(),
                a["subject"]["port"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    ports.sort();
    assert_eq!(ports.len(), 3, "{a}");

    // 모두 돌아오면 60초 뒤 두 경보가 풀린다(eno3는 그대로).
    set(true, true).await;
    rig.wait_alerts(|a| {
        a["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["clear_since"].is_i64())
            .count()
            == 2
    })
    .await;
    rig.step(RESOLVE_AFTER_MS + 1_000, 1.0);
    let hits = rig.hook.wait(5).await;
    for rule in ["uplinks", "bonds"] {
        by_rule(&hits, rule, "resolved");
    }
    settle().await;
    assert_eq!(rig.hook.hits().len(), 5, "{:?}", rig.hook.hits());
    let a = rig.alerts().await;
    assert_eq!(a["alerts"].as_array().unwrap().len(), 1, "{a}");
    assert_eq!(a["alerts"][0]["subject"]["port"], "eno3", "{a}");
    engine.shutdown().await;
}

/// 리뷰 1·2: 주소만 가진 NIC(스토리지·클러스터 링크망)도 기본 규칙이 본다. 노드가 기억하는 포트(`known_ports`)는 링크가
/// 끊겨 주소가 떨어져도, netdev가 사라져도 그 역할 그대로 장애다 — pending이 firing으로 이어지고 firing은 풀리지 않는다
/// (다시 나타나 살아 있으면 풀림). 오프라인 노드의 경보는 되풀이하지 않는다. 운영자가 잊으면(`forget-ports`) 풀린다.
#[tokio::test]
async fn link_alerts_hold_vanished_ports_and_stay_quiet_offline() {
    use orbivisor_types::node::{FEATURES, NodeInterface};
    use orbivisor_types::physical::KnownPort;

    // `addressed`: 주소가 붙어 있음(NM이 떼면 거짓)
    let storage = |present: bool, up: bool, addressed: bool| -> Vec<NodeInterface> {
        let st = if up { "up" } else { "down" };
        let mut list =
            vec![json!({ "name": "eno1", "kind": "ethernet", "state": "up", "carrier": true })];
        if present {
            let addresses: Vec<&str> = if addressed {
                vec!["10.10.0.11/24"]
            } else {
                vec![]
            };
            list.push(
                json!({ "name": "ens1f0", "kind": "ethernet", "state": st, "carrier": up,
                              "addresses": addresses }),
            );
        }
        serde_json::from_value(Value::Array(list)).unwrap()
    };
    let known = |missing: bool| -> Vec<KnownPort> {
        serde_json::from_value(
            json!([{ "name": "ens1f0", "kind": "ethernet", "role": "service",
            "addresses": ["10.10.0.11"], "missing": missing, "last_seen_ms": 1 }]),
        )
        .unwrap()
    };
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    let svc01 = add_node(
        &rig.env,
        "svc01",
        NodeStatus {
            online: true,
            features: FEATURES.iter().map(|f| f.to_string()).collect(),
            cluster_addresses: vec!["10.10.0.11:8007".into()],
            // 링크가 끊기자마자 주소가 떨어짐: 기억한 역할로 본다.
            interfaces: storage(true, false, false),
            known_ports: known(false),
            ..NodeStatus::default()
        },
    )
    .await;
    rig.rule(
        "uplinks",
        json!({"condition": {"kind": "node_link_down"}, "severity": "critical", "for_secs": 0,
               "repeat_secs": 60, "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let first = hits[0].json();
    assert_eq!(first["subject"]["port"], "ens1f0", "{first}");
    assert_eq!(
        first["detail"], "ens1f0 down on svc01 — cluster link",
        "{first}"
    );

    let set = |f: &dyn Fn(&mut NodeStatus)| {
        let mut n = rig.env.cluster.get::<NodeSpec>(svc01).unwrap().unwrap();
        f(&mut n.status);
        n.status
    };
    // 사라짐(노드가 missing으로 기억): 풀리지 않고(해제 시작 없음) 그대로
    let status = set(&|s| {
        s.interfaces = storage(false, false, false);
        s.known_ports = known(true);
    });
    rig.env
        .cluster
        .update_status::<NodeSpec>(svc01, &status)
        .await
        .unwrap();
    settle().await;
    rig.step(RESOLVE_AFTER_MS + 1_000, 1.0);
    settle().await;
    let a = rig.alerts().await;
    assert_eq!(a["alerts"].as_array().unwrap().len(), 1, "{a}");
    assert!(a["alerts"][0]["clear_since"].is_null(), "{a}");
    // 되풀이 때가 지나면 "사라짐"으로 다시 알린다.
    let hits = rig.hook.wait(2).await;
    assert_eq!(
        hits[1].json()["detail"],
        "ens1f0 missing on svc01 — cluster link"
    );

    // 오프라인: 그대로 두되 되풀이하지 않는다.
    let status = set(&|s| s.online = false);
    rig.env
        .cluster
        .update_status::<NodeSpec>(svc01, &status)
        .await
        .unwrap();
    settle().await;
    rig.step(120_000, 1.0);
    settle().await;
    assert_eq!(rig.hook.hits().len(), 2, "{:?}", rig.hook.hits());
    assert_eq!(rig.alerts().await["alerts"].as_array().unwrap().len(), 1);

    // 다시 켜졌는데 여전히 사라져 있음: 운영자가 잊으면(NIC를 뺌) 풀린다.
    let status = set(&|s| s.online = true);
    rig.env
        .cluster
        .update_status::<NodeSpec>(svc01, &status)
        .await
        .unwrap();
    let admin = rig.env.admin().await;
    let (st, node) = admin
        .post("/nodes/svc01/forget-ports", json!({ "ports": ["ens1f0"] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{node}");
    assert!(node["status"].get("known_ports").is_none(), "{node}");
    // 다시 잊으려 하면 기억에 없음
    let (st, body) = admin
        .post("/nodes/svc01/forget-ports", json!({ "ports": ["ens1f0"] }))
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND, "{body}");
    rig.wait_alerts(|a| a["alerts"][0]["clear_since"].is_i64())
        .await;
    rig.step(RESOLVE_AFTER_MS + 1_000, 1.0);
    let hits = rig.hook.wait(3).await;
    assert_eq!(hits[2].json()["state"], "resolved", "{:?}", hits[2].json());
    engine.shutdown().await;
}

/// 리뷰 2: pending 중에 포트가 사라져도(PCIe 장애로 carrier가 먼저 떨어지고 netdev가 없어짐) 기억 포트라 `for_secs` 뒤
/// firing이 된다.
#[tokio::test]
async fn a_port_that_vanishes_while_pending_still_fires() {
    use orbivisor_types::node::{FEATURES, NodeInterface};
    use orbivisor_types::physical::KnownPort;

    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    let list: Vec<NodeInterface> = serde_json::from_value(json!([
        { "name": "eno1", "kind": "ethernet", "state": "down", "carrier": false, "master": "vmbr0" },
        { "name": "vmbr0", "kind": "bridge", "state": "down", "carrier": false }
    ]))
    .unwrap();
    let known: Vec<KnownPort> =
        serde_json::from_value(json!([{ "name": "eno1", "kind": "ethernet",
        "role": "uplink", "bridges": ["vmbr0"], "last_seen_ms": 1 }]))
        .unwrap();
    let svc01 = add_node(
        &rig.env,
        "svc01",
        NodeStatus {
            online: true,
            features: FEATURES.iter().map(|f| f.to_string()).collect(),
            interfaces: list,
            known_ports: known.clone(),
            ..NodeStatus::default()
        },
    )
    .await;
    rig.rule(
        "uplinks",
        json!({"condition": {"kind": "node_link_down"}, "severity": "critical", "for_secs": 30,
               "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    rig.wait_alerts(|a| a["alerts"].as_array().is_some_and(|l| l.len() == 1))
        .await;
    let mut n = rig.env.cluster.get::<NodeSpec>(svc01).unwrap().unwrap();
    n.status.interfaces.retain(|i| i.name != "eno1");
    n.status.known_ports[0].missing = true;
    rig.env
        .cluster
        .update_status::<NodeSpec>(svc01, &n.status)
        .await
        .unwrap();
    settle().await;
    rig.step(31_000, 1.0);
    let hits = rig.hook.wait(1).await;
    let h = hits[0].json();
    assert_eq!(
        (h["state"].as_str(), h["detail"].as_str()),
        (Some("firing"), Some("eno1 missing on svc01 — vmbr0")),
        "{h}"
    );
    engine.shutdown().await;
}

/// 계획 78: 의심 백업 조건은 모든 노드가 `backup-suspicion`을 알 때만 받는다(옛 노드가 있으면 409).
#[tokio::test]
async fn suspicion_rules_wait_for_backup_suspicion() {
    let rig = Rig::start().await;
    let mut n = rig
        .env
        .cluster
        .get::<NodeSpec>(rig.env.node)
        .unwrap()
        .unwrap();
    n.status
        .features
        .retain(|f| f != orbivisor_types::node::BACKUP_SUSPICION);
    rig.env
        .cluster
        .update_status::<NodeSpec>(n.id, &n.status)
        .await
        .unwrap();
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    let got = admin
        .post(
            "/alert-rules",
            json!({"name": "suspect", "spec": {"condition": {"kind": "backup_suspicious"}, "severity": "critical", "targets": ["ops"]}}),
        )
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
}

/// 계획 78 §5.2: 오탐으로 표시하지 않은 의심 백업마다 `backup_suspicious`가 울리고(까닭을 자세히), `dismiss-suspicion`으로
/// 표시하면 풀린다. 판정은 저장소 백업 Task가 쓴다(`backup_suspicion.rs`) — 여기서는 상태를 바로 쓴다.
#[tokio::test]
async fn suspicious_backups_fire_until_dismissed() {
    use orbivisor_types::alert::AlertRuleSpec;
    use orbivisor_types::backup::{Backup, BackupPhase, BackupSpec};
    use orbivisor_types::backup_suspicion::Suspicion;

    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    rig.rule(
        "suspect",
        json!({"condition": {"kind": "backup_suspicious"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    let spec: BackupSpec = serde_json::from_value(json!({
        "vm": Uuid::now_v7(), "vm_name": "web", "store": "st",
        "vm_spec": {"cpu": {"cores": 1}, "memory_mib": 256, "machine": "virt"}
    }))
    .unwrap();
    let mut clean: Backup = Resource::new("web-1", spec.clone());
    clean.status.phase = BackupPhase::Ready;
    rig.env.cluster.create(&clean).await.unwrap();
    let mut backup: Backup = Resource::new("web-2", spec);
    backup.status.phase = BackupPhase::Ready;
    backup.status.suspicion = Some(Suspicion {
        at: 1,
        change: 0.62,
        ratio: 0.99,
        baseline_change: 0.03,
        baseline_ratio: 0.41,
        reason:
            "62% of the disk changed (usual 3%) and new data does not compress (0.99, usual 0.41)"
                .into(),
        dismissed_by: None,
        dismissed_at: None,
    });
    rig.env.cluster.create(&backup).await.unwrap();
    let _engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let fired = hits[0].json();
    assert_eq!(fired["state"], "firing", "{fired}");
    assert_eq!(fired["severity"], "critical", "{fired}");
    let text = fired.to_string();
    assert!(
        text.contains("web-2") && text.contains("62% of the disk changed"),
        "{text}"
    );
    let active = || {
        rig.env
            .cluster
            .get_by_name::<AlertRuleSpec>("suspect")
            .unwrap()
            .unwrap()
            .status
            .active
    };
    assert_eq!(active().len(), 1);
    assert_eq!(active()[0].subject.name, "web-2");
    let (status, got) = admin
        .post("/backups/web-2/actions/dismiss-suspicion", Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    for _ in 0..200 {
        rig.clock.advance(RESOLVE_AFTER_MS + 1);
        if active().is_empty() {
            let hits = rig.hook.wait(2).await;
            assert_eq!(hits[1].json()["state"], "resolved", "{:?}", hits[1].json());
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the suspicious backup alert did not resolve");
}

/// 계획 108 §6: `failed`로 끝난 복구 시험마다 `recovery_check_failed`가 울리고(후보마다 까닭), 시험을 지우면 풀린다.
/// 통과한 시험은 울리지 않는다. 시험은 리더의 실행기가 끝낸다(`recovery_checks.rs`) — 여기서는 상태를 바로 쓴다.
#[tokio::test]
async fn failed_recovery_checks_fire_until_deleted() {
    use orbivisor_types::alert::AlertRuleSpec;
    use orbivisor_types::recovery_check::{
        AttemptPhase, BootState, CheckAttempt, CheckState, RecoveryCheck, RecoveryCheckSpec,
    };

    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    rig.rule(
        "checks",
        json!({"condition": {"kind": "recovery_check_failed"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let check = |name: &str, state: CheckState| {
        let spec: RecoveryCheckSpec =
            serde_json::from_value(json!({ "backups": [Uuid::now_v7()], "pool": "local" }))
                .unwrap();
        let mut c: RecoveryCheck = Resource::new(name, spec);
        c.status.state = state;
        c.status.attempts = vec![CheckAttempt {
            backup: c.spec.backups[0],
            backup_name: "web-20261128-030000".into(),
            phase: AttemptPhase::Cleaned,
            result: Some(BootState::Failed),
            vm: Some("web-chk".into()),
            vm_id: None,
            networks: vec![],
            task: None,
            started_at: 1,
            booted_at: Some(2),
            finished_at: Some(3),
            guest: None,
            detail: "guest agent did not answer within 15m".into(),
            boot_recorded: true,
            decided_at: Some(3),
            level: None,
        }];
        c
    };
    rig.env
        .cluster
        .create(&check("web-ok", CheckState::Passed))
        .await
        .unwrap();
    rig.env
        .cluster
        .create(&check("web-bad", CheckState::Failed))
        .await
        .unwrap();
    let _engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let fired = hits[0].json();
    assert_eq!(fired["state"], "firing", "{fired}");
    let text = fired.to_string();
    assert!(
        text.contains("web-bad") && text.contains("guest agent did not answer within 15m"),
        "{text}"
    );
    let active = || {
        rig.env
            .cluster
            .get_by_name::<AlertRuleSpec>("checks")
            .unwrap()
            .unwrap()
            .status
            .active
    };
    assert_eq!(active().len(), 1);
    assert_eq!(active()[0].subject.name, "web-bad");
    let (status, body) = admin.delete("/recovery-checks/web-bad").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for _ in 0..200 {
        rig.clock.advance(RESOLVE_AFTER_MS + 1);
        if active().is_empty() {
            let hits = rig.hook.wait(2).await;
            assert_eq!(hits[1].json()["state"], "resolved", "{:?}", hits[1].json());
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the recovery check alert did not resolve");
}

/// 계획 202: 마지막 시험에 실패한 VM과 기한이 지난 VM이 일정마다 하나씩 울리고, 까닭을 적으며, 일정을 끄면 풀린다.
#[tokio::test]
async fn recovery_proofs_fire_for_failed_and_overdue_vms() {
    use orbivisor_types::alert::AlertRuleSpec;
    use orbivisor_types::recovery_check::CheckWait;
    use orbivisor_types::recovery_proof::{
        ProofOutcome, ProofResult, Proven, RecoveryProof, RecoveryProofSpec,
    };
    use orbivisor_types::vm::Vm;

    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    for (name, kind) in [
        ("failed", "recovery_proof_failed"),
        ("late", "recovery_proof_overdue"),
    ] {
        rig.rule(
            name,
            json!({"condition": {"kind": kind}, "severity": "warning", "targets": ["ops"]}),
        )
        .await;
    }
    let mut ids = vec![];
    for name in ["web", "new"] {
        let spec = serde_json::from_value(common::vm_request(name)["spec"].clone()).unwrap();
        let vm: Vm = Resource::new(name, spec);
        rig.env.cluster.create(&vm).await.unwrap();
        ids.push(vm.id);
    }
    let spec: RecoveryProofSpec = serde_json::from_value(
        json!({ "vms": { "all": true }, "schedule": { "at": "18:00" }, "pool": "local" }),
    )
    .unwrap();
    let mut proof: RecoveryProof = Resource::new("weekly", spec);
    let why = "the guest agent did not answer in 900 s";
    (proof.status.last).insert(ids[0], ProofOutcome::unchecked(ProofResult::Failed, 2, why));
    (proof.status.proven).insert(
        ids[0],
        Proven {
            at: 1,
            point_at: 1,
            level: CheckWait::Agent,
            secs: 60,
        },
    );
    rig.env.cluster.create(&proof).await.unwrap();
    let _engine = rig.engine();
    let hits = rig.hook.wait(2).await;
    for hit in &hits {
        let text = hit.json().to_string();
        assert!(text.contains("weekly") && text.contains(why), "{text}");
        assert!(!text.contains("- new"), "방금 만든 VM: {text}");
    }
    let active = |rule: &str| {
        (rig.env.cluster.get_by_name::<AlertRuleSpec>(rule))
            .unwrap()
            .unwrap()
            .status
            .active
    };
    assert_eq!((active("failed").len(), active("late").len()), (1, 1));
    proof.spec.enabled = false;
    (rig.env.cluster)
        .update_spec(proof.id, None, proof.labels.clone(), &proof.spec)
        .await
        .unwrap();
    for _ in 0..200 {
        rig.clock.advance(RESOLVE_AFTER_MS + 1);
        if active("failed").is_empty() && active("late").is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the recovery proof alerts did not resolve");
}

/// 계획 204: 승인을 기다리는 조치 제안마다 조치와 대상을 알리고, 결정하면 풀린다.
#[tokio::test]
async fn a_waiting_remediation_fires_until_someone_decides() {
    use orbivisor_types::alert::AlertRuleSpec;
    use orbivisor_types::remediation::{Remediation, RemediationState};

    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    rig.rule(
        "waiting",
        json!({"condition": {"kind": "remediation_waiting"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let id = uuid::Uuid::now_v7();
    let mut r: Remediation = serde_json::from_value(json!({
        "id": id, "name": "fix-1", "labels": {}, "revision": 0,
        "spec": {
            "policy": id, "policy_name": "ops", "account": id, "node": id, "opened": 1,
            "alert": { "rule": id, "rule_name": "vm-down", "severity": "warning", "condition": "vm_failed",
                "subject": { "kind": "vm", "id": id, "name": "web" }, "since": 1 },
            "approvals": 1, "verify_minutes": 10, "language": "ko",
        },
        "status": { "state": "proposed", "proposal": {
            "action": "vm-start", "kind": "vm_action", "target": "web", "at": 1,
            "request": { "method": "POST", "path": "/vms/x/actions/start" } } },
    }))
    .unwrap();
    rig.env.cluster.create(&r).await.unwrap();
    let _engine = rig.engine();
    let hit = rig.hook.wait(1).await[0].json().to_string();
    assert!(
        hit.contains("vm-start on web") && hit.contains("vm-down"),
        "{hit}"
    );
    r.status.enter(RemediationState::Rejected, 2, "");
    (rig.env.cluster)
        .update_status::<orbivisor_types::remediation::RemediationSpec>(id, &r.status)
        .await
        .unwrap();
    for _ in 0..200 {
        rig.clock.advance(RESOLVE_AFTER_MS + 1);
        let rule = rig.env.cluster.get_by_name::<AlertRuleSpec>("waiting");
        if rule.unwrap().unwrap().status.active.is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the waiting alert did not resolve");
}

/// 계획 76: DR 조건은 모든 노드가 `dr-plans`를 알 때만 받는다. 1단계에는 아무 노드도 알리지 않으므로 늘 409다.
#[tokio::test]
async fn dr_rules_wait_for_dr_plans() {
    let rig = Rig::start().await;
    withdraw_dr(&rig.env).await;
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    for condition in [
        json!({"kind": "dr_rpo_exceeded"}),
        json!({"kind": "dr_run_failed", "plans": ["web-tier"]}),
    ] {
        let got = admin
            .post(
                "/alert-rules",
                json!({"name": "dr", "spec": {"condition": condition, "severity": "warning", "targets": ["ops"]}}),
            )
            .await;
        assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    }
}

/// 조건 트리(계획 82)는 모든 노드가 `rule-builder`를 알 때만 받는다(409 `cluster_upgrading`). 단일 조건 규칙은 그대로 되고,
/// 모두 알면 트리가 된다. 목록은 응답에만 평가 자리(`status.evaluator`)와 식 한 줄(`status.expression`)을 단다.
#[tokio::test]
async fn condition_trees_wait_for_rule_builder() {
    use orbivisor_types::node::{FEATURES, RULE_BUILDER};
    assert!(FEATURES.contains(&RULE_BUILDER));

    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    let old = add_node(
        &rig.env,
        "old1",
        NodeStatus {
            online: true,
            features: FEATURES
                .iter()
                .filter(|f| **f != RULE_BUILDER)
                .map(|f| f.to_string())
                .collect(),
            ..NodeStatus::default()
        },
    )
    .await;
    let tree = json!({"kind": "all", "of": [
        {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90, "for_secs": 300},
        {"kind": "node_metric", "metric": "mem_percent", "op": "gt", "value": 95}]});
    let body = json!({"name": "tree", "spec": {"condition": tree, "severity": "warning", "targets": ["ops"]}});
    let got = admin.post("/alert-rules", body.clone()).await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    rig.rule(
        "cpu",
        json!({"condition": {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    // 옛 노드가 올라오면 받는다.
    let mut status = rig
        .env
        .cluster
        .get::<NodeSpec>(old)
        .unwrap()
        .unwrap()
        .status;
    status.features = FEATURES.iter().map(|f| f.to_string()).collect();
    rig.env
        .cluster
        .update_status::<NodeSpec>(old, &status)
        .await
        .unwrap();
    let (code, created) = admin.post("/alert-rules", body).await;
    assert_eq!(code, StatusCode::CREATED, "{created}");
    // 경로 붙은 400: 대상이 섞인 트리
    let got = admin
        .post(
            "/alert-rules",
            json!({"name": "mixed", "spec": {"severity": "warning", "targets": ["ops"], "condition": {"kind": "any", "of": [
                {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90},
                {"kind": "vm_failed"}]}}}),
        )
        .await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("condition.of[1]"),
        "{}",
        got.1
    );
    // 리더 이벤트는 트리에 넣지 않는다.
    let got = admin
        .post(
            "/alert-rules",
            json!({"name": "ev", "spec": {"severity": "warning", "targets": ["ops"], "condition": {"kind": "any", "of": [
                {"kind": "backup_job_failed"}, {"kind": "backup_verify_failed"}]}}}),
        )
        .await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);
    let (_, list) = admin.get("/alert-rules").await;
    let by_name = |n: &str| {
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == n)
            .unwrap()
            .clone()
    };
    assert_eq!(by_name("tree")["status"]["evaluator"], "node");
    assert_eq!(
        by_name("tree")["status"]["expression"],
        "node.cpu > 90 for 5m and node.mem_percent > 95"
    );
    assert_eq!(by_name("cpu")["status"]["expression"], "node.cpu > 90");
    let (_, one) = admin.get("/alert-rules/tree").await;
    assert_eq!(one["status"]["evaluator"], "node", "{one}");
    // 저장된 status에는 계산 칸이 없다.
    let stored = rig
        .env
        .cluster
        .get_by_name::<orbivisor_types::alert::AlertRuleSpec>("tree")
        .unwrap()
        .unwrap();
    assert!(stored.status.expression.is_none());
}

/// 노드 자리 조건 트리(계획 82 §3.2): 잎의 지속 시간은 잎 타이머로 재고, 모름(표본 없음)은 단계를 바꾸지 않고, 참이면
/// 바로 firing이다. 알림 본문에 `Condition:`·`Matched:` 줄, webhook JSON에 `matched`, `GET /alerts`에 `matched`가 붙고,
/// 해제 알림에는 맞은 조건이 없다.
#[tokio::test]
async fn a_node_tree_rule_fires_with_condition_and_matched() {
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    rig.target("chat", "slack").await;
    rig.rule(
        "node-overload",
        json!({"condition": {"kind": "all", "of": [
                    {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90, "for_secs": 60},
                    {"kind": "any", "of": [
                        {"kind": "node_metric", "metric": "mem_percent", "op": "gt", "value": 80},
                        {"kind": "node_link_down"}]}]},
               "severity": "critical", "targets": ["ops", "chat"]}),
    )
    .await;
    rig.metrics.cpu_mem(T0, 95.0, 90.0);
    let engine = rig.engine();
    // CPU 잎은 60초를 채우지 않아 거짓 — 경보가 없다.
    settle().await;
    assert_eq!(rig.alerts().await["alerts"], json!([]));
    // 새 점이 없으면(모름) 그대로이고, 60초가 지나 참이 되면 바로 firing이다.
    rig.clock.advance(30_000);
    settle().await;
    assert!(rig.hook.hits().is_empty());
    rig.clock.advance(31_000);
    rig.metrics.cpu_mem(rig.clock.now_ms(), 96.0, 91.0);
    let hits = rig.hook.wait(2).await;
    let json_hit = hits.iter().find(|h| h.path == "/ops").unwrap().json();
    assert_eq!(json_hit["state"], "firing");
    assert_eq!(json_hit["rule"], "node-overload");
    assert!(json_hit["value"].is_null(), "{json_hit}");
    let matched: Vec<&str> = json_hit["matched"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap())
        .collect();
    assert_eq!(matched, ["cpu 96 > 90 (for 1m 1s)", "mem_percent 91 > 80"]);
    assert_eq!(json_hit["matched"][0]["path"], "condition.of[0]");
    assert_eq!(json_hit["matched"][0]["value"], 96.0);
    let slack = hits.iter().find(|h| h.path == "/chat").unwrap().json();
    let text = slack["text"].as_str().unwrap();
    assert!(text.contains("Rule: node-overload (all)\n"), "{text}");
    assert!(
        text.contains(
            "Condition: node.cpu &gt; 90 for 1m and (node.mem_percent &gt; 80 or node_link_down(role=uplink))"
        ) || text.contains("Condition: node.cpu &gt; 90 for 1m and (node.mem_percent &gt; 80 or node_link_down)"),
        "{text}"
    );
    assert!(
        text.contains("Matched: cpu 96 &gt; 90 (for 1m 1s); mem_percent 91 &gt; 80"),
        "{text}"
    );
    let a = rig.wait_alerts(|a| state_of(a) == ["firing"]).await;
    assert_eq!(a["alerts"][0]["condition"], "all");
    assert_eq!(a["alerts"][0]["matched"][1]["text"], "mem_percent 91 > 80");

    // 메모리가 내려가면 거짓 — 60초 뒤 해제(맞은 조건 없이)
    rig.step_mem(1_000, 96.0, 50.0);
    rig.wait_alerts(|a| a["alerts"][0]["clear_since"].is_i64())
        .await;
    rig.step_mem(61_000, 96.0, 50.0);
    let hits = rig.hook.wait(4).await;
    let resolved = hits
        .iter()
        .skip(2)
        .find(|h| h.path == "/ops")
        .unwrap()
        .json();
    assert_eq!(resolved["state"], "resolved");
    assert!(resolved.get("matched").is_none(), "{resolved}");
    engine.shutdown().await;
}

/// 리더 자리 조건 트리: 잎마다 리더 판정(노드 오프라인·합류)을 대상별로 모아 평가하고 상태를 Raft에 둔다.
#[tokio::test]
async fn a_leader_tree_rule_fires_per_node() {
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    add_node(
        &rig.env,
        "node2",
        NodeStatus {
            online: false,
            features: FEATURES.iter().map(|f| f.to_string()).collect(),
            ..NodeStatus::default()
        },
    )
    .await;
    rig.rule(
        "gone-or-new",
        json!({"condition": {"kind": "any", "of": [{"kind": "node_offline"}, {"kind": "node_joined"}]},
               "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let v = hits[0].json();
    assert_eq!(v["subject"]["name"], "node2");
    assert_eq!(v["matched"][0]["text"], "node_offline");
    let rule = rig
        .env
        .cluster
        .get_by_name::<orbivisor_types::alert::AlertRuleSpec>("gone-or-new")
        .unwrap()
        .unwrap();
    assert_eq!(rule.status.active.len(), 1);
    assert_eq!(rule.status.active[0].matched[0].text, "node_offline");
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1);
    engine.shutdown().await;
}

/// 지금 평가(`POST /alert-rules/-preview`): 저장하지 않고 대상마다 참·거짓·모름과 맞은 조건·트리 결과를 준다. 지속
/// 시간은 따지지 않고 덧말로 알린다. 옛 노드는 `unsupported`, 꺼진 노드는 `unreachable`, 사용자마다 5초에 하나(429).
#[tokio::test]
async fn previews_evaluate_without_saving() {
    use orbivisor_types::node::RULE_BUILDER;
    let rig = Rig::start().await;
    rig.metrics.cpu_mem(T0, 95.0, 50.0);
    add_node(
        &rig.env,
        "old1",
        NodeStatus {
            online: true,
            features: FEATURES
                .iter()
                .filter(|f| **f != RULE_BUILDER)
                .map(|f| f.to_string())
                .collect(),
            ..NodeStatus::default()
        },
    )
    .await;
    add_node(
        &rig.env,
        "off1",
        NodeStatus {
            online: false,
            features: FEATURES.iter().map(|f| f.to_string()).collect(),
            ..NodeStatus::default()
        },
    )
    .await;
    let viewer = rig.env.user("watcher", "viewer").await;
    let spec = json!({"severity": "warning", "targets": [], "condition": {"kind": "all", "of": [
        {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90, "for_secs": 300},
        {"kind": "not", "of": [{"kind": "node_metric", "metric": "mem_percent", "op": "gt", "value": 80}]}]}});
    let (code, got) = viewer
        .post("/alert-rules/-preview", json!({"spec": spec}))
        .await;
    assert_eq!(code, StatusCode::OK, "{got}");
    assert_eq!(got["evaluator"], "node");
    assert_eq!(got["subjects"].as_array().unwrap().len(), 1, "{got}");
    let s = &got["subjects"][0];
    assert_eq!(s["subject"]["name"], "node1");
    assert_eq!(s["truth"], "true");
    assert_eq!(s["tree"]["of"][0]["value"], 95.0);
    assert_eq!(s["tree"]["of"][0]["threshold"], 90.0);
    assert_eq!(s["tree"]["of"][1]["truth"], "true");
    assert_eq!(s["tree"]["of"][1]["of"][0]["truth"], "false");
    let texts: Vec<&str> = s["matched"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["cpu 95 > 90", "not node.mem_percent > 80"]);
    assert_eq!(got["notes"][0]["code"], "durations_not_checked", "{got}");
    assert!(
        got["notes"][0]["message"]
            .as_str()
            .unwrap()
            .contains("durations"),
        "{got}"
    );
    assert_eq!(got["unsupported"], json!(["old1"]));
    assert_eq!(got["unreachable"], json!(["off1"]));
    assert_eq!(got["truncated"], false);
    // 저장하지 않는다.
    assert!(
        rig.env
            .cluster
            .list::<orbivisor_types::alert::AlertRuleSpec>()
            .unwrap()
            .1
            .is_empty()
    );
    // 바로 다시 물으면 429
    let got = viewer
        .post("/alert-rules/-preview", json!({"spec": spec}))
        .await;
    assert_error(&got, StatusCode::TOO_MANY_REQUESTS, "preview_rate_limited");

    // 리더 자리: 받은 노드가 Raft로 평가한다(다른 사용자는 따로 센다).
    let admin = rig.env.admin().await;
    let (code, got) = admin
        .post(
            "/alert-rules/-preview",
            json!({"spec": {"severity": "warning", "targets": [], "condition": {"kind": "node_offline"}}}),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{got}");
    assert_eq!(got["evaluator"], "leader");
    let truths: Vec<(String, String)> = got["subjects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["subject"]["name"].as_str().unwrap().to_string(),
                s["truth"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        truths,
        [
            ("off1".to_string(), "true".to_string()),
            ("node1".to_string(), "false".to_string()),
            ("old1".to_string(), "false".to_string()),
        ]
    );
    // 형식이 틀리면 400
    tokio::time::sleep(Duration::from_millis(5_100)).await;
    let got = admin
        .post(
            "/alert-rules/-preview",
            json!({"spec": {"severity": "warning", "targets": [], "condition": {"kind": "not", "of": [{"kind": "node_offline"}]}}}),
        )
        .await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);
}

/// 링크 조건은 모든 노드가 `link-alerts`를 알 때만 받는다(409 `cluster_upgrading`). "링크 경보 켜기"(`link-defaults`)도
/// 그동안 409이고, SDN 묶음은 링크 규칙 없이 열 그대로다. 모두 알면 묶음이 둘을 만들고 다시 부르면 그대로 둔다.
#[tokio::test]
async fn link_rules_wait_for_every_node_to_know_link_alerts() {
    use orbivisor_types::node::{FEATURES, LINK_ALERTS};

    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    add_node(
        &rig.env,
        "old",
        NodeStatus {
            online: true,
            features: FEATURES
                .iter()
                .filter(|f| **f != LINK_ALERTS)
                .map(|f| f.to_string())
                .collect(),
            ..NodeStatus::default()
        },
    )
    .await;
    for condition in [
        json!({"kind": "node_link_down"}),
        json!({"kind": "bond_degraded"}),
    ] {
        let got = admin
            .post(
                "/alert-rules",
                json!({"name": "link", "spec": {"condition": condition, "severity": "warning", "targets": ["ops"]}}),
            )
            .await;
        assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    }
    let got = admin
        .post("/alert-rules/link-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    // 다른 조건은 된다.
    rig.rule(
        "off",
        json!({"condition": {"kind": "node_offline"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    let names = |body: &serde_json::Value, key: &str| -> Vec<String> {
        body[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_str().or(r["name"].as_str()).unwrap().to_string())
            .collect()
    };
    let (status, body) = admin
        .post("/alert-rules/sdn-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let created = names(&body, "created");
    assert_eq!(created.len(), 12, "{body}");
    assert!(created.iter().all(|n| n.starts_with("sdn-")), "{body}");
    // 나쁜 글롭은 400
    let mut n = rig
        .env
        .cluster
        .get_by_name::<NodeSpec>("old")
        .unwrap()
        .unwrap();
    n.status.features = FEATURES.iter().map(|f| f.to_string()).collect();
    rig.env
        .cluster
        .update_status::<NodeSpec>(n.id, &n.status)
        .await
        .unwrap();
    let got = admin
        .post(
            "/alert-rules",
            json!({"name": "link", "spec": {"condition": {"kind": "node_link_down", "ports": "eno 1"},
                   "severity": "warning", "targets": ["ops"]}}),
        )
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    // SDN 묶음은 여전히 링크 규칙을 만들지 않는다.
    let (_, again) = admin
        .post("/alert-rules/sdn-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(again["created"], json!([]), "{again}");
    let (status, body) = admin
        .post("/alert-rules/link-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        names(&body, "created"),
        ["node-link-down", "bond-degraded"],
        "{body}"
    );
    let rule = &body["created"][0]["spec"];
    assert_eq!(rule["severity"], "critical", "{body}");
    assert_eq!(rule["for_secs"], 30, "{body}");
    assert_eq!(rule["condition"]["role"], "uplink", "{body}");
    // 멱등: 다시 부르면 만들지 않고 있던 것을 알린다.
    let (status, again) = admin
        .post("/alert-rules/link-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["created"], json!([]), "{again}");
    assert_eq!(
        names(&again, "existing"),
        ["node-link-down", "bond-degraded"],
        "{again}"
    );
    let missing = admin
        .post("/alert-rules/link-defaults", json!({"targets": ["nobody"]}))
        .await;
    assert_error(&missing, StatusCode::BAD_REQUEST, "invalid_request");
    // admin만 쓴다(SDN 묶음과 같은 권한).
    let operator = rig.env.user("u-operator", "operator").await;
    let got = operator
        .post("/alert-rules/link-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(got.0, StatusCode::FORBIDDEN);
}

// ---- DR 경보(계획 76 §3.4) ----

/// 이 노드가 `dr-plans`를 알린다(4단계가 `FEATURES`에 넣기 전까지 시험이 켠다).
async fn announce_dr(env: &Env) {
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.status
        .features
        .retain(|f| f != orbivisor_types::node::DR_PLANS);
    n.status
        .features
        .push(orbivisor_types::node::DR_PLANS.into());
    env.cluster
        .update_status::<NodeSpec>(n.id, &n.status)
        .await
        .unwrap();
}

/// 이 노드가 `dr-plans`를 알리지 않게 한다(옛 노드가 섞인 판 — 기능은 `FEATURES`에 있다).
async fn withdraw_dr(env: &Env) {
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.status
        .features
        .retain(|f| f != orbivisor_types::node::DR_PLANS);
    env.cluster
        .update_status::<NodeSpec>(n.id, &n.status)
        .await
        .unwrap();
}

/// 저장소에 바로 넣은 복구 계획(보호 상태 `protection`)
async fn dr_plan(env: &Env, name: &str, rpo: u64, protection: Value) -> Uuid {
    use orbivisor_types::dr::RecoveryPlanSpec;
    let spec: RecoveryPlanSpec = serde_json::from_value(json!({
        "source": "prod", "pool": "dr", "rpo_target_secs": rpo,
        "groups": [ { "name": "all", "vms": [ { "vm": "web3" }, { "vm": "db1" } ] } ]
    }))
    .unwrap();
    let mut plan: Resource<RecoveryPlanSpec, _> = Resource::new(name, spec);
    plan.status =
        serde_json::from_value(json!({ "protection": protection, "checked_at": 1 })).unwrap();
    env.cluster.create(&plan).await.unwrap();
    plan.id
}

async fn set_protection(env: &Env, plan: Uuid, protection: Value) {
    use orbivisor_types::dr::RecoveryPlanSpec;
    let status =
        serde_json::from_value(json!({ "protection": protection, "checked_at": 2 })).unwrap();
    env.cluster
        .update_status::<RecoveryPlanSpec>(plan, &status)
        .await
        .unwrap();
}

fn bad_protection() -> Value {
    json!([
        { "vm": "web3", "backup": "web3-a", "point_at": 1, "age_secs": 34 * 3600, "ok": false, "issue": "over-rpo" },
        { "vm": "db1", "ok": false, "issue": "no-recovery-point" }
    ])
}

fn good_protection() -> Value {
    json!([
        { "vm": "web3", "backup": "web3-b", "point_at": 1, "age_secs": 600, "ok": true },
        { "vm": "db1", "backup": "db1-b", "point_at": 1, "age_secs": 600, "ok": true }
    ])
}

/// `dr_rpo_exceeded`: 계획마다 경보 하나(문구는 설계 §3.4, 계획 보고 경로). RPO 목표가 0(끔)인 계획과 `plans`에 없는
/// 계획은 울리지 않는다. 모두 지키면 해제로 알린다.
#[tokio::test]
async fn dr_rpo_alerts_fire_per_plan_and_resolve() {
    let rig = Rig::start().await;
    announce_dr(&rig.env).await;
    rig.target("ops", "json").await;
    let web = dr_plan(&rig.env, "web-tier", 86400, bad_protection()).await;
    // RPO 목표를 끈 계획은 나이로 울리지 않는다(보호 상태가 over-rpo를 내지 않는다).
    dr_plan(&rig.env, "off", 0, good_protection()).await;
    dr_plan(&rig.env, "other", 86400, bad_protection()).await;
    rig.rule(
        "rpo",
        json!({"condition": {"kind": "dr_rpo_exceeded", "plans": ["web-tier", "off"]},
               "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let v = hits[0].json();
    assert_eq!(v["state"], "firing", "{v}");
    assert_eq!(v["rule"], "rpo");
    assert_eq!(v["subject"]["kind"], "recovery_plan");
    assert_eq!(v["subject"]["name"], "web-tier");
    assert_eq!(v["subject"]["id"], web.to_string());
    assert_eq!(
        v["detail"],
        "plan web-tier: 2 of 2 VMs over RPO 24h (web3 34h, db1 no recovery point)\nPlan: /dr-plans/web-tier"
    );
    let a = rig.wait_alerts(|a| state_of(a) == ["firing"]).await;
    assert_eq!(a["alerts"][0]["subject"]["name"], "web-tier");
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1);

    // 모두 지키면 60초 뒤 해제
    set_protection(&rig.env, web, good_protection()).await;
    settle().await;
    rig.clock.advance(RESOLVE_AFTER_MS + 1000);
    let hits = rig.hook.wait(2).await;
    assert_eq!(hits[1].json()["state"], "resolved", "{:?}", hits[1].json());
    rig.wait_alerts(|a| state_of(a).is_empty()).await;
    engine.shutdown().await;
}

/// 시험이 바로 넣는 끝난 DR 실행
async fn dr_run(env: &Env, plan: Uuid, plan_name: &str, name: &str, state: &str, finished_at: u64) {
    use orbivisor_types::dr::{DrRunSpec, RecoveryPlanSpec};
    let spec: RecoveryPlanSpec = serde_json::from_value(json!({
        "source": "prod", "pool": "dr",
        "groups": [ { "name": "all", "vms": [ { "vm": "web3" }, { "vm": "db1" } ] } ]
    }))
    .unwrap();
    let mut run: Resource<DrRunSpec, _> = Resource::new(
        name,
        DrRunSpec {
            plan,
            plan_name: plan_name.into(),
            kind: orbivisor_types::dr::DrRunKind::Test,
            plan_spec: spec,
            max_parallel: 4,
            cleanup: None,
            allow_missing: false,
            skip_vms: Vec::new(),
            point_in_time: None,
        },
    );
    run.status = serde_json::from_value(json!({
        "state": state, "started_at": finished_at - 100, "finished_at": finished_at,
        "steps": [
            { "group": "all", "vm": "web3", "phase": "ready", "at": 1 },
            { "group": "all", "vm": "db1", "phase": "failed", "error": "restore failed: no space", "at": 1 }
        ]
    }))
    .unwrap();
    env.cluster.create(&run).await.unwrap();
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// `dr_run_failed`: `failed`·`partial`로 끝난 실행마다 한 번(이벤트, 계획·실행 경로). 규칙 전에 끝난 실행, 성공한 실행,
/// `plans`에 없는 계획의 실행은 알리지 않는다.
#[tokio::test]
async fn dr_run_failures_are_sent_once() {
    let rig = Rig::start().await;
    announce_dr(&rig.env).await;
    rig.target("ops", "json").await;
    let web = dr_plan(&rig.env, "web-tier", 86400, good_protection()).await;
    let other = dr_plan(&rig.env, "other", 86400, good_protection()).await;
    // 규칙보다 먼저 끝난 실행
    dr_run(
        &rig.env,
        web,
        "web-tier",
        "old",
        "failed",
        unix_now() - 3600,
    )
    .await;
    rig.rule(
        "runs",
        json!({"condition": {"kind": "dr_run_failed", "plans": ["web-tier"]},
               "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    settle().await;
    let later = unix_now() + 5;
    dr_run(&rig.env, web, "web-tier", "ok", "succeeded", later).await;
    dr_run(&rig.env, other, "other", "theirs", "failed", later).await;
    let run_id = {
        dr_run(&rig.env, web, "web-tier", "t2", "partial", later).await;
        rig.env
            .cluster
            .get_by_name::<orbivisor_types::dr::DrRunSpec>("t2")
            .unwrap()
            .unwrap()
            .id
    };
    let hits = rig.hook.wait(1).await;
    let v = hits[0].json();
    assert_eq!(v["state"], "event", "{v}");
    assert_eq!(v["rule"], "runs");
    assert_eq!(v["severity"], "warning");
    assert_eq!(v["subject"]["kind"], "recovery_plan");
    assert_eq!(v["subject"]["id"], web.to_string());
    assert_eq!(
        v["detail"],
        format!(
            "DR test failover t2 of plan web-tier finished partially: 1 of 2 VMs failed\n- db1: restore failed: no space\nPlan: /dr-plans/web-tier\nRun: /dr-runs/{run_id}"
        )
    );
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1, "{:?}", rig.hook.hits());
    engine.shutdown().await;
}

/// "DR 경보 켜기"(`dr-defaults`): 모든 노드가 `dr-plans`를 알아야 하고(409), 규칙 둘을 만들고 다시 부르면 그대로 둔다.
#[tokio::test]
async fn dr_default_rules_are_made_once() {
    let rig = Rig::start().await;
    withdraw_dr(&rig.env).await;
    let admin = rig.env.admin().await;
    let operator = rig.env.user("operator", "operator").await;
    rig.target("ops", "json").await;
    assert_error(
        &admin
            .post("/alert-rules/dr-defaults", json!({"targets": ["ops"]}))
            .await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    announce_dr(&rig.env).await;
    assert_eq!(
        operator
            .post("/alert-rules/dr-defaults", json!({"targets": ["ops"]}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_error(
        &admin
            .post("/alert-rules/dr-defaults", json!({"targets": ["nope"]}))
            .await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    let (status, body) = admin
        .post("/alert-rules/dr-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let created: Vec<&str> = body["created"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        created,
        ["dr-rpo-exceeded", "dr-run-failed", "dr-source-returned"],
        "{body}"
    );
    assert_eq!(body["created"][2]["spec"]["severity"], "critical");
    assert_eq!(body["created"][1]["spec"]["severity"], "warning");
    assert_eq!(
        body["created"][1]["spec"]["condition"],
        json!({"kind": "dr_run_failed"})
    );
    let (status, again) = admin
        .post("/alert-rules/dr-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["created"], json!([]));
    assert_eq!(
        again["existing"],
        json!(["dr-rpo-exceeded", "dr-run-failed", "dr-source-returned"])
    );
}

/// RPO 목표가 0(끔)이어도 복구 지점이 없는 VM은 울린다(리뷰 1 — 목표를 끈 것과 보호가 없는 것은 다르다).
#[tokio::test]
async fn unprotected_vms_alert_even_without_an_rpo_target() {
    let rig = Rig::start().await;
    announce_dr(&rig.env).await;
    rig.target("ops", "json").await;
    dr_plan(
        &rig.env,
        "off",
        0,
        json!([
            { "vm": "web3", "backup": "web3-a", "point_at": 1, "age_secs": 34 * 3600, "ok": true },
            { "vm": "db1", "ok": false, "issue": "no-recovery-point" }
        ]),
    )
    .await;
    rig.rule(
        "rpo",
        json!({"condition": {"kind": "dr_rpo_exceeded"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    assert_eq!(
        hits[0].json()["detail"],
        "plan off: 1 of 2 VMs unprotected (db1 no recovery point)\nPlan: /dr-plans/off"
    );
    engine.shutdown().await;
}

/// `dr_run_failed`의 "stalled"(리뷰 1): 도는 실행이 30분 넘게 나아가지 않으면 한 번 알린다(마지막 일시 오류와 함께). 같은
/// 멈춤에 다시 알리지 않는다.
#[tokio::test]
async fn stalled_dr_runs_are_sent_once() {
    use orbivisor_types::dr::DrRunSpec;
    let rig = Rig::start().await;
    announce_dr(&rig.env).await;
    rig.target("ops", "json").await;
    let web = dr_plan(&rig.env, "web-tier", 86400, good_protection()).await;
    rig.rule(
        "runs",
        json!({"condition": {"kind": "dr_run_failed"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    settle().await;
    dr_run(&rig.env, web, "web-tier", "stuck", "running", unix_now()).await;
    let mut run = rig
        .env
        .cluster
        .get_by_name::<DrRunSpec>("stuck")
        .unwrap()
        .unwrap();
    run.status.finished_at = None;
    // 시험 시계는 1_700_000_000초다.
    run.status.started_at = 1_700_000_000 - 3 * 3600;
    run.status.progress_at = 1_700_000_000 - 2 * 3600;
    run.status.steps[1].phase = orbivisor_types::dr::DrPhase::Preparing;
    run.status.steps[1].last_error = Some("cannot read the source cluster: timed out".into());
    rig.env
        .cluster
        .update_status::<DrRunSpec>(run.id, &run.status)
        .await
        .unwrap();
    let hits = rig.hook.wait(1).await;
    let v = hits[0].json();
    assert_eq!(v["state"], "event", "{v}");
    let detail = v["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("DR run stuck of plan web-tier stalled: no progress for 120 min"),
        "{detail}"
    );
    assert!(
        detail.contains("- db1: cannot read the source cluster: timed out"),
        "{detail}"
    );
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1);
    engine.shutdown().await;
}

/// `dr_source_returned`(리뷰 1): 재해 장애 조치로 되살린 VM이 운영 쪽에서 아직 멈추지 않았는데 운영 클러스터가 다시 닿으면
/// 울린다. 목록을 비우면(fence-source) 풀린다.
#[tokio::test]
async fn a_returning_source_after_a_disaster_alerts() {
    use orbivisor_types::dr::RecoveryPlanSpec;
    use orbivisor_types::remote::RemoteSpec;
    let rig = Rig::start().await;
    announce_dr(&rig.env).await;
    rig.target("ops", "json").await;
    let web = dr_plan(&rig.env, "web-tier", 86400, good_protection()).await;
    let mut plan = rig
        .env
        .cluster
        .get::<RecoveryPlanSpec>(web)
        .unwrap()
        .unwrap();
    plan.status.source_fence_pending = vec!["db1".into(), "web3".into()];
    rig.env
        .cluster
        .update_status::<RecoveryPlanSpec>(web, &plan.status)
        .await
        .unwrap();
    let mut remote: orbivisor_types::remote::Remote = Resource::new(
        "prod",
        serde_json::from_value(json!({
            "url": "https://prod.example:8006",
            "ca_fingerprint": "sha256:00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
            "ca_pem": "",
            "token": "t"
        }))
        .unwrap(),
    );
    remote.status.reachable = false;
    rig.env.cluster.create(&remote).await.unwrap();
    rig.rule(
        "back",
        json!({"condition": {"kind": "dr_source_returned"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    settle().await;
    assert!(rig.hook.hits().is_empty(), "닿지 않는 동안은 조용하다");
    remote.status.reachable = true;
    rig.env
        .cluster
        .update_status::<RemoteSpec>(remote.id, &remote.status)
        .await
        .unwrap();
    let hits = rig.hook.wait(1).await;
    let v = hits[0].json();
    assert_eq!(v["state"], "firing", "{v}");
    assert_eq!(v["severity"], "critical");
    assert!(
        v["detail"]
            .as_str()
            .unwrap()
            .starts_with("plan web-tier: the production cluster prod is reachable again and still runs VMs recovered here: db1, web3"),
        "{v}"
    );
    engine.shutdown().await;
}

/// `dr_replica_failed`(계획 196): 도는 복제가 잇달아 세 번 실패하면 계획마다 울리고, 일시 중지하거나 다시 되면 풀린다.
#[tokio::test]
async fn failing_replication_alerts_per_plan() {
    use orbivisor_types::dr::replica::{VmReplica, VmReplicaSpec};
    let rig = Rig::start().await;
    announce_dr(&rig.env).await;
    rig.target("ops", "json").await;
    let web = dr_plan(&rig.env, "web-tier", 0, good_protection()).await;
    let replica = |vm: &str| -> VmReplica {
        let spec = json!({ "plan": web, "vm": vm, "node": rig.env.node, "pool": "dr" });
        Resource::new(format!("{vm}-r"), serde_json::from_value(spec).unwrap())
    };
    let (mut web3, db1) = (replica("web3"), replica("db1"));
    rig.env.cluster.create(&web3).await.unwrap();
    rig.env.cluster.create(&db1).await.unwrap();
    rig.rule(
        "replication",
        json!({"condition": {"kind": "dr_replica_failed", "plans": ["web-tier"]}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let set = async |r: &VmReplica| {
        let cluster = &rig.env.cluster;
        cluster
            .update_status::<VmReplicaSpec>(r.id, &r.status)
            .await
            .unwrap();
    };
    web3.status.failures = 2;
    web3.status.error = Some("cannot reach prod".into());
    set(&web3).await;
    settle().await;
    assert!(rig.hook.hits().is_empty(), "두 번까지는 조용하다");
    web3.status.failures = 3;
    set(&web3).await;
    let v = rig.hook.wait(1).await[0].json();
    assert_eq!(
        (&v["state"], &v["severity"]),
        (&json!("firing"), &json!("warning"))
    );
    assert!(
        v["detail"].as_str().unwrap().starts_with(
            "plan web-tier: replication of 1 of 2 VMs is failing (web3: cannot reach prod)"
        ),
        "{v}"
    );
    web3.spec.paused = true;
    rig.env
        .cluster
        .update_spec(web3.id, None, web3.labels.clone(), &web3.spec)
        .await
        .unwrap();
    settle().await;
    rig.clock.advance(RESOLVE_AFTER_MS + 1000);
    let v = rig.hook.wait(2).await[1].json();
    assert_eq!(v["state"], "resolved", "{v}");
    engine.shutdown().await;
}

// ---- 계획 79: 경보 안전망 ----

/// `what`이 될 때까지 기다린다.
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 기본 규칙 라벨이 붙은 규칙(이름순)
fn default_rules(env: &Env) -> Vec<orbivisor_types::alert::AlertRule> {
    let mut rules: Vec<_> = env
        .cluster
        .list::<orbivisor_types::alert::AlertRuleSpec>()
        .unwrap()
        .1
        .into_iter()
        .filter(|r| {
            r.labels
                .contains_key(orbivisor_types::alert::DEFAULT_RULE_LABEL)
        })
        .collect();
    rules.sort_by(|a, b| a.name.cmp(&b.name));
    rules
}

fn defaults_listed(env: &Env) -> Vec<String> {
    env.cluster
        .get_by_name::<orbivisor_types::settings::SettingsSpec>(
            orbivisor_types::settings::SETTINGS_NAME,
        )
        .unwrap()
        .and_then(|s| s.status.alerts)
        .map(|a| a.defaults)
        .unwrap_or_default()
}

/// 계획 79의 표지(`defaults_installed`)만 있는 클러스터: 모든 노드가 `rule-builder`를 알면 리더가 깐 이름 목록으로 옮겨
/// 적고, 지운 기본 규칙은 다시 만들지 않는다(13개를 깐 클러스터에는 새 기본 규칙만 더해진다).
#[tokio::test]
async fn plan79_marks_become_a_list_without_reinstalling() {
    let mut rig = Rig::start().await;
    rig.install_defaults = true;
    // 계획 79 판이 쓴 표지
    let mut settings: orbivisor_types::settings::Settings =
        orbivisor_types::resource::Resource::new(
            orbivisor_types::settings::SETTINGS_NAME,
            orbivisor_types::settings::SettingsSpec::default(),
        );
    settings.status.alerts = Some(orbivisor_types::settings::AlertsStatus {
        defaults_installed: true,
        ..Default::default()
    });
    rig.env.cluster.create(&settings).await.unwrap();
    let engine = rig.engine();
    until("the default list", || !defaults_listed(&rig.env).is_empty()).await;
    let all = installable_defaults();
    assert_eq!(defaults_listed(&rig.env).len(), all.len());
    // 계획 79의 13개는 이미 깐 것으로 읽으므로 만들지 않고(사용자가 지운 것으로 본다), 계획 81의 용량 둘(표지 없음)과 계획
    // 82의 하드웨어 넷, 계획 86의 오버커밋 하나, 계획 91-4의 host_id 겹침 하나, 계획 92의 SDN 자동 관리 하나, 계획 93의 깨우기 실패 하나, 계획 94-6의 GPU 다섯, 계획 103-4의 키 공급자 하나, 계획 105의 호스트 신뢰 둘, 계획 107의 내장 DHCP 하나, 계획 127-1의 감사 사슬 하나, 계획 143-5b의 권고 하나, 계획 151의 감사 저장 실패·보존 둘, 계획 177의 무중단 이중화 셋, 계획 187의 USB 끊김 하나, 계획 188의 되읽기와 노드 메모리 부족 둘, 계획 189의 FC 포트 하나, 계획 193의 영역 자격 하나, 계획 194의 CephFS 둘과 공유 폴더 둘, 계획 196의 연속 복제 하나만 한 번 더한다.
    let names =
        |env: &Env| -> Vec<String> { default_rules(env).into_iter().map(|r| r.name).collect() };
    assert_eq!(
        names(&rig.env),
        [
            "default-audit-chain-broken",
            "default-audit-retention-short",
            "default-audit-write-failed",
            "default-bucket-key-expiring",
            "default-bucket-nearly-full",
            "default-ca-request-waiting",
            "default-capacity-runway",
            "default-ceph-fs-down",
            "default-ceph-fs-no-standby",
            "default-dhcp-failing",
            "default-dr-replica-failed",
            "default-evpn-down",
            "default-ft-failover",
            "default-ft-seed-failed",
            "default-ft-unprotected",
            "default-gpu-ecc-uncorrectable",
            "default-gpu-missing",
            "default-gpu-pool-exhausted",
            "default-gpu-temperature",
            "default-gpu-xid",
            "default-ha-capacity-insufficient",
            "default-hw-disk-failing",
            "default-hw-memory-errors",
            "default-hw-psu-redundancy-lost",
            "default-hw-raid-degraded",
            "default-key-provider-unreachable",
            "default-node-exec-log-tampered",
            "default-node-fc-port-down",
            "default-node-lockdown-overridden",
            "default-node-memory-low",
            "default-node-secrets-locked",
            "default-node-trust-unapproved",
            "default-node-unknown-executable",
            "default-node-unstable",
            "default-node-untrusted",
            "default-node-wake-failed",
            "default-overcommit-exceeded",
            "default-pool-lock-host-conflict",
            "default-pool-path-down",
            "default-port-mirror-failed",
            "default-ransomware-suspected",
            "default-realm-credential-expiring",
            "default-recovery-proof-failed",
            "default-recovery-proof-overdue",
            "default-remediation-waiting",
            "default-vm-trust-violated",
            "default-remote-token-expiring",
            "default-router-bgp-down",
            "default-s3-down",
            "default-s3-gateway-down",
            "default-sdn-auto-failed",
            "default-security-advisory",
            "default-share-failed",
            "default-share-nearly-full",
            "default-token-reuse-detected",
            "default-usb-disconnected",
            "default-vm-memory-refault",
            "default-wire-encryption-failed",
        ]
    );
    // 하나를 지우고 새 리더(새 엔진)가 와도 다시 생기지 않는다.
    let admin = rig.env.admin().await;
    let (status, _) = admin.delete("/alert-rules/default-hw-raid-degraded").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    engine.shutdown().await;
    let engine = rig.engine();
    settle().await;
    assert_eq!(names(&rig.env).len(), 57);
    engine.shutdown().await;
}

/// 계획 81 판이 쓴 표지(`defaults_installed`·`capacity_defaults_installed`): 이름 목록으로 옮길 때 용량 규칙 둘도 깐 것으로
/// 읽는다 — 사용자가 지운 용량 규칙을 다시 만들지 않고 하드웨어 넷만 더한다. 표지 둘은 그대로 남는다(섞인 판 계획 81 리더).
#[tokio::test]
async fn plan81_capacity_mark_is_kept_in_the_list() {
    let mut rig = Rig::start().await;
    rig.install_defaults = true;
    let mut settings: orbivisor_types::settings::Settings =
        orbivisor_types::resource::Resource::new(
            orbivisor_types::settings::SETTINGS_NAME,
            orbivisor_types::settings::SettingsSpec::default(),
        );
    settings.status.alerts = Some(orbivisor_types::settings::AlertsStatus {
        defaults_installed: true,
        capacity_defaults_installed: true,
        ..Default::default()
    });
    rig.env.cluster.create(&settings).await.unwrap();
    let engine = rig.engine();
    until("the default list", || !defaults_listed(&rig.env).is_empty()).await;
    let mut listed = defaults_listed(&rig.env);
    listed.sort();
    let mut all: Vec<String> = installable_defaults()
        .into_iter()
        .map(|(n, _)| n.to_string())
        .collect();
    all.sort();
    assert_eq!(listed, all);
    let names: Vec<String> = default_rules(&rig.env)
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(
        names,
        [
            "default-audit-chain-broken",
            "default-audit-retention-short",
            "default-audit-write-failed",
            "default-bucket-key-expiring",
            "default-bucket-nearly-full",
            "default-ca-request-waiting",
            "default-ceph-fs-down",
            "default-ceph-fs-no-standby",
            "default-dhcp-failing",
            "default-dr-replica-failed",
            "default-evpn-down",
            "default-ft-failover",
            "default-ft-seed-failed",
            "default-ft-unprotected",
            "default-gpu-ecc-uncorrectable",
            "default-gpu-missing",
            "default-gpu-pool-exhausted",
            "default-gpu-temperature",
            "default-gpu-xid",
            "default-hw-disk-failing",
            "default-hw-memory-errors",
            "default-hw-psu-redundancy-lost",
            "default-hw-raid-degraded",
            "default-key-provider-unreachable",
            "default-node-exec-log-tampered",
            "default-node-fc-port-down",
            "default-node-lockdown-overridden",
            "default-node-memory-low",
            "default-node-secrets-locked",
            "default-node-trust-unapproved",
            "default-node-unknown-executable",
            "default-node-unstable",
            "default-node-untrusted",
            "default-node-wake-failed",
            "default-overcommit-exceeded",
            "default-pool-lock-host-conflict",
            "default-pool-path-down",
            "default-port-mirror-failed",
            "default-ransomware-suspected",
            "default-realm-credential-expiring",
            "default-recovery-proof-failed",
            "default-recovery-proof-overdue",
            "default-remediation-waiting",
            "default-vm-trust-violated",
            "default-remote-token-expiring",
            "default-router-bgp-down",
            "default-s3-down",
            "default-s3-gateway-down",
            "default-sdn-auto-failed",
            "default-security-advisory",
            "default-share-failed",
            "default-share-nearly-full",
            "default-token-reuse-detected",
            "default-usb-disconnected",
            "default-vm-memory-refault",
            "default-wire-encryption-failed",
        ]
    );
    let mark = rig
        .env
        .cluster
        .get_by_name::<orbivisor_types::settings::SettingsSpec>(
            orbivisor_types::settings::SETTINGS_NAME,
        )
        .unwrap()
        .and_then(|s| s.status.alerts)
        .unwrap();
    assert!(mark.defaults_installed && mark.capacity_defaults_installed);
    engine.shutdown().await;
}

/// 하드웨어 기본 규칙(계획 82 §7.5)은 모든 노드가 `hardware-health`를 알 때만 깔고 이름 목록에 적는다. 옛 노드가 올라오면
/// 그때 넷만 더한다.
#[tokio::test]
async fn hardware_defaults_wait_for_every_node() {
    let mut rig = Rig::start().await;
    rig.install_defaults = true;
    let old_features: Vec<String> = FEATURES
        .iter()
        .filter(|f| **f != orbivisor_types::node::HARDWARE_HEALTH)
        .map(|f| f.to_string())
        .collect();
    let old = add_node(
        &rig.env,
        "old1",
        NodeStatus {
            online: true,
            features: old_features,
            ..NodeStatus::default()
        },
    )
    .await;
    let engine = rig.engine();
    until("the defaults are installed", || defaults_marked(&rig.env)).await;
    let hw = |env: &Env| {
        default_rules(env)
            .iter()
            .filter(|r| r.spec.condition.is_hardware())
            .count()
    };
    // 하드웨어 넷만 기다린다(이 시험의 옛 노드는 `overcommit`·`lvm-shared-identity`·`sdn-builtin`·`dpm`·`san-connect`는 안다 — 계획
    // 86·91-4·92·93·181 규칙 하나씩과 94-6 GPU 다섯·103-4 키 공급자 하나, 202 정기 복구 테스트 둘은 깔린다).
    assert_eq!(default_rules(&rig.env).len(), 65 + host_trust_defaults());
    assert_eq!(hw(&rig.env), 0);
    assert!(
        !defaults_listed(&rig.env)
            .iter()
            .any(|n| n.starts_with("default-hw-"))
    );
    let admin = rig.env.admin().await;
    let got = admin
        .post(
            "/alert-rules",
            json!({"name": "psu", "spec": {"condition": {"kind": "hw_psu_failed"}, "severity": "warning", "targets": []}}),
        )
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    let mut status = rig
        .env
        .cluster
        .get::<NodeSpec>(old)
        .unwrap()
        .unwrap()
        .status;
    status.features = FEATURES.iter().map(|f| f.to_string()).collect();
    rig.env
        .cluster
        .update_status::<NodeSpec>(old, &status)
        .await
        .unwrap();
    until("the hardware defaults", || {
        hw(&rig.env) == 4 && defaults_listed(&rig.env).len() == 69 + host_trust_defaults()
    })
    .await;
    assert_eq!(default_rules(&rig.env).len(), 69 + host_trust_defaults());
    engine.shutdown().await;
}

/// 잠금 규칙(계획 104)은 마지막 노드가 `lockdown`을 알릴 때 깐다 — 다른 기능은 모두 아는 섞인 판에서 리더가 "다 깔았다"고
/// 멈추지 않는다(실험실: 노드를 차례로 올리는 동안 리더가 바뀌지 않으면 규칙이 깔리지 않았다).
#[tokio::test]
async fn lockdown_default_waits_for_the_last_node() {
    let mut rig = Rig::start().await;
    rig.install_defaults = true;
    let old_features: Vec<String> = FEATURES
        .iter()
        .filter(|f| **f != orbivisor_types::node::LOCKDOWN)
        .map(|f| f.to_string())
        .collect();
    let old = add_node(
        &rig.env,
        "old1",
        NodeStatus {
            online: true,
            features: old_features,
            ..NodeStatus::default()
        },
    )
    .await;
    let engine = rig.engine();
    until("the defaults are installed", || defaults_marked(&rig.env)).await;
    let lockdown = |env: &Env| {
        default_rules(env)
            .iter()
            .filter(|r| r.spec.condition.is_lockdown())
            .count()
    };
    until("the other defaults", || {
        default_rules(&rig.env).len() == 68 + host_trust_defaults()
    })
    .await;
    assert_eq!(lockdown(&rig.env), 0);
    let mut status = rig
        .env
        .cluster
        .get::<NodeSpec>(old)
        .unwrap()
        .unwrap()
        .status;
    status.features = FEATURES.iter().map(|f| f.to_string()).collect();
    rig.env
        .cluster
        .update_status::<NodeSpec>(old, &status)
        .await
        .unwrap();
    until("the lockdown default", || lockdown(&rig.env) == 1).await;
    assert_eq!(default_rules(&rig.env).len(), 69 + host_trust_defaults());
    engine.shutdown().await;
}

/// 기능 이름 `features`(없으면 넣음)
fn with_host_trust(mut features: Vec<String>) -> Vec<String> {
    let ht = orbivisor_types::node::HOST_TRUST.to_string();
    if !features.contains(&ht) {
        features.push(ht);
    }
    features
}

/// 호스트 신뢰 규칙 둘(계획 105)은 마지막 노드가 `host-trust`를 알릴 때 깐다 — 다른 기능은 모두 아는 섞인 판에서 리더가
/// "다 깔았다"고 멈추지 않는다(`install_defaults`의 `done`).
#[tokio::test]
async fn host_trust_defaults_wait_for_the_last_node() {
    let mut rig = Rig::start().await;
    rig.install_defaults = true;
    let all: Vec<String> = with_host_trust(FEATURES.iter().map(|f| f.to_string()).collect());
    let mut me = rig
        .env
        .cluster
        .get::<NodeSpec>(rig.env.node)
        .unwrap()
        .unwrap();
    me.status.features = all.clone();
    rig.env
        .cluster
        .update_status::<NodeSpec>(rig.env.node, &me.status)
        .await
        .unwrap();
    let old = add_node(
        &rig.env,
        "old1",
        NodeStatus {
            online: true,
            features: all
                .iter()
                .filter(|f| *f != orbivisor_types::node::HOST_TRUST)
                .cloned()
                .collect(),
            ..NodeStatus::default()
        },
    )
    .await;
    let engine = rig.engine();
    until("the defaults are installed", || defaults_marked(&rig.env)).await;
    let trust = |env: &Env| {
        default_rules(env)
            .iter()
            .filter(|r| r.spec.condition.is_host_trust())
            .count()
    };
    until("the other defaults", || default_rules(&rig.env).len() == 69).await;
    assert_eq!(trust(&rig.env), 0);
    let mut status = rig
        .env
        .cluster
        .get::<NodeSpec>(old)
        .unwrap()
        .unwrap()
        .status;
    status.features = all;
    rig.env
        .cluster
        .update_status::<NodeSpec>(old, &status)
        .await
        .unwrap();
    until("the host trust defaults", || trust(&rig.env) == 2).await;
    assert_eq!(default_rules(&rig.env).len(), 71);
    let severity = |name: &str| {
        default_rules(&rig.env)
            .into_iter()
            .find(|r| r.name == name)
            .unwrap()
            .spec
            .severity
    };
    assert_eq!(
        severity("default-node-untrusted"),
        orbivisor_types::alert::Severity::Critical
    );
    assert_eq!(
        severity("default-node-trust-unapproved"),
        orbivisor_types::alert::Severity::Warning
    );
    engine.shutdown().await;
}

/// 계획 105: 호스트 신뢰가 켜져 있고 노드 판정이 `untrusted`면 `node_untrusted`가 울리고(값 글에 까닭과 다시 승인하는 길),
/// trusted가 되면 풀린다. `node_trust_unapproved`는 unapproved에만 울린다.
#[tokio::test]
async fn an_untrusted_node_raises_node_untrusted() {
    use orbivisor_types::host_trust::{
        HostTrustMode, HostTrustSettings, NodeTrust, NodeTrustSpec, NodeTrustStatus, TrustVerdict,
    };
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let me = rig.env.node;
    let mut node = rig.env.cluster.get::<NodeSpec>(me).unwrap().unwrap();
    node.status.features = with_host_trust(node.status.features);
    rig.env
        .cluster
        .update_status::<NodeSpec>(me, &node.status)
        .await
        .unwrap();
    let settings = Resource::new(
        orbivisor_types::settings::SETTINGS_NAME,
        orbivisor_types::settings::SettingsSpec {
            host_trust: Some(HostTrustSettings {
                mode: HostTrustMode::Audit,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    rig.env.cluster.create(&settings).await.unwrap();
    let mut trust: NodeTrust = Resource::new("node1", NodeTrustSpec::default());
    trust.id = me;
    trust.status = NodeTrustStatus {
        verdict: TrustVerdict::Untrusted,
        reason: Some("PCR 4 changed since approval".into()),
        changed_pcrs: vec![4],
        ..Default::default()
    };
    rig.env.cluster.create(&trust).await.unwrap();
    rig.rule(
        "untrusted",
        json!({"condition": {"kind": "node_untrusted"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "unapproved",
        json!({"condition": {"kind": "node_trust_unapproved"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.starts_with("*[Orbivisor test] FIRING critical: untrusted on "),
        "{text}"
    );
    assert!(text.contains("PCR 4 changed since approval"), "{text}");
    assert!(text.contains("node trust approve node1"), "{text}");
    let set = |verdict: TrustVerdict| {
        let cluster = rig.env.cluster.clone();
        async move {
            let status = NodeTrustStatus {
                verdict,
                ..Default::default()
            };
            cluster
                .update_status::<NodeTrustSpec>(me, &status)
                .await
                .unwrap();
        }
    };
    set(TrustVerdict::Trusted).await;
    let admin = rig.env.admin().await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/untrusted").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (_, rule) = admin.get("/alert-rules/unapproved").await;
    assert!(
        rule["status"]["active"]
            .as_array()
            .is_none_or(|a| a.is_empty()),
        "{rule}"
    );
    set(TrustVerdict::Unapproved).await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/unapproved").await;
        if rule["status"]["active"][0]["subject"]["name"] == "node1" {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 171: 노드의 인증서 요청이 서명을 기다리면 `ca_request_waiting`이 울리고(값 글에 까닭과 서명하는 길), 서명하면 풀린다.
#[tokio::test]
async fn a_waiting_certificate_request_raises_an_alert() {
    use orbivisor_types::ca::{CaRequestSpec, CaRequestStatus, CertPurpose, SignRequest};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let request = Resource::new(
        format!("{}.node", rig.env.node),
        CaRequestSpec {
            request: SignRequest {
                node: rig.env.node,
                purpose: CertPurpose::Node,
                csr_pem: String::new(),
                names: vec!["10.0.0.9".into()],
                reason: "new names: 10.0.0.9".into(),
                cert_pem: String::new(),
                signature: String::new(),
            },
            created_at: 1,
        },
    );
    rig.env.cluster.create(&request).await.unwrap();
    rig.rule(
        "waiting",
        json!({"condition": {"kind": "ca_request_waiting"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(text.contains("new names: 10.0.0.9"), "{text}");
    assert!(text.contains("orbivisorctl cluster ca sign"), "{text}");
    let signed = CaRequestStatus {
        cert_pem: Some("x".into()),
    };
    rig.env
        .cluster
        .update_status::<CaRequestSpec>(request.id, &signed)
        .await
        .unwrap();
    let admin = rig.env.admin().await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/waiting").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 170: 감시가 켜져 있고 노드가 모르는 파일을 알리면 `node_unknown_executable`이 울리고(값 글에 파일과 보는 길), 없어지면
/// 풀린다. 감시가 꺼져 있으면 노드가 알려도 울리지 않고, 감시하지 못하는 노드(`blocked`)는 울린다.
#[tokio::test]
async fn an_unknown_executable_raises_an_alert() {
    use orbivisor_types::host_trust::{
        ExecWatchState, HostTrustSettings, NodeExecWatch, UnknownFile,
    };
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let me = rig.env.node;
    let report = |watch: NodeExecWatch| {
        let cluster = rig.env.cluster.clone();
        async move {
            let mut status = cluster.get::<NodeSpec>(me).unwrap().unwrap().status;
            status.exec_watch = Some(watch);
            cluster
                .update_status::<NodeSpec>(me, &status)
                .await
                .unwrap();
        }
    };
    let file = |path: &str| UnknownFile {
        path: path.into(),
        sha256: "ab".repeat(32),
        first_seen: 1,
    };
    let found = NodeExecWatch {
        state: ExecWatchState::Active,
        unknown_total: 3,
        unknown: vec![file("/tmp/miner")],
        ..Default::default()
    };
    report(found).await;
    rig.rule(
        "unknown-exec",
        json!({"condition": {"kind": "node_unknown_executable"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let admin = rig.env.admin().await;
    let active = || async {
        let (_, rule) = admin.get("/alert-rules/unknown-exec").await;
        rule["status"]["active"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| !x["clear_since"].is_i64()))
    };
    // 감시가 꺼져 있다.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!active().await);
    let settings = Resource::new(
        orbivisor_types::settings::SETTINGS_NAME,
        orbivisor_types::settings::SettingsSpec {
            host_trust: Some(HostTrustSettings {
                exec_watch_keys: vec!["ab".repeat(20)],
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    rig.env.cluster.create(&settings).await.unwrap();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(text.contains("/tmp/miner and 2 more"), "{text}");
    assert!(text.contains("node trust files node1"), "{text}");
    let wait = |want: bool| {
        let active = &active;
        async move {
            let deadline = tokio::time::Instant::now() + WAIT;
            while active().await != want {
                assert!(tokio::time::Instant::now() < deadline, "active != {want}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    };
    report(NodeExecWatch {
        state: ExecWatchState::Active,
        ..Default::default()
    })
    .await;
    wait(false).await;
    report(NodeExecWatch {
        state: ExecWatchState::Blocked,
        reason: Some("another IMA policy is loaded".into()),
        ..Default::default()
    })
    .await;
    wait(true).await;
    engine.shutdown().await;
}

/// 기본 호스트 신뢰 규칙 둘(계획 105)은 모든 노드가 `host-trust`를 알 때 깔린다 — 시험 노드가 알리는 `FEATURES`에 있을 때만
/// (노드가 알리기 시작하는 105-2 전후로 같은 시험이 맞게).
fn host_trust_defaults() -> usize {
    if FEATURES.contains(&orbivisor_types::node::HOST_TRUST) {
        2
    } else {
        0
    }
}

/// 시험 노드(`FEATURES`)가 깔 수 있는 기본 규칙 — 호스트 신뢰 둘은 `FEATURES`에 `host-trust`가 있을 때만
fn installable_defaults() -> Vec<(&'static str, orbivisor_types::alert::AlertRuleSpec)> {
    orbivisor_types::alert::default_safety_rules()
        .into_iter()
        .filter(|(_, s)| host_trust_defaults() > 0 || !s.condition.is_host_trust())
        .collect()
}

fn defaults_marked(env: &Env) -> bool {
    env.cluster
        .get_by_name::<orbivisor_types::settings::SettingsSpec>(
            orbivisor_types::settings::SETTINGS_NAME,
        )
        .unwrap()
        .and_then(|s| s.status.alerts)
        .is_some_and(|a| a.defaults_installed)
}

/// 기본 안전 규칙: 모든 노드가 `alert-safety`를 알 때(업그레이드가 끝났을 때 — 새 클러스터는 곧) 리더가 한 번 깐다. 같은
/// 이름의 규칙은 그대로 두고, 설정 표지를 쓴 뒤로는 지운 규칙을 다시 만들지 않는다(새 리더도). 그 전에는 대상 없는 규칙과
/// `node_joined`를 받지 않는다(409).
#[tokio::test]
async fn default_rules_are_installed_once_after_every_node_knows_alert_safety() {
    let mut rig = Rig::start().await;
    rig.install_defaults = true;
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    let old_features: Vec<String> = FEATURES
        .iter()
        .filter(|f| **f != ALERT_SAFETY)
        .map(|f| f.to_string())
        .collect();
    let old = add_node(
        &rig.env,
        "old1",
        NodeStatus {
            online: true,
            features: old_features,
            ..NodeStatus::default()
        },
    )
    .await;
    for spec in [
        json!({"condition": {"kind": "node_offline"}, "severity": "warning", "targets": []}),
        json!({"condition": {"kind": "node_joined"}, "severity": "warning", "targets": ["ops"]}),
    ] {
        let got = admin
            .post("/alert-rules", json!({"name": "r", "spec": spec}))
            .await;
        assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    }
    let got = admin
        .post("/alert-rules/dr-defaults", json!({"targets": []}))
        .await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    // 사용자가 미리 만든 같은 이름의 규칙
    rig.rule(
        "default-vm-failed",
        json!({"condition": {"kind": "vm_failed"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;

    // 업그레이드 중(옛 노드)에는 깔지 않는다.
    let engine = rig.engine();
    settle().await;
    assert!(default_rules(&rig.env).is_empty());
    assert!(!defaults_marked(&rig.env));

    // 옛 노드가 이 판으로 올라오면(표지 없는 상태) 한 번 깐다.
    let mut status = rig
        .env
        .cluster
        .get::<NodeSpec>(old)
        .unwrap()
        .unwrap()
        .status;
    status.features = FEATURES.iter().map(|f| f.to_string()).collect();
    rig.env
        .cluster
        .update_status::<NodeSpec>(old, &status)
        .await
        .unwrap();
    until("the defaults are installed", || defaults_marked(&rig.env)).await;
    // 계획 82: 깐 이름 목록(사용자가 먼저 만든 같은 이름도 깐 것으로 적는다)
    let mut listed = defaults_listed(&rig.env);
    listed.sort();
    let mut all: Vec<String> = installable_defaults()
        .into_iter()
        .map(|(n, _)| n.to_string())
        .collect();
    all.sort();
    assert_eq!(listed, all);
    let rules = default_rules(&rig.env);
    let names: Vec<&str> = rules.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "default-audit-chain-broken",
            "default-audit-retention-short",
            "default-audit-write-failed",
            "default-backup-store-unavailable",
            "default-backup-suspicious",
            "default-backup-verify-failed",
            "default-bond-degraded",
            "default-bucket-key-expiring",
            "default-bucket-nearly-full",
            "default-ca-request-waiting",
            "default-capacity-runway",
            "default-ceph-fs-down",
            "default-ceph-fs-no-standby",
            "default-certificate-expiring",
            "default-dhcp-failing",
            "default-dr-replica-failed",
            "default-dr-rpo-exceeded",
            "default-dr-run-failed",
            "default-dr-source-returned",
            "default-evpn-down",
            "default-ft-failover",
            "default-ft-seed-failed",
            "default-ft-unprotected",
            "default-gpu-ecc-uncorrectable",
            "default-gpu-missing",
            "default-gpu-pool-exhausted",
            "default-gpu-temperature",
            "default-gpu-xid",
            "default-ha-capacity-insufficient",
            "default-hw-disk-failing",
            "default-hw-memory-errors",
            "default-hw-psu-redundancy-lost",
            "default-hw-raid-degraded",
            "default-key-provider-unreachable",
            "default-node-exec-log-tampered",
            "default-node-fc-port-down",
            "default-node-joined",
            "default-node-link-down",
            "default-node-lockdown-overridden",
            "default-node-memory-low",
            "default-node-offline",
            "default-node-secrets-locked",
            "default-node-trust-unapproved",
            "default-node-unknown-executable",
            "default-node-unstable",
            "default-node-untrusted",
            "default-node-wake-failed",
            "default-overcommit-exceeded",
            "default-pool-lock-host-conflict",
            "default-pool-path-down",
            "default-port-mirror-failed",
            "default-ransomware-suspected",
            "default-realm-credential-expiring",
            "default-recovery-proof-failed",
            "default-recovery-proof-overdue",
            "default-remediation-waiting",
            "default-vm-trust-violated",
            "default-remote-token-expiring",
            "default-router-bgp-down",
            "default-s3-down",
            "default-s3-gateway-down",
            "default-sdn-auto-failed",
            "default-sdn-quorum-lost",
            "default-security-advisory",
            "default-share-failed",
            "default-share-nearly-full",
            "default-token-reuse-detected",
            "default-usb-disconnected",
            "default-vm-memory-refault",
            "default-wire-encryption-failed",
        ]
    );
    assert!(rules.iter().all(|r| r.spec.targets.is_empty()));
    let (_, mine) = admin.get("/alert-rules/default-vm-failed").await;
    assert_eq!(mine["spec"]["severity"], "critical", "{mine}");
    assert_eq!(mine["spec"]["targets"], json!(["ops"]));
    assert!(mine.get("labels").is_none(), "{mine}");
    // 웹이 보는 목록 응답에도 라벨이 있다.
    let (_, list) = admin.get("/alert-rules").await;
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["labels"]["orbivisor.io/default"] == "true"),
        "{list}"
    );

    // 지운 규칙은 다시 생기지 않는다(새 엔진 — 새 리더처럼 메모리가 비어도).
    let (status, _) = admin.delete("/alert-rules/default-node-joined").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    engine.shutdown().await;
    let engine = rig.engine();
    settle().await;
    assert_eq!(default_rules(&rig.env).len(), 67 + host_trust_defaults());
    assert!(
        admin
            .get("/alert-rules/default-node-joined")
            .await
            .0
            .is_client_error()
    );
    engine.shutdown().await;
}

/// 대상 없는 규칙(계획 79)은 울려서 `/alerts`에 보이지만 아무 데도 보내지 않는다. 권하는 묶음도 대상 없이 만든다.
#[tokio::test]
async fn screen_only_rules_fire_on_screen_and_send_nothing() {
    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    rig.rule(
        "down-screen",
        json!({"condition": {"kind": "node_offline"}, "severity": "critical", "targets": []}),
    )
    .await;
    rig.rule(
        "down-ops",
        json!({"condition": {"kind": "node_offline"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let (status, body) = admin
        .post("/alert-rules/link-defaults", json!({"targets": []}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["created"][0]["spec"]["targets"], json!([]), "{body}");
    add_node(
        &rig.env,
        "n2",
        NodeStatus {
            online: false,
            ..NodeStatus::default()
        },
    )
    .await;
    let engine = rig.engine();
    let a = rig
        .wait_alerts(|a| {
            a["alerts"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|a| a["state"] == "firing")
                .count()
                == 2
        })
        .await;
    assert_eq!(a["alerts"][0]["rule_name"], "down-screen", "{a}");
    assert_eq!(a["alerts"][0]["subject"]["name"], "n2");
    let hits = rig.hook.wait(1).await;
    settle().await;
    let hits_now = rig.hook.hits();
    assert_eq!(hits_now.len(), 1, "{hits_now:?}");
    assert_eq!(hits[0].path, "/ops");
    assert_eq!(hits[0].json()["rule"], "down-ops");
    let (_, history) = admin
        .get(&format!(
            "/alerts/history?since=0&until={}",
            T0 + 86_400_000
        ))
        .await;
    let rules: Vec<&str> = history["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["rule"].as_str().unwrap())
        .collect();
    assert_eq!(rules, ["down-ops"], "{history}");
    engine.shutdown().await;
}

/// 합류(계획 79): 합류를 받은 API가 남긴 라벨(합류 시각)로 리더가 한 번 울리고, 1시간 뒤 풀린다(기본 규칙처럼 다시
/// 보내지도, 풀림을 알리지도 않는다). 라벨이 없는 노드(첫 노드·옛 합류)와 오래전 합류는 울리지 않는다.
#[tokio::test]
async fn node_joined_fires_once_and_clears_after_the_window() {
    use orbivisor_types::alert::{JOINED_AT_LABEL, NODE_JOINED_WINDOW_MS};
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    rig.rule(
        "joined",
        json!({"condition": {"kind": "node_joined"}, "severity": "warning", "targets": ["ops"],
               "repeat_secs": 0, "send_resolved": false}),
    )
    .await;
    for (name, at) in [
        ("n2", Some(T0 - 1_000)),
        ("n3", None),
        ("n4", Some(T0 - 2 * NODE_JOINED_WINDOW_MS)),
    ] {
        let id = add_node(
            &rig.env,
            name,
            NodeStatus {
                online: true,
                ..NodeStatus::default()
            },
        )
        .await;
        if let Some(at) = at {
            let node = rig.env.cluster.get::<NodeSpec>(id).unwrap().unwrap();
            let mut labels = node.labels.clone();
            labels.insert(JOINED_AT_LABEL.into(), at.to_string());
            rig.env
                .cluster
                .update_spec(id, None, labels, &node.spec)
                .await
                .unwrap();
        }
    }
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let v = hits[0].json();
    assert_eq!(v["state"], "firing", "{v}");
    assert_eq!(v["rule"], "joined");
    assert_eq!(v["subject"]["kind"], "node");
    assert_eq!(v["subject"]["name"], "n2");
    assert!(
        v["detail"]
            .as_str()
            .unwrap()
            .contains("n2 joined the cluster"),
        "{v}"
    );
    let a = rig.wait_alerts(|a| state_of(a) == ["firing"]).await;
    assert_eq!(a["alerts"][0]["subject"]["name"], "n2");

    // 1시간이 지나면 거짓이 되고, 해제 대기 뒤 풀린다 — 알리지 않는다.
    rig.clock.advance(NODE_JOINED_WINDOW_MS);
    rig.wait_alerts(|a| a["alerts"][0]["clear_since"].is_i64())
        .await;
    rig.clock.advance(RESOLVE_AFTER_MS);
    rig.wait_alerts(|a| a["alerts"] == json!([])).await;
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1, "{:?}", rig.hook.hits());
    engine.shutdown().await;
}

/// "기본 규칙에 알림 대상 붙이기"(계획 79): 기본 라벨 규칙 모두에 없는 대상만 더하고, 라벨 없는 규칙은 그대로 둔다.
/// SDN 정족수는 기본 안전 규칙(`default-sdn-quorum-lost`, 계획 79)이 맡는다: 그 규칙이 있으면 "SDN 경보 켜기"는 같은 조건의
/// `sdn-quorum-lost`를 만들지 않고(있는 것으로 알린다), 리더 엔진은 앞 판이 만든 권하는 그대로의 `sdn-quorum-lost`를 — 대상은
/// 기본 규칙에 옮기고 — 지운다(같은 사건에 경보 두 벌). 손으로 고친 것은 둔다.
#[tokio::test]
async fn sdn_quorum_rule_is_not_doubled_by_the_default_rule() {
    let mut rig = Rig::start().await;
    rig.install_defaults = true;
    rig.target("ops", "json").await;
    let admin = rig.env.admin().await;
    // 앞 판: 기본 규칙이 깔리기 전에 "SDN 경보 켜기"(대상 ops)
    let (status, body) = admin
        .post("/alert-rules/sdn-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["created"].as_array().unwrap().len(), 12, "{body}");
    let engine = rig.engine();
    let deadline = tokio::time::Instant::now() + WAIT;
    while !admin
        .get("/alert-rules/sdn-quorum-lost")
        .await
        .0
        .is_client_error()
    {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (_, kept) = admin.get("/alert-rules/default-sdn-quorum-lost").await;
    assert_eq!(kept["spec"]["targets"], json!(["ops"]), "{kept}");
    assert_eq!(kept["labels"]["orbivisor.io/default"], "true", "{kept}");
    assert_eq!(
        admin.get("/alert-rules/sdn-chassis-down").await.0,
        StatusCode::OK
    );
    // 다시 켜도 정족수 규칙은 만들지 않는다.
    let (status, _) = admin.delete("/alert-rules/sdn-chassis-down").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = admin
        .post("/alert-rules/sdn-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let created: Vec<&str> = body["created"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(created, ["sdn-chassis-down"], "{body}");
    assert!(
        body["existing"]
            .as_array()
            .unwrap()
            .contains(&json!("sdn-quorum-lost")),
        "{body}"
    );
    assert!(
        admin
            .get("/alert-rules/sdn-quorum-lost")
            .await
            .0
            .is_client_error()
    );
    engine.shutdown().await;

    // 손으로 고친 것(심각도)은 둔다.
    let mut rig = Rig::start().await;
    rig.install_defaults = true;
    rig.rule(
        "sdn-quorum-lost",
        json!({"condition": {"kind": "sdn_quorum_lost"}, "severity": "warning", "targets": []}),
    )
    .await;
    let admin = rig.env.admin().await;
    let engine = rig.engine();
    let deadline = tokio::time::Instant::now() + WAIT;
    while admin.get("/alert-rules/default-sdn-quorum-lost").await.0 != StatusCode::OK {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    settle().await;
    assert_eq!(
        admin.get("/alert-rules/sdn-quorum-lost").await.0,
        StatusCode::OK
    );
    engine.shutdown().await;
}

#[tokio::test]
async fn targets_are_attached_to_every_default_rule() {
    let rig = Rig::start().await;
    let admin = rig.env.admin().await;
    rig.target("ops", "json").await;
    rig.target("pager", "json").await;
    for (name, labels, targets) in [
        (
            "default-node-offline",
            json!({"orbivisor.io/default": "true"}),
            json!([]),
        ),
        (
            "default-vm-failed",
            json!({"orbivisor.io/default": "true"}),
            json!(["ops"]),
        ),
        ("mine", json!({}), json!([])),
    ] {
        let (status, body) = admin
            .post(
                "/alert-rules",
                json!({"name": name, "labels": labels, "spec": {"condition": {"kind": "node_offline"},
                       "severity": "warning", "targets": targets}}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = admin
        .post("/alert-rules/attach-defaults", json!({"targets": ["ops"]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["updated"], json!(["default-node-offline"]));
    assert_eq!(body["unchanged"], json!(["default-vm-failed"]));
    let (status, body) = admin
        .post(
            "/alert-rules/attach-defaults",
            json!({"targets": ["ops", "pager"]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["updated"],
        json!(["default-node-offline", "default-vm-failed"])
    );
    let (_, r) = admin.get("/alert-rules/default-vm-failed").await;
    assert_eq!(r["spec"]["targets"], json!(["ops", "pager"]));
    assert_eq!(r["labels"]["orbivisor.io/default"], "true");
    let (_, r) = admin.get("/alert-rules/mine").await;
    assert_eq!(r["spec"]["targets"], json!([]));
    // 없는 대상·빈 목록은 400이고 아무것도 바꾸지 않는다.
    for targets in [json!(["nope"]), json!([])] {
        let got = admin
            .post("/alert-rules/attach-defaults", json!({"targets": targets}))
            .await;
        assert_eq!(got.0, StatusCode::BAD_REQUEST, "{:?}", got.1);
    }
    let (_, r) = admin.get("/alert-rules/default-node-offline").await;
    assert_eq!(r["spec"]["targets"], json!(["ops", "pager"]));
    // viewer는 못 한다.
    let viewer = rig.env.user("viewer1", "viewer").await;
    assert_eq!(
        viewer
            .post("/alert-rules/attach-defaults", json!({"targets": ["ops"]}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}

// ---- 하드웨어(계획 82-6) ----

fn hardware(components: Value) -> Option<orbivisor_types::hardware::HardwareStatus> {
    Some(
        serde_json::from_value(json!({
            "overall": "critical",
            "sources": [{ "kind": "ipmi", "state": "ok" }],
            "components": components,
        }))
        .unwrap(),
    )
}

/// 하나짜리 하드웨어 규칙은 부품마다 경보(경보 키·제목·webhook에 부품), 노드 전체의 것(PSU 이중화)은 부품 없이 하나다. 하드웨어
/// 잎만 있는 트리는 리더가 노드마다 보고 맞은 부품을 `matched`에 싣는다. 부품이 낫으면 60초 뒤 풀린다.
#[tokio::test]
async fn hardware_alerts_fire_per_component_and_resolve() {
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    let broken = json!([
        { "kind": "psu", "id": "PSU1", "health": "ok", "source": "ipmi" },
        { "kind": "psu", "id": "PSU2", "health": "critical", "reason": "no input power", "source": "ipmi" },
        { "kind": "fan", "id": "Fan3", "health": "critical", "source": "ipmi" },
        { "kind": "disk", "id": "nvme0n1", "health": "ok", "source": "smart", "wear_percent": 93 }
    ]);
    let svc01 = add_node(
        &rig.env,
        "svc01",
        NodeStatus {
            online: true,
            features: FEATURES.iter().map(|f| f.to_string()).collect(),
            hardware: hardware(broken),
            ..NodeStatus::default()
        },
    )
    .await;
    rig.rule(
        "psu",
        json!({"condition": {"kind": "hw_psu_failed"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "redundancy",
        json!({"condition": {"kind": "hw_psu_redundancy_lost"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "wear",
        json!({"condition": {"kind": "hw_disk_failing", "level": "critical", "wear_percent": 90},
               "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "hw-risk",
        json!({"condition": {"kind": "any", "of": [{"kind": "hw_fan_failed"}, {"kind": "hw_temperature"}]},
               "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(4).await;
    let by_rule = |hits: &[Hit], rule: &str, state: &str| -> Value {
        hits.iter()
            .map(Hit::json)
            .find(|h| h["rule"] == rule && h["state"] == state)
            .unwrap_or_else(|| panic!("no {state} {rule} in {hits:?}"))
    };
    let psu = by_rule(&hits, "psu", "firing");
    assert_eq!(
        psu["subject"],
        json!({ "kind": "node", "id": svc01, "name": "svc01", "node": "svc01", "component": "PSU2" }),
        "{psu}"
    );
    assert_eq!(psu["detail"], "PSU2: no input power", "{psu}");
    assert!(
        psu["title"]
            .as_str()
            .unwrap()
            .ends_with("psu on svc01/PSU2"),
        "{psu}"
    );
    let red = by_rule(&hits, "redundancy", "firing");
    assert!(red["subject"].get("component").is_none(), "{red}");
    assert_eq!(
        red["detail"], "PSU redundancy lost (1 of 2 PSUs ok): PSU2: no input power",
        "{red}"
    );
    let wear = by_rule(&hits, "wear", "firing");
    assert_eq!(wear["subject"]["component"], "nvme0n1", "{wear}");
    assert_eq!(wear["detail"], "nvme0n1: wear 93%", "{wear}");
    let tree = by_rule(&hits, "hw-risk", "firing");
    assert_eq!(
        tree["matched"][0]["text"], "hw.fan_failed: Fan3 critical",
        "{tree}"
    );
    assert!(tree["subject"].get("component").is_none(), "{tree}");
    let rule = rig
        .env
        .cluster
        .get_by_name::<orbivisor_types::alert::AlertRuleSpec>("psu")
        .unwrap()
        .unwrap();
    assert_eq!(
        rule.status.active[0].key(),
        format!("{}/node/{svc01}/hw/PSU2", rule.id)
    );
    // 값만 바뀌면 그대로다(다시 보내지 않음).
    settle().await;
    assert_eq!(rig.hook.hits().len(), 4);

    // PSU2가 돌아옴 → 이중화·PSU 경보가 60초 뒤 풀린다.
    let mut status = rig
        .env
        .cluster
        .get::<NodeSpec>(svc01)
        .unwrap()
        .unwrap()
        .status;
    status.hardware = hardware(json!([
        { "kind": "psu", "id": "PSU1", "health": "ok", "source": "ipmi" },
        { "kind": "psu", "id": "PSU2", "health": "ok", "source": "ipmi" },
        { "kind": "fan", "id": "Fan3", "health": "critical", "source": "ipmi" },
        { "kind": "disk", "id": "nvme0n1", "health": "ok", "source": "smart", "wear_percent": 93 }
    ]));
    rig.env
        .cluster
        .update_status::<NodeSpec>(svc01, &status)
        .await
        .unwrap();
    settle().await;
    rig.clock.advance(RESOLVE_AFTER_MS + 1_000);
    let hits = rig.hook.wait(6).await;
    by_rule(&hits, "psu", "resolved");
    by_rule(&hits, "redundancy", "resolved");
    settle().await;
    assert_eq!(rig.hook.hits().len(), 6, "{:?}", rig.hook.hits());
    engine.shutdown().await;
}

/// 리더는 오프라인 노드의 전원을 그 노드 펜싱 방법으로 읽어(끄지 않음) `node_offline` 알림에 붙이고 `node_power_off`로
/// 알린다. 펜싱 설정이 없는 노드는 모름이라 `node_power_off`가 울리지 않는다.
#[tokio::test]
async fn offline_nodes_carry_the_power_reading() {
    use orbivisor_types::fence::{CommandFence, FenceMethod, NodeFenceSpec};
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    let mut ids = Vec::new();
    for (name, status) in [("node2", Some("echo off")), ("node3", None)] {
        let id = add_node(
            &rig.env,
            name,
            NodeStatus {
                online: false,
                features: FEATURES.iter().map(|f| f.to_string()).collect(),
                ..NodeStatus::default()
            },
        )
        .await;
        if let Some(status) = status {
            let mut fence = Resource::new(
                name,
                NodeFenceSpec {
                    methods: vec![FenceMethod::Command(CommandFence {
                        off: "false".into(),
                        status: status.into(),
                        on: None,
                    })],
                },
            );
            fence.id = id;
            rig.env.cluster.create(&fence).await.unwrap();
        }
        ids.push(id);
    }
    rig.rule(
        "down",
        json!({"condition": {"kind": "node_offline"}, "severity": "critical", "for_secs": 60, "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "off",
        json!({"condition": {"kind": "node_power_off"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let off = hits[0].json();
    assert_eq!(off["rule"], "off", "{off}");
    assert_eq!(off["subject"]["name"], "node2", "{off}");
    assert_eq!(off["detail"], "power: off (BMC — command)", "{off}");
    // 지속 시간 뒤 노드 꺼짐: 전원 줄이 붙는다.
    rig.clock.advance(61_000);
    let hits = rig.hook.wait(3).await;
    let down = |name: &str| -> Value {
        hits.iter()
            .map(Hit::json)
            .find(|h| h["rule"] == "down" && h["subject"]["name"] == name)
            .unwrap_or_else(|| panic!("no down for {name}: {hits:?}"))
    };
    assert_eq!(down("node2")["detail"], "power: off (BMC — command)");
    assert_eq!(
        down("node3")["detail"],
        "power: unknown (no power fencing configured)"
    );
    settle().await;
    assert_eq!(rig.hook.hits().len(), 3, "{:?}", rig.hook.hits());
    // 지금 평가는 리더 엔진의 전원 읽기를 모른다(덧말).
    let (status, body) = rig
        .env
        .admin()
        .await
        .post(
            "/alert-rules/-preview",
            json!({"spec": {"condition": {"kind": "node_power_off"}, "severity": "warning", "targets": []}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["notes"]
            .to_string()
            .contains("node_power_off shows as unknown"),
        "{body}"
    );
    engine.shutdown().await;
}

/// 속도 낮아짐(`speed_drop`): 기억한 가장 높은 속도보다 낮게 붙은 포트도 포트마다 경보다.
#[tokio::test]
async fn link_alerts_see_speed_drops() {
    use orbivisor_types::node::NodeInterface;
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    let interfaces: Vec<NodeInterface> = serde_json::from_value(json!([
        { "name": "ens1f0", "kind": "ethernet", "state": "up", "carrier": true, "speed_mbps": 1000,
          "addresses": ["10.10.0.11/24"] }
    ]))
    .unwrap();
    let known = serde_json::from_value(json!([
        { "name": "ens1f0", "kind": "ethernet", "role": "service", "addresses": ["10.10.0.11"],
          "last_seen_ms": 1, "speed_mbps": 10000 }
    ]))
    .unwrap();
    add_node(
        &rig.env,
        "svc01",
        NodeStatus {
            online: true,
            features: FEATURES.iter().map(|f| f.to_string()).collect(),
            interfaces,
            known_ports: known,
            ..NodeStatus::default()
        },
    )
    .await;
    rig.rule(
        "slow",
        json!({"condition": {"kind": "node_link_down", "speed_drop": true}, "severity": "warning",
               "for_secs": 0, "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "down-only",
        json!({"condition": {"kind": "node_link_down"}, "severity": "warning", "for_secs": 0, "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let v = hits[0].json();
    assert_eq!(v["rule"], "slow", "{v}");
    assert_eq!(v["subject"]["port"], "ens1f0", "{v}");
    assert_eq!(
        v["detail"], "ens1f0 runs at 1 Gb/s (was 10 Gb/s) on svc01",
        "{v}"
    );
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1);
    engine.shutdown().await;
}

/// HA 검사 관찰(계획 82 §8.4): 관찰 기록 Task(`ha-check-observe`)마다 그 노드를 대상으로 한 번 알린다(규칙 전의 오래된 기록은
/// 보내지 않음). 트리에는 넣지 못한다.
#[tokio::test]
async fn ha_check_observations_are_sent_once() {
    use orbivisor_types::ha_check::HaCheckAction;
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    let record = |detail: &str, finished_at: u64| {
        let mut t: orbivisor_types::task::Task = Resource::new(
            "",
            TaskSpec {
                op: TaskOp::HaCheckObserve {
                    check: "rack".into(),
                    would: HaCheckAction::Fence,
                    branches: vec!["link(bond0) and pool(nas)".into()],
                    leaves: vec![],
                    detail: detail.into(),
                },
                target: rig.env.node,
                node: rig.env.node,
            },
        );
        t.name = t.id.to_string();
        t.status = TaskStatus::record(TaskState::Succeeded, None);
        t.status.finished_at = Some(finished_at);
        t
    };
    // 엔진의 시계(T0) 기준: 한 시간 전의 기록은 보내지 않는다.
    rig.env
        .cluster
        .create(&record("old", T0 as u64 - 3_600_000))
        .await
        .unwrap();
    rig.rule(
        "observed",
        json!({"condition": {"kind": "ha_check_observed"}, "severity": "info", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    settle().await;
    rig.env
        .cluster
        .create(&record("would power off the node", T0 as u64 + 1000))
        .await
        .unwrap();
    let hits = rig.hook.wait(1).await;
    let v = hits[0].json();
    assert_eq!(v["state"], "event", "{v}");
    assert_eq!(v["rule"], "observed");
    assert_eq!(v["subject"]["kind"], "node");
    assert_eq!(v["subject"]["id"], rig.env.node.to_string());
    assert_eq!(
        v["detail"],
        "HA check rack (observe mode) would fence: would power off the node"
    );
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1, "{:?}", rig.hook.hits());
    engine.shutdown().await;
    // 트리에는 넣지 못한다.
    let admin = rig.env.admin().await;
    let (status, body) = admin
        .post(
            "/alert-rules",
            json!({"name": "t", "spec": {"condition": {"kind": "any", "of": [
                {"kind": "ha_check_observed"}, {"kind": "node_offline"}]}, "severity": "info", "targets": []}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        "condition.of[0]: ha_check_observed is an event the leader sends once; it cannot go in a condition tree, keep it as its own rule"
    );
}

// ---- 계획 81 용량 조건 ----

/// 기능 하나를 뒤늦게 알린 노드가 있어도 그 기능의 기본 규칙이 빠지지 않는다(Q-890).
#[tokio::test]
async fn defaults_of_a_late_feature_are_still_added() {
    use orbivisor_types::node::AUDIT_CHAIN;
    let mut rig = Rig::start().await;
    rig.install_defaults = true;
    let all: Vec<String> = FEATURES.iter().map(|f| f.to_string()).collect();
    let mut status = NodeStatus {
        online: true,
        features: all.iter().filter(|f| *f != AUDIT_CHAIN).cloned().collect(),
        ..NodeStatus::default()
    };
    let late = add_node(&rig.env, "late1", status.clone()).await;
    let chain = |env: &Env| {
        default_rules(env)
            .iter()
            .filter(|r| r.spec.condition.is_audit_chain())
            .count()
    };
    let _engine = rig.engine();
    until("the defaults are installed", || defaults_marked(&rig.env)).await;
    settle().await;
    assert_eq!(chain(&rig.env), 0);
    status.features = all;
    rig.env
        .cluster
        .update_status::<NodeSpec>(late, &status)
        .await
        .unwrap();
    until("the late default", || chain(&rig.env) > 0).await;
}

/// 기본 규칙이 이미 깔린 클러스터(계획 79)에도 용량 기본 규칙 둘은 모든 노드가 `capacity-forecast`를 알게 된 뒤 한 번 더한다
/// (따로 표지). 그 전에는 용량 조건 규칙을 받지 않고(409), 지운 용량 규칙은 다시 생기지 않는다.
#[tokio::test]
async fn capacity_default_rules_are_added_once_after_every_node_knows_capacity_forecast() {
    let mut rig = Rig::start().await;
    rig.install_defaults = true;
    let admin = rig.env.admin().await;
    // 계획 80 노드(뒤 판의 기능 셋을 모름)
    let old_features: Vec<String> = FEATURES
        .iter()
        .filter(|f| {
            ![
                CAPACITY_FORECAST,
                orbivisor_types::node::RULE_BUILDER,
                orbivisor_types::node::HARDWARE_HEALTH,
            ]
            .contains(*f)
        })
        .map(|f| f.to_string())
        .collect();
    let old = add_node(
        &rig.env,
        "old1",
        NodeStatus {
            online: true,
            features: old_features,
            ..NodeStatus::default()
        },
    )
    .await;
    for condition in [
        json!({"kind": "ha_capacity_insufficient"}),
        json!({"kind": "capacity_runway", "days": 14}),
    ] {
        let got = admin
            .post(
                "/alert-rules",
                json!({"name": "r", "spec": {"condition": condition, "severity": "warning", "targets": []}}),
            )
            .await;
        assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    }
    let capacity_marked = |env: &Env| {
        env.cluster
            .get_by_name::<orbivisor_types::settings::SettingsSpec>(
                orbivisor_types::settings::SETTINGS_NAME,
            )
            .unwrap()
            .and_then(|s| s.status.alerts)
            .is_some_and(|a| a.capacity_defaults_installed)
    };
    let has = |env: &Env, name: &str| default_rules(env).iter().any(|r| r.name == name);

    // 업그레이드 중: 계획 79 규칙만 깔고 용량 규칙은 아직
    let engine = rig.engine();
    until("the defaults are installed", || defaults_marked(&rig.env)).await;
    settle().await;
    assert_eq!(default_rules(&rig.env).len(), 13);
    assert!(!capacity_marked(&rig.env));
    assert!(!has(&rig.env, "default-ha-capacity-insufficient"));

    // 마지막 노드가 올라오면 둘을 더한다.
    let mut status = rig
        .env
        .cluster
        .get::<NodeSpec>(old)
        .unwrap()
        .unwrap()
        .status;
    status.features = FEATURES.iter().map(|f| f.to_string()).collect();
    rig.env
        .cluster
        .update_status::<NodeSpec>(old, &status)
        .await
        .unwrap();
    until("the capacity defaults are installed", || {
        capacity_marked(&rig.env)
    })
    .await;
    // 용량 둘과 하드웨어 넷(계획 82), 오버커밋 하나(계획 86), host_id 겹침 하나(계획 91-4), SDN 자동 관리 하나(계획 92),
    // 깨우기 실패 하나(계획 93), 키 공급자 하나(계획 103-4), 내장 DHCP 하나(계획 107), 노드 불안정 하나(계획 117),
    // 무중단 이중화 셋(계획 177), 노드 간 암호화 하나(계획 182), 포트 미러링 하나(계획 183), 라우터 BGP 하나(계획 184), EVPN 하나(계획 185), USB 하나(계획 187), FC 포트 하나(계획 189), CephFS 둘과 공유 폴더 둘(계획 194), S3 버킷 둘(계획 195), 연속 복제 하나(계획 196), 정기 복구 테스트 둘(계획 202)
    assert_eq!(default_rules(&rig.env).len(), 69 + host_trust_defaults());
    let (_, ha) = admin
        .get("/alert-rules/default-ha-capacity-insufficient")
        .await;
    assert_eq!(
        ha["spec"]["condition"],
        json!({"kind": "ha_capacity_insufficient", "level": "insufficient"}),
        "{ha}"
    );
    assert_eq!(ha["spec"]["for_secs"], 300, "{ha}");
    let (_, runway) = admin.get("/alert-rules/default-capacity-runway").await;
    assert_eq!(
        runway["spec"]["condition"],
        json!({"kind": "capacity_runway", "days": 30}),
        "{runway}"
    );

    // 지운 용량 규칙은 다시 생기지 않는다(새 엔진도).
    let (status, _) = admin.delete("/alert-rules/default-capacity-runway").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    engine.shutdown().await;
    let engine = rig.engine();
    settle().await;
    assert_eq!(default_rules(&rig.env).len(), 68 + host_trust_defaults());
    assert!(!has(&rig.env, "default-capacity-runway"));
    engine.shutdown().await;
}

/// HA 가능 노드(프로세스 펜싱, 60초 뒤 복구)를 저장소에 직접 만든다.
async fn ha_node(env: &Env, name: &str) -> Uuid {
    add_node(
        env,
        name,
        NodeStatus {
            online: true,
            cpus: 4,
            memory_mib: 8192,
            hypervisor: "mock".into(),
            arch: Some(orbivisor_types::vm::Arch::Aarch64),
            ha: Some(NodeHa {
                fencing: Fencing::Process,
                recover_after_secs: 60,
                fence_after_secs: None,
            }),
            features: FEATURES.iter().map(|f| f.to_string()).collect(),
            ..NodeStatus::default()
        },
    )
    .await
}

/// `ha_capacity_insufficient`(계획 81): 리더 HA 관리자의 N+1 판정이 모자라면 `for_secs`(300초) 뒤 울리고(문구에 어느 노드가
/// 죽으면 무엇이 왜 못 켜지는지), 모자람이 풀리면 해제한다.
#[tokio::test]
async fn ha_capacity_insufficient_fires_after_for_secs_and_resolves() {
    use orbivisor_cluster::types::{LeaderRequest, NodeId};
    use orbivisor_types::placement::{HaGroupNode, HaGroupSpec, HaGroupStatus};
    use orbivisor_types::vm::{PowerState, Vm, VmHa, VmPhase, VmSpec, VmStatus};

    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    rig.rule(
        "ha-short",
        json!({"condition": {"kind": "ha_capacity_insufficient"}, "for_secs": 300,
               "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let a = ha_node(&rig.env, "a").await;
    let b = ha_node(&rig.env, "b").await;
    let group: Resource<HaGroupSpec, HaGroupStatus> = Resource::new(
        "only-a",
        HaGroupSpec {
            nodes: vec![HaGroupNode {
                node: "a".into(),
                priority: 1,
            }],
            restricted: true,
            nofailback: false,
            node_group: None,
        },
    );
    rig.env.cluster.create(&group).await.unwrap();
    // a에서 켜진 HA VM 둘: x는 b로 옮길 수 있고, y는 a에만 묶여 a가 죽으면 켜지 못한다.
    let mut ids = HashMap::new();
    for (name, group) in [("x", None), ("y", Some("only-a"))] {
        let mut spec: VmSpec =
            serde_json::from_value(common::vm_request(name)["spec"].clone()).unwrap();
        spec.memory_mib = 2048;
        spec.nics.clear();
        spec.node = Some(a);
        spec.ha = Some(VmHa {
            group: group.map(String::from),
            ..Default::default()
        });
        spec.power = PowerState::Running;
        let mut vm: Vm = Resource::new(name, spec);
        vm.status = VmStatus {
            phase: VmPhase::Running,
            node: Some(a),
            pid: Some(4242),
            ..Default::default()
        };
        rig.env.cluster.create(&vm).await.unwrap();
        ids.insert(name, vm.id);
    }
    for n in [a, b] {
        rig.env
            .cluster
            .execute_as_leader(LeaderRequest::RenewLease {
                node: NodeId(n),
                checks: vec![],
                load: None,
            })
            .await
            .unwrap();
    }
    // HA 관리자와 엔진이 같은 게시판을 보도록 API 서버의 상태(같은 장부·지표)에 함께 띄운다.
    let state = rig.env.state.clone();
    let manager = HaManager::spawn(
        state.clone(),
        HaManagerConfig {
            tick: Duration::from_millis(100),
            plan_every: Duration::from_millis(200),
            ..Default::default()
        },
    );
    let engine = rig.engine_on(state, fast_sender());

    // 모자라도 300초 전에는 pending이고 알리지 않는다.
    let a_alerts = |v: &Value| -> Vec<String> {
        v["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["rule_name"] == "ha-short")
            .map(|x| {
                format!(
                    "{}:{}",
                    x["subject"]["name"].as_str().unwrap(),
                    x["state"].as_str().unwrap()
                )
            })
            .collect()
    };
    rig.wait_alerts(|v| a_alerts(v) == ["a:pending"]).await;
    rig.clock.advance(200_000);
    settle().await;
    assert!(rig.hook.hits().is_empty());
    rig.clock.advance(100_000);
    let hits = rig.hook.wait(1).await;
    let fired = hits[0].json();
    assert_eq!(fired["state"], "firing", "{fired}");
    assert_eq!(fired["subject"]["kind"], "node", "{fired}");
    assert_eq!(fired["subject"]["name"], "a", "{fired}");
    let detail = fired["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("If a fails, 1 HA VM cannot start (y: "),
        "{detail}"
    );
    rig.wait_alerts(|v| a_alerts(v) == ["a:firing"]).await;

    // y를 지우면 a가 죽어도 모두 켜진다 → 해제(조건이 거짓인 채 60초)
    rig.env
        .cluster
        .delete::<VmSpec>(ids["y"], None)
        .await
        .unwrap();
    // 미리 고르기가 새 판정을 낼 때까지 기다린 뒤 해제 대기를 지난다.
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, r) = rig.env.admin().await.get("/ha/readiness").await;
        if r["readiness"]["level"] == "ok" {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{r}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    settle().await;
    rig.clock.advance(RESOLVE_AFTER_MS + 1_000);
    let hits = rig.hook.wait(2).await;
    assert_eq!(hits[1].json()["state"], "resolved", "{:?}", hits[1].json());
    rig.wait_alerts(|v| a_alerts(v).is_empty()).await;
    engine.shutdown().await;
    manager.shutdown().await;
}

/// `capacity_runway`(계획 81): 리더가 예측(`GET /forecast`와 같은 계산)을 받아, 풀 사용이 `days`일 안에 가득 차면 울린다
/// (문구에 날·80 % 구간). 날이 더 짧은 규칙은 울리지 않고, 자료가 모자란 노드·클러스터 자원도 울리지 않는다.
#[tokio::test]
async fn capacity_runway_fires_for_a_pool_filling_within_the_days() {
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    let admin = rig.env.admin().await;
    let dir = rig.env.dir.path().join("local");
    let (status, pool) = admin
        .post(
            "/storage-pools",
            json!({ "name": "local", "spec": { "backend": { "kind": "dir", "path": dir } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{pool}");
    common::mark_pool_ready(&rig.env.cluster, rig.env.node, "local").await;
    // 하루 10 MiB씩 1000 MiB에: 27일째 약 770 → 약 23일 뒤 가득
    rig.rule(
        "runway-30",
        json!({"condition": {"kind": "capacity_runway", "days": 30}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "runway-3",
        json!({"condition": {"kind": "capacity_runway", "days": 3}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let v = hits[0].json();
    assert_eq!(v["rule"], "runway-30", "{v}");
    assert_eq!(v["subject"]["kind"], "pool", "{v}");
    assert_eq!(v["subject"]["name"], "local", "{v}");
    let detail = v["detail"].as_str().unwrap();
    // 노드 로컬 풀은 어느 노드의 것인지 붙는다(노드 이름은 시험 틀이 정함)
    assert!(
        detail.starts_with("pool local on ") && detail.contains(" used may be full in "),
        "{detail}"
    );
    assert!(detail.contains("80 % range"), "{detail}");
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1, "{:?}", rig.hook.hits());
    let a = rig.alerts().await;
    let firing: Vec<_> = a["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| (x["rule_name"].clone(), x["subject"]["kind"].clone()))
        .collect();
    assert_eq!(firing, [(json!("runway-30"), json!("pool"))], "{a}");
    engine.shutdown().await;
}

/// 계획 86: `overcommit_exceeded` — 노드의 켜기로 된 VM 몫이 설정 비율의 할당 가능을 넘으면(비율을 낮춘 뒤) 그 노드에
/// 울리고, 비율을 올리거나 한도를 끄면 풀린다. 한도가 없으면 울리지 않는다. 트리에는 넣지 못한다.
#[tokio::test]
async fn overcommit_alerts_fire_per_node_and_resolve() {
    use orbivisor_types::vm::VmSpec;

    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    let admin = rig.env.admin().await;
    let (status, body) = admin
        .post(
            "/alert-rules",
            json!({"name": "tree", "spec": {"condition": {"kind": "any", "of": [
                {"kind": "node_offline"}, {"kind": "overcommit_exceeded"}]},
                "severity": "warning", "targets": ["ops"]}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    rig.rule(
        "oc",
        json!({"condition": {"kind": "overcommit_exceeded", "resource": "memory"},
               "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    // 어느 노드에도 들지 않는 메모리로 켜기로 된 VM(저장소에만 — 한도는 켜기를 막지만 이미 도는 VM이다)
    let vm: orbivisor_types::vm::Vm = Resource::new(
        "huge",
        serde_json::from_value::<VmSpec>(json!({
            "cpu": { "cores": 1 }, "memory_mib": 4_000_000, "machine": "virt",
            "power": "running", "node": rig.env.node,
        }))
        .unwrap(),
    );
    rig.env.cluster.create(&vm).await.unwrap();
    let engine = rig.engine();
    settle().await;
    assert!(rig.hook.hits().is_empty());

    let (status, body) = admin
        .patch("/settings", json!({"overcommit": {"cpu_pct": 1600}}), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hits = rig.hook.wait(1).await;
    let v = hits[0].json();
    assert_eq!(v["state"], "firing", "{v}");
    assert_eq!(v["rule"], "oc");
    assert_eq!(v["subject"]["kind"], "node");
    assert_eq!(v["subject"]["id"], rig.env.node.to_string());
    assert!(
        v["detail"]
            .as_str()
            .unwrap()
            .contains("is over its overcommit limit: 4000000 of"),
        "{v}"
    );

    let (status, body) = admin
        .patch("/settings", json!({"overcommit": null}), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    settle().await;
    rig.clock.advance(RESOLVE_AFTER_MS + 1000);
    let hits = rig.hook.wait(2).await;
    assert_eq!(hits[1].json()["state"], "resolved", "{:?}", hits[1].json());
    rig.wait_alerts(|a| state_of(a).is_empty()).await;
    engine.shutdown().await;
}

/// 계획 93-6: 깨우지 못한 대기 노드(`NodePower` 단계 `wake_failed`)에 `node_wake_failed`가 울리고, 그냥 대기인 노드는 조용하다.
/// 손으로 깨워 `active`가 되면 풀린다.
#[tokio::test]
async fn a_node_that_failed_to_wake_raises_node_wake_failed() {
    use orbivisor_types::dpm::{NodePower, NodePowerSpec, PowerPhase};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let all = || NodeStatus {
        online: false,
        features: orbivisor_types::node::FEATURES
            .iter()
            .map(|f| f.to_string())
            .collect(),
        ..NodeStatus::default()
    };
    let failed = add_node(&rig.env, "node2", all()).await;
    let asleep = add_node(&rig.env, "node3", all()).await;
    for (id, name, phase) in [
        (failed, "node2", PowerPhase::WakeFailed),
        (asleep, "node3", PowerPhase::Standby),
    ] {
        let mut p: NodePower = Resource::new(
            name,
            serde_json::from_value(json!({ "wake": [{ "kind": "bmc" }] })).unwrap(),
        );
        p.id = id;
        p.status.phase = phase;
        p.status.last_error = Some("the node did not come back within 15 minutes".into());
        rig.env.cluster.create(&p).await.unwrap();
    }
    rig.rule(
        "wake",
        json!({"condition": {"kind": "node_wake_failed"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.starts_with("*[Orbivisor test] FIRING critical: wake on node2*"),
        "{text}"
    );
    let admin = rig.env.admin().await;
    let (_, rule) = admin.get("/alert-rules/wake").await;
    assert_eq!(
        rule["status"]["active"].as_array().unwrap().len(),
        1,
        "{rule}"
    );
    assert_eq!(
        rule["status"]["active"][0]["subject"]["id"],
        failed.to_string()
    );
    // 깨어남 → 풀림
    let mut p = rig
        .env
        .cluster
        .get::<NodePowerSpec>(failed)
        .unwrap()
        .unwrap();
    p.status.phase = PowerPhase::Active;
    rig.env
        .cluster
        .update_status::<NodePowerSpec>(failed, &p.status)
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/wake").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 103-4: 노드 상태 `crypto.provider_errors`가 있는 온라인 노드에 `key_provider_unreachable`이 울리고(값 글에 공급자와
/// 까닭), 오류가 없어지면 풀린다.
#[tokio::test]
async fn a_node_without_a_provider_key_raises_key_provider_unreachable() {
    use orbivisor_types::node::{KeyProviderError, NodeCrypto};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let me = rig.env.node;
    let set = |errors: Vec<KeyProviderError>| {
        let cluster = rig.env.cluster.clone();
        async move {
            let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
            node.status.crypto = Some(NodeCrypto {
                ready_keks: Vec::new(),
                provider_errors: errors,
                tpm_keks: Vec::new(),
            });
            cluster
                .update_status::<NodeSpec>(me, &node.status)
                .await
                .unwrap();
        }
    };
    set(vec![KeyProviderError {
        provider: "kms".into(),
        error: "cannot reach the KMS: 10.0.0.9:5696: timed out".into(),
    }])
    .await;
    rig.rule(
        "keys",
        json!({"condition": {"kind": "key_provider_unreachable"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.starts_with("*[Orbivisor test] FIRING critical: keys on "),
        "{text}"
    );
    assert!(text.contains("kms: cannot reach the KMS"), "{text}");
    set(Vec::new()).await;
    let admin = rig.env.admin().await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/keys").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 172: 저장된 비밀의 지금 키가 없는 온라인 노드에 `node_secrets_locked`가 울리고, 키를 가지면 풀린다.
#[tokio::test]
async fn a_node_without_the_secrets_key_raises_node_secrets_locked() {
    use orbivisor_types::cluster::{ClusterSpec, SecretKeys};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let key = orbivisor_types::disk_key::Kek::generate();
    let (state, cluster) = (&rig.env.state, &rig.env.cluster);
    assert!(orbivisor_api::key_ring::sync_secret_keys(state).await);
    let info = cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let mut spec = info.spec.clone();
    spec.secrets = Some(SecretKeys {
        current: Some(key.id()),
        ..Default::default()
    });
    // 키를 가진 노드가 켠 것처럼: 키 없이는 쓰지 못한다.
    state.keys.store(&key).unwrap();
    cluster
        .update_spec(info.id, None, info.labels.clone(), &spec)
        .await
        .unwrap();
    state.keys.remove(&key.id()).unwrap();
    assert!(!orbivisor_api::key_ring::sync_secret_keys(state).await);
    rig.rule(
        "locked",
        json!({"condition": {"kind": "node_secrets_locked"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.contains("does not have the key that opens the stored secrets"),
        "{text}"
    );
    state.keys.store(&key).unwrap();
    orbivisor_api::key_ring::sync_once(state).await;
    let admin = rig.env.admin().await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/locked").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 182: 노드 간 암호화가 켜졌는데 단계를 마치지 못한 온라인 노드에 `wire_encryption_failed`가 울리고, 마치면 풀린다.
#[tokio::test]
async fn a_node_that_cannot_encrypt_tunnels_raises_wire_encryption_failed() {
    use orbivisor_types::settings::{SETTINGS_NAME, Settings, SettingsSpec};
    use orbivisor_types::wire::{NodeWire, WireEncryption, WireStage};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let (cluster, me) = (&rig.env.cluster, rig.env.node);
    let report = async |wire: NodeWire| {
        let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
        node.status.underlay = Some("192.0.2.1".parse().unwrap());
        node.status.wire = Some(wire);
        cluster
            .update_status::<NodeSpec>(me, &node.status)
            .await
            .unwrap();
    };
    report(NodeWire {
        stage: WireStage::Sending,
        error: Some("no route".into()),
        ..Default::default()
    })
    .await;
    let mut spec = SettingsSpec::default();
    let old = cluster.get_by_name::<SettingsSpec>(SETTINGS_NAME).unwrap();
    if let Some(s) = &old {
        spec = s.spec.clone();
    }
    spec.wire_encryption = Some(WireEncryption {
        enabled: true,
        stage: WireStage::Enforced,
    });
    match old {
        Some(s) => {
            cluster
                .update_spec(s.id, None, s.labels.clone(), &spec)
                .await
                .unwrap();
        }
        None => {
            let settings = Settings::new(SETTINGS_NAME, spec);
            cluster.create(&settings).await.unwrap();
        }
    }
    rig.rule(
        "wire",
        json!({"condition": {"kind": "wire_encryption_failed"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(text.contains("is not done: no route"), "{text}");
    report(NodeWire {
        stage: WireStage::Enforced,
        ..Default::default()
    })
    .await;
    let admin = rig.env.admin().await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/wire").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 183: 복사하지 못하는 포트 미러링이 있는 노드에 `port_mirror_failed`가 이름·까닭과 함께 울리고, 미러링을 지우면 (보고가
/// 남아 있어도) 풀린다.
#[tokio::test]
async fn a_node_that_cannot_copy_raises_port_mirror_failed() {
    use orbivisor_types::port_mirror::{MirrorProblem, NodeMirror, PortMirror, PortMirrorSpec};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let (cluster, me) = (&rig.env.cluster, rig.env.node);
    let spec: PortMirrorSpec = serde_json::from_value(json!({
        "source": {"labels": {"app": "web"}},
        "destination": {"kind": "vm", "vm": uuid::Uuid::now_v7(), "mac": "52:54:00:00:00:09"},
        "vni": 4242,
    }))
    .unwrap();
    let mirror = PortMirror::new("ids", spec);
    cluster.create(&mirror).await.unwrap();
    let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
    node.status.mirrors = vec![NodeMirror {
        id: mirror.id,
        nics: 0,
        error: Some(MirrorProblem::DestinationStopped),
    }];
    cluster
        .update_status::<NodeSpec>(me, &node.status)
        .await
        .unwrap();
    rig.rule(
        "mirror",
        json!({"condition": {"kind": "port_mirror_failed"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.contains("\"ids\": the destination VM is not running"),
        "{text}"
    );
    cluster
        .delete::<PortMirrorSpec>(mirror.id, None)
        .await
        .unwrap();
    let admin = rig.env.admin().await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/mirror").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 184: 게이트웨이 노드의 BGP 세션이 끊기면 `router_bgp_down`이 라우터·이웃과 함께 울리고, 그 이웃을 빼면 (보고가 남아
/// 있어도) 풀린다.
#[tokio::test]
async fn a_gateway_without_its_bgp_session_raises_router_bgp_down() {
    use orbivisor_types::router::bgp::{BgpSession, NodeBgp};
    use orbivisor_types::router::{Router, RouterSpec};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let (cluster, me) = (&rig.env.cluster, rig.env.node);
    let spec: RouterSpec = serde_json::from_value(json!({
        "external": {"network": "ext", "ips": ["172.24.4.10"]},
        "bgp": {"asn": 65010, "neighbors": [
            {"address": "172.24.4.1", "asn": 65000}, {"address": "172.24.4.2", "asn": 65000},
        ]},
    }))
    .unwrap();
    let router = Router::new("edge", spec);
    cluster.create(&router).await.unwrap();
    let session = |ip: &str, established| BgpSession {
        neighbor: ip.parse().unwrap(),
        established,
        since: 1,
        received: 0,
        sent: 0,
    };
    let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
    node.status.bgp = vec![NodeBgp {
        router: router.id,
        sessions: vec![session("172.24.4.1", true)],
        error: None,
    }];
    cluster
        .update_status::<NodeSpec>(me, &node.status)
        .await
        .unwrap();
    rig.rule(
        "bgp",
        json!({"condition": {"kind": "router_bgp_down"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.contains("Router \"edge\": no BGP session with 172.24.4.2."),
        "{text}"
    );
    let mut fixed = cluster.get::<RouterSpec>(router.id).unwrap().unwrap();
    fixed.spec.bgp.as_mut().unwrap().neighbors.pop();
    cluster
        .update_spec(router.id, None, fixed.labels, &fixed.spec)
        .await
        .unwrap();
    let admin = rig.env.admin().await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/bgp").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 107: 노드 상태 `dhcp.errors`가 있는 온라인 노드에 `dhcp_failing`이 울리고(값 글에 tap과 까닭), 오류가 없어지면
/// 풀린다.
#[tokio::test]
async fn a_node_whose_dhcp_cannot_open_a_tap_raises_dhcp_failing() {
    use orbivisor_types::node::DhcpStatus;
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let me = rig.env.node;
    let set = |errors: Vec<String>| {
        let cluster = rig.env.cluster.clone();
        async move {
            let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
            node.status.dhcp = Some(DhcpStatus { serving: 1, errors });
            cluster
                .update_status::<NodeSpec>(me, &node.status)
                .await
                .unwrap();
        }
    };
    set(vec![
        "op0123456789n0: Operation not permitted (os error 1)".into(),
    ])
    .await;
    rig.rule(
        "dhcp",
        json!({"condition": {"kind": "dhcp_failing"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.starts_with("*[Orbivisor test] FIRING warning: dhcp on "),
        "{text}"
    );
    assert!(
        text.contains("op0123456789n0: Operation not permitted"),
        "{text}"
    );
    set(Vec::new()).await;
    let admin = rig.env.admin().await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/dhcp").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 143-5b: 가져온 권고 파일의 높음 이상 권고에 노드 판이 걸리면 `security_advisory`가 노드마다 한 건 울리고(값 글에 걸린
/// 권고 모두 — 낮음은 빠짐), 판을 올리면 풀린다.
#[tokio::test]
async fn alert_once_per_node_for_high() {
    use orbivisor_types::advisory::{ADVISORIES_NAME, AdvisoriesSpec};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let me = rig.env.node;
    let set = |qemu: &'static str| {
        let cluster = rig.env.cluster.clone();
        async move {
            let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
            node.status.components = BTreeMap::from([("qemu".to_string(), qemu.to_string())]);
            cluster
                .update_status::<NodeSpec>(me, &node.status)
                .await
                .unwrap();
        }
    };
    set("9.2.0").await;
    let json = r#"{"generated_at":"2026-12-20T00:00:00Z","items":[
      {"id":"CVE-A","component":"qemu","affected":"<9.2.3","fixed":"9.2.3","severity":"critical"},
      {"id":"CVE-B","component":"qemu","affected":"<9.3.0","severity":"high"},
      {"id":"CVE-C","component":"qemu","affected":"<9.3.0","severity":"low"}
    ]}"#;
    rig.env
        .cluster
        .create(&Resource::new(
            ADVISORIES_NAME,
            AdvisoriesSpec {
                json: json.into(),
                signature: String::new(),
                imported_at: 1,
                count: 3,
            },
        ))
        .await
        .unwrap();
    rig.rule(
        "adv",
        json!({"condition": {"kind": "security_advisory"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.starts_with("*[Orbivisor test] FIRING warning: adv on "),
        "{text}"
    );
    assert!(
        text.contains("CVE-A (critical): qemu 9.2.0, fixed in 9.2.3"),
        "{text}"
    );
    assert!(text.contains("CVE-B (high)"), "{text}");
    assert!(!text.contains("CVE-C"), "{text}");
    let admin = rig.env.admin().await;
    let (_, rule) = admin.get("/alert-rules/adv").await;
    assert_eq!(
        rule["status"]["active"].as_array().unwrap().len(),
        1,
        "{rule}"
    );
    set("9.3.1").await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/adv").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 104: 잠금 설정이 켜져 있고 온라인 노드가 비상 해제(`overridden`)면 `node_lockdown_overridden`이 울리고(값 글에 까닭),
/// 해제를 끝내면 풀린다. 설정이 꺼져 있으면 울리지 않는다.
#[tokio::test]
async fn a_released_node_raises_node_lockdown_overridden() {
    use orbivisor_types::lockdown::{
        CockpitState, ConsoleState, LockdownMode, LockdownSettings, NodeLockdown, SshState,
    };
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let me = rig.env.node;
    let set = |overridden: bool| {
        let cluster = rig.env.cluster.clone();
        async move {
            let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
            node.status.lockdown = Some(NodeLockdown {
                mode: LockdownMode::Normal,
                ssh: if overridden {
                    SshState::On
                } else {
                    SshState::Off
                },
                cockpit: CockpitState::Absent,
                console: ConsoleState::On,
                missing_users: vec![],
                overridden,
                error: None,
            });
            cluster
                .update_status::<NodeSpec>(me, &node.status)
                .await
                .unwrap();
        }
    };
    set(true).await;
    let settings = orbivisor_types::resource::Resource::new(
        orbivisor_types::settings::SETTINGS_NAME,
        orbivisor_types::settings::SettingsSpec {
            lockdown: Some(LockdownSettings {
                mode: LockdownMode::Normal,
                exception_users: vec![],
            }),
            ..Default::default()
        },
    );
    rig.env.cluster.create(&settings).await.unwrap();
    rig.rule(
        "lockdown",
        json!({"condition": {"kind": "node_lockdown_overridden"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.starts_with("*[Orbivisor test] FIRING warning: lockdown on "),
        "{text}"
    );
    assert!(text.contains("orbivisord lockdown resume"), "{text}");
    set(false).await;
    let admin = rig.env.admin().await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/lockdown").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 94-6: 노드 표본의 GPU에 치명 Xid(79)가 보이면 `gpu_xid`가 그 GPU에 울리고(대상 노드, `component`는 주소), 풀이 이름으로
/// 넣은 장치가 노드의 GPU 목록에서 빠지면 리더의 `gpu_missing`이 울린다. 목록에 있는 장치는 조용하다.
#[tokio::test]
async fn gpu_xid_and_missing_gpus_raise_alerts() {
    use orbivisor_types::gpu::{GpuDevice, GpuMode, GpuPool, GpuPoolSpec, NodeGpus, PoolDevice};
    use orbivisor_types::metrics::{GpuSample, XidCount};
    let (here, gone) = ("0000:41:00.0", "0000:42:00.0");
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let me = rig.env.node;
    let mut node = rig.env.cluster.get::<NodeSpec>(me).unwrap().unwrap();
    node.status.gpus = Some(NodeGpus {
        devices: vec![GpuDevice {
            address: here.into(),
            ..Default::default()
        }],
        ..Default::default()
    });
    rig.env
        .cluster
        .update_status::<NodeSpec>(me, &node.status)
        .await
        .unwrap();
    let pool = GpuPool::new(
        "pt",
        GpuPoolSpec {
            mode: GpuMode::Passthrough,
            select: None,
            devices: [here, gone]
                .map(|a| PoolDevice {
                    node: "node1".into(),
                    address: a.into(),
                })
                .to_vec(),
            vgpu_types: vec![],
            mig_layout: vec![],
            allowed_folders: vec![],
            description: None,
            enabled: true,
        },
    );
    rig.env.cluster.create(&pool).await.unwrap();
    *rig.metrics.node.lock().unwrap() = Some(NodeSample {
        gpus: vec![GpuSample {
            address: here.into(),
            xids: vec![XidCount {
                xid: 79,
                count: 1,
                last_t: T0 - 60_000,
            }],
            ..Default::default()
        }],
        ..NodeSample::from_values(T0, &[None; 9])
    });
    rig.rule(
        "xid",
        json!({"condition": {"kind": "gpu_xid"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "missing",
        json!({"condition": {"kind": "gpu_missing"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    // 트리에는 넣을 수 없다.
    let (status, body) = rig
        .env
        .admin()
        .await
        .post(
            "/alert-rules",
            json!({"name": "tree", "spec": {"condition": {"kind": "any", "of": [{"kind": "node_offline"}, {"kind": "gpu_missing"}]}}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let engine = rig.engine();
    let hits = rig.hook.wait(2).await;
    let mut texts: Vec<String> = hits
        .iter()
        .map(|h| h.json()["text"].as_str().unwrap().to_string())
        .collect();
    texts.sort();
    assert!(
        texts[0].starts_with(&format!(
            "*[Orbivisor test] FIRING critical: missing on node1/{gone}*"
        )) && texts[0].contains("GPU pool pt uses it"),
        "{texts:?}"
    );
    assert!(
        texts[1].starts_with(&format!(
            "*[Orbivisor test] FIRING critical: xid on node1/{here}*"
        )) && texts[1].contains("Value: 79"),
        "{texts:?}"
    );
    let a = rig
        .wait_alerts(|a| state_of(a) == ["firing", "firing"])
        .await;
    let xid = a["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["rule_name"] == "xid")
        .unwrap();
    assert_eq!(xid["subject"]["component"], here, "{a}");
    let admin = rig.env.admin().await;
    let (_, rule) = admin.get("/alert-rules/missing").await;
    let active = rule["status"]["active"].as_array().unwrap();
    assert_eq!(active.len(), 1, "{rule}");
    assert_eq!(active[0]["subject"]["component"], gone);
    engine.shutdown().await;
}

/// 계획 111-2: 무음은 알림만 막는다 — 경보는 `silenced_by`와 함께 보이고, 삼킨 울림의 해제는 보내지 않으며, 무음이 끝났는데
/// 아직 울리면 곧바로 알린다. 끝내기(DELETE)는 켜진 무음을 지금 끝내고 아직 시작하지 않은 무음은 지운다.
#[tokio::test]
async fn silences_hold_notifications_and_release_them_when_they_end() {
    use orbivisor_types::alert::silence::AlertSilenceSpec;
    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    rig.rule(
        "cpu-hot",
        json!({"condition": {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90},
               "repeat_secs": 600, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    // 엔진은 손 시계(T0)로, API의 `silenced_by`는 벽시계로 본다 — 엔진이 보는 무음(T0 둘레)과 API가 보는 무음(지금 둘레)
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let admin = rig.env.admin().await;
    let bad = admin
        .post(
            "/alert-silences",
            json!({"name": "no-why", "spec": {"starts_at": T0, "ends_at": T0 + 1000, "comment": " "}}),
        )
        .await;
    assert_error(&bad, StatusCode::BAD_REQUEST, "invalid_request");
    let (status, body) = admin
        .post(
            "/alert-silences",
            json!({"name": "kernel-update", "spec": {"rules": ["cpu-hot"], "subject_kind": "node",
                   "starts_at": T0 - 1000, "ends_at": T0 + 3_600_000, "comment": "kernel update"}}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["status"]["created_by"], "admin");
    let silence: Uuid = body["id"].as_str().unwrap().parse().unwrap();
    let (status, body) = admin
        .post(
            "/alert-silences",
            json!({"name": "wall-clock", "spec": {"subjects": ["node1"],
                   "starts_at": wall - 1000, "ends_at": wall + 3_600_000, "comment": "for /alerts"}}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    rig.metrics.cpu(T0, 95.0);
    let engine = rig.engine();
    let a = rig.wait_alerts(|a| state_of(a) == ["firing"]).await;
    assert_eq!(a["alerts"][0]["silenced_by"], "wall-clock");
    settle().await;
    assert!(rig.hook.hits().is_empty(), "{:?}", rig.hook.hits());

    // 무음 중에 풀린 경보의 해제는 보내지 않는다(울림을 알린 적이 없다).
    rig.step(1_000, 50.0);
    rig.wait_alerts(|a| a["alerts"][0]["clear_since"].is_i64())
        .await;
    rig.step(RESOLVE_AFTER_MS + 1_000, 40.0);
    rig.wait_alerts(|a| a["alerts"] == json!([])).await;
    settle().await;
    assert!(rig.hook.hits().is_empty(), "{:?}", rig.hook.hits());

    // 다시 울린다(무음 중 — 보내지 않음). 무음이 끝나면 곧바로 한 번 알린다.
    rig.step(1_000, 97.0);
    rig.wait_alerts(|a| state_of(a) == ["firing"]).await;
    settle().await;
    assert!(rig.hook.hits().is_empty(), "{:?}", rig.hook.hits());
    let current = rig
        .env
        .cluster
        .get::<AlertSilenceSpec>(silence)
        .unwrap()
        .unwrap();
    let mut spec = current.spec.clone();
    spec.ends_at = rig.clock.now_ms() + 500;
    rig.env
        .cluster
        .update_spec(silence, None, current.labels.clone(), &spec)
        .await
        .unwrap();
    rig.step(1_000, 98.0);
    let hits = rig.hook.wait(1).await;
    assert_eq!(hits[0].json()["state"], "firing");
    assert_eq!(hits[0].json()["rule"], "cpu-hot");
    settle().await;
    assert_eq!(rig.hook.hits().len(), 1);
    engine.shutdown().await;

    // 끝내기: 켜진 무음은 지금 끝나고 남는다, 아직 시작하지 않은 무음은 지운다.
    let (status, body) = admin
        .post(
            "/alert-silences",
            json!({"name": "later", "spec": {"starts_at": wall + 3_600_000,
                   "ends_at": wall + 7_200_000, "comment": "tomorrow"}}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .post(
            "/alert-silences",
            json!({"name": "now", "spec": {"starts_at": wall - 1000,
                   "ends_at": wall + 3_600_000, "comment": "now"}}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, _) = admin.delete("/alert-silences/later").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = admin.get("/alert-silences/later").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = admin.delete("/alert-silences/now").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = admin.get("/alert-silences/now").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["spec"]["ends_at"].as_i64().unwrap() <= wall + 60_000);
    let (status, body) = admin.get("/alert-silences").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 3, "{body}");
}

/// 계획 122: 원격 토큰이 곧 끝나는데 교체가 안 되면(교체 불가 토큰) `remote_token_expiring`이 그 원격에 울리고, 교체가 되는
/// 원격은 조용하다. 교체된 토큰이 유예 뒤에 쓰여 재사용 표시가 붙은 토큰에는 `token_reuse_detected`가 울린다.
#[tokio::test]
async fn remote_tokens_and_reuse_raise_alerts() {
    use orbivisor_types::auth::{ApiTokenSpec, TokenRotation};
    use orbivisor_types::remote::{RemoteSpec, RemoteStatus, RemoteTokenState};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let remote = |name: &str, token: RemoteTokenState| {
        let cluster = rig.env.cluster.clone();
        let name = name.to_string();
        async move {
            let r = Resource::new(
                name,
                RemoteSpec {
                    url: "https://dr.example:8006".into(),
                    ca_fingerprint: format!("sha256:{}", "a".repeat(64)),
                    token: "opl_0192f0c15d2e70008000000000000000_x".into(),
                    ca_pem: String::new(),
                    cluster_identity: None,
                    next_ca_fingerprint: None,
                },
            );
            cluster.create(&r).await.unwrap();
            cluster
                .update_status::<RemoteSpec>(
                    r.id,
                    &RemoteStatus {
                        reachable: true,
                        token: Some(token),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
        }
    };
    remote(
        "stuck",
        RemoteTokenState {
            expires_at: Some(now + 5 * 86_400),
            rotatable: false,
            ..Default::default()
        },
    )
    .await;
    remote(
        "fine",
        RemoteTokenState {
            expires_at: Some(now + 5 * 86_400),
            rotatable: true,
            ..Default::default()
        },
    )
    .await;
    let owner = rig
        .env
        .cluster
        .get_by_name::<orbivisor_types::auth::UserSpec>("admin")
        .unwrap()
        .unwrap()
        .id;
    let mut rotation = TokenRotation::start(Uuid::now_v7(), now, None);
    rotation.reused_at = Some(now);
    rotation.revoked_at = Some(now);
    rig.env
        .cluster
        .create(&Resource::new(
            "leaked",
            ApiTokenSpec {
                user: owner,
                secret_hash: "00".into(),
                scope: None,
                expires_at: Some(now + 86_400),
                rotation: Some(rotation),
            },
        ))
        .await
        .unwrap();
    rig.rule(
        "remote-token",
        json!({"condition": {"kind": "remote_token_expiring"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    rig.rule(
        "reuse",
        json!({"condition": {"kind": "token_reuse_detected"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(2).await;
    let texts: Vec<String> = hits
        .iter()
        .map(|h| h.json()["text"].as_str().unwrap().to_string())
        .collect();
    assert!(
        texts.iter().any(|t| t.contains("remote-token on stuck")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("reuse on leaked")),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|t| t.contains("fine")), "{texts:?}");
    engine.shutdown().await;
}

/// 계획 193: SCIM 토큰이 모두 곧 만료되는 영역에만 울린다. 새 토큰을 함께 등록한 영역과 SCIM이 없는 영역은 조용하다.
#[tokio::test]
async fn expiring_realm_credentials_raise_alerts() {
    use orbivisor_types::realm::{RealmSpec, ScimAccess, ScimToken};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for (name, days) in [("ending", &[5][..]), ("renewed", &[5, 300]), ("plain", &[])] {
        let mut spec: RealmSpec = serde_json::from_value(json!({
            "backend": { "kind": "oidc", "issuer": "https://idp.example", "client_id": "opl" }
        }))
        .unwrap();
        spec.scim = (!days.is_empty()).then(|| ScimAccess {
            tokens: days
                .iter()
                .map(|d| ScimToken {
                    id: Uuid::now_v7(),
                    secret_hash: "00".repeat(32),
                    created_at: now,
                    expires_at: now + d * 86_400 + 3600,
                })
                .collect(),
        });
        rig.env
            .cluster
            .create(&Resource::new(name, spec))
            .await
            .unwrap();
    }
    rig.rule(
        "credentials",
        json!({"condition": {"kind": "realm_credential_expiring"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let text = rig.hook.wait(1).await[0].json()["text"].to_string();
    assert!(text.contains("credentials on ending"), "{text}");
    assert!(
        text.contains("the SCIM token expires in 5 day(s)"),
        "{text}"
    );
    assert!(
        !text.contains("renewed") && !text.contains("plain"),
        "{text}"
    );
    engine.shutdown().await;
}

/// 계획 177: 켜져 있는데 보호되지 않는 VM, 막 넘어간 VM, 세 번 이어 실패한 VM이 울린다. 사용자가 푼 VM과 두 번만 실패한 VM은 울리지
/// 않고, 보호되면 풀린다.
#[tokio::test]
async fn fault_tolerance_alerts() {
    use orbivisor_types::ft::{FtFailover, FtReason, FtState, FtStatus};
    use orbivisor_types::task::{TaskOp, TaskSpec, TaskState, TaskStatus};
    use orbivisor_types::vm::{Vm, VmPhase, VmSpec};

    let rig = Rig::start().await;
    rig.target("ops", "json").await;
    for kind in ["ft_unprotected", "ft_failover", "ft_seed_failed"] {
        let spec = json!({"condition": {"kind": kind}, "severity": "warning", "targets": ["ops"]});
        rig.rule(&kind.replace('_', "-"), spec).await;
    }
    let c = &rig.env.cluster;
    let make = async |name: &str, state: FtState, ends: &[TaskState]| {
        let mut body = common::vm_request(name)["spec"].clone();
        body["ft"] = json!({});
        let mut vm: Vm = Resource::new(name, serde_json::from_value(body).unwrap());
        vm.status.phase = VmPhase::Running;
        vm.status.ft = Some(FtStatus {
            state,
            ..FtStatus::new(rig.env.node)
        });
        c.create(&vm).await.unwrap();
        c.update_status::<VmSpec>(vm.id, &vm.status).await.unwrap();
        for (i, state) in ends.iter().enumerate() {
            let (op, node) = (TaskOp::VmFtProtect, Uuid::from_u128(5));
            let spec = TaskSpec {
                op,
                target: vm.id,
                node,
            };
            let task = Resource::<TaskSpec, TaskStatus>::new(format!("{name}-{i}"), spec);
            c.create(&task).await.unwrap();
            let status = TaskStatus {
                finished_at: Some(i as u64 + 1),
                ..TaskStatus::finished(*state, None, None)
            };
            c.update_status::<TaskSpec>(task.id, &status).await.unwrap();
        }
        vm
    };
    let (ok, no) = (TaskState::Succeeded, TaskState::Failed);
    let free = FtState::Paused { task: None };
    make("free", free, &[no, no, no]).await;
    make("safe", FtState::Protected, &[no, no, no]).await;
    let bad = |message: &str| FtState::Unprotected {
        reason: FtReason::failed(message),
    };
    let mut lost = make("lost", bad("disk full"), &[no, ok, no, no, no]).await;
    make("twice", bad("no node"), &[no, ok, no, no]).await;
    // 꺼진 VM은 보호할 것이 없다.
    let mut stopped = make("stopped", bad("no node"), &[no, no, no]).await;
    stopped.status.phase = VmPhase::Stopped;
    c.update_status::<VmSpec>(stopped.id, &stopped.status)
        .await
        .unwrap();
    let mut moved = make("moved", FtState::Protected, &[]).await;
    let last = |at: i64| {
        Some(FtFailover {
            at: at as u64,
            from: Uuid::from_u128(5),
            to: rig.env.node,
            took_ms: 900,
            planned: false,
        })
    };
    moved.status.ft.as_mut().unwrap().last_failover = last(T0 - 1000);
    c.update_status::<VmSpec>(moved.id, &moved.status)
        .await
        .unwrap();
    let mut old = make("old", FtState::Protected, &[]).await;
    old.status.ft.as_mut().unwrap().last_failover = last(T0 - 3_600_000);
    c.update_status::<VmSpec>(old.id, &old.status)
        .await
        .unwrap();

    // 노드를 비우느라 넘긴 것은 장애가 아니다.
    let mut drained = make("drained", FtState::Protected, &[]).await;
    let last = last(T0 - 1000).map(|f| FtFailover { planned: true, ..f });
    drained.status.ft.as_mut().unwrap().last_failover = last;
    c.update_status::<VmSpec>(drained.id, &drained.status)
        .await
        .unwrap();

    let engine = rig.engine();
    let hits = rig.hook.wait(4).await;
    settle().await;
    let mut fired: Vec<String> = hits
        .iter()
        .map(|h| h.json()["detail"].to_string())
        .collect();
    fired.sort();
    let want = [
        "VM lost could not be protected 3 times in a row: disk full",
        "VM lost runs without its standby: disk full",
        "VM moved went on without a restart on node node1 after node a removed node",
        "VM twice runs without its standby: no node",
    ];
    assert_eq!(fired, want.map(|w| format!("{w:?}")));
    assert_eq!(rig.hook.hits().len(), 4, "{:?}", rig.hook.hits());

    lost.status.ft.as_mut().unwrap().state = FtState::Protected;
    c.update_status::<VmSpec>(lost.id, &lost.status)
        .await
        .unwrap();
    rig.wait_alerts(|a| {
        let alerts = a["alerts"].as_array().unwrap().iter();
        alerts.filter(|a| a["clear_since"].is_i64()).count() == 2
    })
    .await;
    rig.step(RESOLVE_AFTER_MS + 1_000, 1.0);
    let hits = rig.hook.wait(6).await;
    for h in &hits[4..] {
        let h = h.json();
        assert_eq!(
            (&h["state"], &h["subject"]["name"]),
            (&json!("resolved"), &json!("lost"))
        );
    }
    engine.shutdown().await;
}

/// 계획 187: 켜진 VM의 USB 장치가 이어지지 않으면 `usb_disconnected`가 까닭과 함께 울리고, 이어지면 풀린다. 꺼진 VM은 세지 않는다.
#[tokio::test]
async fn a_vm_without_its_usb_device_raises_usb_disconnected() {
    use orbivisor_types::usb::{UsbState, VmUsbStatus};
    use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let (cluster, me) = (&rig.env.cluster, rig.env.node);
    let report = async |vm: &mut Vm, state, reason: Option<&str>| {
        vm.status.usb = vec![VmUsbStatus {
            state,
            reason: reason.map(Into::into),
        }];
        cluster
            .update_status::<VmSpec>(vm.id, &vm.status)
            .await
            .unwrap();
    };
    let make = async |name: &str, port: &str, phase| {
        let mut body = common::vm_request(name)["spec"].clone();
        body["usb"] =
            json!([{ "node": me, "vendor_id": "0529", "product_id": "0001", "port": port }]);
        let mut vm: Vm = Resource::new(name, serde_json::from_value(body).unwrap());
        cluster.create(&vm).await.unwrap();
        vm.status.phase = phase;
        report(
            &mut vm,
            UsbState::Missing,
            Some("the device is not plugged in"),
        )
        .await;
        vm
    };
    make("off", "1-1", VmPhase::Stopped).await;
    let mut web = make("web", "1-2", VmPhase::Running).await;
    let spec = json!({"condition": {"kind": "usb_disconnected"}, "severity": "warning", "targets": ["ops"]});
    rig.rule("usb", spec).await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.contains("USB device 0529:0001: the device is not plugged in."),
        "{text}"
    );
    let admin = rig.env.admin().await;
    let (_, rule) = admin.get("/alert-rules/usb").await;
    let active = rule["status"]["active"].as_array().unwrap();
    assert_eq!(active.len(), 1, "{rule}");
    report(&mut web, UsbState::Connected, None).await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/usb").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 189: 링크가 있던 FC 포트가 끊기면 `node_fc_port_down`이 그 WWPN과 함께 울리고, 돌아오면 풀린다. 꽂은 적 없는 포트는 세지
/// 않는다.
#[tokio::test]
async fn a_lost_fc_link_raises_node_fc_port_down() {
    use orbivisor_types::node::{FcPort, FcPortState, SanNodeState};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let (cluster, me) = (&rig.env.cluster, rig.env.node);
    let report = async |state| {
        let port = |n: u8, state, seen_online| FcPort {
            wwpn: format!("50:01:43:80:00:00:00:0{n}"),
            wwnn: "20:00:00:25:b5:00:00:01".into(),
            state,
            speed: None,
            targets: Vec::new(),
            truncated: false,
            seen_online,
        };
        let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
        node.status.san = Some(SanNodeState {
            fc: vec![port(1, state, true), port(2, FcPortState::Linkdown, false)],
            ..Default::default()
        });
        cluster
            .update_status::<NodeSpec>(me, &node.status)
            .await
            .unwrap();
    };
    report(FcPortState::Linkdown).await;
    let spec = json!({"condition": {"kind": "node_fc_port_down"}, "severity": "warning", "targets": ["ops"]});
    rig.rule("fc", spec).await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.contains("FC port 50:01:43:80:00:00:00:01 has no link."),
        "{text}"
    );
    let admin = rig.env.admin().await;
    // 노드를 고른 무음이 듣는다.
    let (_, rule) = admin.get("/alert-rules/fc").await;
    let subject = &rule["status"]["active"][0]["subject"];
    assert_eq!(subject["node"], subject["name"], "{rule}");
    report(FcPortState::Online).await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/fc").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 189: 풀이 준비되었어도 그 LUN 가운데 하나가 노드에 보이지 않으면 `pool_path_down`이 까닭과 함께 울린다.
#[tokio::test]
async fn a_pool_without_one_of_its_luns_raises_pool_path_down() {
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let admin = rig.env.admin().await;
    let pool =
        json!({ "name": "fc", "spec": { "backend": { "kind": "lvm-shared", "vg": "san" } } });
    let (status, pool) = admin.post("/storage-pools", pool).await;
    assert_eq!(status, StatusCode::CREATED, "{pool}");
    let (cluster, me) = (&rig.env.cluster, rig.env.node);
    let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
    let state = orbivisor_types::node::PoolState {
        pool_id: pool["id"].as_str().unwrap().parse().unwrap(),
        ready: true,
        error: Some("1 LUN(s) of volume group san are not visible".into()),
        ..Default::default()
    };
    node.status.pools.insert("fc".into(), state);
    cluster
        .update_status::<NodeSpec>(me, &node.status)
        .await
        .unwrap();
    let spec =
        json!({"condition": {"kind": "pool_path_down"}, "severity": "warning", "targets": ["ops"]});
    rig.rule("path", spec).await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(text.contains("cannot use all of storage pool fc"), "{text}");
    assert!(text.contains("1 LUN(s) of volume group san"), "{text}");
    engine.shutdown().await;
}

/// 계획 185: evpn 영역이 있는데 노드가 어느 이웃과도 연결되지 않으면 `evpn_down`이 까닭과 함께 울리고, 하나라도 연결되면 풀린다.
#[tokio::test]
async fn a_node_without_an_evpn_session_raises_evpn_down() {
    use orbivisor_types::evpn::NodeEvpn;
    use orbivisor_types::network_zone::{NetworkZone, NetworkZoneSpec};
    use orbivisor_types::router::bgp::BgpSession;
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let (cluster, me) = (&rig.env.cluster, rig.env.node);
    let spec: NetworkZoneSpec = serde_json::from_value(json!({
        "backing": {"kind": "evpn"}, "tags": {"start": 100, "end": 199},
        "evpn": {"asn": 65010, "vteps": ["10.0.0.3"],
                 "neighbors": [{"address": "10.0.0.3", "asn": 65000}]},
    }))
    .unwrap();
    cluster
        .create(&NetworkZone::new("fabric", spec))
        .await
        .unwrap();
    let report = async |established| {
        let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
        node.status.evpn = Some(NodeEvpn {
            sessions: vec![BgpSession {
                neighbor: "10.0.0.3".parse().unwrap(),
                established,
                since: 1,
                received: 0,
                sent: 0,
            }],
            error: None,
        });
        cluster
            .update_status::<NodeSpec>(me, &node.status)
            .await
            .unwrap();
    };
    report(false).await;
    rig.rule(
        "evpn",
        json!({"condition": {"kind": "evpn_down"}, "severity": "critical", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.contains("The node has no BGP session with any EVPN neighbor."),
        "{text}"
    );
    report(true).await;
    let admin = rig.env.admin().await;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, rule) = admin.get("/alert-rules/evpn").await;
        if rule["status"]["active"][0]["clear_since"].is_i64() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{rule}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.shutdown().await;
}

/// 계획 199: 노드가 심각·중요 보안 공지나 심각도를 모르는 보안 업데이트(apt)를 알리면 `os_security_updates`가 수와 할 일을 적어 울리고,
/// 보통 공지만 남으면 풀린다. 설치하고 재부팅을 기다리는 노드도 울린다.
#[tokio::test]
async fn security_updates_to_install_raise_an_alert() {
    use orbivisor_types::os_patch::{OsPatchReport, SeverityCounts};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let (cluster, me) = (&rig.env.cluster, rig.env.node);
    let report = async |counts| {
        let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
        node.status.os_patches = Some(OsPatchReport {
            checked_at: Some(1),
            counts,
            ..Default::default()
        });
        cluster
            .update_status::<NodeSpec>(me, &node.status)
            .await
            .unwrap();
    };
    let counts = |critical, high, medium, unrated| SeverityCounts {
        critical,
        high,
        medium,
        low: 0,
        unrated,
    };
    report(counts(2, 27, 5, 0)).await;
    rig.rule(
        "patches",
        json!({"condition": {"kind": "os_security_updates"}, "severity": "warning", "targets": ["ops"]}),
    )
    .await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(
        text.contains("Node node1 has 2 critical and 27 important security updates to install"),
        "{text}"
    );
    let admin = rig.env.admin().await;
    let wait = async |cleared: bool| {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let (_, rule) = admin.get("/alert-rules/patches").await;
            let active = rule["status"]["active"].as_array().unwrap();
            if active.iter().all(|a| a["clear_since"].is_i64()) == cleared {
                return;
            }
            assert!(tokio::time::Instant::now() < deadline, "{rule}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    report(counts(0, 0, 5, 0)).await;
    wait(true).await;
    report(counts(0, 0, 0, 3)).await;
    wait(false).await;
    report(counts(0, 0, 0, 0)).await;
    wait(true).await;
    // 설치했어도 재부팅하기 전에는 옛 커널이 돈다.
    let mut node = cluster.get::<NodeSpec>(me).unwrap().unwrap();
    node.status.os_patches.as_mut().unwrap().reboot_required = true;
    (cluster.update_status::<NodeSpec>(me, &node.status).await).unwrap();
    wait(false).await;
    engine.shutdown().await;
}

/// 계획 194: CephFS의 active MDS가 없으면 `ceph_fs_down`, standby만 없으면 `ceph_fs_no_standby`가 그 풀에 까닭과 함께 울린다. 다른
/// 파일 시스템의 풀에는 울리지 않는다.
#[tokio::test]
async fn a_file_system_without_metadata_servers_raises_alerts() {
    use orbivisor_types::ceph::{CEPH_NAME, CephFsTrouble, CephSpec, CephStatus};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let (cluster, me) = (&rig.env.cluster, rig.env.node);
    for (name, user) in [("files", "orbivisor-fs"), ("archive", "someone")] {
        let spec = serde_json::from_value(json!({
            "backend": {"kind": "cephfs", "fs": name, "user": user}, "shared": true,
        }))
        .unwrap();
        cluster
            .create(&orbivisor_types::storage::StoragePool::new(name, spec))
            .await
            .unwrap();
    }
    let spec: CephSpec = serde_json::from_value(json!({
        "fsid": Uuid::nil(), "public_network": "10.0.0.0/24",
        "keys": {"mon": "a", "admin": "a", "bootstrap_osd": "a", "client": "a"},
    }))
    .unwrap();
    let ceph = orbivisor_types::resource::Resource::new(CEPH_NAME, spec);
    cluster.create(&ceph).await.unwrap();
    let report = async |fs_trouble| {
        let status = CephStatus {
            mds: vec![me],
            fs: Some("files".into()),
            fs_trouble,
            ..CephStatus::default()
        };
        cluster
            .update_status::<CephSpec>(ceph.id, &status)
            .await
            .unwrap();
    };
    report(Some(CephFsTrouble::NoStandby)).await;
    for kind in ["ceph_fs_down", "ceph_fs_no_standby"] {
        let spec = json!({"condition": {"kind": kind}, "severity": "warning", "targets": ["ops"]});
        rig.rule(&kind.replace('_', "-"), spec).await;
    }
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let text = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(text.contains("has no standby metadata server"), "{text}");
    assert!(
        text.contains("files") && !text.contains("archive"),
        "{text}"
    );
    report(Some(CephFsTrouble::NoActive)).await;
    let text = loop {
        let hits = rig.hook.wait(2).await;
        let found = hits.iter().find_map(|h| {
            let text = h.json()["text"].as_str().unwrap().to_string();
            text.contains("has no active metadata server")
                .then_some(text)
        });
        if let Some(text) = found {
            break text;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert!(text.contains("does not respond"), "{text}");
    engine.shutdown().await;
}

/// 계획 195: 게이트웨이 하나가 답하지 않으면 그 노드에 `s3_gateway_down`, 답하는 것이 없으면 클러스터에 `s3_down`이 울린다. 유지보수 중인
/// 노드는 앞의 것에서 빼고, 꺼진 노드의 게이트웨이는 스스로 적지 못해도 답하지 않는 것으로 본다.
#[tokio::test]
async fn silent_s3_gateways_raise_alerts() {
    use orbivisor_types::ceph::{CEPH_NAME, CephCluster, CephSpec, CephStatus};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let (cluster, me) = (&rig.env.cluster, rig.env.node);
    let mut other = cluster.get::<NodeSpec>(me).unwrap().unwrap();
    (other.id, other.name) = (Uuid::now_v7(), "node2".into());
    cluster.create(&other).await.unwrap();
    let spec: CephSpec = serde_json::from_value(json!({
        "fsid": Uuid::nil(), "public_network": "10.0.0.0/24",
        "keys": {"mon": "a", "admin": "a", "bootstrap_osd": "a", "client": "a"},
        "s3": {"host": "s3.example.com"},
    }))
    .unwrap();
    let mut ceph: CephCluster = Resource::new(CEPH_NAME, spec);
    ceph.status.rgw = vec![me, other.id];
    cluster.create(&ceph).await.unwrap();
    let silent = async |rgw_down: Vec<Uuid>| {
        let status = CephStatus {
            rgw_down,
            ..ceph.status.clone()
        };
        let write = cluster.update_status::<CephSpec>(ceph.id, &status);
        write.await.unwrap();
    };
    for kind in ["s3_down", "s3_gateway_down"] {
        let spec = json!({"condition": {"kind": kind}, "severity": "warning", "targets": ["ops"]});
        rig.rule(&kind.replace('_', "-"), spec).await;
    }
    let engine = rig.engine();
    let firing = async |want: &[(&str, &str)]| {
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            let alerts = rig.alerts().await["alerts"].as_array().unwrap().clone();
            let mut seen: Vec<(String, String)> = alerts
                .iter()
                .filter(|a| a["state"] == "firing")
                .map(|a| (text(&a["rule_name"]), text(&a["subject"]["name"])))
                .collect();
            seen.sort();
            let want: Vec<_> = want.iter().map(|w| (w.0.into(), w.1.into())).collect();
            if seen == want {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "{want:?} {alerts:#?}");
            rig.clock.advance(RESOLVE_AFTER_MS);
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    };
    fn text(v: &Value) -> String {
        v.as_str().unwrap().into()
    }
    silent(vec![other.id]).await;
    firing(&[("s3-gateway-down", "node2")]).await;
    let hits = rig.hook.wait(1).await;
    let said = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(said.contains("ceph-radosgw@rgw.node2"), "{said}");

    // 꺼진 노드는 적지 못한다.
    silent(vec![]).await;
    firing(&[]).await;
    let off = NodeStatus {
        online: false,
        ..other.status.clone()
    };
    let write = cluster.update_status::<NodeSpec>(other.id, &off);
    write.await.unwrap();
    firing(&[("s3-gateway-down", "node2")]).await;

    // 유지보수 중인 노드의 게이트웨이는 멈춰도 된다. 남은 하나도 답하지 않으면 S3가 멈춘 것이다.
    let spec = NodeSpec {
        maintenance: true,
        ..other.spec.clone()
    };
    let write = cluster.update_spec(other.id, None, other.labels.clone(), &spec);
    write.await.unwrap();
    firing(&[]).await;
    silent(vec![me]).await;
    let cluster_name = lab_name(cluster);
    firing(&[("s3-down", &cluster_name), ("s3-gateway-down", "node1")]).await;
    engine.shutdown().await;
}

fn lab_name(cluster: &orbivisor_cluster::Cluster) -> String {
    use orbivisor_types::cluster::ClusterSpec;
    cluster.list::<ClusterSpec>().unwrap().1.remove(0).name
}

/// 계획 195: S3에 올린 인증서는 저절로 갱신되지 않는다. 게이트웨이 노드마다 `certificate_expiring`이 알린다.
#[tokio::test]
async fn an_uploaded_s3_certificate_is_watched_on_the_gateway_node() {
    use orbivisor_types::ceph::{CEPH_NAME, CephCluster, CephSpec};
    use orbivisor_types::tls_certificate::TlsCertificateSpec;
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let cluster = &rig.env.cluster;
    let (chain, key) = common::acme::TestCa::new("corp").issue(&["s3.example.com"]);
    let cert: TlsCertificateSpec =
        serde_json::from_value(json!({ "chain_pem": chain, "key_pem": key })).unwrap();
    let cert = Resource::new("s3", cert);
    cluster.create(&cert).await.unwrap();
    let spec: CephSpec = serde_json::from_value(json!({
        "fsid": Uuid::nil(), "public_network": "10.0.0.0/24",
        "keys": {"mon": "a", "admin": "a", "bootstrap_osd": "a", "client": "a"},
        "s3": {"host": "s3.example.com", "certificate": {"uploaded": cert.id}},
    }))
    .unwrap();
    let mut ceph: CephCluster = Resource::new(CEPH_NAME, spec);
    ceph.status.rgw = vec![rig.env.node];
    cluster.create(&ceph).await.unwrap();
    // 시험 인증서는 30일 남았다.
    let spec = json!({"condition": {"kind": "certificate_expiring", "days": 45}, "severity": "warning", "targets": ["ops"]});
    rig.rule("expiring", spec).await;
    let engine = rig.engine();
    let hits = rig.hook.wait(1).await;
    let said = hits[0].json()["text"].as_str().unwrap().to_string();
    assert!(said.contains("node1"), "{said}");
    engine.shutdown().await;
}

/// 계획 195 2부: 크기나 객체 수 제한의 90 %를 넘긴 버킷에 `bucket_nearly_full`, 7일 안에 기한이 끝나는 접근 키가 있는 버킷에
/// `bucket_key_expiring`이 울린다. 끈 키와 교체로 물러나는 키는 보지 않는다.
#[tokio::test]
async fn buckets_raise_alerts() {
    use orbivisor_types::bucket::{BucketSpec, BucketStatus};
    const DAY: u64 = 24 * 3_600_000;
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let cluster = &rig.env.cluster;
    let now = u64::try_from(rig.clock.now_ms()).unwrap();
    let key = |name: &str, days: u64, extra: &str| {
        let mut key = json!({
            "name": name, "uid": format!("ork-{}", uuid::Uuid::now_v7().simple()), "access_key": "AK",
            "expires_at": now + days * DAY, "created_by": "admin", "created_at": 1,
        });
        if !extra.is_empty() {
            key[extra] = json!(true);
        }
        key
    };
    for (name, objects, keys) in [
        ("logs", 91, json!([key("app", 6, ""), key("late", 8, "")])),
        (
            "media",
            90,
            json!([key("off", 1, "disabled"), key("app-old", 1, "replaced")]),
        ),
    ] {
        let spec = json!({ "quota_bytes": 100 << 20, "quota_objects": 100, "keys": keys });
        let spec: BucketSpec = serde_json::from_value(spec).unwrap();
        let bucket = orbivisor_types::resource::Resource::new(name, spec);
        cluster.create(&bucket).await.unwrap();
        let status = BucketStatus {
            ready: true,
            used_bytes: Some(10 << 20),
            objects: Some(objects),
            ..BucketStatus::default()
        };
        cluster
            .update_status::<BucketSpec>(bucket.id, &status)
            .await
            .unwrap();
    }
    for kind in ["bucket_nearly_full", "bucket_key_expiring"] {
        let spec = json!({"condition": {"kind": kind}, "severity": "warning", "targets": ["ops"]});
        rig.rule(&kind.replace('_', "-"), spec).await;
    }
    let engine = rig.engine();
    let hits = rig.hook.wait(2).await;
    let text: String = hits.iter().map(|h| h.json()["text"].to_string()).collect();
    assert!(
        text.contains("logs uses 91 % of its object limit"),
        "{text}"
    );
    assert!(text.contains("Access key app of bucket logs"), "{text}");
    assert!(!text.contains("media") && !text.contains("late"), "{text}");
    engine.shutdown().await;
}

/// 계획 194 2부: 크기 제한의 90 %를 넘긴 공유 폴더에 `share_nearly_full`, 서비스가 끝난 공유 폴더가 있는 도는 VM에 `share_failed`가 울린다.
#[tokio::test]
async fn shared_folders_raise_alerts() {
    use orbivisor_types::share::{ShareSpec, ShareStatus};
    use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
    let rig = Rig::start().await;
    rig.target("ops", "slack").await;
    let cluster = &rig.env.cluster;
    for (name, used) in [("docs", 91), ("media", 90)] {
        let spec: ShareSpec =
            serde_json::from_value(json!({"pool": "files", "quota_bytes": 100 << 20})).unwrap();
        let share = orbivisor_types::resource::Resource::new(name, spec);
        cluster.create(&share).await.unwrap();
        let status = ShareStatus {
            ready: true,
            used_bytes: Some(used << 20),
            ..ShareStatus::default()
        };
        cluster
            .update_status::<ShareSpec>(share.id, &status)
            .await
            .unwrap();
    }
    for (name, phase) in [("web", VmPhase::Running), ("db", VmPhase::Stopped)] {
        let mut request = common::vm_request(name);
        request["spec"]["shares"] = json!([{"share": "docs", "tag": "docs"}]);
        let spec: VmSpec = serde_json::from_value(request["spec"].take()).unwrap();
        let mut vm: Vm = orbivisor_types::resource::Resource::new(name, spec);
        cluster.create(&vm).await.unwrap();
        vm.status.phase = phase;
        vm.status.node = Some(rig.env.node);
        vm.status.failed_shares = vec!["docs".into()];
        cluster
            .update_status::<VmSpec>(vm.id, &vm.status)
            .await
            .unwrap();
    }
    for kind in ["share_nearly_full", "share_failed"] {
        let spec = json!({"condition": {"kind": kind}, "severity": "warning", "targets": ["ops"]});
        rig.rule(&kind.replace('_', "-"), spec).await;
    }
    let engine = rig.engine();
    let hits = rig.hook.wait(2).await;
    let text: String = hits.iter().map(|h| h.json()["text"].to_string()).collect();
    assert!(text.contains("docs uses 91 %"), "{text}");
    assert!(text.contains("shared folder docs of VM web"), "{text}");
    assert!(!text.contains("media") && !text.contains("VM db"), "{text}");
    engine.shutdown().await;
}
