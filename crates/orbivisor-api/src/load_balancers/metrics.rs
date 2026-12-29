//! 부하 분산 모니터링(계획 178): 노드마다 자기가 나눈 몫의 기록을 모아 더한다. 자동 확장의 기록은 그때의 리더에만 있으므로 칸마다
//! 가장 큰 값을 쓴다(칸을 두 노드가 함께 가지는 때는 리더가 바뀐 때뿐이다).
//!
//! 읽을 수 없는 VM의 멤버는 주소·이름 없이 수치만 내고, 자동 확장의 원본을 읽을 수 없으면 자동 확장 기록을 내지 않는다.

use orbivisor_peer::HistoryError;
use orbivisor_types::metrics::{
    Cf, DEFAULT_HISTORY_POINTS, HistoryQuery, HistoryReply, HistoryScope, LB_PROXY_FIELDS,
    LbMemberRate, LbProxyTraffic, MetricField, Tier,
};
use orbivisor_types::metrics_math::cluster_sum;
use orbivisor_types::node::LB_METRICS;

use super::*;
use crate::metrics_history::{HistoryParams, read_history};

/// 목록의 작은 그래프의 점 수
const LIST_POINTS: u16 = 60;

/// 멤버 하나의 지난 1분
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct LbMemberTraffic {
    /// 리스너 `tcp/80`
    pub listener: String,
    /// HTTP 규칙의 멤버면 그 리스너의 몇째 규칙인지(1부터)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub rule: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub vm: Option<Uuid>,
    /// VM 이름(부른 사용자가 읽을 수 있을 때만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub vm_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = String, format = "ipv4", nullable = false, default)]
    pub ip: Option<Ipv4Addr>,
    pub port: u16,
    /// 초당 새 연결(`proxy` 방식의 HTTP 리스너는 요청)
    pub new: f64,
    /// 열린 연결
    pub open: f64,
    /// 클라이언트 → 멤버, 멤버 → 클라이언트 바이트/초
    pub bytes_in: f64,
    pub bytes_out: f64,
}

/// `GET /load-balancers/{key}/metrics`. 점 `i`의 시각은 `start + i × step_ms`다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct LoadBalancerMetrics {
    pub tier: Tier,
    pub step_ms: i64,
    pub start: i64,
    /// `lb_new`(초당 새 연결)·`lb_open`(열린 연결)·`lb_in`·`lb_out`(바이트/초): 노드의 합(AVG만). `proxy` 방식이면 HTTP의
    /// `lb_requests`(초당 요청)·`lb_2xx`~`lb_5xx`(초당 답)·`lb_response_ms`(멤버가 답을 시작하기까지의 평균)와
    /// `lb_tls_failed`(초당 실패한 TLS 연결)도 있다.
    pub columns: BTreeMap<String, Cf>,
    /// 자동 확장의 `lb_members`·`lb_cpu`·`lb_memory`(%)·`lb_scale_out`·`lb_scale_in`·`lb_scale_failed`(MAX가 0보다 크면 그
    /// 칸에 있었다). 설정하지 않았거나 원본 VM을 읽을 수 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub autoscale: Option<BTreeMap<String, Cf>>,
    /// 지금 멤버마다의 지난 1분(리스너 차례)
    pub members: Vec<LbMemberTraffic>,
    /// 통신이나 자동 확장의 기록을 주지 않은 노드 이름(그 노드의 값이 빠진다)
    pub unreachable: Vec<String>,
    /// 이 기록을 모르는 옛 노드 이름
    pub unsupported: Vec<String>,
}

/// `GET /metrics/load-balancers`: 볼 수 있는 부하 분산기마다의 초당 새 연결
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct LoadBalancerRates {
    pub step_ms: i64,
    pub start: i64,
    /// 부하 분산기 id → 초당 새 연결(노드의 합)
    pub items: BTreeMap<Uuid, Vec<Option<f32>>>,
}

/// 노드들의 답(이름, 답)과 답하지 않은·모르는 노드
struct Answers {
    replies: Vec<HistoryReply>,
    unreachable: Vec<String>,
    unsupported: Vec<String>,
}

