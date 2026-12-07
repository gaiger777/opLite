//! 에너지(계획 93-2, 설계 §5·§7·§13): `GET /energy`(클러스터 지금 W·오늘/이번 달 kWh·탄소·노드별 줄)와 `GET /energy/history`
//! (노드 하나나 클러스터 합의 전력 열과 기간 합, `recompute=current`).
//!
//! 전력 기록은 노드마다 자기 `power/node.rrd`에 있으므로 기능 `power-metrics`를 알리는 노드에만 `HistoryScope::Power`로 묻고
//! (옛 노드는 `unsupported`, [`crate::fan_out::gather`]로 동시에 32개까지), kWh·탄소는 이 API 노드가 칸 그대로의 열로
//! [`integrate`]해 PUE를 곱한다. 대기 구간(`standby_s`)은 93-6이 `NodePower.status.cycles`로 넘긴다 — 그 전에는 빈 목록이다.

use std::sync::Arc;

use axum::extract::State;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::HistoryError;
use orbivisor_types::clock::{Clock, SystemClock};
use orbivisor_types::dpm::{NodePower, NodePowerSpec, PowerPhase};
use orbivisor_types::energy::{
    CarbonSettings, EnergyHistory, EnergyNodeRow, EnergyNodeTotals, EnergySummary, EnergyTotals,
    PowerCells, carbon, integrate, period_starts,
};
use orbivisor_types::metrics::{
    Cf, DEFAULT_HISTORY_POINTS, HistoryQuery, HistoryRange, HistoryReply, HistoryScope,
    MAX_HISTORY_POINTS, MetricField, MetricsQuery, MetricsScope, NodeSample,
};
use orbivisor_types::metrics_math::{downsample, group_size};
use orbivisor_types::node::{Node, NodeSpec, POWER_METRICS};
use orbivisor_types::resource::ResourceSpec;
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

use crate::auth::{Action, Principal};
use crate::error::{ApiError, Json, Query};
use crate::metrics::{NodeRead, read_node};
use crate::metrics_history::{HistoryParams, history_error, read_history};
use crate::resources::lookup;
use crate::state::AppState;

/// 지금 W로 보는 마지막 표본의 나이(측정 간격 5초의 세 배 — Prometheus와 같다)
const FRESH_MS: i64 = 15_000;

/// 지난 기간을 다시 셈하는 방법
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Recompute {
    /// 지금 설정의 탄소 강도(일정 포함)로 다시 셈한다.
    Current,
}

/// `GET /energy/history`의 조건. 범위는 `range`이거나 `from`(과 `until`)이고, 둘 다 없으면 지난 1시간이다.
#[derive(Debug, Clone, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct EnergyHistoryParams {
    /// 지금에서 끝나는 범위: `hour`, `day`, `week`, `month`(30일), `year`(365일)
    #[param(inline)]
    pub range: Option<HistoryRange>,
    /// 범위 시작(유닉스 밀리초)
    pub from: Option<i64>,
    /// 범위 끝(유닉스 밀리초, 없으면 지금)
    pub until: Option<i64>,
    /// 돌려줄 점 수의 상한(1~1000, 기본 300). 기간 합은 묶기 전 칸으로 셈한다.
    #[param(minimum = 1, maximum = 1000)]
    pub points: Option<u16>,
    /// 이 노드만(id나 이름). 없으면 클러스터 합
    pub node: Option<String>,
    /// `current`면 탄소를 지금 설정의 강도로 다시 셈한다(기록은 잰 때의 강도).
    #[param(inline)]
    pub recompute: Option<Recompute>,
}

/// 설정의 탄소 칸(없으면 탄소는 모름)
fn carbon_settings(state: &AppState) -> Result<Option<CarbonSettings>, ApiError> {
    Ok(crate::settings::current(&state.cluster)?
        .spec
        .energy
        .and_then(|e| e.carbon))
}

/// 노드의 대기 구간(유닉스 ms) — `NodePower.status.cycles`(유닉스 초, 아직 대기면 지금까지). 기간으로 자르기는 `integrate`가 한다.
fn standby_spans(power: Option<&NodePower>) -> Vec<(i64, i64)> {
    let Some(power) = power else {
        return Vec::new();
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    orbivisor_types::dpm::standby_spans(&power.status, 0, u64::MAX, now)
        .into_iter()
        .map(|(a, b)| (a as i64 * 1000, b as i64 * 1000))
        .collect()
}

/// 대기 중 전력(설정 `standby_w`, 없으면 0 — 재지 못함)
fn standby_w(power: Option<&NodePower>) -> f64 {
    power.and_then(|p| p.spec.standby_w).map_or(0.0, f64::from)
}

/// 노드 상태의 원천이 추정(RAPL·모델)인지 — 칸별 원천은 기록하지 않아 지금 원천으로 근사(설계 §5.2)
fn estimated(node: &Node) -> bool {
    node.status
        .power
        .as_ref()
        .and_then(|p| p.source)
        .is_some_and(|s| s.estimated())
}

fn now_ms() -> i64 {
    SystemClock.now_ms()
}

/// 위트니스를 뺀 노드(이름 순)
fn powered_nodes(state: &AppState) -> Result<Vec<Node>, ApiError> {
    let mut nodes: Vec<Node> = state
        .cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| !n.spec.witness)
        .collect();
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(nodes)
}

