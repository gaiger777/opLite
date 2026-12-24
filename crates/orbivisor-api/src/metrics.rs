//! 사용량 지표 읽기(설계 §3.3). 지표는 노드마다 메모리에 있으므로, 이 노드는 [`AppState::metrics`]로
//! 직접, 다른 노드는 노드 사이 RPC(`ReadMetrics`)로 읽어 합친다. 위트니스는 VM을 돌리지 않아 묻지 않는다.
//! 답하지 않은 노드는 `unreachable`, 지표를 모르는 옛 노드는 `unsupported`다. 꺼진 것으로 기록된 다른
//! 노드는 묻지 않고(연결 제한을 매번 기다리지 않게) `unreachable`이다.
//!
//! VM 사용 목록(`GET /metrics/vms`, 계획 80)은 읽을 수 있는 VM마다 할당(스펙)과 사용(도는 노드에서 읽은 최근 점)을 한 번에
//! 준다. 도는 VM을 노드별로 묶어 그 노드에만 VM 여럿 읽기(`MetricsScope::Vms`)를 묻는다. 옛 노드는 그 범위를 풀지 못하므로
//! 기능 `vm-metrics-list`를 알리지 않은 노드는 묻지 않고 `unsupported`다.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::MetricsReply;
use orbivisor_types::metrics::{
    MetricsQuery, MetricsScope, NodeMetricsResponse, NodeSeries, VM_USAGE_POINTS, VmAlloc,
    VmMetricsResponse, VmSample, VmUsage, VmUsageResponse, VmUsageSort, VmUsageState,
    sort_vm_usage,
};
use orbivisor_types::node::{NodeSpec, VM_METRICS_LIST};
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::storage::VolumeSpec;
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::auth::{Action, Principal};
use crate::authz::{AuthzObject, Owned};
use crate::error::{ApiError, Json, Query};
use crate::resources::lookup;
use crate::state::AppState;

/// 다른 노드 하나의 지표를 기다리는 최대 시간
const PEER_READ_TIMEOUT: Duration = Duration::from_secs(3);

/// 지표 읽기의 조건
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct MetricsParams {
    /// 이 `t`(그 노드 시계의 유닉스 밀리초)보다 뒤의 점만. 없으면 남은 것 모두(1시간)
    pub since: Option<i64>,
}

/// 노드 하나를 읽은 결과
pub(crate) enum NodeRead {
    Reply(MetricsReply),
    /// 지표를 모르는 노드(옛 노드, 지표 소스가 없는 노드)
    Unsupported,
    /// 답하지 않은 노드와 그 이유
    Unreachable(String),
}

/// 노드 하나의 지표. 이 노드면 직접, 다른 노드면 노드 사이 RPC로 읽는다.
pub(crate) async fn read_node(
    state: &AppState,
    id: NodeId,
    addr: &str,
    query: MetricsQuery,
) -> NodeRead {
    if id.0 == state.node {
        return match &state.metrics {
            Some(source) => NodeRead::Reply(source.read(&query)),
            None => NodeRead::Unsupported,
        };
    }
    let Some(peers) = &state.peers else {
        return NodeRead::Unreachable("no node-to-node connection".into());
    };
    let read = tokio::time::timeout(
        PEER_READ_TIMEOUT,
        peers.read_metrics(id, addr, query, PEER_READ_TIMEOUT),
    )
    .await;
    match read {
        Ok(Ok(Some(reply))) => NodeRead::Reply(reply),
        Ok(Ok(None)) => NodeRead::Unsupported,
        Ok(Err(status)) => NodeRead::Unreachable(status.message().to_string()),
        Err(_) => NodeRead::Unreachable("timed out".into()),
    }
}

/// 위트니스를 뺀 모든 멤버에게 `query`를 묻는다(동시에 `FAN_OUT`개까지). (노드 id, 이름, 결과)를 돌려준다. Node 리소스가 없는
/// 멤버는 id를 이름으로 쓴다. 꺼진 것으로 기록된 다른 노드는 묻지 않고 닿지 않는 노드로 둔다.
async fn read_all(
    state: &AppState,
    query: MetricsQuery,
) -> Result<Vec<(NodeId, String, NodeRead)>, ApiError> {
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let members = state.cluster.members();
    let reads = members
        .voters
        .iter()
        .chain(&members.learners)
        .chain(&members.observers)
        .filter_map(|(id, addr)| {
            let node = nodes.iter().find(|n| n.id == id.0);
            if node.is_some_and(|n| n.spec.witness) {
                return None;
            }
            let name = node.map_or_else(|| id.0.to_string(), |n| n.name.clone());
            let offline = id.0 != state.node && node.is_some_and(|n| !n.status.online);
            let query = query.clone();
            Some(async move {
                let read = if offline {
                    NodeRead::Unreachable("offline".into())
                } else {
                    read_node(state, *id, addr, query).await
                };
                (*id, name, read)
            })
        });
    Ok(crate::fan_out::gather(reads.collect()).await)
}