/// 모든 노드(위트니스 빼고)에 묻는다. 칸이 다른 답(시계가 크게 어긋난 노드)은 답하지 않은 것으로 친다.
async fn ask(state: &AppState, query: &HistoryQuery) -> Result<Answers, ApiError> {
    let mut nodes = state.cluster.list::<NodeSpec>()?.1;
    nodes.retain(|n| !n.spec.witness);
    // 칸의 기준은 이 노드의 답(없으면 이름 순으로 첫 답)이다.
    nodes.sort_by(|a, b| {
        ((a.id != state.node).cmp(&(b.id != state.node))).then_with(|| a.name.cmp(&b.name))
    });
    let asks = nodes.iter().map(|n| async move {
        if !n.status.features.iter().any(|f| f == LB_METRICS) {
            return Err(HistoryError::Unsupported);
        }
        read_history(state, n, query.clone()).await
    });
    let mut out = Answers {
        replies: Vec::new(),
        unreachable: Vec::new(),
        unsupported: Vec::new(),
    };
    for (node, answer) in nodes
        .iter()
        .zip(crate::fan_out::gather(asks.collect()).await)
    {
        let grid = |r: &HistoryReply| (r.tier, r.start, r.step_ms);
        match answer {
            Ok(r) if out.replies.first().is_none_or(|f| grid(f) == grid(&r)) => {
                out.replies.push(r);
            }
            Err(HistoryError::Unsupported) => out.unsupported.push(node.name.clone()),
            Ok(_) | Err(_) => out.unreachable.push(node.name.clone()),
        }
    }
    out.unreachable.sort();
    out.unsupported.sort();
    Ok(out)
}

/// 칸마다 가장 큰 값
fn largest(replies: &[HistoryReply]) -> BTreeMap<String, Cf> {
    let mut out: BTreeMap<String, Cf> = BTreeMap::new();
    let merge = |into: &mut Vec<Option<f32>>, from: &[Option<f32>]| {
        into.resize(into.len().max(from.len()), None);
        for (a, b) in into.iter_mut().zip(from) {
            *a = a.map_or(*b, |x| Some(b.map_or(x, |y| x.max(y))));
        }
    };
    for (name, cf) in replies.iter().flat_map(|r| &r.columns) {
        let o = out.entry(name.clone()).or_default();
        merge(&mut o.avg, &cf.avg);
        merge(&mut o.max, &cf.max);
    }
    out
}

/// 지금 멤버마다 노드들의 몫을 더한다. 바깥에서 뗀 멤버의 남은 연결은 내지 않는다(전체 열에는 있다).
fn member_traffic(
    members: Vec<(LbMemberView, Option<Ipv4Addr>)>,
    rates: &[LbMemberRate],
) -> Vec<LbMemberTraffic> {
    members
        .into_iter()
        .map(|(m, ip)| {
            let mut out = LbMemberTraffic {
                listener: m.listener,
                rule: m.rule,
                vm: m.vm,
                vm_name: m.vm_name,
                ip: m.ip,
                port: m.port,
                new: 0.0,
                open: 0.0,
                bytes_in: 0.0,
                bytes_out: 0.0,
            };
            for r in rates {
                if Some(r.ip) == ip
                    && r.member_port == out.port
                    && r.rule == out.rule
                    && format!("{}/{}", r.protocol, r.port) == out.listener
                {
                    out.new += r.new;
                    out.open += r.open;
                    out.bytes_in += r.bytes_in;
                    out.bytes_out += r.bytes_out;
                }
            }
            out
        })
        .collect()
}

/// 프록시들이 지금 본 것(계획 178-4). `lbs` 가운데 프록시가 나누는 것이 없으면 묻지 않는다. 답하지 않은 노드의 몫은 빠진다.
pub(crate) async fn proxies(
    state: &AppState,
    lbs: &[LoadBalancer],
) -> Result<Vec<LbProxyTraffic>, ApiError> {
    let mut hosts = BTreeSet::new();
    let serving = lbs.iter().filter_map(|l| l.status.proxy.as_ref());
    for p in serving.filter(|p| p.serving).flat_map(|p| &p.vms) {
        let vm = state.cluster.get::<VmSpec>(p.vm)?;
        hosts.extend(vm.and_then(|v| v.status.node));
    }
    if hosts.is_empty() {
        return Ok(Vec::new());
    }
    let until = orbivisor_types::clock::Clock::now_ms(&orbivisor_types::clock::SystemClock);
    let query = HistoryQuery {
        scope: HistoryScope::LbProxies,
        from: until - 60_000,
        until,
        points: 1,
    };
    let mut nodes = state.cluster.list::<NodeSpec>()?.1;
    nodes.retain(|n| hosts.contains(&n.id) && n.status.features.iter().any(|f| f == LB_PROXY));
    let asks = nodes.iter().map(|n| read_history(state, n, query.clone()));
    let answers = crate::fan_out::gather(asks.collect()).await;
    Ok((answers.into_iter().flatten())
        .flat_map(|r| r.lb_proxies)
        .collect())
}