fn node_power<'a>(powers: &'a [NodePower], node: &Node) -> Option<&'a NodePower> {
    powers.iter().find(|p| p.id == node.id)
}

/// 노드 하나의 전력 기록 `[from, until)`(칸 그대로). 기능 `power-metrics`를 알리지 않는 노드는 묻지 않고 `Unsupported`다.
async fn ask(
    state: &AppState,
    node: &Node,
    from: i64,
    until: i64,
) -> Result<HistoryReply, HistoryError> {
    if !node.status.features.iter().any(|f| f == POWER_METRICS) {
        return Err(HistoryError::Unsupported);
    }
    let query = HistoryQuery {
        scope: HistoryScope::Power,
        from,
        until,
        points: MAX_HISTORY_POINTS,
    };
    read_history(state, node, query).await
}

/// 노드의 마지막 표본(지난 15초). 표본·지표가 없으면 `Ok(None)`, 닿지 않으면 `Err`
async fn live(state: &AppState, node: &Node, now: i64) -> Result<Option<NodeSample>, String> {
    if node.id != state.node && !node.status.online {
        return Err("offline".into());
    }
    let addr = state
        .cluster
        .members()
        .addr(NodeId(node.id))
        .map(str::to_string)
        .unwrap_or_default();
    let query = MetricsQuery {
        scope: MetricsScope::Nodes,
        since: Some(now - FRESH_MS),
    };
    match read_node(state, NodeId(node.id), &addr, query).await {
        NodeRead::Reply(r) => Ok(r.node.and_then(|s| s.samples.into_iter().last())),
        NodeRead::Unsupported => Ok(None),
        NodeRead::Unreachable(e) => Err(e),
    }
}

/// 답의 AVG 열(없으면 빈 열)
fn avg(reply: &HistoryReply, field: MetricField) -> &[Option<f32>] {
    reply
        .columns
        .get(field.as_str())
        .map_or(&[], |c| c.avg.as_slice())
}

/// 답 하나의 기간 합
fn totals_of(
    reply: &HistoryReply,
    range: (i64, i64),
    power: Option<&NodePower>,
    pue: f64,
    recompute: Option<&CarbonSettings>,
    estimated: bool,
) -> EnergyTotals {
    let cells = PowerCells {
        tier: reply.tier,
        start: reply.start,
        power_w: avg(reply, MetricField::PowerW),
        co2_rate: avg(reply, MetricField::Co2Rate),
    };
    let mut t = integrate(
        &cells,
        range,
        &standby_spans(power),
        standby_w(power),
        pue,
        recompute,
    );
    t.estimated = estimated;
    t
}

/// 기록을 읽지 못한 노드를 목록에 넣는다(옛 노드는 `unsupported`, 그 밖은 `unreachable`).
fn sort_out(
    name: &str,
    e: &HistoryError,
    unreachable: &mut Vec<String>,
    unsupported: &mut Vec<String>,
) {
    match e {
        HistoryError::Unsupported => unsupported.push(name.to_string()),
        e => {
            tracing::debug!(node = %name, error = %e, "cannot read the power history of a node");
            unreachable.push(name.to_string());
        }
    }
}

/// 이름을 한 번씩만(같은 노드가 지금 값과 기록 둘 다에서 빠질 수 있다)
fn dedup(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names.dedup();
    names
}

