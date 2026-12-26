//! 여러 클러스터 한 화면(계획 90 설계 §5.1)의 회원 쪽 끝점: `GET /fleet/summary`(작은 요약)와 `GET /fleet/inventory`
//! (조밀한 줄, `ETag`·`If-None-Match` → 304). 둘 다 이 노드의 로컬 상태로 셈하고(리더에 묻지 않음) 루트 `cluster.read`가
//! 필요하다(경로표). 인벤토리는 목록 API처럼 볼 수 없는 VM·네트워크·풀을 뺀다 — 원격 관리자가 폴더 범위 토큰을 주면 허브는
//! 그 폴더만 본다. 기능 `fleet-view`는 이 노드가 알면 답한다(섞인 판에서도 — 로컬 셈).
//!
//! 허브 쪽 끝점(계획 90-2 — 설계 §5.4·§6): `GET /fleet`(허브 자신 + 원격 클러스터들의 요약·신선함), `GET /fleet/clusters/{cluster}`
//! (한 클러스터와 인벤토리 쪽), `GET /fleet/search`(모든 클러스터의 인벤토리 찾기). 허브 자신은 이 노드가 로컬로 셈하고(늘 `fresh`,
//! 이 주체에게 보이는 줄만), 원격 몫은 리더의 fleet 캐시([`crate::fleet_collector`])에서 읽는다 — 이 노드가 리더가 아니면 피어
//! RPC `ReadFleet`으로 묻고(답 5초 캐시) 닿지 않으면 503 `fleet_unavailable`. 원격이 없으면 리더에 묻지 않는다. 허브 쪽 끝점은
//! 모든 노드가 `fleet-view`를 알릴 때만(409 `cluster_upgrading`). 인벤토리는 `Accept-Encoding: gzip`이면 gzip으로 답한다.
//!
//! 요약의 셈: 노드 칸은 Node 상태(+ 리더면 리스에 실린 부하 요약 — 리더가 아니면 CPU·사용 메모리가 빔), VM 수는 인벤토리
//! 메모리 표, 경보는 Raft의 리더 경보와 이 노드의 노드 경보(`firing`만), 용량 합·HA는 `GET /capacity`와 같은 셈을 리비전마다
//! 한 번(대시보드 캐시).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::{ReadFleetReply, ReadFleetRequest};
use orbivisor_types::alert::{AlertRuleSpec, AlertState, AlertSubject, Severity, SubjectKind};
use orbivisor_types::capacity::{self, Capacity};
use orbivisor_types::fleet::{
    FLEET_PROTOCOL, FleetAlertCounts, FleetCapacity, FleetCluster, FleetClusterInfo,
    FleetClusterPage, FleetFreshness, FleetHa, FleetHaState, FleetHitCluster, FleetInventory,
    FleetNodeAlerts, FleetNodeRole, FleetNodeTile, FleetOverview, FleetSearchParams,
    FleetSearchResult, FleetSummary, FleetVmCounts, InventoryRow,
};
use orbivisor_types::node::FLEET_VIEW;
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::Kind;
use orbivisor_types::storage::{StoragePoolSpec, VolumeSpec};
use orbivisor_types::version;
use orbivisor_types::vm::{Vm, VmPhase};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::Principal;
use crate::authz::Subject;
use crate::error::{ApiError, Json};
use crate::inventory::{self, Snapshot};
use crate::state::AppState;

/// 노드 하나의 부하(1분 CPU ‰, 사용 메모리 MiB)
type Load = (Option<u16>, Option<u64>);

/// 클러스터 정보: 이름·id·이 노드 판·가장 낮은 판·모든 노드가 아는 기능. 둘째 값은 판이 섞였는지(판을 적지 않은 옛
/// 노드가 있거나 판이 둘 이상).
pub(crate) fn cluster_part(name: String, id: Uuid, nodes: &[Node]) -> (FleetClusterInfo, bool) {
    let mut features: Vec<String> = nodes
        .first()
        .map(|n| n.status.features.clone())
        .unwrap_or_default();
    features.retain(|f| nodes.iter().all(|n| n.status.features.contains(f)));
    features.sort();
    features.dedup();
    let versions: Vec<&str> = nodes
        .iter()
        .filter_map(|n| n.status.version.as_deref())
        .collect();
    let min_version = versions
        .iter()
        .copied()
        .min_by(|a, b| version::compare(a, b))
        .map(str::to_string);
    let upgrading = versions.len() < nodes.len()
        || versions
            .iter()
            .any(|v| version::compare(v, versions[0]).is_ne());
    (
        FleetClusterInfo {
            name,
            id,
            version: version::BUILD.to_string(),
            min_version,
            features,
            fleet_protocol: FLEET_PROTOCOL,
        },
        upgrading,
    )
}