/// 노드의 합에서 화면에 낼 열만 남기고 평균 응답 시간을 낸다.
fn proxy_columns(columns: &mut BTreeMap<String, Cf>, proxied: bool) {
    let mut take = |f: MetricField| columns.remove(f.as_str()).unwrap_or_default().avg;
    let (answered, wait) = (take(MetricField::LbAnswered), take(MetricField::LbWaitMs));
    if !proxied {
        for f in LB_PROXY_FIELDS {
            columns.remove(f.as_str());
        }
        return;
    }
    let avg = (answered.iter().zip(&wait))
        .map(|(n, ms)| n.filter(|n| *n > 0.0).zip(*ms).map(|(n, ms)| ms / n))
        .collect();
    let column = Cf {
        avg,
        ..Cf::default()
    };
    columns.insert("lb_response_ms".into(), column);
}

/// 부하 분산기 하나의 통신과 자동 확장의 기록, 멤버마다의 지난 1분. `sdn` 방식의 값은 노드마다 conntrack을 5초마다 읽어 센다: 두 번
/// 읽는 사이에 생겼다가 사라진 연결은 빠진다.
#[utoipa::path(get, path = "/load-balancers/{key}/metrics", tag = "load-balancers",
    params(("key" = String, Path, description = "id or name"), HistoryParams),
    responses((status = 200, body = LoadBalancerMetrics), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_load_balancer_metrics(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Query(params): Query<HistoryParams>,
) -> Result<Json<LoadBalancerMetrics>, ApiError> {
    // 경로표가 이 부하 분산기를 읽을 수 있는지 봤다.
    let lb = lookup::<LoadBalancerSpec>(&state.cluster, &key)?;
    let now = orbivisor_types::clock::Clock::now_ms(&orbivisor_types::clock::SystemClock);
    let query = |scope| params.query(scope, now, DEFAULT_HISTORY_POINTS);
    let source = lb.spec.autoscale.as_ref().map(|a| a.source);
    let (traffic, scale) = (
        query(HistoryScope::Lb { id: lb.id })?,
        query(HistoryScope::LbScale { id: lb.id })?,
    );
    let scale = async {
        if !sees_source(&state, &principal, source) {
            return Ok(None);
        }
        ask(&state, &scale).await.map(Some)
    };
    let (traffic, scale) = tokio::join!(ask(&state, &traffic), scale);
    let (mut traffic, scale) = (traffic?, scale?);
    let Some(first) = traffic.replies.first() else {
        return Err(if traffic.unreachable.is_empty() {
            ApiError::conflict(
                "cluster_upgrading",
                "no node keeps load balancer metrics yet; upgrade the nodes first",
            )
        } else {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "node_unreachable",
                "no node answered with load balancer metrics",
            )
        });
    };
    // 자동 확장 기록만 주지 못한 노드도 알린다: 빈 기록이 "있은 일 없음"으로 보이지 않게(Q-1965).
    let autoscale = scale.map(|a| {
        traffic.unreachable.extend(a.unreachable);
        largest(&a.replies)
    });
    traffic.unreachable.sort();
    traffic.unreachable.dedup();
    let world = World::load(&state)?;
    let view =
        |sees: &dyn Fn(&Vm) -> bool| lb_view(&world, sees, &|_| {}, None, &[], lb.clone()).members;
    // 잇는 데 쓰는 주소는 모두 보는 보기에서, 내는 값은 사용자의 보기에서
    let all = view(&|_| true);
    let mine = view(&sees_vm(&state, &principal));
    let members = mine
        .into_iter()
        .zip(all.into_iter().map(|m| m.ip))
        .collect();
    let rates: Vec<LbMemberRate> = (traffic.replies.iter())
        .flat_map(|r| r.lb_members.iter().cloned())
        .collect();
    let mut columns = cluster_sum(traffic.replies.iter().map(|r| (0, &r.columns)));
    proxy_columns(&mut columns, lb.spec.proxy.is_some());
    Ok(Json(LoadBalancerMetrics {
        tier: first.tier,
        step_ms: first.step_ms,
        start: first.start,
        columns,
        autoscale,
        members: member_traffic(members, &rates),
        unreachable: traffic.unreachable,
        unsupported: traffic.unsupported,
    }))
}

