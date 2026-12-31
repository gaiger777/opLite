//! DR 오케스트레이션 API(계획 76 설계 §3): 복구 계획 `/dr-plans`(만들기·바꾸기·지우기 — 목록과 조회는 `resources`의 공통
//! 핸들러), 보고 `/dr-plans/{key}/report`, 실행 기록 `/dr-plans/{key}/runs`·`/dr-runs/{key}`, 실행 끝점
//! `/dr-plans/{key}/actions/{test|failover|cleanup|cancel|reprotect}`.
//!
//! - 권한: 읽기는 `cluster.read`(viewer), 쓰기·실행은 `cluster.admin`(종류 단위 기본 규칙 — 설계의 `dr.read`·admin에 가장
//!   가까운 것). 쓰기·실행은 모든 노드가 기능 `dr-plans`를 알 때만 받는다(409 `cluster_upgrading`, 검증보다 먼저).
//! - 실행 끝점은 요청을 보고 실행 리소스(`DrRun`, 시작한 때의 계획 사본과 [`DrRunStatus::start`]의 첫 상태)를 만들 뿐이다.
//!   진행은 리더의 DR 스케줄러가 한다. 계획 하나에 도는 실행은 하나다(상태 머신이 `dr-run` 독점 값으로 지킨다 — 409
//!   `dr_run_active`).
//! - `fence-source`도 여기서 끝난다: 재해 장애 조치 뒤 돌아온 운영 쪽의 그 VM들을 멈춘다(두 벌 막기).
//! - `reprotect`는 여기서 끝난다: 장애 조치로 되살린 VM(라벨 `orbivisor.io/dr` = 계획)에 백업 작업
//!   `dr-reprotect-<plan>`(복제 `{remote, pool}`)을 만들거나 바꾼다.

pub(crate) mod protection;
pub(crate) mod replica;
pub(crate) mod scheduler;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::backup::BackupSpec;
use orbivisor_types::backup_job::{
    BackupJob, BackupJobSpec, BackupJobStatus, JobSchedule, Keep, ReplicateTarget, VmSelector,
    next_run,
};
use orbivisor_types::dr::replica::{ReplicaPhase, VmReplica};
use orbivisor_types::dr::{
    self, DEFAULT_MAX_PARALLEL, DR_LABEL, DR_TEST_LABEL, DrCleanupTarget, DrPhase, DrRun,
    DrRunKind, DrRunSpec, DrRunState, DrRunStatus, ERR_CLEANUP_REQUIRED,
    ERR_MISSING_RECOVERY_POINTS, ERR_PLANNED_PREFLIGHT, ERR_RUN_ACTIVE, ERR_SOURCE_MISSING,
    ERR_TEST_NETWORK_NOT_ISOLATED, ERR_TEST_NETWORK_REQUIRED, MAX_RUNS_PER_PLAN, RecoveryPlan,
    RecoveryPlanSpec, RecoveryPlanStatus, VmProtection,
};
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::node::{DR_PLANS, NodeSpec};
use orbivisor_types::remote::{Remote, RemoteSpec};
use orbivisor_types::resource::{
    Kind, MigratedFrom, Resource, ResourceSpec, keep_migrated_from, set_migrated_from,
};
use orbivisor_types::security_group::SecurityGroupSpec;
use orbivisor_types::storage::StoragePoolSpec;
use orbivisor_types::vm::VmSpec;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::backups::now;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::remote_client::RemoteClient;
use crate::resources::{
    CreateRequest, List, MigratedFromQuery, UpdateRequest, check_name, if_match, lookup,
};
use crate::state::AppState;
use replica::{DeleteReplicasQuery, OverwriteVmsQuery};

pub use protection::{DrProtection, DrProtectionConfig};
pub use replica::agent::{ReplicaAgent, ReplicaAgentConfig};
pub use replica::keeper::{ReplicaKeeper, ReplicaKeeperConfig};
pub use scheduler::{DrScheduler, DrSchedulerConfig};

/// 계획된 이전 앞에 운영 쪽(원격)에 닿는지 보는 제한 시간
const REACH_TIMEOUT: Duration = Duration::from_secs(10);
/// 보고에 넣는 최근 시험 수
const REPORT_TESTS: usize = 3;

/// 원격이 없음(409 `dr_source_missing`)
fn source_missing(source: &str) -> ApiError {
    ApiError::conflict(
        ERR_SOURCE_MISSING,
        format!("remote {source:?} not found; register the production cluster as a remote first"),
    )
}

fn bad(e: impl std::fmt::Display) -> ApiError {
    ApiError::bad_request(e.to_string())
}

/// 계획 검사: 형식(400), 원격(409 `dr_source_missing`), 이 클러스터의 풀·노드·네트워크·보안 그룹 이름이 있는지(400).
/// 기능 검사(409)는 부르는 쪽이 이름·키 검사보다 먼저 한다. 폴더는 복원 때 본다(없으면 복원 기본 폴더에 둔다).
fn check_plan(
    state: &AppState,
    spec: &RecoveryPlanSpec,
    this: Option<Uuid>,
    name: &str,
) -> Result<(), ApiError> {
    spec.validate().map_err(bad)?;
    let c = &state.cluster;
    let Some(remote) = c.get_by_name::<RemoteSpec>(&spec.source)? else {
        return Err(source_missing(&spec.source));
    };
    // 한 VM은 한 계획에만(리뷰 2): 같은 운영 클러스터(원격의 CA 지문)의 같은 VM을 두 계획이 되살리면 서로의 복원·라벨을
    // 다툰다.
    let remotes = c.list::<RemoteSpec>()?.1;
    let ca_of = |name: &str| {
        remotes
            .iter()
            .find(|r| r.name == name)
            .map(|r| r.spec.identity().to_string())
    };
    for other in c.list::<RecoveryPlanSpec>()?.1 {
        // 같은 이름(만들기)은 이름 겹침 409 `name_taken`으로 따로 거절된다.
        if Some(other.id) == this
            || other.name == name
            || ca_of(&other.spec.source).as_deref() != Some(remote.spec.identity())
        {
            continue;
        }
        if let Some((_, v)) = spec
            .vms()
            .find(|(_, v)| other.spec.vms().any(|(_, o)| o.vm == v.vm))
        {
            let mut e = ApiError::conflict(
                dr::ERR_VM_IN_OTHER_PLAN,
                format!(
                    "VM {:?} of {:?} is already in plan {:?}; a VM can be in one recovery plan only",
                    v.vm, spec.source, other.name
                ),
            );
            e.details = Some(serde_json::json!({ "vm": v.vm, "plan": other.name }));
            return Err(e);
        }
    }
    let pools: BTreeSet<&str> = std::iter::once(spec.pool.as_str())
        .chain(spec.vms().filter_map(|(_, v)| v.pool.as_deref()))
        .collect();
    for pool in pools {
        if c.get_by_name::<StoragePoolSpec>(pool)?.is_none() {
            return Err(bad(format!("storage pool {pool:?} not found")));
        }
    }
    let nodes: BTreeSet<&str> = spec.vms().filter_map(|(_, v)| v.node.as_deref()).collect();
    for node in nodes {
        if c.get_by_name::<NodeSpec>(node)?.is_none() {
            return Err(bad(format!("node {node:?} not found")));
        }
    }
    for (field, map) in [
        ("networks", &spec.networks),
        ("test_networks", &spec.test_networks),
    ] {
        for to in map.values() {
            if c.get_by_name::<NetworkSpec>(to)?.is_none() {
                return Err(bad(format!("{field}: network {to:?} not found")));
            }
        }
    }
    for to in spec.security_groups.values() {
        if c.get_by_name::<SecurityGroupSpec>(to)?.is_none() {
            return Err(bad(format!(
                "security_groups: security group {to:?} not found"
            )));
        }
    }
    Ok(())
}

/// 새 계획의 첫 보호 상태(리더의 반복 작업을 기다리지 않게)
fn first_status(state: &AppState, plan: &RecoveryPlan) -> Result<RecoveryPlanStatus, ApiError> {
    let backups = state.cluster.list::<BackupSpec>()?.1;
    let remotes = state.cluster.list::<RemoteSpec>()?.1;
    Ok(protection::recount(plan, &backups, &remotes, now()).unwrap_or_default())
}

/// 복구 계획 만들기·바꾸기 응답: 계획과 경고(계획 79)
#[derive(Debug, Serialize, ToSchema)]
pub struct RecoveryPlanWritten {
    #[serde(flatten)]
    pub plan: Resource<RecoveryPlanSpec, RecoveryPlanStatus>,
    /// 이 계획을 지켜보는 켠 DR 경보 규칙(`dr_source_returned`·`dr_rpo_exceeded`·`dr_run_failed`)이 없는 조건마다 한 줄. 비면
    /// 없다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(default)]
    pub warnings: Vec<String>,
}