/// VM 수(템플릿 빼고)
pub(crate) fn vm_counts(snap: &Snapshot) -> FleetVmCounts {
    let mut out = FleetVmCounts::default();
    for e in snap.items.values() {
        if e.kind != Kind::Vm || e.summary.template {
            continue;
        }
        out.total += 1;
        match e.summary.phase {
            Some(VmPhase::Running) => out.running += 1,
            Some(VmPhase::Migrating) => out.migrating += 1,
            _ => {}
        }
    }
    out
}

/// `firing` 경보 수
pub(crate) fn alert_counts(alerts: &[(Severity, AlertSubject)]) -> FleetAlertCounts {
    let mut out = FleetAlertCounts::default();
    for (severity, _) in alerts {
        match severity {
            Severity::Critical => out.critical += 1,
            Severity::Warning => out.warning += 1,
            Severity::Info => out.info += 1,
        }
    }
    out
}

/// 노드 건강 칸(이름 순). 경보는 대상이 그 노드이거나 그 노드에서 일어난 것(`subject.node`)이다.
pub(crate) fn node_tiles(
    nodes: &[Node],
    observers: &[Uuid],
    snap: &Snapshot,
    loads: &BTreeMap<Uuid, Load>,
    alerts: &[(Severity, AlertSubject)],
) -> Vec<FleetNodeTile> {
    let mut running: BTreeMap<Uuid, u32> = BTreeMap::new();
    for e in snap.items.values() {
        if e.kind == Kind::Vm
            && matches!(e.summary.phase, Some(VmPhase::Running | VmPhase::Migrating))
            && let Some(node) = e.summary.node
        {
            *running.entry(node).or_default() += 1;
        }
    }
    let mut tiles: Vec<FleetNodeTile> = nodes
        .iter()
        .map(|n| {
            let mut tile_alerts = FleetNodeAlerts::default();
            for (severity, s) in alerts {
                let here = (s.kind == SubjectKind::Node && s.id == n.id)
                    || s.node.as_deref() == Some(n.name.as_str());
                match severity {
                    Severity::Critical if here => tile_alerts.critical += 1,
                    Severity::Warning if here => tile_alerts.warning += 1,
                    _ => {}
                }
            }
            let (cpu, mem) = loads.get(&n.id).copied().unwrap_or_default();
            FleetNodeTile {
                id: n.id,
                name: n.name.clone(),
                online: n.status.online,
                maintenance: n.spec.maintenance,
                role: if n.spec.witness {
                    FleetNodeRole::Witness
                } else if observers.contains(&n.id) {
                    FleetNodeRole::Observer
                } else {
                    FleetNodeRole::Voter
                },
                cpu_pct: cpu.map(|permille| permille.div_ceil(10)),
                mem_used_mib: mem,
                mem_total_mib: n.status.memory_mib,
                vms_running: running.get(&n.id).copied().unwrap_or(0),
                alerts: tile_alerts,
            }
        })
        .collect();
    tiles.sort_by(|a, b| a.name.cmp(&b.name));
    tiles
}

/// `GET /capacity`의 합에서 요약 칸: 할당은 만든 VM의 합(없는 옛 셈이면 자리 잡은 것), 스토리지는 디스크마다 한 번 센 것
/// (없으면 풀마다의 합)
pub(crate) fn capacity_part(cap: &Capacity) -> FleetCapacity {
    let t = &cap.totals;
    FleetCapacity {
        vcpus_alloc: u64::from(t.cpu.vcpus_defined.unwrap_or(t.cpu.vcpus_allocated)),
        vcpus_total: u64::from(t.cpu.threads),
        mem_alloc_mib: t.memory.defined_mib.unwrap_or(t.memory.allocated_mib),
        mem_total_mib: t.memory.total_mib,
        storage_used_bytes: t.storage.disk_used_bytes.unwrap_or(t.storage.used_bytes),
        storage_total_bytes: t.storage.disk_total_bytes.unwrap_or(t.storage.total_bytes),
    }
}

