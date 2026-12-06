//! 흐름 읽기(계획 89-5 §6.5·§7.3, 기능 `flow-observe`): `GET /flows`(시간 칸)·`GET /flows/live`(최근 60분 분 칸)와 보안 그룹 규칙
//! 맞은 수 `GET /security-groups/{key}/hits`. 흐름은 기록한 노드의 `flows.redb`·분 칸에만 있으므로 모든 노드(위트니스 빼고)에 피어
//! RPC `ReadFlows`로 묻고([`ask_all`] — `fan_out::gather`) 같은 [`FlowRows`]로 합친다. 답하지 않거나 이 읽기를 모르는 노드는
//! `incomplete_nodes`. 같은 질의는 이 노드에서 10초 동안 다시 묻지 않는다.
//!
//! 권한(§12): 흐름 줄은 기록한 VM의 `network.flows`가 있는 것만(범위를 주지 않으면 볼 수 있는 모든 VM). 상대가 보는 사람이 볼 수
//! 없는(`system.read` 없는) VM이면 상대 풀기를 `vm_hidden`으로 바꿔 id·NIC를 지운다(주소는 남김). 맞은 수는 그룹 읽기와 같다
//! (`cluster.read` — 경로표).
//!
//! 제안(89-6)처럼 서버 안에서 접지 않은 흐름이 필요하면 [`gather_flows`]를 부른다(권한 거르기 없음 — 부르는 쪽이 VM을 고른다).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use orbivisor_peer::{ReadFlowsReply, ReadFlowsRequest};
use orbivisor_types::authz::Privilege;
use orbivisor_types::flow::{
    FlowDir, FlowFilter, FlowGroupBy, FlowNic, FlowQuery, FlowRow, FlowRows, HitsAnswer, HitsQuery,
    PeerKind, Verdict, VerdictCounts, group_prefix,
};
use orbivisor_types::flow_watch::{
    FlowWatchScope, FlowWatchSpec, LogPolicy, NicRef, observed_nics, watch_nics, watch_vms,
};
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::node::{FLOW_OBSERVE, NodeSpec};
use orbivisor_types::security_group::{SecurityGroupMode, SecurityGroupSpec};
use orbivisor_types::vm::VmSpec;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::Principal;
use crate::authz::AuthzObject;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::flow_watches::Snapshot;
use crate::resources::lookup;
use crate::state::AppState;

/// 노드 하나에 묻는 시간
const FLOWS_TIMEOUT: Duration = Duration::from_secs(10);
/// 같은 질의를 다시 묻지 않는 시간
const CACHE_TTL: Duration = Duration::from_secs(10);
/// 캐시에 두는 질의 수
const CACHE_MAX: usize = 32;
/// 기본·최대 기간(보존 상한 90일)
const DEFAULT_RANGE_MS: i64 = 24 * 3_600_000;
const MAX_RANGE_MS: i64 = 90 * 24 * 3_600_000;
/// 줄 수 기본·최대
const DEFAULT_LIMIT: usize = 1_000;
const MAX_LIMIT: usize = 10_000;
/// `live`의 기본·최대 분
const LIVE_MINUTES: u32 = 60;

fn now_ms() -> i64 {
    crate::auth::unix_now() as i64 * 1000
}

// ---------------------------------------------------------------- 노드에 묻기

/// 모든 노드의 흐름 답을 합친 것(보는 사람 거르기 전)
#[derive(Debug, Clone, Default)]
pub(crate) struct Gathered {
    /// 수가 큰 것부터
    pub rows: Vec<FlowRow>,
    /// 어느 노드가 답 상한으로 줄을 뺐음
    pub truncated: bool,
    pub truncated_before_ms: Option<i64>,
    /// 답하지 않은 노드(이름)
    pub incomplete_nodes: Vec<String>,
    /// 답한 노드 수
    pub answered: usize,
}

