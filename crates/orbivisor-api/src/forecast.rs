//! 용량 예측(계획 81 설계 §3.3): `GET /forecast`. 클러스터·노드·풀마다 CPU·메모리·할당·스토리지의 하루 값 추세와
//! "주의·가득이 되는 날"을 순수 계산([`orbivisor_types::forecast`])으로 낸다.
//!
//! - 클러스터: 위트니스를 뺀 노드마다 기록 범위 `demand`(그 노드가 주인인 VM 기록의 `Hour6` 칸 합 + 호스트 몫)를 묻고
//!   칸끼리 더한다. 답한 노드 가운데 하나라도 기록이 없던 칸은 모름이다. 답하지 않은 노드·옛 노드는 `partial`이고
//!   클러스터 추세의 `ok`를 `low_confidence`로 낮춘다.
//! - 노드: 그 노드 기록(`Hour6`) 그대로. 풀: 그 풀이 `ready`인 노드 하나의 기록.
//! - 기준은 지금 용량(`capacity::build`)이다. 같은 `(window, vcpu_ratio)`는 이 API 노드에서 15분 캐시하고(자료가 6시간
//!   칸이라 더 자주 셀 이유가 없다), 채우는 동안 온 요청은 기다린다. 풀은 볼 수 있는 것만 낸다(캐시는 함께 쓴다).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use orbivisor_peer::HistoryError;
use orbivisor_types::capacity::{self, NodeCapacity};
use orbivisor_types::clock::{Clock, SystemClock};
use orbivisor_types::forecast::{
    self, ClusterForecast, DAY_MS, DEFAULT_VCPU_RATIO, DEFAULT_WINDOW, DEMAND_ALLOC_COVERED,
    DEMAND_BUSY_CORES, DEMAND_COVERED, DEMAND_MEM_ALLOC, DEMAND_MEM_RSS, DEMAND_VCPUS_ALLOC,
    DayKind, ForecastPartial, ForecastResponse, HORIZON_CAP_DAYS, Hour6Cell, MAX_VCPU_RATIO,
    NodeForecast, PoolForecast, Trend, TrendUnit, WINDOWS,
};
use orbivisor_types::metrics::{
    Cf, HistoryQuery, HistoryReply, HistoryScope, MAX_HISTORY_POINTS, Tier,
};
use orbivisor_types::node::{CAPACITY_FORECAST, Node, NodeSpec};
use orbivisor_types::storage::{StoragePoolSpec, VolumeSpec, is_shared};
use orbivisor_types::vm::VmSpec;
use serde::Deserialize;
use utoipa::IntoParams;

use crate::auth::Principal;
use crate::error::{ApiError, Json, Query};
use crate::metrics_history::{pool_reader, read_history};
use crate::state::AppState;

/// 같은 조건의 예측을 다시 셈하지 않는 시간
pub(crate) const FORECAST_CACHE_TTL: Duration = Duration::from_secs(15 * 60);

/// `GET /forecast`의 조건
#[derive(Debug, Clone, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ForecastParams {
    /// 직선을 맞추는 창(일): 14, 28, 56, 91. 기본 28.
    pub window: Option<u32>,
    /// 할당 vCPU 기준 = 공유 스레드 × 이 비율(0보다 크고 64 이하, 기본 4)
    pub vcpu_ratio: Option<f64>,
}

/// 캐시 열쇠: (창, 비율의 비트)
type ForecastKey = (u32, u64);
type ForecastSlot = Arc<tokio::sync::OnceCell<(Instant, Arc<ForecastResponse>)>>;

/// 예측 캐시(이 API 노드 메모리). 조건은 창 넷 × 비율이라 많지 않지만, 비율을 바꿔 가며 물어도 끝없이 크지 않게
/// 오래된 칸은 정리한다.
#[derive(Default)]
pub(crate) struct ForecastCache {
    entries: HashMap<ForecastKey, ForecastSlot>,
}

impl ForecastCache {
    fn slot(&mut self, key: ForecastKey, now: Instant, ttl: Duration) -> ForecastSlot {
        let fresh = |s: &ForecastSlot| s.get().is_none_or(|(at, _)| now.duration_since(*at) < ttl);
        if let Some(s) = self.entries.get(&key)
            && fresh(s)
        {
            return s.clone();
        }
        self.entries.retain(|_, s| fresh(s));
        let s = ForecastSlot::default();
        self.entries.insert(key, s.clone());
        s
    }
}