/// HA 요약: 지키는 VM이 없으면 `off`, 펜싱이 켜진 온라인 노드가 둘이 안 되거나 지키는 VM의 노드가 오프라인이면
/// `degraded`, 아니면 `ok`
pub(crate) fn ha_part(nodes: &[Node], vms: &[Vm]) -> FleetHa {
    let protected: Vec<&Vm> = vms.iter().filter(|v| v.spec.ha_active()).collect();
    let state = if protected.is_empty() {
        FleetHaState::Off
    } else {
        let fenced_online = nodes
            .iter()
            .filter(|n| !n.spec.witness && n.status.online && n.status.ha.is_some())
            .count();
        let offline = |id: Uuid| nodes.iter().any(|n| n.id == id && !n.status.online);
        let stranded = protected
            .iter()
            .any(|v| v.status.node.or(v.spec.node).is_some_and(offline));
        if fenced_online < 2 || stranded {
            FleetHaState::Degraded
        } else {
            FleetHaState::Ok
        }
    };
    FleetHa {
        state,
        protected_vms: protected.len() as u64,
    }
}

/// 이 노드가 아는 `firing` 경보(심각도와 대상): Raft의 리더 경보와 이 노드의 노드 경보. 다른 노드의 노드 경보는 묻지
/// 않는다(로컬 셈).
fn firing(state: &AppState) -> Result<Vec<(Severity, AlertSubject)>, ApiError> {
    let rules: BTreeMap<Uuid, (Severity, Vec<_>)> = state
        .cluster
        .list::<AlertRuleSpec>()?
        .1
        .into_iter()
        .map(|r| (r.id, (r.spec.severity, r.status.active)))
        .collect();
    let mut out: Vec<(Severity, AlertSubject)> = rules
        .values()
        .flat_map(|(severity, active)| {
            active
                .iter()
                .filter(|a| a.state == AlertState::Firing)
                .map(|a| (*severity, a.subject.clone()))
        })
        .collect();
    if let Some(book) = &state.alerts {
        out.extend(
            book.firing()
                .into_iter()
                .filter_map(|a| rules.get(&a.rule).map(|(s, _)| (*s, a.subject))),
        );
    }
    Ok(out)
}