/// 계획 `name`을 지켜보는 켠 규칙이 없는 DR 경보 조건마다 경고 한 줄(계획 79 §2 — 같은 VM 두 벌·RPO·실행 실패를 아무도 모르게
/// 되지 않게). 대상 없는 규칙도 화면에 울리므로 지켜보는 것으로 센다. 계획을 쓴 뒤에 부르므로 규칙 목록을 읽지 못해도 오류로
/// 만들지 않는다(쓰기는 됐다 — 경고 없이 돌려주고 로그만 남긴다).
fn alert_warnings(state: &AppState, name: &str) -> Vec<String> {
    use orbivisor_types::alert::AlertRuleSpec;
    let rules = match state.cluster.list::<AlertRuleSpec>() {
        Ok((_, rules)) => rules,
        Err(e) => {
            tracing::warn!(plan = %name, error = %e, "cannot read the alert rules for the DR plan warnings");
            return Vec::new();
        }
    };
    ["dr_source_returned", "dr_rpo_exceeded", "dr_run_failed"]
        .into_iter()
        .filter(|kind| {
            !rules.iter().any(|r| {
                r.spec.enabled
                    && r.spec.condition.kind() == *kind
                    && r.spec.condition.applies_to_plan(name)
            })
        })
        .map(|kind| {
            format!(
                "no enabled alert rule watches {kind} for this plan; enable default-{} or add a rule (Alerts > Rules)",
                kind.replace('_', "-")
            )
        })
        .collect()
}

