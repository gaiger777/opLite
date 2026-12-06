//! 여러 클러스터 한 화면(계획 90 설계 §5.1)의 회원 쪽 끝점: `GET /fleet/summary`(작은 요약)와 `GET /fleet/inventory`
//! (조밀한 줄, `ETag`·`If-None-Match` → 304). 둘 다 이 노드의 로컬 상태로 셈하고(리더에 묻지 않음) 루트 `cluster.read`가
//! 필요하다(경로표). 인벤토리는 목록 API처럼 볼 수 없는 VM·네트워크·풀을 뺀다 — 원격 관리자가 폴더 범위 토큰을 주면 허브는
//! 그 폴더만 본다. 기능 `fleet-view`는 이 노드가 알면 답한다(섞인 판에서도 — 로컬 셈).
//!
//! 요약의 셈: 노드 칸은 Node 상태(+ 리더면 리스에 실린 부하 요약 — 리더가 아니면 CPU·사용 메모리가 빔), VM 수는 인벤토리
//! 메모리 표, 경보는 Raft의 리더 경보와 이 노드의 노드 경보(`firing`만), 용량 합·HA는 `GET /capacity`와 같은 셈을 리비전마다
//! 한 번(대시보드 캐시).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::types::NodeId;
use orbivisor_types::alert::{AlertRuleSpec, AlertState, AlertSubject, Severity, SubjectKind};
use orbivisor_types::capacity::{self, Capacity};
use orbivisor_types::fleet::{
    FLEET_PROTOCOL, FleetAlertCounts, FleetCapacity, FleetClusterInfo, FleetHa, FleetHaState,
    FleetInventory, FleetNodeAlerts, FleetNodeRole, FleetNodeTile, FleetSummary, FleetVmCounts,
};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::resource::Kind;
use orbivisor_types::storage::{StoragePoolSpec, VolumeSpec};
use orbivisor_types::version;
use orbivisor_types::vm::{Vm, VmPhase};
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
    let cluster = &state.cluster;
    let info = crate::cluster::cluster_info(&state)?;
    let revision = cluster.revision();
    let nodes = cluster.list::<NodeSpec>()?.1;
    let index = state.authz.index(Subject::from(&principal))?;
    let snap = state.inventory.snapshot().await?;
    let inventory_etag = inventory::rows_etag(&inventory::fleet_rows(&snap, &index));
    let alerts = firing(&state)?;
    let observers: Vec<Uuid> = cluster.members().observers.keys().map(|n| n.0).collect();
    let (capacity, ha) = state.dashboard.fleet.get_or(revision, || {
        let inv = crate::overcommit_api::limits_inventory(cluster)?;
        let volumes = cluster.list::<VolumeSpec>()?.1;
        let pools = cluster.list::<StoragePoolSpec>()?.1;
        let cap = capacity::build(&inv.nodes, &inv.vms, &volumes, &pools, &[]);
        Ok::<_, ApiError>((capacity_part(&cap), ha_part(&inv.nodes, &inv.vms)))
    })?;
    let (cluster_info, upgrading) = cluster_part(info.name, info.id, &nodes);
    Ok(Json(FleetSummary {
        cluster: cluster_info,
        revision,
        inventory_etag,
        nodes: node_tiles(&nodes, &observers, &snap, &loads(&state), &alerts),
        vms: vm_counts(&snap),
        alerts: alert_counts(&alerts),
        capacity,
        ha,
        upgrading,
        generated_at: now_ms(),
    }))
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
    Ok(([(header::ETAG, etag)], Json(inv)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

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