/// 닿지 않거나 옛 노드면 이름을 목록에 넣고 None, 읽었으면 그 응답
fn sort_out(
    name: String,
    read: NodeRead,
    unreachable: &mut Vec<String>,
    unsupported: &mut Vec<String>,
) -> Option<MetricsReply> {
    match read {
        NodeRead::Reply(reply) => Some(reply),
        NodeRead::Unsupported => {
            unsupported.push(name);
            None
        }
        NodeRead::Unreachable(e) => {
            // 폴링마다 부르므로 경고를 쌓지 않는다.
            tracing::debug!(node = %name, error = %e, "cannot read the metrics of a node");
            unreachable.push(name);
            None
        }
    }
}

/// 모든 노드(위트니스 제외)의 노드 지표. 답하지 않은 노드는 `unreachable`, 지표를 모르는 옛 노드는
/// `unsupported`에 이름이 들어간다.
#[utoipa::path(get, path = "/metrics/nodes", tag = "metrics",
    params(MetricsParams),
    responses((status = 200, body = NodeMetricsResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_node_metrics(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(params): Query<MetricsParams>,
) -> Result<Json<NodeMetricsResponse>, ApiError> {
    state.authorize(&principal, Action::Read, NodeSpec::KIND)?;
    let query = MetricsQuery {
        scope: MetricsScope::Nodes,
        since: params.since,
    };
    let mut nodes = Vec::new();
    let mut unreachable = Vec::new();
    let mut unsupported = Vec::new();
    for (id, name, read) in read_all(&state, query).await? {
        if let Some(reply) = sort_out(name.clone(), read, &mut unreachable, &mut unsupported) {
            let samples = reply.node.map(|s| s.samples).unwrap_or_default();
            nodes.push((
                name,
                NodeSeries {
                    node: id.0,
                    samples,
                },
            ));
        }
    }
    nodes.sort_by(|a, b| a.0.cmp(&b.0));
    unreachable.sort();
    unsupported.sort();
    Ok(Json(NodeMetricsResponse {
        nodes: nodes.into_iter().map(|(_, series)| series).collect(),
        unreachable,
        unsupported,
    }))
}

/// 노드 하나의 지표. 위트니스면 409 `node_unavailable`, 꺼진 것으로 기록됐거나 닿지 않으면 503
/// `node_unreachable`, 지표를 모르는 옛 노드면 409 `cluster_upgrading`.
#[utoipa::path(get, path = "/nodes/{key}/metrics", tag = "metrics",
    params(("key" = String, Path, description = "node id or name"), MetricsParams),
    responses((status = 200, body = NodeSeries), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn get_node_metrics(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
    Query(params): Query<MetricsParams>,
) -> Result<Json<NodeSeries>, ApiError> {
    // 경로표가 이 노드의 `system.read`를 봤다(계획 101 — 호스트 폴더 위임).
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    if node.spec.witness {
        return Err(ApiError::conflict(
            "node_unavailable",
            format!(
                "node {:?} is a witness node and runs no workloads",
                node.name
            ),
        ));
    }
    let unreachable = |why: &str| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "node_unreachable",
            format!("node {:?} did not answer: {why}", node.name),
        )
    };
    let members = state.cluster.members();
    let Some((id, addr)) = members
        .voters
        .iter()
        .chain(&members.learners)
        .chain(&members.observers)
        .find(|(id, _)| id.0 == node.id)
    else {
        return Err(unreachable("not a cluster member"));
    };
    if node.id != state.node && !node.status.online {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "node_unreachable",
            format!("node {:?} is offline", node.name),
        ));
    }
    let query = MetricsQuery {
        scope: MetricsScope::Nodes,
        since: params.since,
    };
    match read_node(&state, *id, addr, query).await {
        NodeRead::Reply(reply) => Ok(Json(NodeSeries {
            node: node.id,
            samples: reply.node.map(|s| s.samples).unwrap_or_default(),
        })),
        NodeRead::Unsupported => Err(ApiError::conflict(
            "cluster_upgrading",
            format!("node {:?} does not report metrics yet", node.name),
        )),
        NodeRead::Unreachable(e) => Err(unreachable(&e)),
    }
}

