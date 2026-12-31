//! 랜섬웨어 자동 대응(계획 203). VM을 돌리는 노드가 신호를 모아 사건을 열고 막은 VM을 맞춘다([`watch`]). 리더가 대응한다([`respond`]).
//! 여기는 정책과 사건의 API다.
//!
//! 권한: 정책은 루트 `cluster.read`·`cluster.admin`, 사건과 상태 읽기는 그 VM을 볼 수 있는 사람, 막기·풀기·닫기는 루트 `backup.lock`
//! (의심 백업의 오탐 표시와 같은 힘 — 보호를 거두는 일이다).

mod respond;
mod watch;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::node::RANSOMWARE_GUARD;
use orbivisor_types::ransomware::writes::{DecoyWatch, WatchRecord, WriteWatch};
use orbivisor_types::ransomware::{
    self as types, Closed, ContainState, IncidentEventKind, RansomwareIncident,
    RansomwareIncidentSpec, RansomwareIncidentStatus, RansomwarePolicy, RansomwarePolicySpec,
    RansomwarePolicyStatus, policy_for,
};
use orbivisor_types::recovery_check::is_test_vm;
use orbivisor_types::resource::Resource;
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::backups::now;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{CreateRequest, List, UpdateRequest, check_name, if_match, lookup, visible};
use crate::state::AppState;

pub use respond::{RansomwareResponder, RansomwareResponderConfig};
pub use watch::{RansomwareWatch, RansomwareWatchConfig, WriteWatchBook};

const MAX_NOTE_CHARS: usize = 500;
/// 오탐으로 닫으면 보호 스냅샷을 이만큼 뒤에 지운다(초).
const FALSE_ALARM_SNAPSHOT_SECS: u64 = 86_400;

type Policy = Resource<RansomwarePolicySpec, RansomwarePolicyStatus>;
type Incident = Resource<RansomwareIncidentSpec, RansomwareIncidentStatus>;

/// 열린 사건이 있는 VM들과 의심이 시작된 시각. 그 앞의 복구 지점은 지우지 않는다.
pub(crate) fn held(cluster: &Cluster) -> Result<BTreeMap<Uuid, u64>, ClusterError> {
    Ok(types::held(&cluster.list::<RansomwareIncidentSpec>()?.1))
}

/// VM `vm`의 열린 사건이 있으면, 이 시각 뒤의 복구 지점은 믿지 않는다.
pub(crate) fn distrust_after(cluster: &Cluster, vm: Uuid) -> Result<Option<u64>, ClusterError> {
    let (_, incidents) = cluster.list::<RansomwareIncidentSpec>()?;
    Ok(types::distrust_after(&incidents, vm))
}

/// 랜섬웨어 대응이 막은 VM이면 409 `vm_contained`. 복제하거나 다른 클러스터로 옮긴 VM에는 막은 것이 따라가지 않는다.
pub(crate) fn refuse_contained(cluster: &Cluster, vm: &Vm, what: &str) -> Result<(), ApiError> {
    let (_, incidents) = cluster.list::<RansomwareIncidentSpec>()?;
    if types::restraint(&incidents, vm.id) == types::Restraint::default() {
        return Ok(());
    }
    Err(ApiError::conflict(
        "vm_contained",
        format!(
            "VM {:?} is contained by the ransomware response; release it before {what}",
            vm.name
        ),
    ))
}

// ---- 정책 ----

fn check_spec(state: &AppState, spec: &RansomwarePolicySpec) -> Result<(), ApiError> {
    require_feature(&state.cluster, RANSOMWARE_GUARD)?;
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))
}