/// 모든 노드(위트니스 빼고)에 `req`를 묻는다: 답들과 답하지 않은 노드 이름(오프라인·닿지 않음·이 읽기를 모르는 옛 노드).
pub(crate) async fn ask_all(
    state: &AppState,
    req: ReadFlowsRequest,
) -> (Vec<ReadFlowsReply>, Vec<String>) {
    let nodes = state
        .cluster
        .list::<NodeSpec>()
        .map(|l| l.1)
        .unwrap_or_default();
    let name_of = |id: Uuid| {
        nodes
            .iter()
            .find(|n| n.id == id)
            .map_or_else(|| id.to_string(), |n| n.name.clone())
    };
    let members = state.cluster.members();
    let mut ids: Vec<(Uuid, Option<String>)> = members
        .voters
        .iter()
        .chain(&members.learners)
        .chain(&members.observers)
        .map(|(id, addr)| (id.0, Some(addr.clone())))
        .collect();
    // 이 노드가 구성원 목록에 아직 없더라도(시험 하나짜리 클러스터) 자기 흐름은 읽는다.
    if !ids.iter().any(|(id, _)| *id == state.node) {
        ids.push((state.node, None));
    }
    let reads = ids.into_iter().filter_map(|(id, addr)| {
        let node = nodes.iter().find(|n| n.id == id);
        if node.is_some_and(|n| n.spec.witness) {
            return None;
        }
        let offline = id != state.node && node.is_some_and(|n| !n.status.online);
        let req = req.clone();
        Some(async move {
            if offline {
                return (id, None);
            }
            if id == state.node {
                let Some(source) = state.flows.clone() else {
                    return (id, None);
                };
                let got = tokio::task::spawn_blocking(move || source.read(&req)).await;
                return match got {
                    Ok(Ok(reply)) => (id, Some(reply)),
                    Ok(Err(e)) => {
                        tracing::warn!(error = %e, "cannot read this node's flows");
                        (id, None)
                    }
                    Err(_) => (id, None),
                };
            }
            let (Some(peers), Some(addr)) = (&state.peers, addr) else {
                return (id, None);
            };
            let got = tokio::time::timeout(
                FLOWS_TIMEOUT,
                peers.read_flows(
                    orbivisor_cluster::types::NodeId(id),
                    &addr,
                    req,
                    FLOWS_TIMEOUT,
                ),
            )
            .await;
            match got {
                Ok(Ok(Some(reply))) => (id, Some(reply)),
                _ => (id, None),
            }
        })
    });
    let mut replies = Vec::new();
    let mut incomplete = BTreeSet::new();
    for (id, reply) in crate::fan_out::gather(reads.collect()).await {
        match reply {
            Some(r) => replies.push(r),
            None => {
                incomplete.insert(name_of(id));
            }
        }
    }
    (replies, incomplete.into_iter().collect())
}

/// 모든 노드의 흐름 표를 합친다(권한 거르기 없음).
pub(crate) async fn gather_flows(state: &AppState, q: FlowQuery) -> Gathered {
    let (replies, incomplete_nodes) = ask_all(state, ReadFlowsRequest::Flows(q)).await;
    let mut rows = FlowRows::default();
    let mut out = Gathered {
        incomplete_nodes,
        answered: replies.len(),
        ..Gathered::default()
    };
    for r in replies {
        if let ReadFlowsReply::Flows(a) = r {
            out.truncated |= a.truncated;
            out.truncated_before_ms = out.truncated_before_ms.max(a.truncated_before_ms);
            a.rows.into_iter().for_each(|row| rows.add(row));
        }
    }
    out.rows = rows.finish(|_| true).0;
    out
}

/// 같은 질의의 10초 캐시. 줄은 `limit`까지만 둔다(열쇠에 `limit`이 들어감 — 노드 답이 커도 캐시는 32 × 10,000줄까지).
#[derive(Default)]
pub(crate) struct FlowsCache {
    entries: Mutex<HashMap<String, (Instant, Arc<Gathered>)>>,
}

impl FlowsCache {
    async fn get_or_fill(&self, state: &AppState, q: FlowQuery, limit: usize) -> Arc<Gathered> {
        let key = format!("{limit} {}", serde_json::to_string(&q).unwrap_or_default());
        let now = Instant::now();
        if let Some((at, g)) = self.entries.lock().unwrap().get(&key)
            && now.duration_since(*at) < CACHE_TTL
        {
            return g.clone();
        }
        let mut g = gather_flows(state, q).await;
        g.truncated |= g.rows.len() > limit;
        g.rows.truncate(limit);
        let g = Arc::new(g);
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|_, (at, _)| now.duration_since(*at) < CACHE_TTL);
        if entries.len() >= CACHE_MAX
            && let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
        {
            entries.remove(&oldest);
        }
        entries.insert(key, (Instant::now(), g.clone()));
        g
    }
}