/// 리스에 실린 신선한 부하 요약(리더 메모리 — 리더가 아니면 빔)
fn loads(state: &AppState) -> BTreeMap<Uuid, Load> {
    let now = tokio::time::Instant::now();
    state
        .cluster
        .leases()
        .loads
        .into_iter()
        .filter(|(_, r)| now.duration_since(r.at) <= crate::score::LOAD_STALE)
        .map(|(NodeId(id), r)| (id, (r.load.cpu1, r.load.mem)))
        .collect()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// 이 클러스터의 작은 요약: 클러스터 정보(이름·id·판·가장 낮은 판·기능·규약 판 1), 이 주체의 인벤토리 판
/// (`inventory_etag`), 노드 건강 칸, VM 수, `firing` 경보 수, 용량 합, HA, 판이 섞였는지. 이 노드의 로컬 상태로 셈한다
/// (CPU·사용 메모리는 리더가 답할 때만). 루트 `cluster.read`.
#[utoipa::path(get, path = "/fleet/summary", tag = "fleet",
    responses((status = 200, body = FleetSummary), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn fleet_summary(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<FleetSummary>, ApiError> {
    Ok(Json(local_summary(&state, &principal).await?.0))
}

/// 이 클러스터의 요약과 이 주체에게 보이는 인벤토리 줄 전부(상한으로 자르기 전)
async fn local_summary(
    state: &AppState,
    principal: &Principal,
) -> Result<(FleetSummary, Vec<InventoryRow>), ApiError> {
    let cluster = &state.cluster;
    let info = crate::cluster::cluster_info(state)?;
    let revision = cluster.revision();
    let nodes = cluster.list::<NodeSpec>()?.1;
    let index = state.authz.index(Subject::from(principal))?;
    let snap = state.inventory.snapshot().await?;
    let rows = inventory::fleet_rows(&snap, &index);
    let inventory_etag = inventory::rows_etag(&rows);
    let alerts = firing(state)?;
    let observers: Vec<Uuid> = cluster.members().observers.keys().map(|n| n.0).collect();
    let (capacity, ha) = state.dashboard.fleet.get_or(revision, || {
        let inv = crate::overcommit_api::limits_inventory(cluster)?;
        let volumes = cluster.list::<VolumeSpec>()?.1;
        let pools = cluster.list::<StoragePoolSpec>()?.1;
        let cap = capacity::build(&inv.nodes, &inv.vms, &volumes, &pools, &[]);
        Ok::<_, ApiError>((capacity_part(&cap), ha_part(&inv.nodes, &inv.vms)))
    })?;
    let (cluster_info, upgrading) = cluster_part(info.shown_name().to_string(), info.id, &nodes);
    let summary = FleetSummary {
        cluster: cluster_info,
        revision,
        inventory_etag,
        nodes: node_tiles(&nodes, &observers, &snap, &loads(state), &alerts),
        vms: vm_counts(&snap),
        alerts: alert_counts(&alerts),
        capacity,
        ha,
        upgrading,
        generated_at: now_ms(),
    };
    Ok((summary, rows))
}

/// `If-None-Match`가 `etag`를 담았는지(`*`·약한 표시 `W/` 받음)
fn not_modified(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().trim_start_matches("W/").trim_matches('"'))
        .any(|t| t == "*" || t == etag)
}

/// 조밀한 인벤토리: 노드·네트워크·풀·VM 줄(노드·네트워크·풀 다음 VM, 종류 안에서는 이름 순 — 이름·폴더 경로·레이블·상태·
/// 노드·IP·MAC·크기·종류). 볼 수 없는 VM·네트워크·풀은 빠진다. 20,000줄·8 MiB를 넘으면 뒤를 자르고 `truncated`.
/// 응답 머리 `ETag`(요약의 `inventory_etag`)를 `If-None-Match`로 주면 바뀌지 않았을 때 304(본문 없음). 루트 `cluster.read`.
#[utoipa::path(get, path = "/fleet/inventory", tag = "fleet",
    params(("If-None-Match" = Option<String>, Header, description = "an earlier ETag; 304 when unchanged")),
    responses(
        (status = 200, body = FleetInventory, headers(("ETag" = String, description = "inventory version"))),
        (status = 304, description = "unchanged since the given ETag"),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn fleet_inventory(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let index = state.authz.index(Subject::from(&principal))?;
    let snap = state.inventory.snapshot().await?;
    let inv = inventory::fleet_inventory(&snap, &index);
    let etag = HeaderValue::from_str(&format!("\"{}\"", inv.etag))
        .map_err(|e| ApiError::internal(e.to_string()))?;
    if not_modified(&headers, &inv.etag) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response());
    }
    if accepts_gzip(&headers) {
        let body = serde_json::to_vec(&inv).map_err(ApiError::internal)?;
        let gz = gzip(&body).map_err(ApiError::internal)?;
        return Ok((
            [
                (header::ETAG, etag),
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                ),
                (header::CONTENT_ENCODING, HeaderValue::from_static("gzip")),
                (header::VARY, HeaderValue::from_static("accept-encoding")),
            ],
            gz,
        )
            .into_response());
    }
    Ok((
        [
            (header::ETAG, etag),
            (header::VARY, HeaderValue::from_static("accept-encoding")),
        ],
        Json(inv),
    )
        .into_response())
}

/// `Accept-Encoding`이 gzip을 받는지(`q=0`이면 아님)
fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|t| {
            let mut parts = t.split(';').map(str::trim);
            let name = parts.next().unwrap_or("");
            let zero = parts.any(|p| {
                p.strip_prefix("q=")
                    .and_then(|q| q.parse::<f32>().ok())
                    .is_some_and(|q| q == 0.0)
            });
            (name.eq_ignore_ascii_case("gzip") || name == "*") && !zero
        })
}