/// 온라인 노드가 모두 `capacity-forecast`를 아는지(아니면 409 `cluster_upgrading`)
pub(crate) fn require_forecast(cluster: &orbivisor_cluster::Cluster) -> Result<(), ApiError> {
    let mut old: Vec<String> = cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| n.status.online && !knows_forecast(n))
        .map(|n| n.name)
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    old.sort();
    Err(ApiError::conflict(
        "cluster_upgrading",
        format!(
            "some nodes do not support capacity forecasts yet ({}); upgrade them first",
            old.join(", ")
        ),
    ))
}

fn knows_forecast(n: &Node) -> bool {
    n.status.features.iter().any(|f| f == CAPACITY_FORECAST)
}

/// 클러스터·노드·풀의 용량 예측: 하루 값(하루 중 가장 바쁜 6시간)에 맞춘 직선으로 주의(80 %)·가득(100 %)이 되는 날과
/// 80 % 구간, 상태(`insufficient_data`·`low_confidence`·`no_growth`·`already_full`·`beyond_horizon`·`ok`). 클러스터는
/// VM 수요의 합이다. 루트 `cluster.read`, 온라인 노드가 모두 `capacity-forecast`를 알아야 한다(409
/// `cluster_upgrading`). 같은 조건은 이 노드에서 15분 동안 다시 셈하지 않는다.
#[utoipa::path(get, path = "/forecast", tag = "nodes",
    params(ForecastParams),
    responses((status = 200, body = ForecastResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_forecast(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(params): Query<ForecastParams>,
) -> Result<Json<ForecastResponse>, ApiError> {
    let window = params.window.unwrap_or(DEFAULT_WINDOW);
    if !WINDOWS.contains(&window) {
        return Err(ApiError::bad_request(format!(
            "window {window} is not one of 14, 28, 56, 91"
        )));
    }
    let ratio = params.vcpu_ratio.unwrap_or(DEFAULT_VCPU_RATIO);
    if !(ratio.is_finite() && ratio > 0.0 && ratio <= MAX_VCPU_RATIO) {
        return Err(ApiError::bad_request(format!(
            "vcpu_ratio {ratio} is out of range: use a number above 0 and at most {MAX_VCPU_RATIO}"
        )));
    }
    require_forecast(&state.cluster)?;
    let response = cached(&state, window, ratio).await?;
    let mut response = response.as_ref().clone();
    // 풀은 볼 수 있는 것만(캐시는 모든 주체가 함께 쓴다, 계획 62)
    let pools = state.cluster.list::<StoragePoolSpec>()?.1;
    let target = |id| {
        crate::authz::Owned::object(orbivisor_types::authz_eval::AuthzTarget::Object {
            kind: orbivisor_types::resource::Kind::StoragePool,
            id,
            folder: pools
                .iter()
                .find(|x| x.id == id)
                .and_then(|x| x.spec.folder),
        })
    };
    response.pools = state
        .authz
        .filter_by(&principal, response.pools, |p| target(p.id))?;
    let visible = state
        .authz
        .filter_by(&principal, pools.clone(), |p| target(p.id))?;
    response
        .partial
        .unknown_pools
        .retain(|name| visible.iter().any(|p| &p.name == name));
    Ok(Json(response))
}

/// 캐시를 거친 예측(모든 풀 — 권한으로 거르지 않음). 같은 `(window, ratio)`는 15분 동안 다시 셈하지 않고, 채우는 동안 온
/// 요청은 기다린다. 경보 `capacity_runway`(리더)도 이것으로 받는다.
pub(crate) async fn cached(
    state: &AppState,
    window: u32,
    ratio: f64,
) -> Result<Arc<ForecastResponse>, ApiError> {
    let slot = state.forecast_cache.lock().unwrap().slot(
        (window, ratio.to_bits()),
        Instant::now(),
        FORECAST_CACHE_TTL,
    );
    let (_, response) = slot
        .get_or_try_init(|| async {
            let r = compute(state, window, ratio, SystemClock.now_ms()).await?;
            Ok::<_, ApiError>((Instant::now(), Arc::new(r)))
        })
        .await?;
    Ok(response.clone())
}

/// 노드 하나의 답: 수요(`demand`)와 노드 기록
struct NodeAnswer {
    node: Node,
    demand: Result<HistoryReply, HistoryError>,
    history: Result<HistoryReply, HistoryError>,
}

async fn compute(
    state: &AppState,
    window: u32,
    ratio: f64,
    now: i64,
) -> Result<ForecastResponse, ApiError> {
    let cluster = &state.cluster;
    let (revision, all_nodes) = cluster.list::<NodeSpec>()?;
    let vms = cluster.list::<VmSpec>()?.1;
    let volumes = cluster.list::<VolumeSpec>()?.1;
    let pools = cluster.list::<StoragePoolSpec>()?.1;
    let cap = capacity::build(&all_nodes, &vms, &volumes, &pools, &[]);
    let nodes: Vec<&Node> = all_nodes.iter().filter(|n| !n.spec.witness).collect();
    let today = now.div_euclid(DAY_MS);
    let from = (today - i64::from(window)) * DAY_MS;
    let query = |scope| HistoryQuery {
        scope,
        from,
        until: now,
        points: MAX_HISTORY_POINTS,
    };
    let node_futs = nodes
        .iter()
        .map(|node| async move {
            let (demand, history) = if knows_forecast(node) {
                tokio::join!(
                    read_history(state, node, query(HistoryScope::Demand)),
                    read_history(state, node, query(HistoryScope::Node)),
                )
            } else {
                (
                    Err(HistoryError::Unsupported),
                    Err(HistoryError::Unsupported),
                )
            };
            NodeAnswer {
                node: (*node).clone(),
                demand,
                history,
            }
        })
        .collect();
    let readers: Vec<_> = pools
        .iter()
        .map(|p| (p, pool_reader(p, &all_nodes, state.node)))
        .collect();
    let pool_futs = readers
        .iter()
        .filter_map(|(p, node)| {
            let node = (*node)?;
            Some(async move {
                (
                    p.id,
                    node.name.clone(),
                    read_history(state, node, query(HistoryScope::Pool { id: p.id })).await,
                )
            })
        })
        .collect();
    let (answers, pool_answers) = tokio::join!(
        crate::fan_out::gather(node_futs),
        crate::fan_out::gather(pool_futs)
    );

    let mut partial = ForecastPartial::default();
    let mut demands = Vec::new();
    let mut node_rows = Vec::new();
    for a in answers {
        match (&a.demand, &a.history) {
            (Ok(d), Ok(h)) => {
                demands.push(d.clone());
                if let Some(c) = cap.nodes.iter().find(|c| c.id == a.node.id) {
                    node_rows.push(node_forecast(&a.node, c, h, ratio, now, window));
                }
            }
            (Err(HistoryError::Unsupported), _) | (_, Err(HistoryError::Unsupported)) => {
                partial.unsupported.push(a.node.name.clone())
            }
            (Err(e), _) | (_, Err(e)) => {
                tracing::debug!(node = %a.node.name, error = %e, "cannot read the capacity forecast history of a node");
                partial.unreachable.push(a.node.name.clone())
            }
        }
    }
    let baseline = forecast::cluster_baseline(&cap.nodes, ratio);
    let mut cluster_trends = cluster_forecast(&demands, baseline, now, window);
    for t in [
        &mut cluster_trends.cpu,
        &mut cluster_trends.memory,
        &mut cluster_trends.vcpus_alloc,
        &mut cluster_trends.memory_alloc,
    ] {
        forecast::lower_if_partial(t, &partial);
    }

    let mut pool_rows = Vec::new();
    let answered: BTreeMap<_, _> = pool_answers
        .into_iter()
        .map(|(id, node, r)| (id, (node, r)))
        .collect();
    for p in &pools {
        match answered.get(&p.id) {
            Some((node, Ok(reply))) => {
                let total = last_known(reply.columns.get("pool_total"));
                let trend = |name: &str| {
                    fit_column(
                        reply.columns.get(name),
                        reply.start,
                        DayKind::Level,
                        total,
                        TrendUnit::Mib,
                        now,
                        window,
                    )
                };
                pool_rows.push(PoolForecast {
                    id: p.id,
                    pool: p.name.clone(),
                    shared: is_shared(p),
                    node: node.clone(),
                    used: trend("pool_used"),
                    provisioned: trend("pool_prov"),
                });
            }
            _ => partial.unknown_pools.push(p.name.clone()),
        }
    }
    node_rows.sort_by(|a, b| a.node.cmp(&b.node));
    pool_rows.sort_by(|a, b| a.pool.cmp(&b.pool));
    partial.unreachable.sort();
    partial.unsupported.sort();
    partial.unknown_pools.sort();
    Ok(ForecastResponse {
        generated_at: now,
        window_days: window,
        vcpu_ratio: ratio,
        revision,
        cluster: cluster_trends,
        nodes: node_rows,
        pools: pool_rows,
        partial,
    })
}

/// 열의 마지막으로 알려진 값(MAX가 있으면 MAX)
fn last_known(cf: Option<&Cf>) -> Option<f64> {
    let cf = cf?;
    let col = if cf.max.is_empty() { &cf.avg } else { &cf.max };
    col.iter().rev().find_map(|v| *v).map(f64::from)
}

/// 열 하나를 날로 접어 맞춘다. 기준을 모르면 자료 모자람으로 낸다(빈 날).
fn fit_column(
    cf: Option<&Cf>,
    start: i64,
    kind: DayKind,
    capacity: Option<f64>,
    unit: TrendUnit,
    now: i64,
    window: u32,
) -> Trend {
    let days = match (cf, capacity) {
        (Some(cf), Some(_)) => forecast::fold_daily(&forecast::cells_from_cf(start, cf), kind),
        _ => Vec::new(),
    };
    forecast::fit(
        &days,
        capacity.unwrap_or(0.0),
        unit,
        now,
        window,
        HORIZON_CAP_DAYS,
    )
}

/// 열의 모든 값에 `k`를 곱한다.
fn scaled(cf: &Cf, k: f64) -> Cf {
    let map = |v: &Vec<Option<f32>>| {
        v.iter()
            .map(|x| x.map(|x| (f64::from(x) * k) as f32))
            .collect()
    };
    Cf {
        avg: map(&cf.avg),
        max: map(&cf.max),
        min: map(&cf.min),
    }
}

fn node_forecast(
    node: &Node,
    cap: &NodeCapacity,
    reply: &HistoryReply,
    ratio: f64,
    now: i64,
    window: u32,
) -> NodeForecast {
    let b = forecast::node_baseline(cap, ratio);
    let col = |name: &str| reply.columns.get(name);
    let fit = |cf: Option<&Cf>, kind, capacity: f64, unit| {
        fit_column(cf, reply.start, kind, Some(capacity), unit, now, window)
    };
    // 노드 CPU %는 모든 스레드를 합해 100이다 → 바쁜 스레드
    let cores = col("cpu").map(|cf| scaled(cf, f64::from(node.status.cpus) / 100.0));
    NodeForecast {
        id: node.id,
        node: node.name.clone(),
        cpu: fit(
            cores.as_ref(),
            DayKind::Usage,
            b.cpu_cores,
            TrendUnit::Cores,
        ),
        memory: fit(
            col("mem_used"),
            DayKind::Usage,
            b.memory_mib,
            TrendUnit::Mib,
        ),
        vcpus_alloc: fit(
            col("vcpus_alloc"),
            DayKind::Level,
            b.vcpus,
            TrendUnit::Vcpus,
        ),
        memory_alloc: fit(
            col("mem_alloc"),
            DayKind::Level,
            b.memory_mib,
            TrendUnit::Mib,
        ),
        data_fs: fit_column(
            col("fs_used"),
            reply.start,
            DayKind::Level,
            last_known(col("fs_total")),
            TrendUnit::Mib,
            now,
            window,
        ),
    }
}

/// 노드들의 `demand` 답을 칸끼리 더해 클러스터 추세 넷을 낸다. 답한 노드 가운데 하나라도 그 칸을 모르면(`covered`가
/// 없거나 그 칸이 없음) 그 칸은 모름이다. 실제 메모리는 RSS 합에 노드 호스트 몫(지금 값, 상수)을 더한다.
fn cluster_forecast(
    demands: &[HistoryReply],
    b: forecast::Baseline,
    now: i64,
    window: u32,
) -> ClusterForecast {
    let step = Tier::Hour6.step_ms();
    // 칸 번호 → (답한 노드 수, 할당을 아는 노드 수, [AVG, MAX] × 열 넷)
    let mut cells: BTreeMap<i64, (usize, usize, [[f64; 2]; 4])> = BTreeMap::new();
    let host: f64 = demands
        .iter()
        .filter_map(|d| d.host_mem_mib)
        .map(f64::from)
        .sum();
    let names = [
        DEMAND_BUSY_CORES,
        DEMAND_MEM_RSS,
        DEMAND_VCPUS_ALLOC,
        DEMAND_MEM_ALLOC,
    ];
    for d in demands {
        let first = d.start.div_euclid(step);
        let flag = |name: &str, k: usize| {
            d.columns
                .get(name)
                .and_then(|c| c.avg.get(k).copied().flatten())
                .is_some()
        };
        let count = d.columns.get(DEMAND_COVERED).map_or(0, |c| c.avg.len());
        for k in 0..count {
            let cell = cells.entry(first + k as i64).or_default();
            if flag(DEMAND_COVERED, k) {
                cell.0 += 1;
            }
            if flag(DEMAND_ALLOC_COVERED, k) {
                cell.1 += 1;
            }
            for (j, name) in names.iter().enumerate() {
                let Some(cf) = d.columns.get(*name) else {
                    continue;
                };
                let v =
                    |col: &Vec<Option<f32>>| col.get(k).copied().flatten().map_or(0.0, f64::from);
                cell.2[j][0] += v(&cf.avg);
                cell.2[j][1] += v(&cf.max);
            }
        }
    }
    let n = demands.len();
    let series = |j: usize, alloc: bool, add: f64| -> Vec<Hour6Cell> {
        cells
            .iter()
            .map(|(b, (covered, alloc_covered, sums))| {
                let known = n > 0
                    && if alloc {
                        *alloc_covered == n
                    } else {
                        *covered == n
                    };
                let v = |x: f64| known.then_some(x + add);
                Hour6Cell {
                    start: b * step,
                    avg: v(sums[j][0]),
                    max: v(sums[j][1]),
                }
            })
            .collect()
    };
    let trend = |cells: Vec<Hour6Cell>, kind, capacity, unit| {
        let days = forecast::fold_daily(&cells, kind);
        forecast::fit(&days, capacity, unit, now, window, HORIZON_CAP_DAYS)
    };
    ClusterForecast {
        cpu: trend(
            series(0, false, 0.0),
            DayKind::Usage,
            b.cpu_cores,
            TrendUnit::Cores,
        ),
        memory: trend(
            series(1, false, host),
            DayKind::Usage,
            b.memory_mib,
            TrendUnit::Mib,
        ),
        vcpus_alloc: trend(
            series(2, true, 0.0),
            DayKind::Level,
            b.vcpus,
            TrendUnit::Vcpus,
        ),
        memory_alloc: trend(
            series(3, true, 0.0),
            DayKind::Level,
            b.memory_mib,
            TrendUnit::Mib,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbivisor_types::forecast::TrendStatus;

    const H6: i64 = 6 * 3_600_000;
    /// 2026-12-01 12:00 UTC
    const NOW: i64 = 1_796_126_400_000;

    /// 오늘 앞 `days`일의 칸(하루 4칸)에 `f(날 x)`를 넣은 `demand` 답(할당은 `alloc_from`날부터 앎)
    fn demand(
        days: i64,
        f: impl Fn(i64) -> f32,
        alloc_from: i64,
        host: Option<f32>,
    ) -> HistoryReply {
        let today = NOW.div_euclid(DAY_MS);
        let start = (today - days) * DAY_MS;
        let cells = (days * 4) as usize;
        let x = |k: usize| k as i64 / 4 - days;
        let col = |known: &dyn Fn(i64) -> bool| Cf {
            avg: (0..cells).map(|k| known(x(k)).then(|| f(x(k)))).collect(),
            max: (0..cells).map(|k| known(x(k)).then(|| f(x(k)))).collect(),
            min: vec![],
        };
        let all = |_| true;
        let alloc = |d| d >= alloc_from;
        let flag = |known: &dyn Fn(i64) -> bool| Cf {
            avg: (0..cells).map(|k| known(x(k)).then_some(1.0)).collect(),
            ..Cf::default()
        };
        HistoryReply {
            tier: Tier::Hour6,
            step_ms: H6,
            start,
            columns: BTreeMap::from([
                (DEMAND_BUSY_CORES.into(), col(&all)),
                (DEMAND_MEM_RSS.into(), col(&all)),
                (DEMAND_VCPUS_ALLOC.into(), col(&alloc)),
                (DEMAND_MEM_ALLOC.into(), col(&alloc)),
                (DEMAND_COVERED.into(), flag(&all)),
                (DEMAND_ALLOC_COVERED.into(), flag(&alloc)),
            ]),
            stats: BTreeMap::new(),
            pct: BTreeMap::new(),
            covered_from: None,
            top: vec![],
            host_mem_mib: host,
        }
    }

    fn baseline() -> forecast::Baseline {
        forecast::Baseline {
            cpu_cores: 100.0,
            memory_mib: 1000.0,
            vcpus: 400.0,
        }
    }

    /// 두 노드의 수요는 칸끼리 더하고, 메모리에는 호스트 몫을 더한다. 할당은 두 노드 모두 아는 칸만(업그레이드 뒤).
    #[test]
    fn demands_add_up_per_cell() {
        let a = demand(28, |x| 100.0 + 2.0 * x as f32, -20, Some(50.0));
        let b = demand(28, |x| 200.0 + 3.0 * x as f32, -10, None);
        let c = cluster_forecast(&[a, b], baseline(), NOW, 28);
        assert_eq!(c.memory.current, Some(300.0 - 5.0 + 50.0));
        assert!((c.memory.slope_per_day.unwrap() - 5.0).abs() < 1e-6);
        assert_eq!(c.cpu.current, Some(295.0));
        assert_eq!(c.cpu.status, TrendStatus::AlreadyFull);
        // 할당은 10일(둘 다 아는 날)만
        assert_eq!(c.vcpus_alloc.days_used, 10);
        assert_eq!(c.vcpus_alloc.status, TrendStatus::LowConfidence);
        assert_eq!(c.memory_alloc.days_used, 10);
        // 한 노드가 칸을 모르면 그 칸은 모른다.
        let mut gap = demand(28, |_| 1.0, -28, None);
        for k in 0..8 {
            gap.columns.get_mut(DEMAND_COVERED).unwrap().avg[k] = None;
        }
        let full = demand(28, |_| 1.0, -28, None);
        let c = cluster_forecast(&[full, gap], baseline(), NOW, 28);
        assert_eq!(c.cpu.days_used, 26);
        // 답한 노드가 없으면 자료 모자람
        let none = cluster_forecast(&[], baseline(), NOW, 28);
        assert_eq!(none.cpu.status, TrendStatus::InsufficientData);
    }

    #[test]
    fn the_cache_keeps_fifteen_minutes() {
        let mut cache = ForecastCache::default();
        let t0 = Instant::now();
        let s = cache.slot((28, 4f64.to_bits()), t0, FORECAST_CACHE_TTL);
        s.set((t0, Arc::new(empty()))).unwrap();
        let again = cache.slot(
            (28, 4f64.to_bits()),
            t0 + Duration::from_secs(899),
            FORECAST_CACHE_TTL,
        );
        assert!(Arc::ptr_eq(&s, &again));
        let later = cache.slot(
            (28, 4f64.to_bits()),
            t0 + Duration::from_secs(901),
            FORECAST_CACHE_TTL,
        );
        assert!(!Arc::ptr_eq(&s, &later));
        assert!(later.get().is_none());
        let other = cache.slot((14, 4f64.to_bits()), t0, FORECAST_CACHE_TTL);
        assert!(!Arc::ptr_eq(&later, &other));
    }

    fn empty() -> ForecastResponse {
        let t = forecast::fit(&[], 1.0, TrendUnit::Mib, NOW, 28, HORIZON_CAP_DAYS);
        ForecastResponse {
            generated_at: NOW,
            window_days: 28,
            vcpu_ratio: 4.0,
            revision: 1,
            cluster: ClusterForecast {
                cpu: t.clone(),
                memory: t.clone(),
                vcpus_alloc: t.clone(),
                memory_alloc: t,
            },
            nodes: vec![],
            pools: vec![],
            partial: ForecastPartial::default(),
        }
    }
}
