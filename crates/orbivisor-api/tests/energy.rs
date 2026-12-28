//! 에너지 API(계획 93-2): `GET /energy`·`/energy/history`(가짜 전력 기록 노드 — kWh·탄소·coverage·PUE·`recompute`, 옛 노드
//! `unsupported`·꺼진 노드 `unreachable`), `PATCH /settings`의 `energy.carbon`(검사·권한·섞인 판 409·지움), 경보 지표 `power_w`의
//! 기능 게이트, 대기 구간(`NodePower.status.cycles` → `standby_s`). 다른 노드에 묻기는 `two_nodes.rs`의 기록 길과 같다.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::Env;
use orbivisor_peer::{HistoryError, MetricsReply, MetricsSource};
use orbivisor_types::dpm::{NodePower, NodePowerSpec, PowerCycle, PowerPhase};
use orbivisor_types::metrics::{
    Cf, HistoryQuery, HistoryReply, HistoryScope, MetricsQuery, NodeSample, NodeSeries,
};
use orbivisor_types::metrics_math::{bucket_window, choose_tier};
use orbivisor_types::node::{METRICS_HISTORY, NodeSpec, NodeStatus, POWER_METRICS};
use orbivisor_types::power::PowerSource;
use orbivisor_types::resource::Resource;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const HOUR: i64 = 3_600_000;

/// 늘 600 W·300 g/h(= 500 g/kWh)인 노드: 받은 범위의 층 칸을 모두 채워 답한다(`gap`이면 앞 절반은 모름).
#[derive(Default)]
struct FakePower {
    asked: Mutex<Vec<HistoryQuery>>,
    gap: Mutex<bool>,
}

fn now_ms() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

impl MetricsSource for FakePower {
    fn read(&self, _: &MetricsQuery) -> MetricsReply {
        let mut s = NodeSample::from_values(now_ms(), &[Some(10.0)]);
        s.power_w = Some(600.0);
        s.power_source = Some(PowerSource::HwmonMeter);
        MetricsReply {
            node: Some(NodeSeries {
                node: Uuid::nil(),
                samples: vec![s],
            }),
            vms: vec![],
        }
    }