fn gzip(data: &[u8]) -> std::io::Result<Vec<u8>> {
    use std::io::Write;
    let mut enc = flate2::write::GzEncoder::new(
        Vec::with_capacity(data.len() / 4),
        flate2::Compression::fast(),
    );
    enc.write_all(data)?;
    enc.finish()
}

// ---- 허브 쪽(계획 90-2) ----

/// 리더의 `ReadFleet`을 기다리는 시간
const READ_FLEET_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

fn fleet_unavailable(why: impl std::fmt::Display) -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "fleet_unavailable",
        format!("cannot read the fleet cache from the leader: {why}"),
    )
}

/// 원격 몫: 리더면 캐시에서, 아니면 리더에 `ReadFleet`(5초 캐시). 못 읽으면 503 `fleet_unavailable`.
async fn remote_part(
    state: &AppState,
    remotes: &[orbivisor_types::remote::Remote],
    req: ReadFleetRequest,
) -> Result<ReadFleetReply, ApiError> {
    let cluster = &state.cluster;
    let members = cluster.members();
    if members.leader == Some(cluster.id()) {
        return state
            .fleet
            .read(remotes, &req)
            .map_err(ApiError::bad_request);
    }
    let key = serde_json::to_string(&req).map_err(ApiError::internal)?;
    if let Some(reply) = state.fleet.cached_read(&key) {
        return Ok(reply);
    }
    let leader = members
        .leader
        .ok_or_else(|| fleet_unavailable("no leader"))?;
    let addr = members
        .addr(leader)
        .ok_or_else(|| fleet_unavailable("the leader has no address"))?;
    let peers = state
        .peers
        .as_ref()
        .ok_or_else(|| fleet_unavailable("no node-to-node connection"))?;
    let reply = match tokio::time::timeout(
        READ_FLEET_TIMEOUT,
        peers.read_fleet(leader, addr, req, READ_FLEET_TIMEOUT),
    )
    .await
    {
        Ok(Ok(Some(reply))) => reply,
        Ok(Ok(None)) => {
            return Err(fleet_unavailable(
                "the leader does not keep the fleet cache",
            ));
        }
        Ok(Err(status)) => return Err(fleet_unavailable(status.message())),
        Err(_) => return Err(fleet_unavailable("timed out")),
    };
    state.fleet.remember_read(key, reply.clone());
    Ok(reply)
}

/// 허브 자신의 클러스터 칸(늘 `fresh`)
fn local_cluster(summary: FleetSummary, rows: usize) -> FleetCluster {
    let at = summary.generated_at;
    FleetCluster {
        name: summary.cluster.name.clone(),
        remote: None,
        state: FleetFreshness::Fresh,
        summary: Some(summary),
        fetched_at: Some(at),
        inventory_at: Some(at),
        inventory_rows: rows as u64,
        inventory_truncated: false,
        error: None,
    }
}

/// 허브 자신과 원격 클러스터들(허브 자신이 먼저, 그다음 원격 이름 순)의 요약과 신선함(`fresh`·`stale`·`unreachable`·
/// `limited`·`unauthorized`). 원격 값은 리더가 15초마다 모은 캐시다. 루트 `cluster.read`, 모든 노드가 `fleet-view`를 알릴 때만.
#[utoipa::path(get, path = "/fleet", tag = "fleet",
    responses((status = 200, body = FleetOverview), (status = "4XX", body = crate::error::ErrorBody),
              (status = 503, body = crate::error::ErrorBody)))]