// ---------------------------------------------------------------- GET /flows

/// 흐름 질의의 범위·거르기·묶기. 범위(`vm`·`folder`·`network`·`security_group`)는 하나까지 — 없으면 볼 수 있는 모든 VM.
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct FlowsParams {
    /// 이 VM(이름 또는 id)
    pub vm: Option<String>,
    /// 이 VM 폴더(id)와 그 하위 폴더의 VM
    pub folder: Option<Uuid>,
    /// 이 네트워크(이름 또는 id)에 붙은 NIC
    pub network: Option<String>,
    /// 이 보안 그룹(이름 또는 id)을 건 NIC
    pub security_group: Option<String>,
    /// 시작(유닉스 밀리초, 기본 `to` − 24시간). 시간 칸(UTC 정시) 단위로 자른다 — `live`는 쓰지 않는다.
    pub from: Option<i64>,
    /// 끝(유닉스 밀리초, 기본 지금). 기간은 90일까지
    pub to: Option<i64>,
    /// `live`의 최근 분 수(1~60, 기본 60)
    #[param(minimum = 1, maximum = 60)]
    pub minutes: Option<u32>,
    #[param(inline)]
    pub dir: Option<FlowDir>,
    /// 판정(쉼표로 여럿: `allow`·`deny`·`would_deny`·`observe`)
    pub verdict: Option<String>,
    /// 프로토콜: `tcp`·`udp`·`icmp`·`icmpv6` 또는 번호
    pub proto: Option<String>,
    /// tcp·udp 목적지 포트, icmp 형
    pub port: Option<u16>,
    /// 묶기(기본 `flow`)
    #[param(inline)]
    pub group_by: Option<FlowGroupBy>,
    /// 줄 수(1~10000, 기본 1000) — 수가 큰 것부터
    #[param(minimum = 1, maximum = 10000)]
    pub limit: Option<usize>,
}

/// 흐름 질의의 답
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FlowsResponse {
    /// 실제로 읽은 범위(시간 칸 경계 — `live`면 분 경계)
    pub from_ms: i64,
    pub to_ms: i64,
    pub live: bool,
    pub group_by: FlowGroupBy,
    /// 범위에서 볼 수 있는 VM 수
    pub vms: usize,
    /// 수가 큰 것부터 `limit`줄
    pub rows: Vec<FlowRow>,
    /// `limit`이나 노드 답 상한으로 줄을 뺐음
    pub truncated: bool,
    /// 답하지 않은 노드(그 노드에 기록된 흐름은 빠짐)
    pub incomplete_nodes: Vec<String>,
    /// 노드 파일 상한으로 이 시각 앞의 시간 칸을 지운 노드가 있음
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub truncated_before_ms: Option<i64>,
}

fn parse_proto(s: &str) -> Result<u8, ApiError> {
    Ok(match s {
        "tcp" => 6,
        "udp" => 17,
        "icmp" => 1,
        "icmpv6" => 58,
        n => n.parse().map_err(|_| {
            ApiError::bad_request(format!(
                "proto {s:?}: use tcp, udp, icmp, icmpv6 or a protocol number"
            ))
        })?,
    })
}

fn parse_verdicts(s: &str) -> Result<Vec<Verdict>, ApiError> {
    s.split(',')
        .filter(|v| !v.is_empty())
        .map(|v| {
            serde_json::from_value(serde_json::Value::String(v.into())).map_err(|_| {
                ApiError::bad_request(format!(
                    "verdict {v:?}: use allow, deny, would_deny or observe"
                ))
            })
        })
        .collect()
}

/// 보는 사람이 흐름을 볼 VM과 NIC 거르기
struct Scope {
    vms: Vec<Uuid>,
    nics: Vec<FlowNic>,
}