#[utoipa::path(post, path = "/ransomware-policies", tag = "backups",
    request_body = CreateRequest<RansomwarePolicySpec>,
    responses((status = 201, body = Resource<RansomwarePolicySpec, RansomwarePolicyStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_ransomware_policy(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Json(req): Json<CreateRequest<RansomwarePolicySpec>>,
) -> Result<(StatusCode, Json<Policy>), ApiError> {
    check_name(&req.name)?;
    check_spec(&state, &req.spec)?;
    let mut policy: RansomwarePolicy = Resource::new(req.name, req.spec);
    policy.labels = req.labels;
    policy.revision = state.cluster.create(&policy).await?;
    audit.detail(format!("ransomware-policy create {}", policy.name));
    Ok((StatusCode::CREATED, Json(policy)))
}

/// 이름 차례. VM 하나에 여럿이 맞으면 켜진 것 가운데 첫째가 지킨다.
#[utoipa::path(get, path = "/ransomware-policies", tag = "backups",
    responses((status = 200, body = List<Resource<RansomwarePolicySpec, RansomwarePolicyStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_ransomware_policies(
    State(state): State<Arc<AppState>>,
) -> Result<Json<List<Policy>>, ApiError> {
    let (revision, mut items) = state.cluster.list::<RansomwarePolicySpec>()?;
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(List { revision, items }))
}

#[utoipa::path(get, path = "/ransomware-policies/{key}", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<RansomwarePolicySpec, RansomwarePolicyStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_ransomware_policy(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<Policy>, ApiError> {
    Ok(Json(lookup::<RansomwarePolicySpec>(&state.cluster, &key)?))
}

/// 스펙 전체를 바꾼다. 이미 막은 VM은 그대로다. 사건에서 풀거나 닫는다.
#[utoipa::path(put, path = "/ransomware-policies/{key}", tag = "backups",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = UpdateRequest<RansomwarePolicySpec>,
    responses((status = 200, body = Resource<RansomwarePolicySpec, RansomwarePolicyStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn update_ransomware_policy(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateRequest<RansomwarePolicySpec>>,
) -> Result<Json<Policy>, ApiError> {
    let policy = lookup::<RansomwarePolicySpec>(&state.cluster, &key)?;
    check_spec(&state, &req.spec)?;
    state
        .cluster
        .update_spec(policy.id, if_match(&headers)?, req.labels, &req.spec)
        .await?;
    audit.detail(format!("ransomware-policy update {}", policy.name));
    let id = policy.id.to_string();
    Ok(Json(lookup::<RansomwarePolicySpec>(&state.cluster, &id)?))
}

/// 정책을 지운다. 그 정책이 연 사건과 막은 VM은 남는다.
#[utoipa::path(delete, path = "/ransomware-policies/{key}", tag = "backups",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_ransomware_policy(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let policy = lookup::<RansomwarePolicySpec>(&state.cluster, &key)?;
    state
        .cluster
        .delete::<RansomwarePolicySpec>(policy.id, if_match(&headers)?)
        .await?;
    audit.detail(format!("ransomware-policy delete {}", policy.name));
    Ok(StatusCode::NO_CONTENT)
}

// ---- VM마다의 상태 ----

/// VM 하나를 지금 어떻게 지켜보는가
#[derive(Debug, Serialize, ToSchema)]
pub struct WatchedVm {
    pub vm: Uuid,
    pub name: String,
    /// 이 VM을 지키는 정책
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub policy: Option<String>,
    /// 지켜보지 않는 까닭. 지켜보고 있으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub gap: Option<WatchGap>,
    /// 디스크 쓰기의 판정
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub writes: Option<WriteWatch>,
    /// 미끼 파일. 정책이 쓰지 않으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub decoys: Option<DecoyWatch>,
    /// 마지막으로 본 시각(유닉스 초)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub seen_at: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum WatchGap {
    /// 켜진 정책 가운데 맞는 것이 없음
    NoPolicy,
    /// 컨테이너는 디스크에 쓰는 길이 달라 지켜보지 않음
    Container,
    /// FT가 켜진 VM은 쓰기를 표본으로 읽을 수 없음
    FaultTolerant,
    NotRunning,
    /// 막 켜졌거나 정책을 막 만들어 아직 보지 못함
    Starting,
    /// VM을 돌리는 노드가 답하지 않음
    NodeUnreachable,
}

/// `answered`는 상태를 알려 준 노드들이다.
fn watched(
    vm: &Vm,
    policies: &[RansomwarePolicy],
    record: Option<WatchRecord>,
    answered: &BTreeSet<Uuid>,
) -> WatchedVm {
    let policy = policy_for(policies, vm);
    let gap = match (policy, vm.status.node) {
        _ if vm.spec.container.is_some() => Some(WatchGap::Container),
        (None, _) => Some(WatchGap::NoPolicy),
        _ if vm.status.phase != VmPhase::Running => Some(WatchGap::NotRunning),
        (_, Some(node)) if !answered.contains(&node) => Some(WatchGap::NodeUnreachable),
        _ if vm.spec.ft.is_some() => Some(WatchGap::FaultTolerant),
        _ if record.is_none() => Some(WatchGap::Starting),
        _ => None,
    };
    let record = record.filter(|_| policy.is_some());
    WatchedVm {
        vm: vm.id,
        name: vm.name.clone(),
        policy: policy.map(|p| p.name.clone()),
        gap,
        writes: (record.as_ref()).filter(|_| gap.is_none()).map(|r| r.watch),
        seen_at: record.as_ref().map(|r| r.at),
        decoys: record.and_then(|r| r.decoys),
    }
}

/// 볼 수 있는 VM마다 지켜보는 상태(이름 차례). 노드들에 그때 묻는다.
#[utoipa::path(get, path = "/ransomware-watch", tag = "backups",
    responses((status = 200, body = [WatchedVm]), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_ransomware_watch(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<Vec<WatchedVm>>, ApiError> {
    let cluster = &state.cluster;
    let (_, vms) = cluster.list::<VmSpec>()?;
    let mut vms = visible(&state, &principal, vms)?;
    vms.retain(|vm| !vm.spec.template && !is_test_vm(&vm.labels));
    vms.sort_by(|a, b| a.name.cmp(&b.name));
    let (_, policies) = cluster.list::<RansomwarePolicySpec>()?;
    let me = cluster.id().0;
    let mut records: HashMap<(Uuid, Uuid), WatchRecord> = HashMap::new();
    let mut answered = BTreeSet::from([me]);
    let mine = state.write_watch.as_ref().map(|b| (me, b.records()));
    let others = watch::ask_others(&state, vms.iter().map(|vm| vm.id).collect()).await?;
    for (node, found) in mine.into_iter().chain(others) {
        answered.insert(node);
        records.extend(found.into_iter().map(|r| ((node, r.vm), r)));
    }
    let of = |vm: &Vm| records.get(&(vm.status.node?, vm.id)).cloned();
    let items = vms
        .iter()
        .map(|vm| watched(vm, &policies, of(vm), &answered));
    Ok(Json(items.collect()))
}

// ---- 사건 ----

/// 사건의 상태를 `edit`으로 바꿔 쓴다(그사이 노드나 리더가 썼으면 다시 읽어).
async fn mark(
    cluster: &Cluster,
    key: &str,
    edit: impl Fn(&RansomwareIncident) -> Result<RansomwareIncidentStatus, ApiError>,
) -> Result<RansomwareIncident, ApiError> {
    for _ in 0..10 {
        let incident = lookup::<RansomwareIncidentSpec>(cluster, key)?;
        if !incident.status.is_open() {
            return Err(ApiError::conflict(
                "incident_closed",
                format!("ransomware incident {:?} is already closed", incident.name),
            ));
        }
        let status = edit(&incident)?;
        match cluster
            .update_status_checked::<RansomwareIncidentSpec>(
                incident.id,
                incident.revision,
                &status,
            )
            .await
        {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => return lookup::<RansomwareIncidentSpec>(cluster, &incident.id.to_string()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the ransomware incident kept changing; try again",
    ))
}

/// `POST /ransomware-incidents/{key}/actions/contain` 본문
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ContainRansomware {
    /// 모든 NIC의 링크를 내린다.
    #[serde(default)]
    #[schema(default)]
    pub isolate: bool,
    /// 디스크 쓰기를 초당 1 MiB로 늦춘다.
    #[serde(default)]
    #[schema(default)]
    pub limit_writes: bool,
}

/// 사건의 VM을 막는다. 확인을 기다리던 것을 승인하거나, 정책이 막지 않은 VM을 손으로 막거나, 막은 것을 바꾼다. 둘 다 거짓이면 400.
#[utoipa::path(post, path = "/ransomware-incidents/{key}/actions/contain", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    request_body = ContainRansomware,
    responses((status = 200, body = Resource<RansomwareIncidentSpec, RansomwareIncidentStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn contain_ransomware_incident(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<ContainRansomware>,
) -> Result<Json<Incident>, ApiError> {
    if !req.isolate && !req.limit_writes {
        return Err(ApiError::bad_request("give isolate or limit_writes"));
    }
    // 풀기와 닫기는 옛 노드가 섞여 있어도 된다. 막은 VM이 풀리지 않게 되지 않도록.
    require_feature(&state.cluster, RANSOMWARE_GUARD)?;
    let what = respond::actions(req.isolate, req.limit_writes);
    let incident = mark(&state.cluster, &key, |i| {
        let mut status = i.status.clone();
        let mut on = respond::contain(ContainState::On, req.isolate, req.limit_writes, now());
        let by = Some(principal.name.clone());
        on.by = by.clone();
        status.containment = Some(on);
        status.note(now(), IncidentEventKind::Contained, by, what.into());
        Ok(status)
    })
    .await?;
    let vm = &incident.spec.vm_name;
    audit.detail(format!("ransomware contain VM {vm}: {what}"));
    Ok(Json(incident))
}

/// 막은 VM을 풀거나, 확인을 기다리는 것을 막지 않기로 한다. 이 사건은 다시 스스로 막지 않는다. 막은 것이 없으면 409 `not_contained`.
#[utoipa::path(post, path = "/ransomware-incidents/{key}/actions/release", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<RansomwareIncidentSpec, RansomwareIncidentStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn release_ransomware_incident(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<Incident>, ApiError> {
    let incident = mark(&state.cluster, &key, |i| {
        let mut status = i.status.clone();
        let Some(c) = (status.containment.as_mut()).filter(|c| c.state != ContainState::Released)
        else {
            return Err(ApiError::conflict(
                "not_contained",
                format!("VM {:?} is not contained", i.spec.vm_name),
            ));
        };
        c.state = ContainState::Released;
        c.error = None;
        let by = Some(principal.name.clone());
        status.note(now(), IncidentEventKind::Released, by, String::new());
        Ok(status)
    })
    .await?;
    audit.detail(format!("ransomware release VM {}", incident.spec.vm_name));
    Ok(Json(incident))
}

/// `POST /ransomware-incidents/{key}/actions/close` 본문
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CloseRansomwareIncident {
    /// 오탐. 이 VM의 같은 양의 쓰기를 30일 동안 봐주고, 보호 스냅샷은 하루 뒤에 지운다.
    pub false_alarm: bool,
    /// 500자까지
    #[serde(default)]
    #[schema(default)]
    pub note: String,
}

/// 사건을 닫는다. 막은 것이 풀리고, 붙잡던 복구 지점이 다시 보존 규칙을 따른다. 백업의 자동 잠금은 끝날 때까지 남는다.
#[utoipa::path(post, path = "/ransomware-incidents/{key}/actions/close", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    request_body = CloseRansomwareIncident,
    responses((status = 200, body = Resource<RansomwareIncidentSpec, RansomwareIncidentStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn close_ransomware_incident(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<CloseRansomwareIncident>,
) -> Result<Json<Incident>, ApiError> {
    if req.note.chars().count() > MAX_NOTE_CHARS {
        return Err(ApiError::bad_request(format!(
            "note must be at most {MAX_NOTE_CHARS} characters"
        )));
    }
    let incident = mark(&state.cluster, &key, |i| {
        let mut status = i.status.clone();
        status.closed = Some(Closed {
            at: now(),
            by: principal.name.clone(),
            false_alarm: req.false_alarm,
            note: req.note.clone(),
        });
        let by = Some(principal.name.clone());
        status.note(now(), IncidentEventKind::Closed, by, req.note.clone());
        Ok(status)
    })
    .await?;
    audit.detail(format!(
        "ransomware close {} (VM {}, false alarm: {})",
        incident.name, incident.spec.vm_name, req.false_alarm
    ));
    if req.false_alarm {
        let name = respond::snapshot_name(&incident);
        let (_, snapshots) = state.cluster.list::<SnapshotSpec>()?;
        let made =
            (snapshots.iter()).find(|s| s.spec.vm == incident.spec.vm && s.spec.name == name);
        if let Some(s) = made
            && let Err(e) =
                crate::schedule::delete_later(&state.cluster, s.id, FALSE_ALARM_SNAPSHOT_SECS).await
        {
            tracing::warn!(vm = %incident.spec.vm_name, snapshot = %name, error = %e, "cannot schedule the deletion of a snapshot");
        }
    }
    Ok(Json(incident))
}