pub async fn fleet_overview(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<FleetOverview>, ApiError> {
    crate::cluster::require_feature(&state.cluster, FLEET_VIEW)?;
    let (summary, rows) = local_summary(&state, &principal).await?;
    let mut clusters = vec![local_cluster(summary, rows.len())];
    let remotes = state.cluster.list::<RemoteSpec>()?.1;
    if !remotes.is_empty() {
        match remote_part(&state, &remotes, ReadFleetRequest::Overview).await? {
            ReadFleetReply::Overview(r) => clusters.extend(r),
            _ => return Err(fleet_unavailable("the leader answered another read")),
        }
    }
    Ok(Json(FleetOverview {
        clusters,
        generated_at: now_ms(),
    }))
}

/// `GET /fleet/clusters/{cluster}`의 쿼리
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FleetPageQuery {
    /// 이 종류의 줄만(`vm`·`node`·`network`·`pool`)
    kind: Option<String>,
    /// 건너뛸 줄 수(기본 0)
    offset: Option<usize>,
    /// 줄 수(기본 200, 최대 1,000)
    limit: Option<usize>,
}

/// 클러스터 하나(원격 이름, 허브 자신은 그 클러스터 이름)의 요약·신선함과 인벤토리 쪽(종류로 거른 뒤 `offset`부터 `limit`줄).
/// 없는 이름은 404, 모르는 종류는 400. 루트 `cluster.read`.
#[utoipa::path(get, path = "/fleet/clusters/{cluster}", tag = "fleet",
    params(("cluster" = String, Path, description = "remote name, or this cluster's name"), FleetPageQuery),
    responses((status = 200, body = FleetClusterPage), (status = "4XX", body = crate::error::ErrorBody),
              (status = 503, body = crate::error::ErrorBody)))]
pub async fn fleet_cluster(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Query(q): Query<FleetPageQuery>,
) -> Result<Json<FleetClusterPage>, ApiError> {
    crate::cluster::require_feature(&state.cluster, FLEET_VIEW)?;
    let kind = q.kind.as_deref().filter(|k| !k.is_empty());
    let parsed = kind
        .map(crate::fleet_search::parse_kind)
        .transpose()
        .map_err(ApiError::bad_request)?;
    let offset = q.offset.unwrap_or(0);
    let limit = q
        .limit
        .unwrap_or(crate::fleet_search::DEFAULT_LIMIT)
        .clamp(1, crate::fleet_search::MAX_LIMIT);
    let remotes = state.cluster.list::<RemoteSpec>()?.1;
    if remotes.iter().any(|r| r.name == key) {
        let req = ReadFleetRequest::Cluster {
            remote: key.clone(),
            kind: kind.map(str::to_string),
            offset,
            limit,
        };
        return match remote_part(&state, &remotes, req).await? {
            ReadFleetReply::Cluster(Some(page)) => Ok(Json(*page)),
            ReadFleetReply::Cluster(None) => Err(ApiError::not_found(format!(
                "no cluster {key:?} in the fleet"
            ))),
            _ => Err(fleet_unavailable("the leader answered another read")),
        };
    }
    let info = crate::cluster::cluster_info(&state)?;
    if key != info.shown_name() {
        return Err(ApiError::not_found(format!(
            "no cluster {key:?} in the fleet"
        )));
    }
    let (summary, rows) = local_summary(&state, &principal).await?;
    let n = rows.len();
    Ok(Json(crate::fleet_collector::page_of(
        local_cluster(summary, n),
        &rows,
        parsed,
        offset,
        limit,
    )))
}

/// 모든 클러스터(허브 자신 + 원격 캐시)의 VM·노드·네트워크·풀 찾기. `q`: 낱말(이름 부분·대소문자 무시), `ip:`·`mac:`·`id:`
/// (앞부분), `label:<열쇠>[=<값>]` — 여럿은 AND. 순서는 (맞음 정도, 클러스터, 이름), 같은 VM id가 두 클러스터에 보이면(옮기는
/// 중) 한 줄. 신선하지 않거나 잘린 원격은 `incomplete`. 루트 `cluster.read`(허브 자신의 줄은 볼 수 있는 것만).
#[utoipa::path(get, path = "/fleet/search", tag = "fleet",
    params(
        ("q" = Option<String>, Query, description = "words (name part), ip:, mac:, id: prefixes, label:key[=value]; all must match"),
        ("kind" = Option<String>, Query, description = "vm, node, network or pool"),
        ("cluster" = Option<String>, Query, description = "remote name, or this cluster's name"),
        ("state" = Option<String>, Query, description = "row state"),
        ("limit" = Option<usize>, Query, description = "default 200, at most 1000")),
    responses((status = 200, body = FleetSearchResult), (status = "4XX", body = crate::error::ErrorBody),
              (status = 503, body = crate::error::ErrorBody)))]