fn resolve_scope(
    state: &AppState,
    principal: &Principal,
    p: &FlowsParams,
) -> Result<Scope, ApiError> {
    state
        .authz
        .require_anywhere(principal, Privilege::NetworkFlows)?;
    let given = [
        p.vm.is_some(),
        p.folder.is_some(),
        p.network.is_some(),
        p.security_group.is_some(),
    ];
    if given.iter().filter(|g| **g).count() > 1 {
        return Err(ApiError::bad_request(
            "give at most one of vm, folder, network, security_group",
        ));
    }
    if let Some(key) = &p.vm {
        let vm = lookup::<VmSpec>(&state.cluster, key)?;
        state
            .authz
            .require(principal, Privilege::NetworkFlows, &vm)?;
        return Ok(Scope {
            vms: vec![vm.id],
            nics: vec![],
        });
    }
    let snap = Snapshot::load(&state.cluster)?;
    let world = snap.world();
    let mut scope = FlowWatchScope {
        recursive: true,
        ..FlowWatchScope::default()
    };
    let mut by_nic = false;
    if let Some(folder) = p.folder {
        if !world.folders.iter().any(|f| f.id == folder) {
            return Err(ApiError::not_found(format!("folder {folder} not found")));
        }
        scope.folder = Some(folder);
    } else if let Some(key) = &p.network {
        scope.network = Some(lookup::<NetworkSpec>(&state.cluster, key)?.id);
        by_nic = true;
    } else if let Some(key) = &p.security_group {
        scope.security_group = Some(lookup::<SecurityGroupSpec>(&state.cluster, key)?.id);
        by_nic = true;
    }
    let index = state.authz.index(principal.into())?;
    let can = |vm: &orbivisor_types::vm::Vm| {
        index.is_all()
            || index
                .get(&vm.authz_target())
                .contains(Privilege::NetworkFlows)
    };
    let spec = FlowWatchSpec {
        scope,
        until: u64::MAX,
        log: LogPolicy::default(),
        note: None,
    };
    let everything = p.folder.is_none() && !by_nic;
    let picked: BTreeSet<Uuid> = if everything {
        world.vms.iter().map(|v| v.id).collect()
    } else {
        watch_vms(&spec, &world)
    };
    let vms: Vec<Uuid> = world
        .vms
        .iter()
        .filter(|v| picked.contains(&v.id) && can(v))
        .map(|v| v.id)
        .collect();
    let nics = if by_nic {
        let allowed: HashSet<Uuid> = vms.iter().copied().collect();
        watch_nics(&spec, &world)
            .into_iter()
            .filter(|n| allowed.contains(&n.vm))
            .map(|n| FlowNic {
                vm: n.vm,
                nic: u16::try_from(n.index).unwrap_or(u16::MAX),
            })
            .collect()
    } else {
        vec![]
    };
    Ok(Scope { vms, nics })
}

/// 상대가 보는 사람이 볼 수 없는 VM이면 `vm_hidden`(id·NIC 지움)
fn hide_peers(
    state: &AppState,
    principal: &Principal,
    rows: &mut [FlowRow],
) -> Result<(), ApiError> {
    let index = state.authz.index(principal.into())?;
    if index.is_all() {
        return Ok(());
    }
    let vms = state.cluster.list::<VmSpec>()?.1;
    let visible: HashSet<Uuid> = vms
        .iter()
        .filter(|v| index.get(&v.authz_target()).contains(Privilege::SystemRead))
        .map(|v| v.id)
        .collect();
    for row in rows {
        if let Some(r) = &mut row.peer_ref
            && r.kind == PeerKind::Vm
            && !r.id.is_some_and(|id| visible.contains(&id))
        {
            r.kind = PeerKind::VmHidden;
            r.id = None;
            r.nic = None;
        }
    }
    Ok(())
}