/// 클러스터 전력 요약(설계 §13): 지금 W(노드 마지막 표본 합)·오늘/이번 달 kWh·탄소(PUE 곱함, 탄소 설정의 시간대로 가름)·
/// 노드별 줄(W·원천·단계·합)·대기 노드 수. 전력 기록을 모르는 옛 노드는 `unsupported`, 답하지 않은 노드는 `unreachable`이다.
/// 노드 읽기 권한이 있으면 된다.
#[utoipa::path(get, path = "/energy", tag = "energy",
    responses((status = 200, body = EnergySummary), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_energy(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<EnergySummary>, ApiError> {
    state.authorize(&principal, Action::Read, NodeSpec::KIND)?;
    let carbon = carbon_settings(&state)?;
    let pue = carbon.as_ref().map_or(1.0, CarbonSettings::pue);
    let timezone = carbon
        .as_ref()
        .map(|c| c.timezone.clone())
        .filter(|tz| !tz.is_empty())
        .unwrap_or_else(|| "UTC".to_string());
    let now = now_ms();
    let (day, month) = period_starts(&timezone, now);
    let nodes = powered_nodes(&state)?;
    let powers = state.cluster.list::<NodePowerSpec>()?.1;
    let answers = crate::fan_out::gather(
        nodes
            .iter()
            .map(|node| {
                let state = &state;
                async move {
                    if !node.status.features.iter().any(|f| f == POWER_METRICS) {
                        return (
                            Ok(None),
                            Err(HistoryError::Unsupported),
                            Err(HistoryError::Unsupported),
                        );
                    }
                    let (l, d, m) = tokio::join!(
                        live(state, node, now),
                        ask(state, node, day, now),
                        ask(state, node, month, now)
                    );
                    (l, d, m)
                }
            })
            .collect(),
    )
    .await;
    let (mut unreachable, mut unsupported) = (Vec::new(), Vec::new());
    let mut rows = Vec::new();
    for (node, (live, today, this_month)) in nodes.iter().zip(answers) {
        let power = node_power(&powers, node);
        let est = estimated(node);
        let sample = match live {
            Ok(s) => s,
            Err(e) => {
                tracing::debug!(node = %node.name, error = %e, "cannot read the power of a node");
                unreachable.push(node.name.clone());
                None
            }
        };
        let mut total = |r: Result<HistoryReply, HistoryError>, from: i64| match r {
            Ok(reply) => Some(totals_of(&reply, (from, now), power, pue, None, est)),
            Err(e) => {
                sort_out(&node.name, &e, &mut unreachable, &mut unsupported);
                None
            }
        };
        let today = total(today, day);
        let this_month = total(this_month, month);
        rows.push(EnergyNodeRow {
            node: node.id,
            name: node.name.clone(),
            power_w: sample.as_ref().and_then(|s| s.power_w),
            source: sample.as_ref().and_then(|s| s.power_source),
            estimated: sample.as_ref().is_some_and(|s| s.power_estimated) || est,
            phase: power.map(|p| p.status.phase),
            today,
            month: this_month,
        });
    }
    let watts: Vec<f64> = rows.iter().filter_map(|r| r.power_w).collect();
    let summary = EnergySummary {
        power_w: (!watts.is_empty()).then(|| watts.iter().sum()),
        intensity_g_per_kwh: carbon::intensity_at(carbon.as_ref(), u64::try_from(now).unwrap_or(0)),
        pue,
        timezone,
        today: EnergyTotals::sum(rows.iter().filter_map(|r| r.today.as_ref())),
        month: EnergyTotals::sum(rows.iter().filter_map(|r| r.month.as_ref())),
        standby_nodes: powers
            .iter()
            .filter(|p| p.status.phase == PowerPhase::Standby)
            .count() as u32,
        nodes: rows,
        unreachable: dedup(unreachable),
        unsupported: dedup(unsupported),
    };
    Ok(Json(summary))
}

/// 노드 하나(`node`)나 클러스터 합의 전력 열과 기간 kWh·탄소(설계 §5.2·§13). 열은 층 칸을 `points` 안으로 묶은 평균이고
/// (클러스터면 같은 층·칸으로 답한 노드의 합 — 시계가 크게 어긋난 노드는 `skewed`), 합은 묶기 전 칸으로 셈한 뒤 PUE를 곱한다.
/// `recompute=current`면 탄소를 지금 설정의 강도로 다시 셈한다(탄소 설정이 없으면 400). 노드를 주면: 위트니스는 409
/// `node_unavailable`, 옛 노드는 409 `cluster_upgrading`, 닿지 않으면 503 `node_unreachable`이다.
#[utoipa::path(get, path = "/energy/history", tag = "energy",
    params(EnergyHistoryParams),
    responses((status = 200, body = EnergyHistory), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn get_energy_history(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(params): Query<EnergyHistoryParams>,
) -> Result<Json<EnergyHistory>, ApiError> {
    state.authorize(&principal, Action::Read, NodeSpec::KIND)?;
    let carbon = carbon_settings(&state)?;
    let recompute = match (params.recompute, &carbon) {
        (None, _) => None,
        (Some(Recompute::Current), Some(c)) => Some(c),
        (Some(Recompute::Current), None) => {
            return Err(ApiError::bad_request(
                "recompute=current needs the carbon settings (energy.carbon)",
            ));
        }
    };
    let pue = carbon.as_ref().map_or(1.0, CarbonSettings::pue);
    let now = now_ms();
    let window = HistoryParams {
        range: params.range,
        from: params.from,
        until: params.until,
        points: params.points,
    }
    .query(HistoryScope::Power, now, DEFAULT_HISTORY_POINTS)?;
    let range = (window.from, window.until);
    let powers = state.cluster.list::<NodePowerSpec>()?.1;
    let nodes = match &params.node {
        Some(key) => {
            let node = lookup::<NodeSpec>(&state.cluster, key)?;
            if node.spec.witness {
                return Err(ApiError::conflict(
                    "node_unavailable",
                    format!(
                        "node {:?} is a witness node and has no power reading",
                        node.name
                    ),
                ));
            }
            vec![node]
        }
        None => powered_nodes(&state)?,
    };
    let replies = crate::fan_out::gather(
        nodes
            .iter()
            .map(|node| ask(&state, node, range.0, range.1))
            .collect(),
    )
    .await;
    if params.node.is_some()
        && let Some(Err(e)) = replies.first()
    {
        return Err(history_error(&nodes[0].name, e.clone()));
    }
    let (mut unreachable, mut unsupported, mut skewed) = (Vec::new(), Vec::new(), Vec::new());
    let mut answered: Vec<(&Node, HistoryReply)> = Vec::new();
    for (node, reply) in nodes.iter().zip(replies) {
        match reply {
            Ok(r) => answered.push((node, r)),
            Err(e) => sort_out(&node.name, &e, &mut unreachable, &mut unsupported),
        }
    }
    // 기준 칸: 이 노드의 답, 없으면 처음 답한 노드의 것
    let reference = answered
        .iter()
        .find(|(n, _)| n.id == state.node)
        .or(answered.first())
        .map(|(_, r)| (r.tier, r.start, avg(r, MetricField::PowerW).len()));
    let (tier, start, count) = reference.unwrap_or_else(|| {
        let tier = orbivisor_types::metrics_math::choose_tier(range.0, range.1, now);
        let (first, count) = orbivisor_types::metrics_math::bucket_window(tier, range.0, range.1);
        (tier, first * tier.step_ms(), count)
    });
    let mut sum_w: Vec<Option<f32>> = vec![None; count];
    let mut sum_co2: Vec<Option<f32>> = vec![None; count];
    let add = |acc: &mut Option<f32>, v: Option<f32>| {
        if let Some(v) = v.filter(|v| v.is_finite()) {
            *acc = Some(acc.unwrap_or(0.0) + v);
        }
    };
    let mut per_node = Vec::new();
    for (node, reply) in &answered {
        let w = avg(reply, MetricField::PowerW);
        if (reply.tier, reply.start, w.len()) != (tier, start, count) {
            skewed.push(node.name.clone());
            continue;
        }
        let co2 = avg(reply, MetricField::Co2Rate);
        for k in 0..count {
            add(&mut sum_w[k], w[k]);
            add(&mut sum_co2[k], co2.get(k).copied().flatten());
        }
        let power = node_power(&powers, node);
        per_node.push(EnergyNodeTotals {
            node: node.id,
            name: node.name.clone(),
            totals: totals_of(reply, range, power, pue, recompute, estimated(node)),
        });
    }
    if let Some(c) = recompute {
        let step = tier.step_ms();
        for (k, (w, g)) in sum_w.iter().zip(sum_co2.iter_mut()).enumerate() {
            let mid = start + k as i64 * step + step / 2;
            *g = w.and_then(|w| {
                carbon::intensity_at(Some(c), u64::try_from(mid).unwrap_or(0))
                    .map(|i| w * i / 1000.0)
            });
        }
    }
    let group = group_size(count, window.points);
    let shrink = |v: Vec<Option<f32>>| {
        downsample(
            &Cf {
                avg: v,
                ..Cf::default()
            },
            group,
        )
        .avg
    };
    let history = EnergyHistory {
        tier,
        step_ms: tier.step_ms() * group as i64,
        start,
        power_w: shrink(sum_w),
        co2_rate: shrink(sum_co2),
        totals: EnergyTotals::sum(per_node.iter().map(|n| &n.totals)),
        pue,
        recomputed: recompute.is_some(),
        nodes: per_node,
        unreachable: dedup(unreachable),
        unsupported: dedup(unsupported),
        skewed: dedup(skewed),
    };
    Ok(Json(history))
}

/// 지금 클러스터 W(노드 마지막 표본 합, Prometheus `orbivisor_cluster_power_watts` — 리더만 낸다). 아는 노드가 없으면 None.
pub(crate) async fn cluster_power_now(state: &AppState) -> Option<f64> {
    let nodes: Vec<Node> = powered_nodes(state)
        .ok()?
        .into_iter()
        .filter(|n| n.status.features.iter().any(|f| f == POWER_METRICS))
        .collect();
    let now = now_ms();
    let watts: Vec<f64> =
        crate::fan_out::gather(nodes.iter().map(|n| live(state, n, now)).collect())
            .await
            .into_iter()
            .filter_map(|r| r.ok().flatten().and_then(|s| s.power_w))
            .collect();
    (!watts.is_empty()).then(|| watts.iter().sum())
}