/// VM 하나의 지표. 모든 노드(위트니스 제외)에 물어 시각 순으로 합치므로 마이그레이션 앞뒤 기록이
/// 이어진다. 같은 `t`가 두 노드에서 오면 둘 다 둔다.
#[utoipa::path(get, path = "/vms/{key}/metrics", tag = "metrics",
    params(("key" = String, Path, description = "VM id or name"), MetricsParams),
    responses((status = 200, body = VmMetricsResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_vm_metrics(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
    Query(params): Query<MetricsParams>,
) -> Result<Json<VmMetricsResponse>, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let query = MetricsQuery {
        scope: MetricsScope::Vm { id: vm.id },
        since: params.since,
    };
    let mut samples = Vec::new();
    let mut unreachable = Vec::new();
    let mut unsupported = Vec::new();
    for (_, name, read) in read_all(&state, query).await? {
        if let Some(reply) = sort_out(name, read, &mut unreachable, &mut unsupported) {
            samples.extend(
                reply
                    .vms
                    .into_iter()
                    .filter(|s| s.vm == vm.id)
                    .flat_map(|s| s.samples),
            );
        }
    }
    // 안정 정렬이라 같은 `t`는 둘 다 남는다.
    samples.sort_by_key(|s| s.t);
    unreachable.sort();
    unsupported.sort();
    Ok(Json(VmMetricsResponse {
        vm: vm.id,
        samples,
        unreachable,
        unsupported,
    }))
}

/// `GET /metrics/vms`의 기본 VM 수
const VM_USAGE_DEFAULT_LIMIT: usize = 25;
/// `GET /metrics/vms`가 한 번에 돌려주는 VM 수의 상한(점 [`VM_USAGE_POINTS`]개씩이라 응답이 수 MB를 넘지 않게)
const VM_USAGE_MAX_LIMIT: usize = 100;
/// `vms`에 적을 수 있는 VM 수의 상한
const VM_USAGE_MAX_KEYS: usize = 200;

/// VM 사용 목록의 조건
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct VmUsageParams {
    /// 이 `t`(VM이 도는 노드 시계의 유닉스 밀리초)보다 뒤의 점만. 없으면 끝에서 120개(10분)까지
    pub since: Option<i64>,
    /// 쉼표로 나눈 VM id나 이름(200개까지). 없으면 읽을 수 있는 모든 VM이다. 없거나 읽을 수 없는 VM은 조용히 빠진다.
    pub vms: Option<String>,
    /// 돌려줄 VM 수(1~100, 기본 25). 정렬한 뒤 앞에서 자른다.
    #[param(minimum = 1, maximum = 100)]
    pub limit: Option<usize>,
    /// 정렬: `name`(기본), `cpu`, `memory`, `disk_io`, `network`(최근 값 큰 순, 값이 없는 VM은 뒤에 이름 순). 값 정렬의 순위는
    /// `since`와 상관없이 VM마다 가장 최근 점으로 매긴다(`since`는 돌려줄 점만 정한다).
    #[param(inline)]
    pub sort: Option<VmUsageSort>,
}

/// 사용 값을 읽는 VM의 단계: QEMU가 있는 단계
fn has_qemu(phase: VmPhase) -> bool {
    matches!(
        phase,
        VmPhase::Starting | VmPhase::Running | VmPhase::Stopping | VmPhase::Migrating
    )
}

/// VM 사용 목록에서 노드 하나를 읽은 결과
enum UsageRead {
    /// VM마다 점(그 노드에서 잰 적이 없는 VM은 빠진다)
    Read(HashMap<Uuid, Vec<VmSample>>),
    Unsupported,
    Unreachable,
}

/// 노드별로 묶은 도는 VM(`groups`: 노드 id → VM id)의 점을 VM마다 끝에서 `last`개까지 읽는다(노드마다 동시에 `FAN_OUT`개
/// 까지). 돌려주는 것: VM마다 (상태, 점), 닿지 않은 노드·옛 노드의 이름. 꺼진 것으로 기록되었거나 멤버가 아닌 노드는
/// 묻지 않고 닿지 않는 노드다.
pub(crate) async fn read_vm_usage(
    state: &AppState,
    groups: &BTreeMap<Uuid, Vec<Uuid>>,
    since: Option<i64>,
    last: u32,
) -> Result<
    (
        HashMap<Uuid, (VmUsageState, Vec<VmSample>)>,
        Vec<String>,
        Vec<String>,
    ),
    ApiError,
> {
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let members = state.cluster.members();
    let reads = groups.iter().map(|(node_id, ids)| {
        let node = nodes.iter().find(|n| n.id == *node_id);
        let name = node.map_or_else(|| node_id.to_string(), |n| n.name.clone());
        let member = members
            .voters
            .iter()
            .chain(&members.learners)
            .chain(&members.observers)
            .find(|(id, _)| id.0 == *node_id);
        let local = *node_id == state.node;
        async move {
            let read = match member {
                None => UsageRead::Unreachable,
                Some(_) if !local && node.is_some_and(|n| !n.status.online) => {
                    UsageRead::Unreachable
                }
                // 옛 노드는 `Vms` 범위를 풀지 못한다(이 노드는 이 빌드라 늘 안다).
                Some(_)
                    if !local
                        && !node.is_some_and(|n| {
                            n.status.features.iter().any(|f| f == VM_METRICS_LIST)
                        }) =>
                {
                    UsageRead::Unsupported
                }
                Some((id, addr)) => {
                    let query = MetricsQuery {
                        scope: MetricsScope::Vms {
                            ids: ids.clone(),
                            last,
                        },
                        since,
                    };
                    match read_node(state, *id, addr, query).await {
                        NodeRead::Reply(reply) => UsageRead::Read(
                            reply
                                .vms
                                .into_iter()
                                .filter(|s| ids.contains(&s.vm))
                                .map(|s| (s.vm, s.samples))
                                .collect(),
                        ),
                        NodeRead::Unsupported => UsageRead::Unsupported,
                        NodeRead::Unreachable(e) => {
                            tracing::debug!(node = %name, error = %e, "cannot read the VM metrics of a node");
                            UsageRead::Unreachable
                        }
                    }
                }
            };
            (name, ids, read)
        }
    });
    let mut out = HashMap::new();
    let mut unreachable = Vec::new();
    let mut unsupported = Vec::new();
    for (name, ids, read) in crate::fan_out::gather(reads.collect()).await {
        match read {
            UsageRead::Read(mut series) => {
                for id in ids {
                    let samples = series.remove(id).unwrap_or_default();
                    out.insert(*id, (VmUsageState::Ok, samples));
                }
            }
            UsageRead::Unsupported => {
                unsupported.push(name);
                out.extend(
                    ids.iter()
                        .map(|id| (*id, (VmUsageState::Unsupported, Vec::new()))),
                );
            }
            UsageRead::Unreachable => {
                unreachable.push(name);
                out.extend(
                    ids.iter()
                        .map(|id| (*id, (VmUsageState::Unavailable, Vec::new()))),
                );
            }
        }
    }
    unreachable.sort();
    unsupported.sort();
    Ok((out, unreachable, unsupported))
}

/// 도는 VM을 노드별로 묶는다(QEMU가 있는 단계이고 상태에 노드가 있는 VM만).
pub(crate) fn running_by_node<'a>(
    vms: impl IntoIterator<Item = &'a Vm>,
) -> BTreeMap<Uuid, Vec<Uuid>> {
    let mut groups: BTreeMap<Uuid, Vec<Uuid>> = BTreeMap::new();
    for vm in vms {
        if let (true, Some(node)) = (has_qemu(vm.status.phase), vm.status.node) {
            groups.entry(node).or_default().push(vm.id);
        }
    }
    groups
}