async fn answer(
    state: &AppState,
    principal: &Principal,
    p: FlowsParams,
    live: bool,
) -> Result<FlowsResponse, ApiError> {
    require_feature(&state.cluster, FLOW_OBSERVE)?;
    let now = now_ms();
    let (from_ms, to_ms) = if live {
        let minutes = p.minutes.unwrap_or(LIVE_MINUTES);
        if !(1..=LIVE_MINUTES).contains(&minutes) {
            return Err(ApiError::bad_request("minutes: use 1-60"));
        }
        let to = now.div_euclid(60_000);
        (
            (to - i64::from(minutes) + 1) * 60_000,
            (to + 1) * 60_000 - 1,
        )
    } else {
        if p.minutes.is_some() {
            return Err(ApiError::bad_request("minutes is only for /flows/live"));
        }
        let to = p.to.unwrap_or(now).min(now);
        let from = p.from.unwrap_or(to - DEFAULT_RANGE_MS);
        if from > to {
            return Err(ApiError::bad_request("from is after to"));
        }
        if to - from > MAX_RANGE_MS {
            return Err(ApiError::bad_request("the range is at most 90 days"));
        }
        let h = orbivisor_types::flow::MS_PER_HOUR;
        (from.div_euclid(h) * h, (to.div_euclid(h) + 1) * h - 1)
    };
    let limit = p.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::bad_request("limit: use 1-10000"));
    }
    let filter = FlowFilter {
        dir: p.dir,
        verdicts: p
            .verdict
            .as_deref()
            .map(parse_verdicts)
            .transpose()?
            .unwrap_or_default(),
        proto: p.proto.as_deref().map(parse_proto).transpose()?,
        port: p.port,
        nics: vec![],
    };
    let group_by = p.group_by.unwrap_or_default();
    let scope = resolve_scope(state, principal, &p)?;
    let mut response = FlowsResponse {
        from_ms,
        to_ms,
        live,
        group_by,
        vms: scope.vms.len(),
        rows: vec![],
        truncated: false,
        incomplete_nodes: vec![],
        truncated_before_ms: None,
    };
    if scope.vms.is_empty()
        || (scope.nics.is_empty() && (p.network.is_some() || p.security_group.is_some()))
    {
        return Ok(response);
    }
    let q = FlowQuery {
        vms: scope.vms,
        from_ms,
        to_ms,
        live,
        group_by,
        filter: FlowFilter {
            nics: scope.nics,
            ..filter
        },
        days: false,
    };
    let g = state.flows_cache.get_or_fill(state, q, limit).await;
    response.truncated = g.truncated;
    response.rows = g.rows.clone();
    response.incomplete_nodes = g.incomplete_nodes.clone();
    response.truncated_before_ms = g.truncated_before_ms;
    hide_peers(state, principal, &mut response.rows)?;
    Ok(response)
}