/// 복구 계획을 만든다(설계 §3.1). 이름이 겹치면 409 `name_taken`, 원격이 없으면 409 `dr_source_missing`. 첫 보호 상태를
/// 곧 센다. 이 계획을 지켜보는 켠 DR 경보 규칙이 없으면 `warnings`에 적는다. `overwrite_vms`는 되돌리기다: 남은 옛 VM을 지우고 그
/// 디스크에 받는다. 넘겨받을 수 없으면 409 `dr_overwrite_refused`이고 계획을 만들지 않는다.
#[utoipa::path(post, path = "/dr-plans", tag = "dr",
    params(MigratedFromQuery, OverwriteVmsQuery),
    request_body = CreateRequest<RecoveryPlanSpec>,
    responses((status = 201, body = RecoveryPlanWritten), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_plan(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Query(migrated): Query<MigratedFromQuery>,
    Query(overwrite): Query<OverwriteVmsQuery>,
    Json(req): Json<CreateRequest<RecoveryPlanSpec>>,
) -> Result<(StatusCode, Json<RecoveryPlanWritten>), ApiError> {
    state.authorize(&principal, Action::Write, RecoveryPlanSpec::KIND)?;
    let migrated = migrated.check(MigratedFrom::Orbivisor)?;
    require_feature(&state.cluster, DR_PLANS)?;
    replica::check_feature(&state.cluster, &req.spec)?;
    check_name(&req.name)?;
    audit.detail(format!("dr-plan create {}", req.name));
    check_plan(&state, &req.spec, None, &req.name)?;
    let mut plan: RecoveryPlan = Resource::new(req.name, req.spec);
    plan.labels = req.labels;
    set_migrated_from(&mut plan.labels, migrated);
    plan.status = first_status(&state, &plan)?;
    let names = overwrite.overwrite_vms.as_deref();
    let reused = replica::reuse::prepare(&state, &plan, names, &audit)?;
    plan.revision = state.cluster.create(&plan).await?;
    replica::reuse::start(&state.cluster, &reused).await?;
    let warnings = alert_warnings(&state, &plan.name);
    Ok((
        StatusCode::CREATED,
        Json(RecoveryPlanWritten { plan, warnings }),
    ))
}

/// 계획을 통째로 바꾼다. 도는 실행은 시작한 때의 계획 그대로 간다. 보호 상태는 리더가 곧 다시 센다. 이 계획을 지켜보는
/// 켠 DR 경보 규칙이 없으면 `warnings`에 적는다. 복제 시점이 있는 VM을 빼거나 그 풀을 바꾸거나 복제를 끄면 409
/// `dr_replicas_remain`이고, `delete_replicas=true`면 그 시점과 볼륨을 지운다.
#[utoipa::path(put, path = "/dr-plans/{key}", tag = "dr",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header), DeleteReplicasQuery),
    request_body = UpdateRequest<RecoveryPlanSpec>,
    responses((status = 200, body = RecoveryPlanWritten), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn update_plan(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Query(query): Query<DeleteReplicasQuery>,
    headers: HeaderMap,
    audit: AuditNote,
    Json(req): Json<UpdateRequest<RecoveryPlanSpec>>,
) -> Result<Json<RecoveryPlanWritten>, ApiError> {
    state.authorize(&principal, Action::Write, RecoveryPlanSpec::KIND)?;
    require_feature(&state.cluster, DR_PLANS)?;
    replica::check_feature(&state.cluster, &req.spec)?;
    let plan = lookup::<RecoveryPlanSpec>(&state.cluster, &key)?;
    audit.detail(format!("dr-plan update {}", plan.name));
    check_plan(&state, &req.spec, Some(plan.id), &plan.name)?;
    let lost = replica::check_removal(
        &state.cluster,
        &plan,
        Some(&req.spec),
        query.delete_replicas,
    )?;
    state
        .cluster
        .update_spec(
            plan.id,
            if_match(&headers)?,
            // 이전 출처 레이블은 서버만 단다(리뷰 2 중요 4)
            keep_migrated_from(&plan.labels, req.labels),
            &req.spec,
        )
        .await?;
    replica::delete_replicas(&state.cluster, &lost, &audit).await?;
    let warnings = alert_warnings(&state, &plan.name);
    Ok(Json(RecoveryPlanWritten {
        plan: lookup::<RecoveryPlanSpec>(&state.cluster, &plan.id.to_string())?,
        warnings,
    }))
}

/// 계획과 그 실행 기록을 지운다. 도는 실행이 있으면 409 `dr_run_active`(취소하고 끝나기를 기다린다), 지난 시험이 남긴 VM·
/// 거품 네트워크가 있으면 409 `dr_cleanup_required`(먼저 `cleanup` — 기록을 지우면 다시 찾지 못한다). 장애 조치로 만든 VM은
/// 그대로 둔다. 복제 시점이 있으면 409 `dr_replicas_remain`이고, `delete_replicas=true`면 그 시점과 볼륨도 지운다.
#[utoipa::path(delete, path = "/dr-plans/{key}", tag = "dr",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header), DeleteReplicasQuery),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_plan(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Query(query): Query<DeleteReplicasQuery>,
    headers: HeaderMap,
    audit: AuditNote,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, RecoveryPlanSpec::KIND)?;
    require_feature(&state.cluster, DR_PLANS)?;
    let plan = lookup::<RecoveryPlanSpec>(&state.cluster, &key)?;
    audit.detail(format!("dr-plan delete {}", plan.name));
    let runs = runs_of(&state.cluster, plan.id)?;
    if let Some(run) = active(&runs) {
        return Err(run_active(&plan.name, run));
    }
    // 실행 기록을 지우면 남은 시험 VM·거품 네트워크를 다시 찾지 못한다.
    let left = leftovers(&state, &plan, &runs)?;
    if !left.vms.is_empty() || !left.networks.is_empty() {
        return Err(ApiError::conflict(
            ERR_CLEANUP_REQUIRED,
            format!(
                "plan {:?} has test VMs or networks left ({}); run cleanup first",
                plan.name,
                left.vms
                    .iter()
                    .chain(&left.networks)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    let lost = replica::check_removal(&state.cluster, &plan, None, query.delete_replicas)?;
    state
        .cluster
        .delete::<RecoveryPlanSpec>(plan.id, if_match(&headers)?)
        .await?;
    replica::delete_replicas(&state.cluster, &lost, &audit).await?;
    for run in runs {
        delete_run(&state.cluster, &run).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---- 실행 기록 ----

/// 계획의 실행(새것부터)
fn runs_of(cluster: &Cluster, plan: Uuid) -> Result<Vec<DrRun>, ApiError> {
    let mut runs: Vec<DrRun> = cluster
        .list::<DrRunSpec>()?
        .1
        .into_iter()
        .filter(|r| r.spec.plan == plan)
        .collect();
    runs.sort_by_key(|r| std::cmp::Reverse((r.status.started_at, r.id)));
    Ok(runs)
}

/// 도는 실행
fn active(runs: &[DrRun]) -> Option<&DrRun> {
    runs.iter().find(|r| !r.status.state.is_finished())
}

fn run_active(plan: &str, run: &DrRun) -> ApiError {
    ApiError::conflict(
        ERR_RUN_ACTIVE,
        format!(
            "plan {plan:?} has a running {} run {:?}; cancel it or wait for it to finish",
            kind_word(run.spec.kind),
            run.name
        ),
    )
}

async fn delete_run(cluster: &Cluster, run: &DrRun) {
    match cluster.delete::<DrRunSpec>(run.id, None).await {
        Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
        Err(e) => tracing::warn!(run = %run.name, error = %e, "cannot delete a DR run"),
    }
}

/// 계획의 실행 기록(새것부터, 계획마다 최근 20개)
#[utoipa::path(get, path = "/dr-plans/{key}/runs", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = List<Resource<DrRunSpec, DrRunStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_runs(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<List<DrRun>>, ApiError> {
    state.authorize(&principal, Action::Read, Kind::DrRun)?;
    let plan = lookup::<RecoveryPlanSpec>(&state.cluster, &key)?;
    let revision = state.cluster.revision();
    Ok(Json(List {
        revision,
        items: runs_of(&state.cluster, plan.id)?,
    }))
}

/// 실행 하나(단계마다 그룹·VM·복구 지점·단계·새 VM·Task·오류)
#[utoipa::path(get, path = "/dr-runs/{key}", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<DrRunSpec, DrRunStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_run(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<DrRun>, ApiError> {
    state.authorize(&principal, Action::Read, Kind::DrRun)?;
    Ok(Json(lookup::<DrRunSpec>(&state.cluster, &key)?))
}

// ---- 보고 ----

/// 실행 하나의 요약(보고)
#[derive(Debug, Serialize, ToSchema)]
pub struct DrRunSummary {
    pub id: Uuid,
    pub name: String,
    pub kind: DrRunKind,
    pub state: DrRunState,
    pub started_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub finished_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub rto_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub prepare_secs: Option<u64>,
    /// `failed`·`timed_out`으로 끝난 VM(원본 이름)
    pub failed_vms: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub error: Option<String>,
}

fn summary(run: &DrRun) -> DrRunSummary {
    DrRunSummary {
        id: run.id,
        name: run.name.clone(),
        kind: run.spec.kind,
        state: run.status.state,
        started_at: run.status.started_at,
        finished_at: run.status.finished_at,
        rto_secs: run.status.rto_secs,
        prepare_secs: run.status.prepare_secs,
        failed_vms: run
            .status
            .steps
            .iter()
            .filter(|s| matches!(s.phase, DrPhase::Failed | DrPhase::TimedOut))
            .map(|s| s.vm.clone())
            .collect(),
        error: run.status.error.clone(),
    }
}

/// `GET /dr-plans/{key}/report`(설계 §3.5)
#[derive(Debug, Serialize, ToSchema)]
pub struct DrReport {
    pub plan: String,
    pub plan_id: Uuid,
    /// 운영 클러스터(원격 이름)
    pub source: String,
    /// 원격이 등록돼 있는지(없으면 모든 VM이 복구 지점 없음)
    pub source_registered: bool,
    pub rpo_target_secs: u64,
    /// 보고를 센 시각(유닉스 초) — 아래 나이는 이때의 것이다.
    pub at: u64,
    /// 계획의 VM 수와 그 가운데 RPO를 지키는(`ok`) 수
    pub total: usize,
    pub protected: usize,
    /// VM마다의 복구 지점(그룹 차례, 지금 다시 셈)
    pub protection: Vec<VmProtection>,
    /// VM마다의 장애 조치 준비(지금 셈 — 네트워크 맵·보안 그룹 대상, 풀, 노드, 복구 지점이 이 클러스터에 있는지)
    pub failover_readiness: Vec<dr::VmReadiness>,
    /// 재해 장애 조치 뒤 운영 쪽에서 아직 멈추지 않은 VM(계획 `status.source_fence_pending`)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub source_fence_pending: Vec<dr::FencePending>,
    /// 보호 상태·장애 조치 준비를 센 기준 시각(요청의 `point_in_time` — 없으면 가장 새 사본)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub point_in_time: Option<u64>,
    /// 지난 시험이 남긴 것(뒷정리가 지울 시험 VM·거품 네트워크 — `cleanup`이 받는 것과 같다)
    pub leftovers: DrCleanupTarget,
    /// 최근 끝난 시험(새것부터 셋까지)
    pub tests: Vec<DrRunSummary>,
    /// 마지막으로 끝난 장애 조치
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub last_failover: Option<DrRunSummary>,
    /// 지금 도는 실행
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub running: Option<DrRunSummary>,
}

/// `GET /dr-plans/{key}/report`의 물음
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ReportQuery {
    /// 이 시각(유닉스 초) 이하의 사본으로 보호 상태·장애 조치 준비를 센다(시험·장애 조치의 `point_in_time` 대화상자 — 리뷰 2).
    /// 나이는 그래도 지금에서 잰다.
    pub point_in_time: Option<u64>,
}

/// 계획의 RPO/RTO 보고: VM별 보호 상태(복구 지점·나이·RPO 목표 — 지금 다시 셈, `point_in_time`이면 그 시각 이하의 사본으로),
/// 최근 시험 셋의 RTO·결과·실패 VM, 지난 장애 조치, 도는 실행.
#[utoipa::path(get, path = "/dr-plans/{key}/report", tag = "dr",
    params(("key" = String, Path, description = "id or name"), ReportQuery),
    responses((status = 200, body = DrReport), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn plan_report(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Query(q): Query<ReportQuery>,
) -> Result<Json<DrReport>, ApiError> {
    state.authorize(&principal, Action::Read, RecoveryPlanSpec::KIND)?;
    let plan = lookup::<RecoveryPlanSpec>(&state.cluster, &key)?;
    let remotes = state.cluster.list::<RemoteSpec>()?.1;
    let ca = protection::source_ca(&plan.spec, &remotes);
    let backups = replica::recovery_sources(&state.cluster, plan.id, ca)?;
    let at = now();
    let protection = dr::protection_at(&plan.spec, &backups, ca, at, q.point_in_time);
    let failover_readiness = dr::failover_readiness_at(
        &plan.spec,
        &backups,
        ca,
        &inventory(&state.cluster, plan.id)?,
        q.point_in_time,
    );
    let runs = runs_of(&state.cluster, plan.id)?;
    let finished = |r: &&DrRun| r.status.state.is_finished();
    Ok(Json(DrReport {
        plan: plan.name.clone(),
        plan_id: plan.id,
        source: plan.spec.source.clone(),
        source_registered: ca.is_some(),
        rpo_target_secs: plan.spec.rpo_target_secs,
        at,
        total: protection.len(),
        protected: protection.iter().filter(|p| p.ok).count(),
        protection,
        failover_readiness,
        source_fence_pending: plan.status.source_fence_pending.clone(),
        point_in_time: q.point_in_time,
        leftovers: leftovers(&state, &plan, &runs)?,
        tests: runs
            .iter()
            .filter(finished)
            .filter(|r| r.spec.kind == DrRunKind::Test)
            .take(REPORT_TESTS)
            .map(summary)
            .collect(),
        last_failover: runs
            .iter()
            .filter(finished)
            .find(|r| r.spec.kind.is_failover())
            .map(summary),
        running: active(&runs).map(summary),
    }))
}

// ---- 실행 끝점 ----

fn kind_word(kind: DrRunKind) -> &'static str {
    match kind {
        DrRunKind::Test => "test",
        DrRunKind::FailoverPlanned | DrRunKind::FailoverDisaster => "failover",
        DrRunKind::Cleanup => "cleanup",
    }
}

/// 실행 끝점의 계획: 기능(409), 계획(404), 도는 실행(409 `dr_run_active`)
fn plan_for_action(
    state: &AppState,
    principal: &Principal,
    key: &str,
) -> Result<(RecoveryPlan, Vec<DrRun>), ApiError> {
    state.authorize(principal, Action::Operate, RecoveryPlanSpec::KIND)?;
    require_feature(&state.cluster, DR_PLANS)?;
    let plan = lookup::<RecoveryPlanSpec>(&state.cluster, key)?;
    let runs = runs_of(&state.cluster, plan.id)?;
    Ok((plan, runs))
}

fn no_active(plan: &RecoveryPlan, runs: &[DrRun]) -> Result<(), ApiError> {
    match active(runs) {
        Some(run) => Err(run_active(&plan.name, run)),
        None => Ok(()),
    }
}

/// 계획의 원격(없으면 409 `dr_source_missing`)
fn source_of(state: &AppState, plan: &RecoveryPlan) -> Result<Remote, ApiError> {
    state
        .cluster
        .get_by_name::<RemoteSpec>(&plan.spec.source)?
        .ok_or_else(|| source_missing(&plan.spec.source))
}

/// 지난 시험이 남긴 것: 시험 실행이 만든 VM(기록한 id) 가운데 아직 있고 시험 라벨(`orbivisor.io/dr-test`)이 이 계획인 것,
/// 시험 실행의 거품 네트워크 가운데 아직 있고 시험 라벨이 이 계획인 것. 이름만 같은 VM·라벨만 단 VM은 넣지 않는다 — 시험이
/// 만들지 않은 것을 지우지 않는다(리뷰 1).
fn leftovers(
    state: &AppState,
    plan: &RecoveryPlan,
    runs: &[DrRun],
) -> Result<DrCleanupTarget, ApiError> {
    let tests: Vec<&DrRun> = runs
        .iter()
        .filter(|r| r.spec.kind == DrRunKind::Test)
        .collect();
    let mut vms: BTreeMap<String, Uuid> = BTreeMap::new();
    let mut nets = BTreeSet::new();
    for run in &tests {
        let (v, n) = left_by(&state.cluster, &plan.name, run)?;
        vms.extend(v);
        nets.extend(n);
    }
    Ok(DrCleanupTarget {
        run: tests.first().map_or(Uuid::nil(), |r| r.id),
        vm_ids: vms.values().copied().collect(),
        vms: vms.into_keys().collect(),
        networks: nets.into_iter().collect(),
    })
}

/// 시험 실행 하나가 남긴 VM(이름 → id)과 거품 네트워크
fn left_by(
    c: &Cluster,
    plan: &str,
    run: &DrRun,
) -> Result<(BTreeMap<String, Uuid>, BTreeSet<String>), ApiError> {
    let mine = |labels: &std::collections::BTreeMap<String, String>| {
        labels.get(DR_TEST_LABEL).map(String::as_str) == Some(plan)
    };
    let mut vms = BTreeMap::new();
    for id in run.status.cleanup_target(run.id).vm_ids {
        if let Some(vm) = c.get::<VmSpec>(id)?
            && mine(&vm.labels)
        {
            vms.insert(vm.name, id);
        }
    }
    let mut nets = BTreeSet::new();
    for b in &run.status.bubbles {
        if let Some(n) = c.get_by_name::<NetworkSpec>(&b.name)?
            && mine(&n.labels)
        {
            nets.insert(n.name);
        }
    }
    Ok((vms, nets))
}

/// 실행을 시작하는 요청의 고름
#[derive(Debug, Clone, Default)]
struct RunOptions {
    allow_missing: bool,
    skip_vms: Vec<String>,
    point_in_time: Option<u64>,
    preempted_test: Option<Uuid>,
    /// 실행 id를 미리 정함(장애 조치가 끊는 시험에 `preempted_by`로 적는다)
    id: Option<Uuid>,
}

/// 이 클러스터에 있는 네트워크·보안 그룹·풀·노드 이름과 읽지 못하는 복제(계획 `plan`의 장애 조치 준비 검사)
fn inventory(c: &Cluster, plan: Uuid) -> Result<dr::DrInventory, ApiError> {
    Ok(dr::DrInventory {
        unreadable: replica::replicas_of(c, plan)?
            .into_iter()
            .filter(dr::replica::unreadable)
            .map(|r| r.spec.vm)
            .collect(),
        networks: c
            .list::<NetworkSpec>()?
            .1
            .into_iter()
            .map(|n| n.name)
            .collect(),
        security_groups: c
            .list::<SecurityGroupSpec>()?
            .1
            .into_iter()
            .map(|g| g.name)
            .collect(),
        pools: c
            .list::<StoragePoolSpec>()?
            .1
            .into_iter()
            .map(|p| p.name)
            .collect(),
        nodes: c
            .list::<NodeSpec>()?
            .1
            .into_iter()
            .map(|n| n.name)
            .collect(),
        gpu_pools: c
            .list::<orbivisor_types::gpu::GpuPoolSpec>()?
            .1
            .into_iter()
            .map(|p| p.name)
            .collect(),
    })
}

/// 실행 리소스를 만들고 계획의 `status.run`에 적는다. 같은 계획의 다른 실행이 그사이 시작했으면 409 `dr_run_active`
/// (상태 머신의 독점 값). 오래된 끝난 실행은 계획마다 [`MAX_RUNS_PER_PLAN`]개만 남긴다.
async fn start_run(
    state: &AppState,
    plan: &RecoveryPlan,
    kind: DrRunKind,
    cleanup: Option<DrCleanupTarget>,
    opts: RunOptions,
) -> Result<DrRun, ApiError> {
    let c = &state.cluster;
    let spec = DrRunSpec {
        plan: plan.id,
        plan_name: plan.name.clone(),
        kind,
        plan_spec: plan.spec.clone(),
        // 설정 `dr_max_parallel`(새 실행부터 — 도는 실행은 시작한 때의 값)
        max_parallel: crate::settings::current(c)
            .map_or(DEFAULT_MAX_PARALLEL, |s| s.spec.dr_max_parallel()),
        cleanup,
        allow_missing: opts.allow_missing,
        skip_vms: opts.skip_vms,
        point_in_time: opts.point_in_time,
    };
    let remotes = c.list::<RemoteSpec>()?.1;
    let at = now();
    let ca = protection::source_ca(&plan.spec, &remotes);
    let backups = replica::recovery_sources(c, plan.id, ca)?;
    let mut status = DrRunStatus::start(&spec, &backups, ca, at);
    status.preempted_test = opts.preempted_test;
    if kind == DrRunKind::Test {
        status.failover_readiness = dr::failover_readiness_at(
            &plan.spec,
            &backups,
            ca,
            &inventory(c, plan.id)?,
            spec.point_in_time,
        );
    }
    let base = dr::run_name(&plan.name, kind_word(kind), at);
    let mut run: DrRun = Resource::new(base.clone(), spec);
    if let Some(id) = opts.id {
        run.id = id;
    }
    run.status = status;
    for n in 2.. {
        match c.create(&run).await {
            Ok(revision) => {
                run.revision = revision;
                break;
            }
            // 같은 초에 같은 종류(취소한 시험 뒤의 뒷정리 등): 꼬리에 수를 붙인다.
            Err(ClusterError::Rejected(Rejection::NameTaken { .. })) if n < 10 => {
                run.name = dr::run_name(&plan.name, kind_word(kind), at * 10 + n);
            }
            Err(e) => return Err(e.into()),
        }
    }
    claim(c, plan.id, run.id).await;
    prune(c, plan.id).await;
    Ok(run)
}

/// 계획의 `status.run`을 `run`으로(보호 상태를 쓰는 리더와 겹치면 다시 읽어 쓴다). 실패해도 실행은 그대로 간다 — 지금
/// 실행은 실행 기록이 정한다.
async fn claim(cluster: &Cluster, plan: Uuid, run: Uuid) {
    for _ in 0..10 {
        let Ok(Some(p)) = cluster.get::<RecoveryPlanSpec>(plan) else {
            return;
        };
        let status = RecoveryPlanStatus {
            run: Some(run),
            ..p.status.clone()
        };
        match cluster
            .update_status_checked::<RecoveryPlanSpec>(p.id, p.revision, &status)
            .await
        {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => {
                tracing::warn!(plan = %p.name, error = %e, "cannot record the DR run on the plan");
                return;
            }
            Ok(_) => return,
        }
    }
}

/// 끝난 실행 가운데 오래된 것을 지워 계획마다 [`MAX_RUNS_PER_PLAN`]개만 남긴다.
async fn prune(cluster: &Cluster, plan: Uuid) {
    let Ok(runs) = runs_of(cluster, plan) else {
        return;
    };
    for run in runs
        .iter()
        .skip(MAX_RUNS_PER_PLAN)
        .filter(|r| r.status.state.is_finished())
    {
        // 남긴 것이 있는 시험 기록은 둔다(뒷정리가 그 기록으로 찾는다).
        if run.spec.kind == DrRunKind::Test
            && left_by(cluster, &run.spec.plan_name, run)
                .is_ok_and(|(v, n)| !v.is_empty() || !n.is_empty())
        {
            continue;
        }
        delete_run(cluster, run).await;
    }
}

/// `POST /dr-plans/{key}/actions/test` 본문(없어도 된다)
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TestRequest {
    /// 복구 지점이 없는 VM을 모두 `skipped`로 두고 진행(옛 칸 — `skip_vms`를 쓴다)
    #[serde(default)]
    #[schema(default)]
    pub allow_missing: bool,
    /// 복구 지점이 없으면 건너뛸 VM(원본 이름 — 사용자가 본 목록, 리뷰 2). 여기 없는 VM에 복구 지점이 없으면 400
    /// `dr_missing_recovery_points`(`details.vms`)
    #[serde(default)]
    #[schema(default)]
    pub skip_vms: Vec<String>,
    /// 이 시각(유닉스 초) 이전의 가장 새 복구 지점으로
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub point_in_time: Option<u64>,
    /// `test_networks`가 라우터·업링크가 있는(밖과 닿을 수 있는) 네트워크를 가리켜도 진행(없으면 400
    /// `dr_test_network_not_isolated`)
    #[serde(default)]
    #[schema(default)]
    pub allow_routed_test_networks: bool,
}

/// 복구 지점이 없는 VM(400 `dr_missing_recovery_points`, `details.vms` — `skip`에 든 VM은 빼고). `skip`에 계획에 없는
/// VM이 있으면 400.
fn check_points(
    state: &AppState,
    plan: &RecoveryPlan,
    ca: &str,
    point_in_time: Option<u64>,
    allow: bool,
    skip: &[String],
) -> Result<(), ApiError> {
    if let Some(v) = skip
        .iter()
        .find(|v| !plan.spec.vms().any(|(_, p)| &p.vm == *v))
    {
        return Err(bad(format!(
            "skip_vms: VM {v:?} is not in plan {:?}",
            plan.name
        )));
    }
    if allow {
        return Ok(());
    }
    let backups = replica::recovery_sources(&state.cluster, plan.id, Some(ca))?;
    let missing: Vec<String> = plan
        .spec
        .vms()
        .filter(|(_, v)| !skip.contains(&v.vm))
        .filter(|(_, v)| dr::recovery_points(&v.vm, &backups, ca, point_in_time).is_empty())
        .map(|(_, v)| v.vm.clone())
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let mut e = ApiError::new(
        StatusCode::BAD_REQUEST,
        ERR_MISSING_RECOVERY_POINTS,
        format!(
            "no recovery point{} for {}; list {} in skip_vms to skip and go on",
            if point_in_time.is_some() {
                " at or before point_in_time"
            } else {
                ""
            },
            missing.join(", "),
            if missing.len() == 1 { "it" } else { "them" }
        ),
    );
    e.details = Some(serde_json::json!({ "vms": missing }));
    Err(e)
}

/// 시험망이 밖과 닿을 수 있는지: 브리지(물리망) 네트워크, 공급자(업링크) SDN 네트워크, 라우터에 붙은 네트워크
fn routed_networks(state: &AppState, plan: &RecoveryPlan) -> Result<Vec<String>, ApiError> {
    crate::bubble::routed(state, plan.spec.test_networks.values().map(String::as_str))
}

/// 시험 장애 조치를 시작한다(설계 §3.2): 운영 쪽을 건드리지 않고 시험 VM(`<vm>-drt`, 폴더 `dr-test/<plan>`)을 격리망
/// (`test_networks` 맵, 없는 원본 네트워크는 거품 SDN 네트워크)에서 되살린다. 도는 실행이 있으면 409 `dr_run_active`,
/// 지난 시험의 VM·네트워크가 남았으면 409 `dr_cleanup_required`(먼저 `cleanup`), 원격이 없으면 409 `dr_source_missing`,
/// 거품 네트워크가 필요한데 SDN이 세워지지 않았으면 400 `dr_test_network_required`, 시험망이 밖과 닿을 수 있으면 400
/// `dr_test_network_not_isolated`(`allow_routed_test_networks`), 복구 지점이 없는 VM이 있으면 400
/// `dr_missing_recovery_points`(`allow_missing`). 실행의 `failover_readiness`에 장애 조치 준비(네트워크 맵·보안 그룹·풀·
/// 노드·복구 지점)를 적는다.
#[utoipa::path(post, path = "/dr-plans/{key}/actions/test", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    request_body(content = Option<TestRequest>),
    responses((status = 202, body = Resource<DrRunSpec, DrRunStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn test_plan(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    req: Option<Json<TestRequest>>,
) -> Result<(StatusCode, Json<DrRun>), ApiError> {
    let req = req.map(|Json(r)| r).unwrap_or_default();
    let (plan, runs) = plan_for_action(&state, &principal, &key)?;
    audit.detail(format!("dr-plan test {}", plan.name));
    no_active(&plan, &runs)?;
    let source = source_of(&state, &plan)?;
    let left = leftovers(&state, &plan, &runs)?;
    if !left.vms.is_empty() || !left.networks.is_empty() {
        let mut what: Vec<String> = left.vms.iter().map(|v| format!("VM {v}")).collect();
        what.extend(left.networks.iter().map(|n| format!("network {n}")));
        return Err(ApiError::conflict(
            ERR_CLEANUP_REQUIRED,
            format!(
                "the last test of plan {:?} left {}; run cleanup first",
                plan.name,
                what.join(", ")
            ),
        ));
    }
    if !req.allow_routed_test_networks {
        let routed = routed_networks(&state, &plan)?;
        if !routed.is_empty() {
            let mut e = ApiError::new(
                StatusCode::BAD_REQUEST,
                ERR_TEST_NETWORK_NOT_ISOLATED,
                format!(
                    "test network {} can reach other networks (bridge, provider uplink or router); test VMs come up with production addresses and names — map isolated networks, or give allow_routed_test_networks",
                    routed.join(", ")
                ),
            );
            e.details = Some(serde_json::json!({ "networks": routed }));
            return Err(e);
        }
    }
    let ca = source.spec.identity().to_string();
    check_points(
        &state,
        &plan,
        &ca,
        req.point_in_time,
        req.allow_missing,
        &req.skip_vms,
    )?;
    let backups = replica::recovery_sources(&state.cluster, plan.id, Some(&ca))?;
    // 실행이 고를 사본(`point_in_time`)이 쓰는 네트워크로 센다(리뷰 2).
    let bubbles = dr::bubble_sources_at(&plan.spec, &backups, Some(&ca), req.point_in_time);
    if !bubbles.is_empty() && crate::sdn::require_ready(&state.cluster).is_err() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            ERR_TEST_NETWORK_REQUIRED,
            format!(
                "SDN is not set up, so a test cannot make isolated networks; map {} in test_networks",
                bubbles.join(", ")
            ),
        ));
    }
    let opts = RunOptions {
        allow_missing: req.allow_missing,
        skip_vms: req.skip_vms,
        point_in_time: req.point_in_time,
        ..Default::default()
    };
    let run = start_run(&state, &plan, DrRunKind::Test, None, opts).await?;
    Ok((StatusCode::ACCEPTED, Json(run)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FailoverMode {
    /// 운영 쪽이 살아 있음: 운영 VM을 끄고 마지막 백업을 이 클러스터로 보낸 뒤 넘긴다.
    Planned,
    /// 운영 쪽이 없음: 지금 있는 가장 새 사본으로 곧장
    Disaster,
}

/// `POST /dr-plans/{key}/actions/failover` 본문
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FailoverRequest {
    pub mode: FailoverMode,
    /// 계획 이름(실수로 누르지 않게 그대로 다시 친다)
    pub confirm: String,
    /// 재해: 복구 지점이 없는 VM을 모두 `skipped`로 두고 진행(옛 칸 — `skip_vms`를 쓴다). 계획된 이전에 주면 400.
    #[serde(default)]
    #[schema(default)]
    pub allow_missing: bool,
    /// 재해: 복구 지점이 없으면 건너뛸 VM(원본 이름 — 사용자가 본 목록, 리뷰 2). 계획된 이전에 주면 400.
    #[serde(default)]
    #[schema(default)]
    pub skip_vms: Vec<String>,
    /// 재해: 이 시각(유닉스 초) 이전의 가장 새 복구 지점으로(랜섬웨어·논리 손상이 복제된 경우). 계획된 이전에 주면 400
    /// (계획된 이전은 막 뜬 사본을 쓴다).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub point_in_time: Option<u64>,
}

/// 운영 쪽(원격)에 닿는지 본다(저장한 CA와 토큰으로 `GET /auth/whoami`, 10초 제한). 토큰의 권한은 [`planned_preflight`]가 본다.
async fn reach(remote: &Remote) -> Result<(), String> {
    let work = async {
        let client = RemoteClient::new(&remote.spec.url, &remote.spec.ca_pem, &remote.spec.token)
            .map_err(|e| e.to_string())?;
        client
            .get_json::<serde_json::Value>("/auth/whoami")
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    tokio::time::timeout(REACH_TIMEOUT, work)
        .await
        .unwrap_or_else(|_| Err("timed out".into()))
}

/// 계획된 이전의 사전 검사 문제 하나(409 `dr_planned_preflight`의 `details.problems`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PreflightProblem {
    /// `token_role`(원격 토큰이 admin이 아님 — 운영 쪽 복제는 루트 `cluster.admin`), `no_remote_here`(운영 쪽에 이 클러스터의
    /// 원격이 없음), `vm_missing`(운영 쪽에 그 VM이 없음), `no_backup_pool`(운영 쪽 지난 백업도 `source_backup_pool`도 없음),
    /// `no_receiving_pool`(이 클러스터에 사본을 받을 백업 풀이 없음), `unreadable`(운영 쪽 목록을 읽지 못함),
    /// `dr_readiness`(이 클러스터에 복원할 네트워크 맵 대상·보안 그룹·풀·노드가 없음 — 운영 쪽 VM의 지금 NIC로 셈),
    /// `dr_name_taken`(이 클러스터에 그 이름의, 이 계획이 되살리지 않은 VM이 있음). 연속 복제하는 VM은 토큰의 `vm.power`
    /// (`token_privilege`)와 복제가 도는지(`replica_not_running`)를 보고 백업·풀·원격은 보지 않는다.
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub vm: Option<String>,
    pub message: String,
}

fn problem(code: &str, vm: Option<&str>, message: String) -> PreflightProblem {
    PreflightProblem {
        code: code.into(),
        vm: vm.map(str::to_string),
        message,
    }
}

fn unreadable(vm: &str) -> String {
    format!(
        "this cluster cannot read the settings of VM {vm} in its replica; the source runs a newer version, so upgrade this cluster first"
    )
}

/// 계획된 이전의 사전 검사(리뷰 1): 운영 쪽에서 아무것도 끄기 전에 끝까지 갈 수 있는지 본다 — 원격 토큰의 역할(admin),
/// 운영 쪽에 이 클러스터의 원격(CA 지문)이 있는지, 계획의 VM이 운영 쪽에 있고 마지막 백업을 뜰 풀(지난 백업의 풀·저장소,
/// 없으면 `source_backup_pool`)이 있는지, 이 클러스터에 사본을 받을 백업 풀이 있는지. 연속 복제하는 VM은 끄기만 하면 되므로
/// 토큰이 그 VM을 끌 수 있고 복제가 도는지만 본다.
async fn planned_preflight(
    state: &AppState,
    plan: &RecoveryPlan,
    remote: &Remote,
) -> Vec<PreflightProblem> {
    let mut out = Vec::new();
    let Some(side) = scheduler::SourceSide::new(state, remote) else {
        out.push(problem(
            "unreadable",
            None,
            format!(
                "cannot use the stored address and CA of remote {:?}",
                remote.name
            ),
        ));
        return out;
    };
    let read = |what: &str, e: crate::remote_client::RemoteError| {
        problem(
            "unreadable",
            None,
            format!("cannot read {what} on the source cluster: {e}"),
        )
    };
    let replicated: BTreeSet<&str> = plan.spec.replicated().map(|v| v.vm.as_str()).collect();
    let backs_up = plan
        .spec
        .vms()
        .any(|(_, v)| !replicated.contains(v.vm.as_str()));
    match side.get("/auth/whoami").await {
        Ok(me) => {
            let role = me["role"].as_str().unwrap_or("none");
            if backs_up && role != "admin" {
                out.push(problem(
                    "token_role",
                    None,
                    format!(
                        "the token of remote {:?} is {role}; a planned failover stops VMs, backs them up and replicates them on the source cluster, which needs an admin token",
                        remote.name
                    ),
                ));
            }
        }
        Err(e) => {
            out.push(read("the token", e));
            return out;
        }
    }
    match side.get("/remotes").await {
        _ if !backs_up => {}
        Ok(list) => {
            let here = list["items"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| side.is_here(r));
            if !here {
                out.push(problem(
                    "no_remote_here",
                    None,
                    "the source cluster has no remote for this cluster (same CA fingerprint); register this cluster there so it can replicate the last backups here".into(),
                ));
            }
        }
        Err(e) => out.push(read("the remotes", e)),
    }
    let vms = match side.get("/vms").await {
        Ok(v) => v,
        Err(e) => {
            out.push(read("the VMs", e));
            return out;
        }
    };
    let backups = match side.get("/backups").await {
        Ok(b) => b,
        Err(_) if !backs_up => serde_json::Value::Null,
        Err(e) => {
            out.push(read("the backups", e));
            return out;
        }
    };
    let replicas = replica::replicas_of(&state.cluster, plan.id).unwrap_or_default();
    let names: BTreeSet<&str> = vms["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["name"].as_str())
        .collect();
    let local = state
        .cluster
        .list::<BackupSpec>()
        .map(|l| l.1)
        .unwrap_or_default();
    let backup_pools = state
        .cluster
        .list::<StoragePoolSpec>()
        .map(|l| l.1)
        .unwrap_or_default()
        .into_iter()
        .any(|p| p.spec.backups);
    let mut receive = true;
    for (_, v) in plan.spec.vms() {
        if !names.contains(v.vm.as_str()) {
            out.push(problem(
                "vm_missing",
                Some(&v.vm),
                format!("VM {} is not on the source cluster", v.vm),
            ));
            continue;
        }
        if replicated.contains(v.vm.as_str()) {
            out.extend(replica_problem(&replicas, &v.vm));
            out.extend(power_problem(&side, &remote.name, &v.vm).await);
            continue;
        }
        let has_backup = backups["items"].as_array().into_iter().flatten().any(|b| {
            b["spec"]["vm_name"] == v.vm.as_str()
                && b["spec"]["origin"].is_null()
                && (b["spec"]["store"].is_string() || b["spec"]["pool"].is_string())
        });
        if !has_backup && scheduler::source_backup_pool(&plan.spec, &v.vm).is_none() {
            out.push(problem(
                "no_backup_pool",
                Some(&v.vm),
                format!(
                    "VM {} has no backup on the source cluster to take the backup pool from; set source_backup_pool",
                    v.vm
                ),
            ));
        }
        let copy_pool = dr::recovery_point(&v.vm, &local, remote.spec.identity())
            .is_some_and(|b| b.spec.store.is_none());
        receive &= copy_pool || backup_pools;
    }
    if !receive {
        out.push(problem(
            "no_receiving_pool",
            None,
            "this cluster has no backup pool to receive the last backups".into(),
        ));
    }
    // DR 쪽(리뷰 2): 운영 VM을 끈 뒤 복원이 거절되면 두 사이트 모두 꺼진다 — 네트워크 맵·보안 그룹 대상·풀·노드(운영 쪽
    // VM의 지금 NIC로)와 이 클러스터의 같은 이름 VM을 먼저 본다.
    let source_nics = |name: &str| {
        vms["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|v| v["name"] == name)
            .and_then(|v| {
                serde_json::from_value::<Vec<orbivisor_types::vm::NicSpec>>(
                    v["spec"]["nics"].clone(),
                )
                .ok()
            })
    };
    match inventory(&state.cluster, plan.id) {
        Ok(here) => {
            for r in dr::planned_readiness(&plan.spec, &here, source_nics) {
                for i in &r.issues {
                    let what = match i.kind {
                        dr::ReadinessKind::Network => "network",
                        dr::ReadinessKind::SecurityGroup => "security group",
                        dr::ReadinessKind::Pool => "storage pool",
                        dr::ReadinessKind::Node => "node",
                        dr::ReadinessKind::GpuPool => "gpu pool",
                        dr::ReadinessKind::RecoveryPoint => continue,
                        dr::ReadinessKind::ReplicaSettings => {
                            out.push(problem("dr_readiness", Some(&r.vm), unreadable(&r.vm)));
                            continue;
                        }
                    };
                    out.push(problem(
                        "dr_readiness",
                        Some(&r.vm),
                        format!(
                            "VM {} would be restored with {what} {:?}, which is not on this cluster",
                            r.vm, i.name
                        ),
                    ));
                }
            }
        }
        Err(e) => out.push(problem(
            "dr_readiness",
            None,
            format!(
                "cannot list this cluster's networks, pools and nodes: {}",
                e.message
            ),
        )),
    }
    for (_, v) in plan.spec.vms() {
        if let Ok(Some(vm)) = state.cluster.get_by_name::<VmSpec>(&v.vm)
            && vm.labels.get(DR_LABEL) != Some(&plan.name)
        {
            out.push(problem(
                dr::ERR_NAME_TAKEN,
                Some(&v.vm),
                format!(
                    "a VM named {} is already on this cluster and was not recovered by plan {:?}",
                    v.vm, plan.name
                ),
            ));
        }
    }
    out
}

/// 연속 복제하는 VM `vm`의 복제가 돌고 있지 않으면 그 문제. 이미 장애 조치한 것은 되살린 VM을 이어 받으므로 문제가 아니다.
fn replica_problem(replicas: &[VmReplica], vm: &str) -> Option<PreflightProblem> {
    let r = replicas.iter().find(|r| r.spec.vm == vm);
    let error = r.and_then(|r| r.status.error.as_deref());
    let why = match r {
        Some(r) if r.status.phase == ReplicaPhase::Recovered => return None,
        None => "has not started yet; try again in a minute".to_string(),
        Some(r) if r.spec.paused => "is paused; resume it first".into(),
        Some(r) if r.status.points.is_empty() => {
            "has no recovery point yet; wait for the first one".into()
        }
        Some(_) => format!("fails: {}", error?),
    };
    Some(problem(
        "replica_not_running",
        Some(vm),
        format!("replication of VM {vm} {why}"),
    ))
}

/// 원격의 토큰이 운영 쪽 VM `vm`을 끌 수 없으면 그 문제
async fn power_problem(
    side: &scheduler::SourceSide,
    remote: &str,
    vm: &str,
) -> Option<PreflightProblem> {
    let path = format!(
        "/permissions/effective?object=vm/{}",
        scheduler::path_segment(vm)
    );
    let (code, message) = match side.get(&path).await {
        Ok(p) => {
            let has = p["privileges"].as_array().into_iter().flatten();
            if has.into_iter().any(|p| p == "vm.power") {
                return None;
            }
            (
                "token_privilege",
                format!(
                    "the token of remote {remote:?} cannot stop VM {vm} on the source cluster; it needs the vm.power privilege"
                ),
            )
        }
        Err(e) => (
            "unreadable",
            format!("cannot read what the token may do with VM {vm} on the source cluster: {e}"),
        ),
    };
    Some(problem(code, Some(vm), message))
}

/// 도는 시험을 장애 조치가 끊는다(리뷰 1): 곧 `cancelled`(진행 중인 Task는 그대로 — 그 VM은 라벨로 뒷정리 대상), 자동
/// 뒷정리는 장애 조치가 끝난 뒤로 미룬다. 끝난 시험을 계획에 적는다.
async fn preempt_test(c: &Cluster, test: &DrRun, by: Uuid) -> Result<(), ApiError> {
    for _ in 0..10 {
        let Some(fresh) = c.get::<DrRunSpec>(test.id)? else {
            return Ok(());
        };
        if fresh.status.state.is_finished() {
            scheduler::settle(c, &fresh).await;
            return Ok(());
        }
        let at = now();
        let mut status = fresh.status.clone();
        status.state = DrRunState::Cancelled;
        status.cancel_requested = true;
        status.preempted = true;
        status.preempted_by = Some(by);
        status.finished_at = Some(at);
        for st in status.steps.iter_mut().filter(|s| !s.phase.is_terminal()) {
            st.phase = DrPhase::Skipped;
            st.error = Some("stopped for a failover".into());
            st.at = at;
        }
        match c
            .update_status_checked::<DrRunSpec>(fresh.id, fresh.revision, &status)
            .await
        {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => {
                let done = DrRun { status, ..fresh };
                scheduler::settle(c, &done).await;
                return Ok(());
            }
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the running test kept changing while being stopped for the failover; try again",
    ))
}

/// 실제 장애 조치를 시작한다(설계 §3.2). `confirm`이 계획 이름과 다르면 400 `dr_confirm_mismatch`. 원격이 없으면 409
/// `dr_source_missing`. 도는 시험은 끊고(곧 `cancelled`, 그 뒷정리는 장애 조치가 끝난 뒤 — 실행의 `preempted_test`) 다른
/// 실행이 돌면 409 `dr_run_active`.
/// - `planned`는 운영 쪽에 닿아야 하고(409 `dr_source_unreachable`) 사전 검사를 모두 지나야 한다(409
///   `dr_planned_preflight`, `details.problems` — 아무것도 끄지 않는다).
/// - `disaster`는 복구 지점이 없는 VM이 있으면 400 `dr_missing_recovery_points`(`allow_missing`이면 그 VM `skipped`),
///   `point_in_time`이면 그 시각 이전의 가장 새 복구 지점.
#[utoipa::path(post, path = "/dr-plans/{key}/actions/failover", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    request_body = FailoverRequest,
    responses((status = 202, body = Resource<DrRunSpec, DrRunStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn failover_plan(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<FailoverRequest>,
) -> Result<(StatusCode, Json<DrRun>), ApiError> {
    let (plan, runs) = plan_for_action(&state, &principal, &key)?;
    let mode = match req.mode {
        FailoverMode::Planned => "planned",
        FailoverMode::Disaster => "disaster",
    };
    audit.detail(format!("dr-plan failover {} {mode}", plan.name));
    if req.confirm != plan.name {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "dr_confirm_mismatch",
            format!("confirm must be the plan name {:?}", plan.name),
        ));
    }
    let test = match active(&runs) {
        Some(r) if r.spec.kind == DrRunKind::Test => Some(r.clone()),
        Some(r) => return Err(run_active(&plan.name, r)),
        None => None,
    };
    let source = source_of(&state, &plan)?;
    let mut opts = RunOptions::default();
    let kind = match req.mode {
        FailoverMode::Planned => {
            if req.point_in_time.is_some() || req.allow_missing || !req.skip_vms.is_empty() {
                return Err(bad(
                    "point_in_time, allow_missing and skip_vms are for mode disaster; a planned failover copies the last state of all VMs",
                ));
            }
            if let Err(e) = reach(&source).await {
                return Err(ApiError::conflict(
                    "dr_source_unreachable",
                    format!(
                        "a planned failover needs the production cluster {:?}, which cannot be reached: {e}; use mode disaster if it is down",
                        source.name
                    ),
                ));
            }
            let problems = planned_preflight(&state, &plan, &source).await;
            if !problems.is_empty() {
                let mut e = ApiError::conflict(
                    ERR_PLANNED_PREFLIGHT,
                    format!(
                        "a planned failover of {:?} would stop production VMs and then fail: {}",
                        plan.name,
                        problems
                            .iter()
                            .map(|p| p.message.as_str())
                            .collect::<Vec<_>>()
                            .join("; ")
                    ),
                );
                e.details = Some(serde_json::json!({ "problems": problems }));
                return Err(e);
            }
            DrRunKind::FailoverPlanned
        }
        FailoverMode::Disaster => {
            check_points(
                &state,
                &plan,
                source.spec.identity(),
                req.point_in_time,
                req.allow_missing,
                &req.skip_vms,
            )?;
            opts.allow_missing = req.allow_missing;
            opts.skip_vms = req.skip_vms;
            opts.point_in_time = req.point_in_time;
            DrRunKind::FailoverDisaster
        }
    };
    if let Some(test) = &test {
        let id = Uuid::now_v7();
        preempt_test(&state.cluster, test, id).await?;
        opts.preempted_test = Some(test.id);
        opts.id = Some(id);
    }
    let run = start_run(&state, &plan, kind, None, opts).await?;
    Ok((StatusCode::ACCEPTED, Json(run)))
}

/// 지난 시험이 남긴 시험 VM(끄고 지움)과 거품 네트워크를 지우는 실행을 시작한다. 장애 조치로 만든 VM은 건드리지 않는다.
/// 남은 것이 없으면 409 `dr_nothing_to_clean`, 도는 실행이 있으면 409 `dr_run_active`.
#[utoipa::path(post, path = "/dr-plans/{key}/actions/cleanup", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 202, body = Resource<DrRunSpec, DrRunStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn cleanup_plan(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<DrRun>), ApiError> {
    let (plan, runs) = plan_for_action(&state, &principal, &key)?;
    audit.detail(format!("dr-plan cleanup {}", plan.name));
    no_active(&plan, &runs)?;
    let target = leftovers(&state, &plan, &runs)?;
    if target.vms.is_empty() && target.networks.is_empty() {
        return Err(ApiError::conflict(
            "dr_nothing_to_clean",
            format!("no test VMs or networks of plan {:?} are left", plan.name),
        ));
    }
    let run = start_run(
        &state,
        &plan,
        DrRunKind::Cleanup,
        Some(target),
        RunOptions::default(),
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(run)))
}

/// 도는 실행을 지금 단계 뒤에 멈추게 한다(진행 중인 Task는 끝까지, 시험이면 그 뒤 뒷정리). 도는 실행이 없으면 409
/// `dr_no_active_run`.
#[utoipa::path(post, path = "/dr-plans/{key}/actions/cancel", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<DrRunSpec, DrRunStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn cancel_plan(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<DrRun>, ApiError> {
    let (plan, _) = plan_for_action(&state, &principal, &key)?;
    audit.detail(format!("dr-plan cancel {}", plan.name));
    let c = &state.cluster;
    for _ in 0..10 {
        let runs = runs_of(c, plan.id)?;
        let Some(run) = active(&runs) else {
            return Err(ApiError::conflict(
                "dr_no_active_run",
                format!("plan {:?} has no running run", plan.name),
            ));
        };
        if run.status.cancel_requested {
            return Ok(Json(run.clone()));
        }
        let status = DrRunStatus {
            cancel_requested: true,
            ..run.status.clone()
        };
        match c
            .update_status_checked::<DrRunSpec>(run.id, run.revision, &status)
            .await
        {
            // 그사이 스케줄러가 실행을 적었다: 다시 읽는다.
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => return Ok(Json(lookup::<DrRunSpec>(c, &run.id.to_string())?)),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the DR run kept changing while being cancelled; try again",
    ))
}

/// `POST /dr-plans/{key}/actions/reprotect` 본문(설계 §3.6)
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReprotectRequest {
    /// 복제를 받을 원격(보통 되살아난 운영 클러스터)
    pub remote: String,
    /// 그 원격의 백업 풀
    pub pool: String,
    /// 백업 시각. 작업이 이미 있으면 없어도 된다(그대로) — 처음 만들 때는 있어야 한다(400).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub schedule: Option<JobSchedule>,
    /// 이 클러스터에서 백업을 쓸 백업 풀. 없으면 이미 있는 작업의 풀, 그것도 없으면 계획의 `pool`(백업 풀이어야 한다)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub backup_pool: Option<String>,
    /// 보존 규칙. 없으면 이미 있는 작업의 것 그대로(처음이면 모두 둠)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub keep: Option<Keep>,
}

/// 되돌리기 준비(설계 §3.6): 장애 조치로 되살린 VM(라벨 `orbivisor.io/dr` = 계획)에 백업 작업 `dr-reprotect-<plan>`
/// (라벨로 고름, 복제 `{remote, pool}`)을 만든다. 이미 있으면 이 값으로 바꾼다(201 대신 200). 되살린 VM이 없으면 409
/// `dr_no_recovered_vms`. 원격·풀 검사는 백업 작업과 같다(400).
#[utoipa::path(post, path = "/dr-plans/{key}/actions/reprotect", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    request_body = ReprotectRequest,
    responses((status = 201, body = Resource<BackupJobSpec, BackupJobStatus>), (status = 200, body = Resource<BackupJobSpec, BackupJobStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn reprotect_plan(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<ReprotectRequest>,
) -> Result<(StatusCode, Json<BackupJob>), ApiError> {
    state.authorize(&principal, Action::Operate, RecoveryPlanSpec::KIND)?;
    require_feature(&state.cluster, DR_PLANS)?;
    let c = &state.cluster;
    let plan = lookup::<RecoveryPlanSpec>(c, &key)?;
    audit.detail(format!("dr-plan reprotect {} -> {}", plan.name, req.remote));
    let recovered = c
        .list::<VmSpec>()?
        .1
        .iter()
        .filter(|v| v.labels.get(DR_LABEL) == Some(&plan.name))
        .count();
    if recovered == 0 {
        return Err(ApiError::conflict(
            "dr_no_recovered_vms",
            format!(
                "no VMs recovered by plan {:?} are here; run a failover first",
                plan.name
            ),
        ));
    }
    let name = dr::reprotect_job_name(&plan.name);
    let existing = c.get_by_name::<BackupJobSpec>(&name)?;
    let old = existing.as_ref().map(|j| &j.spec);
    // 주지 않은 칸은 이미 있는 작업의 것(백업 작업 화면에서 고친 보존·시각·요일 — 다시 저장해도 지우지 않는다)
    let Some(schedule) = req.schedule.or_else(|| old.map(|o| o.schedule.clone())) else {
        return Err(bad("schedule is required for a new reprotect job"));
    };
    let mut spec = BackupJobSpec {
        vms: VmSelector::Labels([(DR_LABEL.to_string(), plan.name.clone())].into()),
        pool: req
            .backup_pool
            .or_else(|| old.map(|o| o.pool.clone()))
            .unwrap_or_else(|| plan.spec.pool.clone()),
        store: old.and_then(|o| o.store.clone()),
        schedule,
        keep: req.keep.or_else(|| old.map(|o| o.keep)).unwrap_or_default(),
        enabled: true,
        replicate: Some(ReplicateTarget {
            remote: req.remote,
            pool: req.pool,
        }),
        full_every: old.map_or(0, |o| o.full_every),
        copy_to: old.and_then(|o| o.copy_to.clone()),
    };
    crate::backup_jobs::check_spec(&state, &mut spec)?;
    let labels = [(DR_LABEL.to_string(), plan.name.clone())].into();
    if let Some(job) = existing {
        if job.spec != spec || job.labels != labels {
            let reschedule = job.spec.schedule != spec.schedule || !job.spec.enabled;
            c.update_spec(job.id, Some(job.revision), labels, &spec)
                .await?;
            if reschedule {
                let job = lookup::<BackupJobSpec>(c, &job.id.to_string())?;
                let status = BackupJobStatus {
                    next_run: Some(next_run(&spec.schedule, now())),
                    ..job.status.clone()
                };
                c.update_status::<BackupJobSpec>(job.id, &status).await?;
            }
        }
        return Ok((
            StatusCode::OK,
            Json(lookup::<BackupJobSpec>(c, &job.id.to_string())?),
        ));
    }
    let mut job: BackupJob = Resource::new(name, spec);
    job.labels = labels;
    job.status.next_run = Some(next_run(&job.spec.schedule, now()));
    job.revision = c.create(&job).await?;
    Ok((StatusCode::CREATED, Json(job)))
}

/// fence-source 결과(VM 하나)
#[derive(Debug, Serialize, ToSchema)]
pub struct FenceResult {
    /// 운영 쪽 VM 이름
    pub vm: String,
    /// 목록에서 뺌(멈춤·운영 쪽에 없음·같은 이름의 다른 VM)
    pub ok: bool,
    /// `stopped`(강제 stop을 받음·이미 꺼짐), `not_found`(운영 쪽에 없음), `different_vm`(같은 이름이지만 장애 조치 때의
    /// VM이 아님 — 되돌리기로 새로 만든 운영 VM 등, 끄지 않음), `different_cluster`(원격이 다른 클러스터를 가리킴 — 끄지 않고
    /// 목록에 둠: 확인한 뒤 `clear-fence`), `failed`(끄지 못함)
    pub result: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub error: Option<String>,
}

/// `POST /dr-plans/{key}/actions/fence-source` 응답
#[derive(Debug, Serialize, ToSchema)]
pub struct FenceResponse {
    pub results: Vec<FenceResult>,
    /// 아직 멈추지 못한 VM(계획 `status.source_fence_pending`)
    pub pending: Vec<dr::FencePending>,
}

fn fenced(vm: &str, ok: bool, result: &str, error: Option<String>) -> FenceResult {
    FenceResult {
        vm: vm.to_string(),
        ok,
        result: result.into(),
        error,
    }
}

/// 재해 장애 조치 뒤 돌아온 운영 쪽을 막는다(리뷰 1, split-brain): 계획 `status.source_fence_pending`의 VM(이곳에 되살린
/// 것)을 운영 쪽에서 강제로 끄고 원하는 상태를 `stopped`로 둔다(`POST /vms/{id}/actions/stop?mode=force` — 노드가 돌아와도
/// 다시 켜지 않는다). 리뷰 2: 기록한 운영 쪽 VM id가 맞는 VM만 끈다 — 같은 이름의 다른 VM(되돌리기로 새로 만든 운영 VM 등)은
/// 건너뛰고(`different_vm`) 목록에서 뺀다. 원격의 CA 지문이 장애 조치 때와 다르면 끄지 않고 목록에 둔다
/// (`different_cluster`). 멈춘 VM·운영 쪽에 없는 VM도 뺀다. 자동으로는 하지 않는다(경보 `dr_source_returned`).
/// 사전 검사: 목록이 비면 409 `dr_nothing_to_fence`, 운영 쪽에 닿지 않으면 409 `dr_source_unreachable`, 토큰이 VM을 끌 수
/// 없으면(viewer) 409 `dr_fence_preflight`.
#[utoipa::path(post, path = "/dr-plans/{key}/actions/fence-source", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = FenceResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn fence_source(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<FenceResponse>, ApiError> {
    let (plan, _) = plan_for_action(&state, &principal, &key)?;
    audit.detail(format!("dr-plan fence-source {}", plan.name));
    let pending = plan.status.source_fence_pending.clone();
    if pending.is_empty() {
        return Err(ApiError::conflict(
            "dr_nothing_to_fence",
            format!(
                "plan {:?} has no recovered VMs to fence on the source cluster",
                plan.name
            ),
        ));
    }
    let source = source_of(&state, &plan)?;
    let unreachable = |e: String| {
        ApiError::conflict(
            "dr_source_unreachable",
            format!(
                "the production cluster {:?} cannot be reached: {e}",
                source.name
            ),
        )
    };
    let side = scheduler::SourceSide::new(&state, &source)
        .ok_or_else(|| unreachable("the stored address or CA is not usable".into()))?;
    let me = side
        .get("/auth/whoami")
        .await
        .map_err(|e| unreachable(e.to_string()))?;
    let role = me["role"].as_str().unwrap_or("none");
    if !matches!(role, "admin" | "operator") {
        return Err(ApiError::conflict(
            "dr_fence_preflight",
            format!(
                "the token of remote {:?} is {role}; stopping VMs on the source cluster needs an operator or admin token",
                source.name
            ),
        ));
    }
    let mut results = Vec::new();
    for f in &pending {
        let vm = f.vm.as_str();
        if f.ca_fingerprint
            .as_deref()
            .is_some_and(|ca| ca != source.spec.identity())
        {
            results.push(fenced(
                vm,
                false,
                "different_cluster",
                Some(format!(
                    "remote {:?} now points at another cluster than at the failover; check the old production cluster yourself, then clear-fence",
                    source.name
                )),
            ));
            continue;
        }
        // 장애 조치 때의 운영 쪽 VM인지 id로 본다(옛 기록은 이름뿐이라 이름으로).
        let key = match f.source_id {
            None => scheduler::path_segment(vm),
            Some(id) => {
                match side
                    .get(&format!("/vms/{}", scheduler::path_segment(vm)))
                    .await
                {
                    Ok(v) if v["id"].as_str().and_then(|s| s.parse::<Uuid>().ok()) == Some(id) => {
                        id.to_string()
                    }
                    Ok(_) => {
                        results.push(fenced(
                        vm,
                        true,
                        "different_vm",
                        Some("a different VM has this name on the source cluster; not stopping it".into()),
                    ));
                        continue;
                    }
                    Err(crate::remote_client::RemoteError::Status(404, _)) => {
                        results.push(fenced(vm, true, "not_found", None));
                        continue;
                    }
                    Err(e) => {
                        results.push(fenced(vm, false, "failed", Some(e.to_string())));
                        continue;
                    }
                }
            }
        };
        let path = format!("/vms/{key}/actions/stop?mode=force");
        results.push(match side.post(&path, &serde_json::json!({})).await {
            Ok(_) => fenced(vm, true, "stopped", None),
            Err((Some(404), _, _)) => fenced(vm, true, "not_found", None),
            Err((Some(409), code, _)) if code == "vm_stopped" || code == "vm_not_running" => {
                fenced(vm, true, "stopped", None)
            }
            Err((_, _, e)) => fenced(vm, false, "failed", Some(e)),
        });
    }
    let done: BTreeSet<&str> = results
        .iter()
        .filter(|r| r.ok)
        .map(|r| r.vm.as_str())
        .collect();
    let left = update_fence(&state.cluster, plan.id, |list| {
        list.retain(|f| !done.contains(f.vm.as_str()));
    })
    .await?
    .unwrap_or(pending);
    Ok(Json(FenceResponse {
        results,
        pending: left,
    }))
}

/// 계획의 `source_fence_pending`을 `change`로 바꿔 쓴다(겹치면 다시 읽어). 바꾼 뒤의 목록(계획이 없으면 `None`).
async fn update_fence(
    c: &Cluster,
    plan: Uuid,
    change: impl Fn(&mut Vec<dr::FencePending>),
) -> Result<Option<Vec<dr::FencePending>>, ApiError> {
    for _ in 0..10 {
        let Some(p) = c.get::<RecoveryPlanSpec>(plan)? else {
            return Ok(None);
        };
        let mut status = p.status.clone();
        change(&mut status.source_fence_pending);
        if status == p.status {
            return Ok(Some(status.source_fence_pending));
        }
        match c
            .update_status_checked::<RecoveryPlanSpec>(p.id, p.revision, &status)
            .await
        {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => return Ok(Some(status.source_fence_pending)),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the plan kept changing while its fence list was written; try again",
    ))
}

/// 두 벌 막기 목록(`source_fence_pending`)을 비운다(리뷰 2): 운영자가 운영 쪽 옛 VM이 멈췄거나 없음을 스스로 확인했을 때
/// (되돌리기 앞에 옛 VM을 지움, 원격을 새 클러스터로 바꿈 등). 운영 쪽에는 아무것도 하지 않는다. 경보
/// `dr_source_returned`는 다음 평가에서 풀린다. 감사 기록에 비운 VM을 적는다. 목록이 비어 있어도 200.
#[utoipa::path(post, path = "/dr-plans/{key}/actions/clear-fence", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<RecoveryPlanSpec, RecoveryPlanStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn clear_fence(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<RecoveryPlan>, ApiError> {
    let (plan, _) = plan_for_action(&state, &principal, &key)?;
    let names: Vec<&str> = plan
        .status
        .source_fence_pending
        .iter()
        .map(|f| f.vm.as_str())
        .collect();
    audit.detail(format!(
        "dr-plan clear-fence {} ({})",
        plan.name,
        if names.is_empty() {
            "nothing pending".to_string()
        } else {
            names.join(", ")
        }
    ));
    update_fence(&state.cluster, plan.id, Vec::clear).await?;
    Ok(Json(lookup::<RecoveryPlanSpec>(
        &state.cluster,
        &plan.id.to_string(),
    )?))
}