    fn history(&self, q: &HistoryQuery) -> Result<HistoryReply, HistoryError> {
        self.asked.lock().unwrap().push(q.clone());
        assert_eq!(q.scope, HistoryScope::Power);
        let tier = choose_tier(q.from, q.until, now_ms());
        let (first, count) = bucket_window(tier, q.from, q.until);
        let gap = *self.gap.lock().unwrap();
        let col = |v: f32| Cf {
            avg: (0..count)
                .map(|k| (!gap || k >= count / 2).then_some(v))
                .collect(),
            ..Cf::default()
        };
        Ok(HistoryReply {
            tier,
            step_ms: tier.step_ms(),
            start: first * tier.step_ms(),
            columns: BTreeMap::from([
                ("power_w".to_string(), col(600.0)),
                ("co2_rate".to_string(), col(300.0)),
            ]),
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

async fn start() -> (Env, Arc<FakePower>) {
    let source = Arc::new(FakePower::default());
    let s = source.clone();
    let env = Env::start_with_state(move |state| state.metrics = Some(s)).await;
    (env, source)
}

/// 이름이 `name`인 Node 리소스를 클러스터 멤버로 두지 않고 만든다.
async fn add_node(env: &Env, name: &str, witness: bool, status: NodeStatus) -> Uuid {
    let mut r: Resource<NodeSpec, NodeStatus> = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness,
            roles: None,
            gpu: None,
        },
    );
    r.status = status;
    env.cluster.create(&r).await.unwrap();
    r.id
}

fn powered(online: bool) -> NodeStatus {
    NodeStatus {
        online,
        cpus: 2,
        features: vec![METRICS_HISTORY.to_string(), POWER_METRICS.to_string()],
        ..NodeStatus::default()
    }
}

fn near(v: &Value, want: f64) -> bool {
    v.as_f64().is_some_and(|v| (v - want).abs() < 1e-6)
}

#[tokio::test]
async fn energy_sums_nodes_and_marks_old_and_unreachable_ones() {
    let (env, source) = start().await;
    let viewer = env.user("vera", "viewer").await;
    add_node(&env, "old", false, NodeStatus::default()).await;
    add_node(&env, "off", false, powered(false)).await;
    add_node(&env, "w1", true, powered(true)).await;

    let (status, body) = viewer.get("/energy").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["power_w"], 600.0);
    // 탄소 설정이 없으면 강도는 모름, PUE 1, 날·달은 UTC로 가름
    assert_eq!(body["intensity_g_per_kwh"], Value::Null);
    assert_eq!(body["pue"], 1.0);
    assert_eq!(body["timezone"], "UTC");
    assert_eq!(body["unsupported"], json!(["old"]));
    assert_eq!(body["unreachable"], json!(["off"]));
    assert_eq!(body["standby_nodes"], 0);
    // 위트니스는 줄이 없다(이름 순)
    let names: Vec<&str> = body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["node1", "off", "old"]);
    let me = &body["nodes"][0];
    assert_eq!(me["power_w"], 600.0);
    assert_eq!(me["source"], "hwmon_meter");
    assert_eq!(me["estimated"], false);
    assert_eq!(me["phase"], Value::Null);
    assert_eq!(body["nodes"][1]["today"], Value::Null);
    // 오늘: 자정부터 지금까지 600 W 내내, 기록된 탄소율 300 g/h = 500 g/kWh
    let today = &body["today"];
    assert!(near(&today["coverage"], 1.0), "{today}");
    let kwh = today["kwh"].as_f64().unwrap();
    assert!((0.0..=0.6 * 24.0 + 1e-6).contains(&kwh), "{today}");
    assert!(near(&today["co2_g"], kwh * 500.0), "{today}");
    assert_eq!(today["approx"], false);
    // 이번 달은 1일부터(1주를 넘으면 6시간 칸이라 `approx`) — 오늘을 품는다.
    assert!(
        body["month"]["kwh"].as_f64().unwrap() >= kwh - 1e-6,
        "{body}"
    );
    assert!(near(&body["month"]["coverage"], 1.0), "{body}");
    // 이 노드에 오늘·이번 달 둘을 묻는다(옛 노드·꺼진 노드에는 묻지 않음 — 연결 없음).
    let asked = source.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|q| q.until > q.from));
}