/// 흐름 표: 범위의 VM이 기록한 새 연결을 시간 칸(UTC 정시) 단위 기간으로 합쳐 묶기대로 접는다(수가 큰 것부터). 흐름 줄은 기록한 VM의
/// `network.flows`가 있는 것만, 볼 수 없는 상대 VM은 `vm_hidden`. 모든 노드에 묻고 답하지 않은 노드는 `incomplete_nodes`. 모든
/// 노드가 `flow-observe`를 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(get, path = "/flows", tag = "flows",
    params(FlowsParams),
    responses((status = 200, body = FlowsResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_flows(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(p): Query<FlowsParams>,
) -> Result<Json<FlowsResponse>, ApiError> {
    if p.minutes.is_some() {
        return Err(ApiError::bad_request("minutes is only for /flows/live"));
    }
    Ok(Json(answer(&state, &principal, p, false).await?))
}

/// "지금" 흐름: 노드 메모리의 분 칸(최근 `minutes`분, 기본 60)을 분 단위로. 범위·거르기·권한은 `GET /flows`와 같다(`from`·`to`는 쓰지 않음).
#[utoipa::path(get, path = "/flows/live", tag = "flows",
    params(FlowsParams),
    responses((status = 200, body = FlowsResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn live_flows(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(p): Query<FlowsParams>,
) -> Result<Json<FlowsResponse>, ApiError> {
    if p.from.is_some() || p.to.is_some() {
        return Err(ApiError::bad_request(
            "/flows/live reads the last minutes; use minutes, not from/to",
        ));
    }
    Ok(Json(answer(&state, &principal, p, true).await?))
}

// ---------------------------------------------------------------- 규칙 맞은 수

/// 맞은 수의 기간(기본 지난 24시간, 시간 칸 단위, 90일까지)
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct HitsParams {
    /// 시작(유닉스 밀리초, 기본 `to` − 24시간)
    pub from: Option<i64>,
    /// 끝(유닉스 밀리초, 기본 지금)
    pub to: Option<i64>,
}

/// 규칙 하나의 맞은 수
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RuleHits {
    /// 규칙 번호(1부터 — `security-group get`·`rule rm`과 같다)
    pub rule: usize,
    pub allowed: u64,
    pub denied: u64,
    pub would_deny: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub last_ms: Option<i64>,
}

/// 보안 그룹 규칙 맞은 수(관측 NIC에서만 센다)
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SecurityGroupHits {
    pub group: String,
    pub mode: SecurityGroupMode,
    pub from_ms: i64,
    pub to_ms: i64,
    /// 규칙마다(그룹의 규칙 차례 그대로 — 맞은 수 0인 규칙도)
    pub rules: Vec<RuleHits>,
    /// 그룹을 건 NIC에서 맞는 들어오기 규칙이 없어 막은(기록만이면 막을 뻔한) 수
    pub default_in: VerdictCounts,
    /// 지금 관측되는(기록이 켜진) 그룹 NIC 수 — 이 NIC들만 센다
    pub counted_nics: usize,
    /// 그룹을 건 NIC 수(템플릿·사용자 모드 NAT 빼고)
    pub total_nics: usize,
    pub incomplete_nodes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub truncated_before_ms: Option<i64>,
}

/// 보안 그룹의 규칙마다 허용·막음·막을 뻔함 수와 마지막 맞음, 그룹 NIC의 기본 들어오기 막기 수. 관측 NIC에서만 기록되므로 센 NIC 수와
/// 그룹 NIC 수를 함께 준다. 모든 노드가 `flow-observe`를 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(get, path = "/security-groups/{key}/hits", tag = "security-groups",
    params(("key" = String, Path, description = "id or name"), HitsParams),
    responses((status = 200, body = SecurityGroupHits), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn security_group_hits(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(p): Query<HitsParams>,
) -> Result<Json<SecurityGroupHits>, ApiError> {
    require_feature(&state.cluster, FLOW_OBSERVE)?;
    let group = lookup::<SecurityGroupSpec>(&state.cluster, &key)?;
    let now = now_ms();
    let to = p.to.unwrap_or(now).min(now);
    let from = p.from.unwrap_or(to - DEFAULT_RANGE_MS);
    if from > to {
        return Err(ApiError::bad_request("from is after to"));
    }
    if to - from > MAX_RANGE_MS {
        return Err(ApiError::bad_request("the range is at most 90 days"));
    }
    let h = orbivisor_types::flow::MS_PER_HOUR;
    let (from_ms, to_ms) = (from.div_euclid(h) * h, (to.div_euclid(h) + 1) * h - 1);
    let snap = Snapshot::load(&state.cluster)?;
    let world = snap.world();
    let spec = FlowWatchSpec {
        scope: FlowWatchScope {
            security_group: Some(group.id),
            ..FlowWatchScope::default()
        },
        until: u64::MAX,
        log: LogPolicy::default(),
        note: None,
    };
    let nics: BTreeSet<NicRef> = watch_nics(&spec, &world);
    let watches = state
        .cluster
        .list::<orbivisor_types::flow_watch::FlowWatchSpec>()?
        .1;
    let observed = observed_nics(
        &watches,
        &world,
        &|g| g.spec.mode == SecurityGroupMode::Audit,
        crate::auth::unix_now(),
    );
    let counted_nics = nics.iter().filter(|n| observed.contains_key(n)).count();
    let q = HitsQuery {
        group: group_prefix(group.id),
        nics: nics
            .iter()
            .map(|n| FlowNic {
                vm: n.vm,
                nic: u16::try_from(n.index).unwrap_or(u16::MAX),
            })
            .collect(),
        from_ms,
        to_ms,
    };
    let (replies, incomplete_nodes) = ask_all(&state, ReadFlowsRequest::Hits(q)).await;
    let mut hits = HitsAnswer::default();
    for r in replies {
        if let ReadFlowsReply::Hits(a) = r {
            hits.merge(&a);
        }
    }
    let rules = (0..group.spec.rules.len())
        .map(|i| {
            let c = u16::try_from(i)
                .ok()
                .and_then(|i| hits.rules.get(&i))
                .copied()
                .unwrap_or_default();
            RuleHits {
                rule: i + 1,
                allowed: c.allowed,
                denied: c.denied,
                would_deny: c.would_deny,
                last_ms: c.last_ms,
            }
        })
        .collect();
    Ok(Json(SecurityGroupHits {
        group: group.name.clone(),
        mode: group.spec.mode,
        from_ms,
        to_ms,
        rules,
        default_in: hits.default_in,
        counted_nics,
        total_nics: nics.len(),
        incomplete_nodes,
        truncated_before_ms: hits.truncated_before_ms,
    }))
}