/// VM 사용 목록(계획 80): 읽을 수 있는 VM(폴더·객체 권한 `system.read`)마다 할당(vCPU·메모리·디스크 크기 합 — 고정 값)과
/// 사용(도는 노드에서 잰 최근 점 — CPU %·메모리 RSS·디스크·네트워크)을 준다. 돌지 않는 VM은 `stopped`(점 없음), 도는 노드가
/// 닿지 않으면 `unavailable`, 그 노드가 이 읽기를 모르면(옛 노드) `unsupported`다. 정렬한 뒤 `limit`개까지 돌려주고
/// `total`은 자르기 전 수다. 값으로 정렬하면 먼저 모든 도는 VM의 마지막 점만(`since`와 상관없이) 읽어 줄 세우고, 남은 VM의
/// 점을 다시 읽는다(`since` 뒤의 것). 차례는 그 순위 그대로다.
#[utoipa::path(get, path = "/metrics/vms", tag = "metrics",
    params(VmUsageParams),
    responses((status = 200, body = VmUsageResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_vm_metrics(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(params): Query<VmUsageParams>,
) -> Result<Json<VmUsageResponse>, ApiError> {
    let limit = params.limit.unwrap_or(VM_USAGE_DEFAULT_LIMIT);
    if !(1..=VM_USAGE_MAX_LIMIT).contains(&limit) {
        return Err(ApiError::bad_request(format!(
            "limit must be 1 to {VM_USAGE_MAX_LIMIT}"
        )));
    }
    let keys: Option<Vec<&str>> = params.vms.as_deref().map(|v| {
        v.split(',')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .collect()
    });
    if keys.as_ref().is_some_and(|k| k.len() > VM_USAGE_MAX_KEYS) {
        return Err(ApiError::bad_request(format!(
            "vms may name up to {VM_USAGE_MAX_KEYS} VMs"
        )));
    }
    let sort = params.sort.unwrap_or_default();

    let vms = state.cluster.list::<VmSpec>()?.1;
    let mut vms = state
        .authz
        .filter_by(&principal, vms, |vm| Owned::object(vm.authz_target()))?;
    if let Some(keys) = &keys {
        vms.retain(|vm| {
            keys.iter()
                .any(|k| *k == vm.name || k.parse::<Uuid>().is_ok_and(|id| id == vm.id))
        });
    }
    let total = vms.len();
    vms.sort_by(|a, b| a.name.cmp(&b.name));

    // 값으로 줄 세우기: 도는 VM마다 `since`와 상관없이 마지막 점 하나만 읽어 순위를 매기고 앞의 `limit`개만 남긴다. `since`는
    // 돌려줄 점만 정한다 — 브라우저 시계로 정한 `since`가 노드 시계보다 앞서 점이 비어도 순위는 무너지지 않는다.
    let rank: Option<HashMap<Uuid, usize>> = if sort == VmUsageSort::Name {
        None
    } else {
        let (latest, ..) = read_vm_usage(&state, &running_by_node(&vms), None, 1).await?;
        let mut rows: Vec<VmUsage> = vms
            .iter()
            .map(|vm| usage_row(vm, &HashMap::new(), latest.get(&vm.id).cloned()))
            .collect();
        sort_vm_usage(&mut rows, sort);
        Some(
            rows.iter()
                .take(limit)
                .enumerate()
                .map(|(i, r)| (r.vm, i))
                .collect(),
        )
    };
    if let Some(rank) = &rank {
        vms.retain(|vm| rank.contains_key(&vm.id));
    }
    vms.truncate(limit);

    let volumes: HashMap<String, u64> = state
        .cluster
        .list::<VolumeSpec>()?
        .1
        .into_iter()
        .map(|v| (v.name, v.spec.size_bytes))
        .collect();
    let (mut read, unreachable, unsupported) = read_vm_usage(
        &state,
        &running_by_node(&vms),
        params.since,
        VM_USAGE_POINTS,
    )
    .await?;
    let mut rows: Vec<VmUsage> = vms
        .iter()
        .map(|vm| usage_row(vm, &volumes, read.remove(&vm.id)))
        .collect();
    match &rank {
        Some(rank) => rows.sort_by_key(|r| rank.get(&r.vm).copied().unwrap_or(usize::MAX)),
        None => sort_vm_usage(&mut rows, sort),
    }
    Ok(Json(VmUsageResponse {
        vms: rows,
        total,
        unreachable,
        unsupported,
    }))
}

/// VM 하나의 줄. `read`는 도는 VM을 읽은 결과(돌지 않으면 없다).
fn usage_row(
    vm: &Vm,
    volumes: &HashMap<String, u64>,
    read: Option<(VmUsageState, Vec<VmSample>)>,
) -> VmUsage {
    let (usage, samples) = read.unwrap_or((VmUsageState::Stopped, Vec::new()));
    VmUsage {
        vm: vm.id,
        name: vm.name.clone(),
        phase: vm.status.phase,
        node: vm.status.node,
        alloc: VmAlloc {
            vcpus: vm.spec.cpu.vcpus(),
            memory_mib: vm.spec.memory_mib,
            disk_bytes: vm
                .spec
                .disks
                .iter()
                .map(|d| volumes.get(&d.volume).copied().unwrap_or(0))
                .sum(),
        },
        usage,
        samples,
    }
}