pub async fn fleet_search(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(p): Query<FleetSearchParams>,
) -> Result<Json<FleetSearchResult>, ApiError> {
    crate::cluster::require_feature(&state.cluster, FLEET_VIEW)?;
    let q = crate::fleet_search::parse(&p).map_err(ApiError::bad_request)?;
    let info = crate::cluster::cluster_info(&state)?;
    let mut hits = Vec::new();
    if q.wants_cluster(info.shown_name()) {
        let index = state.authz.index(Subject::from(&principal))?;
        let snap = state.inventory.snapshot().await?;
        let inv = crate::fleet_search::Indexed::new(inventory::fleet_rows(&snap, &index));
        let me = FleetHitCluster {
            name: info.shown_name().to_string(),
            remote: None,
            state: FleetFreshness::Fresh,
        };
        let mut local = Vec::new();
        crate::fleet_search::collect(&q, &me, &inv, &mut local);
        hits.extend(local.into_iter().map(|(_, h)| h));
    }
    let remotes = state.cluster.list::<RemoteSpec>()?.1;
    let mut incomplete = Vec::new();
    let mut truncated = false;
    if remotes.iter().any(|r| q.wants_cluster(&r.name)) {
        match remote_part(&state, &remotes, ReadFleetRequest::Search(p)).await? {
            ReadFleetReply::Search(r) => {
                hits.extend(r.items);
                incomplete = r.incomplete;
                truncated = r.truncated;
            }
            _ => return Err(fleet_unavailable("the leader answered another read")),
        }
    }
    let (items, cut) = crate::fleet_search::finish(&q, hits);
    Ok(Json(FleetSearchResult {
        items,
        incomplete,
        truncated: truncated || cut,
    }))
}

/// 끝난 옮기기를 보여 주는 기간(설계 §11 — 30일)
const MOVES_KEEP_MS: u64 = 30 * 24 * 3600 * 1000;