/// 볼 수 있는 부하 분산기마다 지난 1시간의 초당 새 연결(목록의 작은 그래프). 답하지 않은 노드의 몫은 빠진다.
#[utoipa::path(get, path = "/metrics/load-balancers", tag = "load-balancers",
    responses((status = 200, body = LoadBalancerRates), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_load_balancer_rates(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<LoadBalancerRates>, ApiError> {
    let lbs = state.cluster.list::<LoadBalancerSpec>()?.1;
    let lbs = state.authz.filter(&principal, lbs)?;
    let mut out = LoadBalancerRates {
        step_ms: 0,
        start: 0,
        items: BTreeMap::new(),
    };
    if lbs.is_empty() {
        return Ok(Json(out));
    }
    let now = orbivisor_types::clock::Clock::now_ms(&orbivisor_types::clock::SystemClock);
    let (from, until) = orbivisor_types::metrics::HistoryRange::Hour.window(now);
    let query = HistoryQuery {
        scope: HistoryScope::LbList,
        from,
        until,
        points: LIST_POINTS,
    };
    let answers = ask(&state, &query).await?;
    if let Some(first) = answers.replies.first() {
        (out.step_ms, out.start) = (first.step_ms, first.start);
    }
    let mut sums = cluster_sum(answers.replies.iter().map(|r| (0, &r.columns)));
    for lb in lbs {
        if let Some(cf) = sums.remove(&lb.id.to_string()) {
            out.items.insert(lb.id, cf.avg);
        }
    }
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_time_is_weighted_by_the_answers() {
        let column = |avg: Vec<Option<f32>>| Cf {
            avg,
            ..Cf::default()
        };
        let mut columns: BTreeMap<String, Cf> = [
            ("lb_new", vec![Some(1.0)]),
            ("lb_5xx", vec![Some(1.0)]),
            ("lb_answered", vec![Some(4.0), Some(0.0), None]),
            ("lb_wait_ms", vec![Some(100.0), Some(0.0), None]),
        ]
        .map(|(n, v)| (n.to_string(), column(v)))
        .into();
        let mut direct = columns.clone();
        proxy_columns(&mut columns, true);
        assert_eq!(
            columns.keys().collect::<Vec<_>>(),
            ["lb_5xx", "lb_new", "lb_response_ms"]
        );
        assert_eq!(columns["lb_response_ms"].avg, [Some(25.0), None, None]);
        proxy_columns(&mut direct, false);
        assert_eq!(direct.keys().collect::<Vec<_>>(), ["lb_new"]);
    }

    #[test]
    fn the_leader_that_saw_an_event_wins_each_bucket() {
        let reply = |avg: Vec<Option<f32>>| HistoryReply {
            tier: Tier::Raw5s,
            step_ms: 5000,
            start: 0,
            columns: [(
                MetricField::LbScaleOut.as_str().to_string(),
                Cf {
                    max: avg.clone(),
                    avg,
                    min: vec![],
                },
            )]
            .into(),
            stats: Default::default(),
            pct: Default::default(),
            covered_from: None,
            top: vec![],
            host_mem_mib: None,
            lb_members: vec![],
            lb_proxies: vec![],
        };
        let got = largest(&[
            reply(vec![Some(0.0), None, None, Some(1.0)]),
            reply(vec![None, Some(1.0), None, Some(0.0)]),
        ]);
        assert_eq!(
            got["lb_scale_out"].max,
            [Some(0.0), Some(1.0), None, Some(1.0)]
        );
    }
}