#[tokio::test]
async fn history_integrates_with_coverage_pue_and_recompute() {
    let (env, source) = start().await;
    let admin = env.admin().await;

    let (status, body) = admin.get("/energy/history?range=hour").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tier"], "raw5s");
    // 721칸(끝 칸 포함)을 300점 안으로: 3칸씩
    assert_eq!(body["step_ms"], 15_000);
    assert!(
        body["power_w"]
            .as_array()
            .unwrap()
            .iter()
            .all(|w| w == 600.0)
    );
    let t = &body["totals"];
    assert!(near(&t["kwh"], 0.6), "{t}");
    assert!(near(&t["co2_g"], 300.0), "{t}");
    assert!(near(&t["coverage"], 1.0), "{t}");
    assert_eq!(body["recomputed"], false);
    assert_eq!(body["nodes"][0]["name"], "node1");
    let q = source.asked.lock().unwrap().pop().unwrap();
    assert_eq!((q.until - q.from, q.points), (HOUR, 1000));

    // 빈 칸은 더하지 않고 coverage로 보인다.
    *source.gap.lock().unwrap() = true;
    let (_, body) = admin.get("/energy/history?range=hour&points=1000").await;
    let t = &body["totals"];
    assert!((t["coverage"].as_f64().unwrap() - 0.5).abs() < 0.01, "{t}");
    assert!((t["kwh"].as_f64().unwrap() - 0.3).abs() < 0.01, "{t}");
    assert_eq!(body["power_w"][0], Value::Null);
    *source.gap.lock().unwrap() = false;

    // 지금 설정으로 다시 보기는 탄소 설정이 있어야 한다.
    let (status, body) = admin.get("/energy/history?recompute=current").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "energy": { "carbon": { "intensity_g_per_kwh": 1000, "pue": 1.5 } } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = admin
        .get("/energy/history?range=hour&recompute=current&node=node1")
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let t = &body["totals"];
    // 0.6 kWh × PUE 1.5, 탄소는 지금 강도 1000 g/kWh로 0.6 × 1000 × 1.5
    assert!(near(&t["kwh"], 0.9), "{t}");
    assert!(near(&t["co2_g"], 900.0), "{t}");
    assert_eq!(body["pue"], 1.5);
    assert_eq!(body["recomputed"], true);
    assert_eq!(body["co2_rate"][0], 600.0);
    // 기록된 강도로는 그대로(300 g/h)
    let (_, body) = admin.get("/energy/history?range=hour").await;
    assert!(near(&body["totals"]["co2_g"], 450.0), "{body}");
    let (_, body) = admin.get("/energy").await;
    assert_eq!(body["intensity_g_per_kwh"], 1000.0);
    assert_eq!(body["pue"], 1.5);

    for bad in ["range=day&from=1", "points=0", "recompute=later", "since=1"] {
        let (status, body) = admin.get(&format!("/energy/history?{bad}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
}

#[tokio::test]
async fn history_of_one_node_says_why_it_cannot_answer() {
    let (env, _source) = start().await;
    let viewer = env.user("vera", "viewer").await;
    add_node(&env, "old", false, NodeStatus::default()).await;
    add_node(&env, "w1", true, powered(true)).await;
    add_node(&env, "off", false, powered(false)).await;

    let (status, body) = viewer.get("/energy/history?node=w1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "node_unavailable");
    let (status, body) = viewer.get("/energy/history?node=old").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    let (status, body) = viewer.get("/energy/history?node=off").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let (status, _) = viewer.get("/energy/history?node=nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // 클러스터 합은 옛 노드·꺼진 노드를 빼고 낸다.
    let (status, body) = viewer.get("/energy/history?range=day").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["unsupported"], json!(["old"]));
    assert_eq!(body["unreachable"], json!(["off"]));
    assert_eq!(body["tier"], "min1");
    assert!(near(&body["totals"]["kwh"], 0.6 * 24.0), "{body}");
}

#[tokio::test]
async fn carbon_settings_are_checked_gated_and_cleared() {
    let (env, _source) = start().await;
    let admin = env.admin().await;
    let viewer = env.user("vera", "viewer").await;
    let carbon = json!({
        "intensity_g_per_kwh": 424,
        "timezone": "Asia/Seoul",
        "schedule": [
            { "days": ["mon", "tue", "wed", "thu", "fri"], "from": "09:00", "until": "18:00", "intensity_g_per_kwh": 480 }
        ],
        "pue": 1.4
    });

    let (status, _) = viewer
        .patch("/settings", json!({ "energy": { "carbon": carbon } }), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for bad in [
        json!({ "intensity_g_per_kwh": 2001 }),
        json!({ "intensity_g_per_kwh": 1, "pue": 3.5 }),
        json!({ "intensity_g_per_kwh": 1, "timezone": "Mars/Base" }),
        json!({ "intensity_g_per_kwh": 1, "schedule": [{ "days": [], "from": "00:00", "until": "01:00", "intensity_g_per_kwh": 1 }] }),
        json!({ "intensity_g_per_kwh": 1, "schedule": [{ "days": ["mon"], "from": "01:00", "until": "01:00", "intensity_g_per_kwh": 1 }] }),
    ] {
        let (status, body) = admin
            .patch("/settings", json!({ "energy": { "carbon": bad } }), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let (status, body) = admin
        .patch("/settings", json!({ "energy": { "dpm_typo": {} } }), None)
        .await;
    assert!(status.is_client_error(), "{body}");

    let (status, body) = admin
        .patch("/settings", json!({ "energy": { "carbon": carbon } }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["energy"], json!({ "carbon": carbon }));
    let (_, settings) = admin.get("/settings").await;
    assert_eq!(settings["spec"]["energy"]["carbon"]["pue"], 1.4);

    // 지우면 `energy`가 빠진다(옛 바이트 그대로).
    let (status, body) = admin
        .patch("/settings", json!({ "energy": { "carbon": null } }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["spec"].get("energy").is_none(), "{body}");

    // 기능을 모르는 노드가 있으면 409(검증보다 먼저).
    add_node(&env, "old", false, NodeStatus::default()).await;
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "energy": { "carbon": { "intensity_g_per_kwh": 9999 } } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
}

#[tokio::test]
async fn the_power_alert_metric_needs_every_node_to_know_it() {
    let (env, _source) = start().await;
    let admin = env.admin().await;
    let rule = |name: &str| {
        json!({ "name": name, "spec": {
            "condition": { "kind": "node_metric", "metric": "power_w", "op": "gt", "value": 800 },
            "severity": "warning", "targets": []
        }})
    };
    let (status, body) = admin.post("/alert-rules", rule("hot-power")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    add_node(&env, "old", false, NodeStatus::default()).await;
    let (status, body) = admin.post("/alert-rules", rule("hot-power-2")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
}

/// 대기 구간(계획 93-6 → 93-2 연결, 93-8): `NodePower.status.cycles`가 `/energy`의 노드 줄과 `/energy/history`의 `standby_s`·
/// `standby_kwh`(`standby_w` × 대기 시간)로 나오고, `coverage`의 분모에서 빠진다. 아직 대기인 구간은 지금까지 센다.
#[tokio::test]
async fn energy_reports_standby_seconds_from_the_power_cycles() {
    let (env, _source) = start().await;
    let viewer = env.user("vera", "viewer").await;
    let now = u64::try_from(now_ms() / 1000).unwrap();
    let mut p: NodePower = Resource::new(
        "node1",
        serde_json::from_value(json!({ "wake": [{ "kind": "bmc" }], "standby_w": 10 })).unwrap(),
    );
    p.id = env.node;
    // 닫힌 대기 120초 하나와 1시간 범위 밖의 옛 대기 하나
    p.status.cycles = vec![
        PowerCycle {
            off_at: now - 2 * 3600,
            on_at: Some(now - 2 * 3600 + 600),
            ..PowerCycle::default()
        },
        PowerCycle {
            off_at: now - 180,
            on_at: Some(now - 60),
            ..PowerCycle::default()
        },
    ];
    env.cluster.create(&p).await.unwrap();

    let (status, body) = viewer.get("/energy/history?range=hour&node=node1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let t = &body["totals"];
    assert_eq!(t["standby_s"], 120, "{t}");
    // 10 W × 120초
    assert!(near(&t["standby_kwh"], 10.0 * 120.0 / 3_600_000.0), "{t}");
    // 표본은 대기 중에도 600 W로 차 있다(가짜) — 분모가 대기를 빼므로 coverage는 1로 잘린다.
    assert!(near(&t["coverage"], 1.0), "{t}");

    // `/energy`의 노드 줄: 오늘(UTC 자정부터)에 든 만큼
    let midnight = now - now % 86_400;
    let overlap = |a: u64, b: u64| b.min(now).saturating_sub(a.max(midnight));
    let want = overlap(now - 2 * 3600, now - 2 * 3600 + 600) + overlap(now - 180, now - 60);
    let (status, body) = viewer.get("/energy").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let me = &body["nodes"][0];
    assert_eq!(me["name"], "node1");
    assert_eq!(me["phase"], "active");
    assert_eq!(me["today"]["standby_s"], want, "{me}");
    assert_eq!(body["today"]["standby_s"], want, "{body}");
    assert_eq!(body["standby_nodes"], 0);

    // 아직 대기면 지금까지 센다(대기 노드 수에도 든다).
    p.status.phase = PowerPhase::Standby;
    p.status.cycles.push(PowerCycle {
        off_at: now - 30,
        ..PowerCycle::default()
    });
    env.cluster
        .update_status::<NodePowerSpec>(p.id, &p.status)
        .await
        .unwrap();
    let (_, body) = viewer.get("/energy/history?range=hour&node=node1").await;
    let s = body["totals"]["standby_s"].as_u64().unwrap();
    assert!((150..=160).contains(&s), "{body}");
    let (_, body) = viewer.get("/energy").await;
    assert_eq!(body["standby_nodes"], 1);
    assert_eq!(body["nodes"][0]["phase"], "standby");
}