/// 옮기기 단계·예약 단계의 글(`kebab-case` 직렬화 그대로)
fn state_name(value: impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// 이 클러스터에 들고 나는 클러스터 사이 옮기기(설계 §11): 진행 중(보내는 VM의 `fleet_move`, 받는 VM의 `incoming`)과
/// 지난 30일에 끝난 보내기 Task(`vm-fleet-migrate`·`vm-fleet-move`). 볼 수 있는 VM의 줄만(VM이 없어진 끝난 줄은 루트를
/// 모두 보는 주체만). 진행 중이 먼저, 그 안에서 최근이 먼저.
#[utoipa::path(get, path = "/fleet/moves", tag = "fleet",
    responses((status = 200, body = Vec<orbivisor_types::fleet_move::FleetMoveRow>),
              (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn fleet_moves(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<Vec<orbivisor_types::fleet_move::FleetMoveRow>>, ApiError> {
    use orbivisor_types::authz::Privilege;
    use orbivisor_types::authz_eval::AuthzTarget;
    use orbivisor_types::fleet_move::{FleetMoveDirection, FleetMoveRow};
    use orbivisor_types::task::{TaskOp, TaskSpec, TaskState};
    use orbivisor_types::vm::VmSpec;
    let cluster = &state.cluster;
    let index = state.authz.index(Subject::from(&principal))?;
    let sees = |vm: &Vm| {
        index.is_all()
            || index
                .get(&AuthzTarget::Object {
                    kind: Kind::Vm,
                    id: vm.id,
                    folder: vm.spec.folder,
                })
                .contains(Privilege::SystemRead)
    };
    let (_, vms) = cluster.list::<VmSpec>()?;
    let (_, tasks) = cluster.list::<TaskSpec>()?;
    let (_, remotes) = cluster.list::<RemoteSpec>()?;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let mut rows = Vec::new();
    let mut live = std::collections::HashSet::new();
    for vm in vms.iter().filter(|vm| sees(vm)) {
        if let Some(m) = &vm.status.fleet_move {
            live.insert(m.task);
            let progress = tasks
                .iter()
                .find(|t| t.id == m.task)
                .and_then(|t| t.status.progress.clone());
            rows.push(FleetMoveRow {
                vm: vm.id,
                name: vm.name.clone(),
                direction: FleetMoveDirection::Out,
                peer: m.cluster.clone(),
                task: m.task,
                state: state_name(m.state),
                stage: progress.as_ref().map(|p| p.stage.clone()),
                done_bytes: progress.as_ref().map_or(0, |p| p.done_bytes),
                total_bytes: progress.as_ref().map_or(0, |p| p.total_bytes),
                started_at: m.started_at,
                finished_at: None,
                error: None,
            });
        }
        if let Some(i) = &vm.status.incoming {
            rows.push(FleetMoveRow {
                vm: vm.id,
                name: vm.name.clone(),
                direction: FleetMoveDirection::In,
                peer: i.from.cluster.clone(),
                task: i.from.task,
                state: state_name(i.state),
                stage: None,
                done_bytes: 0,
                total_bytes: 0,
                started_at: 0,
                finished_at: None,
                error: None,
            });
        }
    }
    for t in &tasks {
        let remote = match &t.spec.op {
            TaskOp::VmFleetMigrate { remote, .. } | TaskOp::VmFleetMove { remote, .. } => *remote,
            _ => continue,
        };
        let finished = t.status.finished_at.unwrap_or(0);
        if live.contains(&t.id)
            || !t.status.state.is_finished()
            || finished + MOVES_KEEP_MS < now_ms
        {
            continue;
        }
        match vms.iter().find(|vm| vm.id == t.spec.target) {
            Some(vm) if !sees(vm) => continue,
            None if !index.is_all() => continue,
            _ => {}
        }
        rows.push(FleetMoveRow {
            vm: t.spec.target,
            name: t
                .labels
                .get(crate::tasks::TARGET_NAME)
                .cloned()
                .unwrap_or_default(),
            direction: FleetMoveDirection::Out,
            peer: remotes
                .iter()
                .find(|r| r.id == remote)
                .map(|r| {
                    r.status
                        .cluster_name
                        .clone()
                        .unwrap_or_else(|| r.name.clone())
                })
                .unwrap_or_default(),
            task: t.id,
            state: if t.status.state == TaskState::Succeeded {
                "succeeded".into()
            } else {
                "failed".into()
            },
            stage: None,
            done_bytes: 0,
            total_bytes: 0,
            started_at: t.status.started_at.unwrap_or(0) / 1000,
            finished_at: Some(finished / 1000),
            error: t.status.error.clone(),
        });
    }
    rows.sort_by_key(|r| {
        (
            r.finished_at.is_some(),
            std::cmp::Reverse(r.finished_at.unwrap_or(r.started_at)),
        )
    });
    Ok(Json(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_encoding_forms() {
        let h = |v: &str| {
            let mut m = HeaderMap::new();
            m.insert(header::ACCEPT_ENCODING, HeaderValue::from_str(v).unwrap());
            m
        };
        assert!(accepts_gzip(&h("gzip")));
        assert!(accepts_gzip(&h("br, GZIP;q=0.5")));
        assert!(accepts_gzip(&h("*")));
        assert!(!accepts_gzip(&h("gzip;q=0")));
        assert!(!accepts_gzip(&h("br, deflate")));
        assert!(!accepts_gzip(&HeaderMap::new()));
        let data = br#"{"rows":[]}"#.repeat(100);
        let gz = gzip(&data).unwrap();
        assert!(gz.len() < data.len());
        assert_eq!(crate::remote_client::gunzip(&gz, data.len()).unwrap(), data);
    }

    #[test]
    fn if_none_match_forms() {
        let h = |v: &str| {
            let mut m = HeaderMap::new();
            m.insert(header::IF_NONE_MATCH, HeaderValue::from_str(v).unwrap());
            m
        };
        assert!(not_modified(&h("\"v1-ab\""), "v1-ab"));
        assert!(not_modified(&h("W/\"x\", \"v1-ab\""), "v1-ab"));
        assert!(not_modified(&h("*"), "v1-ab"));
        assert!(!not_modified(&h("\"v1-cd\""), "v1-ab"));
        assert!(!not_modified(&HeaderMap::new(), "v1-ab"));
    }
}
