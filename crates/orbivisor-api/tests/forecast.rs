//! 계획 81 용량 예측 API(`GET /forecast`): 기능 게이트(409 `cluster_upgrading`), 노드마다 `demand`·노드 기록과 풀
//! 기록 묻기, 클러스터 수요 합·기준, 끊긴 노드 `unreachable`·옛 노드 `unsupported`(클러스터 `ok` → `low_confidence`),
//! 준비된 노드가 없는 풀 `unknown_pools`, 15분 캐시, 400, 권한(루트 `cluster.read`, 볼 수 없는 풀은 빠짐). 기록은 가짜
//! 지표 소스가 6시간 칸으로 답한다(다른 노드는 노드 사이 연결이 없어 닿지 않는다).

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::{Env, mark_pool_ready};
use orbivisor_peer::{HistoryError, MetricsReply, MetricsSource};
use orbivisor_types::forecast::DAY_MS;
use orbivisor_types::metrics::{Cf, HistoryQuery, HistoryReply, HistoryScope, MetricsQuery, Tier};
use orbivisor_types::metrics_math::bucket_window;
use orbivisor_types::node::{CAPACITY_FORECAST, METRICS_HISTORY, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use reqwest::StatusCode;
use serde_json::json;
use uuid::Uuid;

/// 6시간 칸마다 값을 내는 가짜 기록: 열 이름 → 칸 시작에서 범위 시작까지의 날 수 `d`로 셈한 값
#[derive(Default)]
struct FakeHistory {
    asked: Mutex<Vec<HistoryQuery>>,
}

impl FakeHistory {
    fn asked(&self) -> Vec<HistoryQuery> {
        self.asked.lock().unwrap().clone()
    }
}

/// 열 이름과 그 열의 값(범위 시작에서의 날 수 → 값)
type Column = (&'static str, fn(f32) -> f32);

fn columns(scope: &HistoryScope) -> Vec<Column> {
    match scope {
        HistoryScope::Demand => vec![
            ("busy_cores", |d| 2.0 + 0.1 * d),
            ("mem_rss", |d| 1000.0 + 10.0 * d),
            ("vcpus_alloc", |_| 6.0),
            ("mem_alloc", |d| 2000.0 + 20.0 * d),
            ("covered", |_| 1.0),
            ("alloc_covered", |_| 1.0),
        ],
        HistoryScope::Node => vec![
            ("cpu", |_| 25.0),
            ("mem_used", |d| 3000.0 + 10.0 * d),
            ("vcpus_alloc", |_| 6.0),
            ("mem_alloc", |_| 2000.0),
            ("fs_used", |d| 100.0 + d),
            ("fs_total", |_| 1000.0),
        ],
        HistoryScope::Pool { .. } => vec![
            ("pool_used", |d| 500.0 + 10.0 * d),
            ("pool_total", |_| 1000.0),
            ("pool_prov", |_| 2000.0),
        ],
        _ => vec![],
    }
}

impl MetricsSource for FakeHistory {
    fn read(&self, _: &MetricsQuery) -> MetricsReply {
        MetricsReply {
            node: None,
            vms: vec![],
        }
    }

    fn history(&self, q: &HistoryQuery) -> Result<HistoryReply, HistoryError> {
        self.asked.lock().unwrap().push(q.clone());
        let tier = Tier::Hour6;
        let (first, count) = bucket_window(tier, q.from, q.until);
        let start = first * tier.step_ms();
        let day = |k: usize| ((start + k as i64 * tier.step_ms() - q.from) / DAY_MS) as f32;
        let columns = columns(&q.scope)
            .into_iter()
            .map(|(name, f)| {
                // 아직 끝나지 않은 마지막 칸은 모른다.
                let col: Vec<Option<f32>> = (0..count)
                    .map(|k| (k + 1 < count).then(|| f(day(k))))
                    .collect();
                // 날마다 한 칸에서 몇 분 거의 가득 찬다(빌드·백업): 그 칸의 MAX만 크고 AVG는 그대로다.
                let spike = match name {
                    "pool_used" | "fs_used" => 995.0,
                    "pool_prov" => 2100.0,
                    _ => 0.0,
                };
                let max = col
                    .iter()
                    .enumerate()
                    .map(|(k, v)| v.map(|v| if k % 4 == 1 { v.max(spike) } else { v }))
                    .collect();
                (
                    name.to_string(),
                    Cf {
                        avg: col,
                        max,
                        min: vec![],
                    },
                )
            })
            .collect();
        Ok(HistoryReply {
            tier,
            step_ms: tier.step_ms(),
            start,
            columns,
            stats: BTreeMap::new(),
            pct: BTreeMap::new(),
            covered_from: None,
            top: vec![],
            host_mem_mib: matches!(q.scope, HistoryScope::Demand).then_some(500.0),
            lb_members: vec![],
            lb_proxies: vec![],
        })
    }
}

async fn start() -> (Env, Arc<FakeHistory>) {
    let source = Arc::new(FakeHistory::default());
    let s = source.clone();
    let env = Env::start_with_state(move |state| state.metrics = Some(s)).await;
    (env, source)
}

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

fn node_status(online: bool, features: &[&str]) -> NodeStatus {
    NodeStatus {
        online,
        cpus: 4,
        memory_mib: 8192,
        features: features.iter().map(|f| f.to_string()).collect(),
        ..NodeStatus::default()
    }
}

/// 노드 `node`가 기능 `capacity-forecast`를 알리게 한다.
async fn upgrade(env: &Env, node: Uuid) {
    let mut n = env.cluster.get::<NodeSpec>(node).unwrap().unwrap();
    if !n.status.features.iter().any(|f| f == CAPACITY_FORECAST) {
        n.status.features.push(CAPACITY_FORECAST.into());
    }
    env.cluster
        .update_status::<NodeSpec>(node, &n.status)
        .await
        .unwrap();
}

async fn add_pool(env: &Env, name: &str) -> Uuid {
    let admin = env.admin().await;
    let dir = env.dir.path().join(name);
    let (status, pool) = admin
        .post(
            "/storage-pools",
            json!({ "name": name, "spec": { "backend": { "kind": "dir", "path": dir } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{pool}");
    serde_json::from_value(pool["id"].clone()).unwrap()
}

#[tokio::test]
async fn the_forecast_needs_every_online_node_upgraded() {
    let (env, source) = start().await;
    let viewer = env.user("vera", "viewer").await;
    // 이 노드도 아직 모른다(옛 판처럼 기능을 빼 둔다).
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.features.retain(|f| f != CAPACITY_FORECAST);
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
    let (status, body) = viewer.get("/forecast").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    upgrade(&env, env.node).await;
    // 켜진 옛 노드가 있으면 막는다(꺼진 옛 노드는 막지 않는다).
    let old = add_node(&env, "old", false, node_status(true, &[METRICS_HISTORY])).await;
    let (status, body) = viewer.get("/forecast").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["message"].as_str().unwrap().contains("old"), "{body}");
    let mut n = env.cluster.get::<NodeSpec>(old).unwrap().unwrap();
    n.status.online = false;
    env.cluster
        .update_status::<NodeSpec>(old, &n.status)
        .await
        .unwrap();
    let (status, body) = viewer.get("/forecast").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["partial"]["unsupported"], json!(["old"]));
    assert!(
        source
            .asked()
            .iter()
            .all(|q| q.scope != HistoryScope::Digest { top: 10 })
    );
}

#[tokio::test]
async fn the_forecast_sums_demand_and_reads_nodes_and_pools() {
    let (env, source) = start().await;
    let viewer = env.user("vera", "viewer").await;
    upgrade(&env, env.node).await;
    let both = [METRICS_HISTORY, CAPACITY_FORECAST];
    // 켜져 있지만 노드 사이 연결이 없어 닿지 않는 노드(기준에는 든다), 꺼진 노드, 위트니스
    add_node(&env, "peer", false, node_status(true, &both)).await;
    add_node(&env, "off", false, node_status(false, &both)).await;
    add_node(&env, "w1", true, node_status(true, &both)).await;
    let local = add_pool(&env, "local").await;
    add_pool(&env, "nowhere").await;
    mark_pool_ready(&env.cluster, env.node, "local").await;

    let (status, body) = viewer.get("/forecast").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let asked = source.asked();
    let now = body["generated_at"].as_i64().unwrap();
    let from = (now.div_euclid(DAY_MS) - 28) * DAY_MS;
    let scopes: Vec<_> = asked.iter().map(|q| q.scope.clone()).collect();
    assert_eq!(scopes.len(), 3, "{scopes:?}");
    for scope in [
        HistoryScope::Demand,
        HistoryScope::Node,
        HistoryScope::Pool { id: local },
    ] {
        let q = asked.iter().find(|q| q.scope == scope).unwrap();
        assert_eq!((q.from, q.until, q.points), (from, now, 1000), "{scope:?}");
    }
    assert_eq!(body["window_days"], 28);
    assert_eq!(body["vcpu_ratio"], 4.0);
    assert_eq!(
        body["partial"],
        json!({ "unreachable": ["off", "peer"], "unsupported": [], "unknown_pools": ["nowhere"] })
    );

    // 클러스터 CPU: 하루 +0.1코어, 기준 = 켜진 노드(node1·peer)의 공유 스레드 4 + 4. 노드가 빠져 낮은 신뢰.
    let cpu = &body["cluster"]["cpu"];
    assert_eq!(cpu["unit"], "cores", "{cpu}");
    assert_eq!(cpu["capacity"], 8.0, "{cpu}");
    assert_eq!(cpu["days_used"], 28, "{cpu}");
    assert!(
        (cpu["slope_per_day"].as_f64().unwrap() - 0.1).abs() < 1e-4,
        "{cpu}"
    );
    assert_eq!(cpu["status"], "low_confidence", "{cpu}");
    assert!(cpu["full_at"].as_i64().unwrap() > now, "{cpu}");
    assert!(cpu["full_range"]["early"].is_i64(), "{cpu}");
    assert_eq!(cpu["daily"].as_array().unwrap().len(), 28);
    // 실제 메모리 = RSS 합 + 호스트 몫 500
    let mem = &body["cluster"]["memory"];
    assert_eq!(mem["current"], 1000.0 + 10.0 * 27.0 + 500.0, "{mem}");
    assert_eq!(mem["capacity"], 16_384.0, "{mem}");
    assert_eq!(body["cluster"]["vcpus_alloc"]["status"], "no_growth");
    assert_eq!(body["cluster"]["vcpus_alloc"]["capacity"], 32.0);
    assert_eq!(body["cluster"]["memory_alloc"]["unit"], "mib");

    // 노드: 답한 node1만. CPU 25 % × 4스레드 = 1코어로 평평, 데이터 파일 시스템은 fs_total 기준.
    let nodes = body["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "{body}");
    assert_eq!(nodes[0]["node"], "node1");
    assert_eq!(nodes[0]["cpu"]["current"], 1.0);
    assert_eq!(nodes[0]["cpu"]["status"], "no_growth");
    assert_eq!(nodes[0]["data_fs"]["capacity"], 1000.0);
    assert_eq!(
        nodes[0]["data_fs"]["status"], "beyond_horizon",
        "{}",
        nodes[0]["data_fs"]
    );
    // 몇 분의 튐(995)이 아니라 가장 바쁜 6시간의 평균이 하루 값이다.
    assert_eq!(nodes[0]["data_fs"]["current"], 127.0);
    assert_eq!(nodes[0]["memory"]["capacity"], 8192.0);

    // 풀: 사용은 하루 +10으로 1000에, 프로비전은 이미 넘음
    let pools = body["pools"].as_array().unwrap();
    assert_eq!(pools.len(), 1, "{body}");
    assert_eq!(pools[0]["pool"], "local");
    assert_eq!(pools[0]["node"], "node1");
    assert_eq!(pools[0]["shared"], false);
    assert_eq!(pools[0]["used"]["status"], "ok", "{}", pools[0]["used"]);
    assert_eq!(pools[0]["used"]["current"], 770.0, "{}", pools[0]["used"]);
    let slope = pools[0]["used"]["slope_per_day"].as_f64().unwrap();
    assert!((slope - 10.0).abs() < 1e-3, "{}", pools[0]["used"]);
    // 프로비전은 약속한 양이라 MAX 그대로
    assert_eq!(pools[0]["provisioned"]["current"], 2100.0);
    assert_eq!(pools[0]["provisioned"]["status"], "already_full");

    // 같은 조건은 15분 동안 다시 묻지 않고, 다른 창은 묻는다.
    let (_, mut again) = viewer.get("/forecast?window=28&vcpu_ratio=4").await;
    // 같은 답이되 비율의 출처만 다르다(계획 86 — 질의로 준 4와 기본 4).
    assert_eq!(
        (body["ratio_source"].clone(), again["ratio_source"].clone()),
        (json!("default"), json!("query"))
    );
    again["ratio_source"] = body["ratio_source"].clone();
    assert_eq!(again, body);
    assert_eq!(source.asked().len(), 3);
    let (status, body) = viewer.get("/forecast?window=14&vcpu_ratio=2").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(source.asked().len(), 6);
    assert_eq!(body["cluster"]["vcpus_alloc"]["capacity"], 16.0);
    assert_eq!(body["cluster"]["cpu"]["days_used"], 14);
    // 비율은 캐시 열쇠가 아니다(리뷰 1): 같은 창의 다른 비율은 다시 묻지 않고 할당 vCPU 기준만 바뀐다.
    let (status, body) = viewer.get("/forecast?window=28&vcpu_ratio=8").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(source.asked().len(), 6);
    assert_eq!(body["vcpu_ratio"], 8.0);
    assert_eq!(body["cluster"]["vcpus_alloc"]["capacity"], 64.0);
    assert_eq!(body["cluster"]["cpu"], again["cluster"]["cpu"]);

    for bad in [
        "/forecast?window=30",
        "/forecast?vcpu_ratio=0",
        "/forecast?vcpu_ratio=65",
        "/forecast?other=1",
    ] {
        let (status, body) = viewer.get(bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
}

/// 루트 `cluster.read`가 있어야 하고, 볼 수 없는 풀은 답에서 빠진다(캐시는 함께 쓴다).
#[tokio::test]
async fn the_forecast_needs_cluster_read_and_hides_pools() {
    let (env, _) = start().await;
    upgrade(&env, env.node).await;
    add_pool(&env, "local").await;
    add_pool(&env, "nowhere").await;
    mark_pool_ready(&env.cluster, env.node, "local").await;
    let admin = env.admin().await;
    let nobody = env.user("nobody", "none").await;
    let (status, _) = nobody.get("/forecast").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = env.anonymous().get("/forecast").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, role) = admin
        .post(
            "/access-roles",
            json!({ "name": "reader", "privileges": ["cluster.read"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let user = (env.cluster)
        .get_by_name::<orbivisor_types::auth::UserSpec>("nobody")
        .unwrap()
        .unwrap()
        .id;
    let (status, body) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": user },
                "role": { "type": "custom", "id": role["id"] },
                "target": { "type": "root" },
                "propagate": false,
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin.get("/forecast").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["pools"].as_array().unwrap().len(), 1);
    assert_eq!(body["partial"]["unknown_pools"], json!(["nowhere"]));
    let (status, body) = nobody.get("/forecast").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["pools"], json!([]));
    assert_eq!(body["partial"]["unknown_pools"], json!([]));
    assert!(body["cluster"]["cpu"]["status"].is_string());
}

/// 계획 86: 할당 기준의 기본 비율은 설정 `overcommit`(노드마다 실효 — 덮어쓰기 포함)이다. 할당 vCPU 기준 = 공유 스레드 ×
/// CPU 비율, 할당 메모리 기준 = 보통 메모리 × 메모리 비율(실제 사용 기준은 물리 그대로). 질의 `vcpu_ratio`는 "만약"으로
/// 이긴다. 설정이 없으면 옛 기본(×4.0).
#[tokio::test]
async fn the_forecast_ratio_defaults_to_the_overcommit_setting() {
    use orbivisor_types::overcommit::{NodeOvercommit, OvercommitSettings};
    use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};

    let (env, _source) = start().await;
    let viewer = env.user("vera", "viewer").await;
    upgrade(&env, env.node).await;
    let (status, body) = viewer.get("/forecast").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ratio_source"], "default");
    assert_eq!(body["vcpu_ratio"], 4.0);
    assert_eq!(body["cluster"]["vcpus_alloc"]["capacity"], 16.0);
    assert!(body.get("memory_ratio").is_none(), "{body}");

    let mut settings: Resource<SettingsSpec, _> = Resource::new(
        SETTINGS_NAME,
        SettingsSpec {
            overcommit: Some(OvercommitSettings {
                cpu_pct: 800,
                memory_pct: 50,
                ..Default::default()
            }),
            ..SettingsSpec::default()
        },
    );
    env.cluster.create(&settings).await.unwrap();
    let (status, body) = viewer.get("/forecast").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ratio_source"], "settings");
    assert_eq!(
        (body["vcpu_ratio"].clone(), body["memory_ratio"].clone()),
        (json!(8.0), json!(0.5))
    );
    assert_eq!(body["cluster"]["vcpus_alloc"]["capacity"], 32.0);
    // 할당 메모리 기준은 호스트 예약(계획 147 — 8 GiB 노드는 자동 1,433 MiB)을 뺀 뒤 비율
    assert_eq!(body["cluster"]["memory_alloc"]["capacity"], 3379.5);
    // 실제 메모리 기준은 물리 그대로
    assert_eq!(body["cluster"]["memory"]["capacity"], 8192.0);
    assert_eq!(body["nodes"][0]["vcpus_alloc"]["capacity"], 32.0);
    assert_eq!(body["nodes"][0]["memory_alloc"]["capacity"], 3379.5);

    // 노드 덮어쓰기
    settings = env
        .cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)
        .unwrap()
        .unwrap();
    let mut spec = settings.spec.clone();
    spec.overcommit.as_mut().unwrap().nodes.insert(
        env.node,
        NodeOvercommit {
            cpu_pct: Some(200),
            memory_pct: None,
        },
    );
    env.cluster
        .update_spec(
            settings.id,
            Some(settings.revision),
            settings.labels.clone(),
            &spec,
        )
        .await
        .unwrap();
    let (_, body) = viewer.get("/forecast").await;
    assert_eq!(body["cluster"]["vcpus_alloc"]["capacity"], 8.0);
    assert_eq!(body["nodes"][0]["vcpus_alloc"]["capacity"], 8.0);

    // 질의가 이긴다("만약").
    let (status, body) = viewer.get("/forecast?vcpu_ratio=2").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ratio_source"], "query");
    assert_eq!(body["cluster"]["vcpus_alloc"]["capacity"], 8.0);
    assert_eq!(body["cluster"]["memory_alloc"]["capacity"], 6759.0);
}
