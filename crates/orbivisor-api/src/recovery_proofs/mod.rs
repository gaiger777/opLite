//! 복구 증명(계획 202) API: 백업을 정한 시각마다 켜 보는 일정과 서명한 보고서. 진행은 리더의 [`RecoveryProofScheduler`]가 하고,
//! API는 일정을 쓰고 읽고 회차를 당기기만 한다.
//!
//! 권한: 읽기는 루트 `cluster.read`, 쓰기는 루트 `cluster.admin`(경로표). 회차는 만든 사람이 아니라 클러스터가 하므로 폴더
//! 권한만으로 남의 VM을 켜는 길이 되지 않는다.

mod scheduler;

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::backup_job::VmSelector;
use orbivisor_types::node::RECOVERY_PROOF;
use orbivisor_types::recovery_proof::report::{RecoveryReport, RecoveryReportSpec, SignedReport};
use orbivisor_types::recovery_proof::{
    ProofOutcome, Proven, RecoveryProof, RecoveryProofSpec, RecoveryProofStatus, overdue,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::StoragePoolSpec;
use orbivisor_types::vm::VmSpec;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::backups::now;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::recovery_checks::check_isolated;
use crate::resources::{CreateRequest, List, UpdateRequest, check_name, if_match, lookup};
use crate::state::AppState;

pub use scheduler::{RecoveryProofScheduler, RecoveryProofSchedulerConfig};

type Proof = Resource<RecoveryProofSpec, RecoveryProofStatus>;

/// 스펙과 풀·네트워크를 본다. 시험 VM은 운영 주소로 켜지므로 밖과 닿는 네트워크는 받지 않는다(사람이 부르는 시험과 달리
/// `allow_routed_networks`가 없다). 시험을 만들 때마다 다시 본다.
fn check_spec(state: &AppState, spec: &RecoveryProofSpec) -> Result<(), ApiError> {
    require_feature(&state.cluster, RECOVERY_PROOF)?;
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    if state
        .cluster
        .get_by_name::<StoragePoolSpec>(&spec.pool)?
        .is_none()
    {
        return Err(ApiError::bad_request(format!(
            "storage pool {:?} not found",
            spec.pool
        )));
    }
    check_isolated(state, &spec.networks)
}

/// 일정을 만든다. 리더가 곧 다음 회차의 시각(`status.next_run`)을 적는다.
#[utoipa::path(post, path = "/recovery-proofs", tag = "backups",
    request_body = CreateRequest<RecoveryProofSpec>,
    responses((status = 201, body = Resource<RecoveryProofSpec, RecoveryProofStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_proof(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Json(req): Json<CreateRequest<RecoveryProofSpec>>,
) -> Result<(StatusCode, Json<Proof>), ApiError> {
    check_name(&req.name)?;
    check_spec(&state, &req.spec)?;
    let mut proof: RecoveryProof = Resource::new(req.name, req.spec);
    proof.labels = req.labels;
    proof.revision = state.cluster.create(&proof).await?;
    audit.detail(format!("recovery-proof create {}", proof.name));
    Ok((StatusCode::CREATED, Json(proof)))
}

#[utoipa::path(get, path = "/recovery-proofs", tag = "backups",
    responses((status = 200, body = List<Resource<RecoveryProofSpec, RecoveryProofStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_proofs(
    State(state): State<Arc<AppState>>,
) -> Result<Json<List<Proof>>, ApiError> {
    let (revision, mut items) = state.cluster.list::<RecoveryProofSpec>()?;
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(List { revision, items }))
}

#[utoipa::path(get, path = "/recovery-proofs/{key}", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<RecoveryProofSpec, RecoveryProofStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_proof(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<Proof>, ApiError> {
    Ok(Json(lookup::<RecoveryProofSpec>(&state.cluster, &key)?))
}

/// 상태를 `edit`으로 바꿔 쓴다(그사이 스케줄러가 썼으면 다시 읽어).
async fn mark(
    cluster: &Cluster,
    key: &str,
    edit: impl Fn(&RecoveryProof) -> Result<RecoveryProofStatus, ApiError>,
) -> Result<RecoveryProof, ApiError> {
    for _ in 0..10 {
        let proof = lookup::<RecoveryProofSpec>(cluster, key)?;
        let status = edit(&proof)?;
        match cluster
            .update_status_checked::<RecoveryProofSpec>(proof.id, proof.revision, &status)
            .await
        {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => return lookup::<RecoveryProofSpec>(cluster, &proof.id.to_string()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the recovery proof schedule kept changing; try again",
    ))
}

/// 일정의 스펙 전체를 바꾼다. 끄면 도는 회차는 지금 시험까지만 하고 끝난다. 시각을 바꾸거나 다시 켜면 다음 회차를 지금부터 다시
/// 센다.
#[utoipa::path(put, path = "/recovery-proofs/{key}", tag = "backups",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = UpdateRequest<RecoveryProofSpec>,
    responses((status = 200, body = Resource<RecoveryProofSpec, RecoveryProofStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn update_proof(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateRequest<RecoveryProofSpec>>,
) -> Result<Json<Proof>, ApiError> {
    let proof = lookup::<RecoveryProofSpec>(&state.cluster, &key)?;
    check_spec(&state, &req.spec)?;
    state
        .cluster
        .update_spec(proof.id, if_match(&headers)?, req.labels, &req.spec)
        .await?;
    audit.detail(format!("recovery-proof update {}", proof.name));
    let id = proof.id.to_string();
    if req.spec.schedule == proof.spec.schedule && req.spec.enabled == proof.spec.enabled {
        return Ok(Json(lookup::<RecoveryProofSpec>(&state.cluster, &id)?));
    }
    let proof = mark(&state.cluster, &id, |p| {
        let mut next = p.status.clone();
        next.reschedule();
        Ok(next)
    })
    .await?;
    Ok(Json(proof))
}

/// 일정을 지운다. 그 보고서도 곧 지워진다(필요하면 먼저 받아 둔다). 도는 복구 시험은 끝까지 간다.
#[utoipa::path(delete, path = "/recovery-proofs/{key}", tag = "backups",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_proof(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let proof = lookup::<RecoveryProofSpec>(&state.cluster, &key)?;
    state
        .cluster
        .delete::<RecoveryProofSpec>(proof.id, if_match(&headers)?)
        .await?;
    audit.detail(format!(
        "recovery-proof delete {} ({} reports)",
        proof.name, proof.status.runs
    ));
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /recovery-proofs/{key}/actions/run` 본문
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RunRecoveryProof {
    /// 차례와 상관없이 시험할 VM(이름이나 id). 비면 차례대로 고른다.
    #[serde(default)]
    #[schema(default)]
    pub vms: Vec<String>,
}

/// 회차를 지금 시작하게 한다. 도는 회차가 있으면 409 `recovery_proof_running`, 꺼 둔 일정이면 409 `recovery_proof_disabled`.
#[utoipa::path(post, path = "/recovery-proofs/{key}/actions/run", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    request_body(content = Option<RunRecoveryProof>),
    responses((status = 200, body = Resource<RecoveryProofSpec, RecoveryProofStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn run_proof(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    body: Option<Json<RunRecoveryProof>>,
) -> Result<Json<Proof>, ApiError> {
    let vms = body.map(|Json(b)| b.vms).unwrap_or_default();
    if vms.len() > orbivisor_types::recovery_proof::MAX_PER_RUN as usize {
        return Err(ApiError::bad_request("too many vms"));
    }
    let vms = (vms.iter())
        .map(|k| lookup::<VmSpec>(&state.cluster, k))
        .collect::<Result<Vec<_>, _>>()?;
    let proof = mark(&state.cluster, &key, |p| {
        if p.status.run.is_some() {
            return Err(ApiError::conflict(
                "recovery_proof_running",
                format!("recovery proof {:?} is already running", p.name),
            ));
        }
        if !p.spec.enabled {
            return Err(ApiError::conflict(
                "recovery_proof_disabled",
                format!(
                    "recovery proof {:?} is turned off; turn it on first",
                    p.name
                ),
            ));
        }
        if let Some(vm) = vms.iter().find(|vm| !p.covers(vm)) {
            return Err(ApiError::bad_request(format!(
                "recovery proof {:?} does not cover VM {:?}",
                p.name, vm.name
            )));
        }
        Ok(RecoveryProofStatus {
            next_run: Some(now()),
            wanted: vms.iter().map(|vm| vm.id).collect(),
            ..p.status.clone()
        })
    })
    .await?;
    audit.detail(format!("recovery-proof run {}", proof.name));
    Ok(Json(proof))
}

/// 일정이 맡는 VM과 그 증명
#[derive(Debug, Serialize, ToSchema)]
pub struct ProofCoverage {
    /// 기한 안에 증명한 VM 수
    pub proven: u32,
    /// 기한이 지난 VM 수
    pub overdue: u32,
    /// 이름으로 골랐지만 없는 VM
    pub missing: Vec<String>,
    /// 맡는 VM(이름 차례)
    pub vms: Vec<CoveredVm>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CoveredVm {
    pub vm: Uuid,
    pub name: String,
    /// 마지막 증명. 한 번도 증명하지 못했으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub proven: Option<Proven>,
    /// 마지막 시도의 결과. 아직 차례가 오지 않았으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub last: Option<ProofOutcome>,
    pub overdue: bool,
}

#[utoipa::path(get, path = "/recovery-proofs/{key}/coverage", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = ProofCoverage), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn proof_coverage(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<ProofCoverage>, ApiError> {
    let proof = lookup::<RecoveryProofSpec>(&state.cluster, &key)?;
    let mut vms = state.cluster.list::<VmSpec>()?.1;
    vms.sort_by(|a, b| a.name.cmp(&b.name));
    let late: Vec<Uuid> = overdue(&proof, &vms, now()).iter().map(|v| v.id).collect();
    let missing = match &proof.spec.vms {
        VmSelector::Names(names) => (names.iter())
            .filter(|n| !vms.iter().any(|vm| vm.name == **n))
            .cloned()
            .collect(),
        VmSelector::All | VmSelector::Labels(_) => Vec::new(),
    };
    let vms: Vec<CoveredVm> = (vms.iter())
        .filter(|vm| proof.covers(vm))
        .map(|vm| CoveredVm {
            vm: vm.id,
            name: vm.name.clone(),
            proven: proof.status.proven.get(&vm.id).cloned(),
            last: proof.status.last.get(&vm.id).cloned(),
            overdue: late.contains(&vm.id),
        })
        .collect();
    let count = |f: fn(&CoveredVm) -> bool| vms.iter().filter(|v| f(v)).count() as u32;
    Ok(Json(ProofCoverage {
        proven: count(|v| v.proven.is_some() && !v.overdue),
        overdue: count(|v| v.overdue),
        missing,
        vms,
    }))
}

/// 보고서 목록의 한 줄(서명한 본문은 빼고)
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = ProofReportSummary)]
pub struct ReportSummary {
    pub number: u64,
    /// 회차가 끝난 시각(유닉스 초)
    pub finished_at: u64,
    pub proven: u32,
    pub failed: u32,
    pub no_point: u32,
    pub skipped: u32,
}

/// 이 일정의 보고서(새것부터)
fn reports_of(cluster: &Cluster, proof: Uuid) -> Result<Vec<RecoveryReport>, ClusterError> {
    let mut reports = cluster.list::<RecoveryReportSpec>()?.1;
    reports.retain(|r| r.spec.proof == proof);
    reports.sort_by_key(|r| std::cmp::Reverse(r.spec.number));
    Ok(reports)
}

#[utoipa::path(get, path = "/recovery-proofs/{key}/reports", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = [ReportSummary]), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_proof_reports(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<Vec<ReportSummary>>, ApiError> {
    let proof = lookup::<RecoveryProofSpec>(&state.cluster, &key)?;
    let reports = reports_of(&state.cluster, proof.id)?.into_iter().map(|r| {
        let s = r.spec;
        ReportSummary {
            number: s.number,
            finished_at: s.finished_at,
            proven: s.proven,
            failed: s.failed,
            no_point: s.no_point,
            skipped: s.skipped,
        }
    });
    Ok(Json(reports.collect()))
}

/// 서명한 보고서 파일. `orbivisorctl recovery-proof verify`가 클러스터에 닿지 않고 확인한다.
#[utoipa::path(get, path = "/recovery-proofs/{key}/reports/{number}", tag = "backups",
    params(("key" = String, Path, description = "id or name"), ("number" = u64, Path)),
    responses((status = 200, body = SignedReport), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_proof_report(
    State(state): State<Arc<AppState>>,
    Path((key, number)): Path<(String, u64)>,
) -> Result<Json<SignedReport>, ApiError> {
    let proof = lookup::<RecoveryProofSpec>(&state.cluster, &key)?;
    let report = reports_of(&state.cluster, proof.id)?
        .into_iter()
        .find(|r| r.spec.number == number)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("recovery proof {:?} has no report {number}", proof.name),
            )
        })?;
    Ok(Json(report.spec.signed))
}
