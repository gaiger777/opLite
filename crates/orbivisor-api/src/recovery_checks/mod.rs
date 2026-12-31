//! 복구 시험(계획 108 설계 §3)과 복구 지점 찾기(§2) API. 시험은 백업 후보를 차례로 거품 네트워크에 복원해 켜 보고 결과를
//! 백업의 `status.boot_check`에 남긴다. 진행은 리더의 [`RecoveryCheckScheduler`]가 한다 — API는 시험 리소스를 만들고 취소·
//! 뒷정리·넘기기 표시를 상태에 적기만 한다.
//!
//! 권한: 읽기는 루트 `system.read`(백업 읽기와 같다), 만들기·취소·뒷정리·넘기기·지우기는 루트 `backup.restore`(경로표)와
//! 복원처럼 풀(`storage.allocate`)·네트워크(`network.assign`) 권한(핸들러).

mod scheduler;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::backup::{Backup, BackupPhase, BackupSpec, default_backup_name};
use orbivisor_types::network::{NetworkSpec, USER_NETWORK};
use orbivisor_types::node::{RECOVERY_CHECK, RECOVERY_PROOF};
use orbivisor_types::recovery_check::{
    BackupSeen, CheckWait, ERR_BUSY, ERR_INVALID, ERR_LEFTOVERS, ERR_NETWORK_REQUIRED,
    ERR_NOT_ISOLATED, ERR_NOT_KEPT, MAX_ACTIVE, MAX_CANDIDATES, PromoteRequest,
    RECOVERY_CHECK_LABEL, RecoveryCheck, RecoveryCheckSpec, RecoveryCheckStatus, RecoveryPoints,
    recovery_points,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::VmSpec;
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::authz::{Owned, Owners};
use crate::backups::now;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::resources::{List, lookup};
use crate::state::AppState;

pub use scheduler::{RecoveryCheckScheduler, RecoveryCheckSchedulerConfig};

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, ERR_INVALID, message)
}

/// 시험 VM·거품에 다는 라벨 값(시험 id)
pub(crate) fn label_value(check: &RecoveryCheck) -> String {
    check.id.to_string()
}

/// 이 시험의 라벨이 붙은 VM과 네트워크의 이름(남은 것)
pub(crate) fn leftovers(
    cluster: &Cluster,
    check: &RecoveryCheck,
) -> Result<(Vec<String>, Vec<String>), ClusterError> {
    let id = label_value(check);
    let mine = |labels: &BTreeMap<String, String>| labels.get(RECOVERY_CHECK_LABEL) == Some(&id);
    let vms = cluster
        .list::<VmSpec>()?
        .1
        .into_iter()
        .filter(|v| mine(&v.labels))
        .map(|v| v.name)
        .collect();
    let networks = cluster
        .list::<NetworkSpec>()?
        .1
        .into_iter()
        .filter(|n| mine(&n.labels))
        .map(|n| n.name)
        .collect();
    Ok((vms, networks))
}

// ---- 만들기 ----

/// `POST /recovery-checks` 본문(설계 §3.4). `backups`(차례대로)와 `backup` 가운데 하나 이상.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateRecoveryCheck {
    /// 시험할 백업 후보(이름이나 id, 차례대로 1~5개, 같은 VM)
    #[serde(default)]
    #[schema(default)]
    pub backups: Vec<String>,
    /// 백업 하나(이름이나 id) — `backups`의 짧은 꼴(둘 다 주면 `backups` 뒤에 붙는다)
    #[serde(default)]
    #[schema(nullable = false)]
    pub backup: Option<String>,
    /// 시험 VM 디스크를 둘 풀
    pub pool: String,
    /// 시험 VM을 복원할 노드(이름이나 id)
    #[serde(default)]
    #[schema(nullable = false)]
    pub node: Option<String>,
    /// 원본 네트워크 → 사람이 고른 격리 네트워크. 맵에 없는 원본 네트워크는 거품(SDN)을 만든다.
    #[serde(default)]
    #[schema(default)]
    pub networks: BTreeMap<String, String>,
    /// 무엇을 기다리나. 없으면 백업한 VM에 게스트 에이전트 채널이 있으면 `agent`, 없으면 `running`.
    #[serde(default)]
    #[schema(nullable = false)]
    pub wait: Option<CheckWait>,
    /// 켠 뒤 기다림 한도(초, 60~3600, 기본 900)
    #[serde(default)]
    #[schema(nullable = false)]
    pub timeout_secs: Option<u64>,
    /// 실행이 이만큼 이어져야 통과(초, 0~600, 기본 60)
    #[serde(default)]
    #[schema(nullable = false)]
    pub settle_secs: Option<u64>,
    /// 격리 복원: 통과한 VM을 거품 안에서 켜 둔다.
    #[serde(default)]
    #[schema(default)]
    pub keep: bool,
    /// `networks` 맵 대상이 밖과 닿아도(브리지·공급자·라우터) 진행
    #[serde(default)]
    #[schema(default)]
    pub allow_routed_networks: bool,
}

/// 후보 백업들을 찾는다(이름이나 id). 없는 백업은 404.
fn candidates(state: &AppState, req: &CreateRecoveryCheck) -> Result<Vec<Backup>, ApiError> {
    let keys: Vec<&String> = req.backups.iter().chain(req.backup.as_ref()).collect();
    if keys.is_empty() || keys.len() > MAX_CANDIDATES {
        return Err(invalid(format!("give 1 to {MAX_CANDIDATES} backups")));
    }
    keys.into_iter()
        .map(|k| lookup::<BackupSpec>(&state.cluster, k))
        .collect()
}

/// 후보 백업 VM의 NIC 네트워크 가운데 맵에 없는 것(거품이 맡을 것)
fn bubble_sources(backups: &[Backup], map: &BTreeMap<String, String>) -> Vec<String> {
    let mut out = BTreeSet::new();
    for b in backups {
        for n in BackupSeen::of(b).networks {
            if !map.contains_key(&n) {
                out.insert(n);
            }
        }
    }
    out.into_iter().collect()
}

/// 시험 이름 `<vm 이름>-<YYYYMMDD-HHMMSS>`(UTC, 겹치면 `-2`…)
fn check_name(vm: &str, at: u64, n: u32) -> String {
    let base = default_backup_name(vm, at);
    if n < 2 { base } else { format!("{base}-{n}") }
}

/// 복구 시험을 만든다(설계 §3.4) — 리더의 스케줄러가 곧 시작한다. 검사 차례: 기능(409 `cluster_upgrading`) → 풀·네트워크
/// 권한 → 400 `recovery_check_invalid`(후보 0개·6개 넘음·겹침·다른 VM·`ready`가 아님·기다림·한도·게스트 에이전트 채널 없는
/// VM에 `agent`·`ip`) → 거품이 필요한데 SDN이 세워지지 않음 400 `recovery_check_network_required` → 맵 대상이 밖과 닿음
/// 400 `recovery_check_not_isolated`(`details.networks`, `allow_routed_networks`) → 도는 시험이 2개거나 같은 백업의 시험이
/// 돎 409 `recovery_check_busy`.
#[utoipa::path(post, path = "/recovery-checks", tag = "backups",
    request_body = CreateRecoveryCheck,
    responses((status = 202, body = Resource<RecoveryCheckSpec, RecoveryCheckStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_check(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateRecoveryCheck>,
) -> Result<(StatusCode, Json<RecoveryCheck>), ApiError> {
    let c = &state.cluster;
    require_feature(c, RECOVERY_CHECK)?;
    let backups = candidates(&state, &req)?;
    audit.detail(format!(
        "recovery-check create (backups {})",
        backups
            .iter()
            .map(|b| b.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    ));
    // 권한: 복원과 같게 새 디스크의 풀, 시험 VM이 붙을 격리 네트워크(거품은 이 시험이 만든다)
    state.authz.require_pool(&principal, &req.pool)?;
    state
        .authz
        .require_networks(&principal, req.networks.values().map(String::as_str))?;
    let names: Vec<String> = backups.iter().map(|b| b.name.clone()).collect();
    let check = Box::pin(start_check(&state, backups, &req, BTreeMap::new())).await?;
    audit.detail(format!(
        "recovery-check create {} (backups {})",
        check.name,
        names.join(", ")
    ));
    Ok((StatusCode::ACCEPTED, Json(check)))
}

/// 후보 `backups`의 시험을 만든다(권한은 부르는 쪽이 본다). 검사는 [`create_check`]에 적은 차례다. 복구 증명(계획 202)도
/// 이 길로 만든다.
pub(crate) async fn start_check(
    state: &AppState,
    backups: Vec<Backup>,
    req: &CreateRecoveryCheck,
    labels: BTreeMap<String, String>,
) -> Result<RecoveryCheck, ApiError> {
    let c = &state.cluster;
    if req.wait == Some(CheckWait::App) {
        require_feature(c, RECOVERY_PROOF)?;
    }
    crate::backups::find_pool(state, &req.pool)?;
    let first = &backups[0];
    if let Some(b) = backups.iter().find(|b| b.spec.vm != first.spec.vm) {
        return Err(invalid(format!(
            "backups {:?} and {:?} are of different VMs; a check tests backups of one VM",
            first.name, b.name
        )));
    }
    if let Some(b) = backups
        .iter()
        .find(|b| b.status.phase != BackupPhase::Ready)
    {
        return Err(invalid(format!("backup {:?} is not ready", b.name)));
    }
    let channel = backups.iter().all(|b| b.spec.vm_spec.agent_channel());
    let wait = req.wait.unwrap_or(if channel {
        CheckWait::Agent
    } else {
        CheckWait::Running
    });
    if wait.needs_agent()
        && let Some(b) = backups.iter().find(|b| !b.spec.vm_spec.agent_channel())
    {
        return Err(invalid(format!(
            "the VM of backup {:?} has no guest agent channel; wait for running instead",
            b.name
        )));
    }
    let spec = RecoveryCheckSpec {
        backups: backups.iter().map(|b| b.id).collect(),
        pool: req.pool.clone(),
        node: req.node.clone(),
        networks: req.networks.clone(),
        wait,
        timeout_secs: req
            .timeout_secs
            .unwrap_or(orbivisor_types::recovery_check::DEFAULT_TIMEOUT_SECS),
        settle_secs: req
            .settle_secs
            .unwrap_or(orbivisor_types::recovery_check::DEFAULT_SETTLE_SECS),
        keep: req.keep,
        allow_routed_networks: req.allow_routed_networks,
    };
    spec.validate().map_err(|e| invalid(e.to_string()))?;
    if let Some(node) = &spec.node {
        lookup::<orbivisor_types::node::NodeSpec>(c, node)?;
    }
    for to in spec.networks.values() {
        if to != USER_NETWORK && c.get_by_name::<NetworkSpec>(to)?.is_none() {
            return Err(invalid(format!("network {to:?} not found")));
        }
    }
    let bubbles = bubble_sources(&backups, &spec.networks);
    if !bubbles.is_empty() && crate::sdn::require_ready(c).is_err() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            ERR_NETWORK_REQUIRED,
            format!(
                "SDN is not set up, so a recovery check cannot make isolated networks; map {} to isolated networks in networks",
                bubbles.join(", ")
            ),
        ));
    }
    if !spec.allow_routed_networks {
        check_isolated(state, &spec.networks)?;
    }
    let checks = c.list::<RecoveryCheckSpec>()?.1;
    let active: Vec<&RecoveryCheck> = checks
        .iter()
        .filter(|k| k.status.state.is_active())
        .collect();
    if active.len() >= MAX_ACTIVE {
        return Err(ApiError::conflict(
            ERR_BUSY,
            format!(
                "{} recovery checks are running ({}); wait for one to finish — test VMs use pool space and memory",
                active.len(),
                active
                    .iter()
                    .map(|k| k.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    if let Some((k, b)) = active.iter().find_map(|k| {
        backups
            .iter()
            .find(|b| k.spec.backups.contains(&b.id))
            .map(|b| (k, b))
    }) {
        return Err(ApiError::conflict(
            ERR_BUSY,
            format!(
                "recovery check {:?} is already testing backup {:?}",
                k.name, b.name
            ),
        ));
    }
    let at = now();
    let mut check: RecoveryCheck = Resource::new(check_name(&first.spec.vm_name, at, 1), spec);
    check.labels = labels;
    for n in 2.. {
        match c.create(&check).await {
            Ok(revision) => {
                check.revision = revision;
                break;
            }
            Err(ClusterError::Rejected(Rejection::NameTaken { .. })) if n < 10 => {
                check.name = check_name(&first.spec.vm_name, at, n);
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(check)
}

/// 원본 → 격리 네트워크 맵의 대상이 밖과 닿지 않는지. 닿으면 400 `recovery_check_not_isolated`.
pub(crate) fn check_isolated(
    state: &AppState,
    networks: &BTreeMap<String, String>,
) -> Result<(), ApiError> {
    let mut targets: Vec<&str> = networks.values().map(String::as_str).collect();
    // 사용자 모드 NAT는 밖으로 나간다.
    let user = targets.contains(&USER_NETWORK);
    targets.retain(|n| *n != USER_NETWORK);
    let mut routed = crate::bubble::routed(state, targets)?;
    if user {
        routed.push(USER_NETWORK.to_string());
    }
    if !routed.is_empty() {
        let mut e = ApiError::new(
            StatusCode::BAD_REQUEST,
            ERR_NOT_ISOLATED,
            format!(
                "network {} can reach other networks (bridge, provider uplink, router or user NAT); the test VM comes up with production addresses and names — map isolated networks, or give allow_routed_networks",
                routed.join(", ")
            ),
        );
        e.details = Some(serde_json::json!({ "networks": routed }));
        return Err(e);
    }
    Ok(())
}

// ---- 읽기 ----

/// 복구 시험 목록(새것부터)
#[utoipa::path(get, path = "/recovery-checks", tag = "backups",
    responses((status = 200, body = List<Resource<RecoveryCheckSpec, RecoveryCheckStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_checks(
    State(state): State<Arc<AppState>>,
) -> Result<Json<List<RecoveryCheck>>, ApiError> {
    let (revision, mut items) = state.cluster.list::<RecoveryCheckSpec>()?;
    items.sort_by_key(|c| std::cmp::Reverse(c.id));
    Ok(Json(List { revision, items }))
}

#[utoipa::path(get, path = "/recovery-checks/{key}", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<RecoveryCheckSpec, RecoveryCheckStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_check(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<RecoveryCheck>, ApiError> {
    Ok(Json(lookup::<RecoveryCheckSpec>(&state.cluster, &key)?))
}

// ---- 표시(취소·뒷정리·넘기기) ----

/// 상태를 `edit`으로 바꿔 쓴다(그사이 스케줄러가 썼으면 다시 읽어). `edit`이 `None`이면 쓰지 않고 지금 것을 돌려준다.
async fn mark(
    state: &AppState,
    key: &str,
    edit: impl Fn(&RecoveryCheck) -> Result<Option<RecoveryCheckStatus>, ApiError>,
) -> Result<RecoveryCheck, ApiError> {
    let c = &state.cluster;
    for _ in 0..10 {
        let check = lookup::<RecoveryCheckSpec>(c, key)?;
        let Some(status) = edit(&check)? else {
            return Ok(check);
        };
        match c
            .update_status_checked::<RecoveryCheckSpec>(check.id, check.revision, &status)
            .await
        {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => return lookup::<RecoveryCheckSpec>(c, &check.id.to_string()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the recovery check kept changing; try again",
    ))
}

fn not_kept(check: &RecoveryCheck) -> ApiError {
    ApiError::conflict(
        ERR_NOT_KEPT,
        format!(
            "recovery check {:?} is not keeping a VM (state {})",
            check.name,
            serde_json::to_value(check.status.state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default()
        ),
    )
}

/// 도는 시험이면 지금 시도를 치우고 `cancelled`로 끝내게 하고, 켜 둔(`kept`) 시험이면 VM·거품을 치우고 `cancelled`로
/// 끝내게 한다. 이미 끝났으면 그대로 돌려준다.
#[utoipa::path(post, path = "/recovery-checks/{key}/actions/cancel", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<RecoveryCheckSpec, RecoveryCheckStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn cancel_check(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<RecoveryCheck>, ApiError> {
    let check = mark(&state, &key, |k| {
        if k.status.state.is_finished() || k.status.cancel_requested {
            return Ok(None);
        }
        let mut s = k.status.clone();
        s.cancel_requested = true;
        Ok(Some(s))
    })
    .await?;
    audit.detail(format!("recovery-check cancel {}", check.name));
    Ok(Json(check))
}

/// 켜 둔(`kept`) 시험의 뒷정리: 시험 VM·거품을 지우고 `passed`로 끝내게 한다(결과는 이미 백업에 있다). `kept`가 아니면
/// 409 `recovery_check_not_kept`.
#[utoipa::path(post, path = "/recovery-checks/{key}/actions/cleanup", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<RecoveryCheckSpec, RecoveryCheckStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn cleanup_check(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<RecoveryCheck>, ApiError> {
    let check = mark(&state, &key, |k| {
        // 이미 청했고 아직 치우는 중이면 그대로
        if k.status.cleanup_requested && !k.status.state.is_finished() {
            return Ok(None);
        }
        if k.status.state != orbivisor_types::recovery_check::CheckState::Kept
            || k.status.promote.is_some()
        {
            return Err(not_kept(k));
        }
        let mut s = k.status.clone();
        s.cleanup_requested = true;
        Ok(Some(s))
    })
    .await?;
    audit.detail(format!("recovery-check cleanup {}", check.name));
    Ok(Json(check))
}

/// `POST /recovery-checks/{key}/actions/promote` 본문(설계 §3.3)
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PromoteBody {
    /// 원본 네트워크 → 넘긴 VM의 NIC를 붙일 네트워크(맵에 없는 원본은 원본 그대로)
    #[serde(default)]
    #[schema(default)]
    pub networks: BTreeMap<String, String>,
}

/// 켜 둔(`kept`) 시험 VM을 운영으로 넘긴다: 스케줄러가 VM을 끄고, NIC를 원본 네트워크(또는 `networks`의 대상)로 되돌리고,
/// 시험 라벨을 떼고, 거품을 지운 뒤 `promoted`로 끝낸다. VM은 꺼진 채 남는다(사람이 켬 — 같은 주소의 원본이 아직 돌 수
/// 있다; 원본이 그 고정 주소를 쥐고 있으면 넘기기는 `status.error`에 까닭을 적고 `kept`로 남는다). `kept`가 아니면 409
/// `recovery_check_not_kept`, 대상 네트워크가 없거나 맵의 원본이 이 시험의 네트워크가 아니면 400, 대상 네트워크에
/// `network.assign`이 없으면 403. VM 이름은 바꾸지 않는다(시험 VM 이름 그대로).
#[utoipa::path(post, path = "/recovery-checks/{key}/actions/promote", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    request_body(content = Option<PromoteBody>),
    responses((status = 200, body = Resource<RecoveryCheckSpec, RecoveryCheckStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn promote_check(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    body: Option<Json<PromoteBody>>,
) -> Result<Json<RecoveryCheck>, ApiError> {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let c = &state.cluster;
    let current = lookup::<RecoveryCheckSpec>(c, &key)?;
    audit.detail(format!("recovery-check promote {}", current.name));
    let req = PromoteRequest {
        networks: body.networks,
        remapped: false,
    };
    let sources: BTreeSet<&String> = current
        .status
        .bubbles
        .keys()
        .chain(current.spec.networks.keys())
        .collect();
    if let Some(from) = req.networks.keys().find(|k| !sources.contains(k)) {
        return Err(ApiError::bad_request(format!(
            "network {from:?} is not a network of this check's VM (give the source networks: {})",
            sources
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let map = orbivisor_types::recovery_check::promote_networks(&current, &req);
    for to in map.values() {
        if to != USER_NETWORK && c.get_by_name::<NetworkSpec>(to)?.is_none() {
            return Err(ApiError::bad_request(format!(
                "network {to:?} not found; map it to an existing network in networks"
            )));
        }
    }
    state
        .authz
        .require_networks(&principal, map.values().map(String::as_str))?;
    // 시험 VM의 허용 주소 NIC(계획 139-2, 백업에서 온 것)를 운영 네트워크로 넘기면 그 네트워크의 `network.config`
    for id in current.status.attempts.iter().filter_map(|a| a.vm_id) {
        let Some(vm) = c.get::<orbivisor_types::vm::VmSpec>(id)? else {
            continue;
        };
        for nic in vm
            .spec
            .nics
            .iter()
            .filter(|n| !n.allowed_addresses.is_empty())
        {
            if let Some(to) = map.get(&nic.network) {
                crate::vms::require_allowed_addresses(&state, &principal, to)?;
            }
        }
    }
    let check = mark(&state, &key, |k| {
        if k.status.promote.is_some() {
            return Ok(None);
        }
        if k.status.state != orbivisor_types::recovery_check::CheckState::Kept
            || k.status.cleanup_requested
            || k.status.cancel_requested
        {
            return Err(not_kept(k));
        }
        let mut s = k.status.clone();
        s.promote = Some(req.clone());
        s.error = None;
        Ok(Some(s))
    })
    .await?;
    Ok(Json(check))
}

/// 끝난 시험 기록을 지운다. 끝나지 않았거나 이 시험의 VM·거품이 남았으면 409 `recovery_check_leftovers`.
#[utoipa::path(delete, path = "/recovery-checks/{key}", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_check(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<StatusCode, ApiError> {
    let c = &state.cluster;
    let check = lookup::<RecoveryCheckSpec>(c, &key)?;
    audit.detail(format!("recovery-check delete {}", check.name));
    if !check.status.state.is_finished() {
        return Err(ApiError::conflict(
            ERR_LEFTOVERS,
            format!(
                "recovery check {:?} has not finished; cancel it (or clean up the kept VM) first",
                check.name
            ),
        ));
    }
    let (vms, networks) = leftovers(c, &check)?;
    if !vms.is_empty() || !networks.is_empty() {
        let mut what: Vec<String> = vms.iter().map(|v| format!("VM {v}")).collect();
        what.extend(networks.iter().map(|n| format!("network {n}")));
        let mut e = ApiError::conflict(
            ERR_LEFTOVERS,
            format!(
                "recovery check {:?} left {}; delete them first",
                check.name,
                what.join(", ")
            ),
        );
        e.details = Some(serde_json::json!({ "vms": vms, "networks": networks }));
        return Err(e);
    }
    match c.delete::<RecoveryCheckSpec>(check.id, None).await {
        Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
        Err(e) => return Err(e.into()),
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---- 복구 지점 찾기(§2) ----

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PointsQuery {
    /// VM 이름이나 id. 이름이 지금 VM과 지운 VM(백업에 남은 이름) 둘에 맞으면 지금 VM이다.
    pub vm: String,
    /// 이 시각(유닉스 초) 이후(같거나 뒤)의 백업은 의심 뒤로 본다(공격 시각을 알 때).
    #[serde(default)]
    #[param(nullable = false)]
    pub before: Option<u64>,
}

/// VM 하나의 모든 `ready` 백업(풀·저장소)을 새것부터 판정하고 권하는 복구 지점을 고른다(설계 §2). 볼 수 있는 백업만 센다.
/// VM이 없고 그 이름의 백업도 없으면 404 `vm_not_found`.
#[utoipa::path(get, path = "/backups/recovery-points", tag = "backups",
    params(PointsQuery),
    responses((status = 200, body = RecoveryPoints), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn recovery_points_of(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(q): Query<PointsQuery>,
) -> Result<Json<RecoveryPoints>, ApiError> {
    let c = &state.cluster;
    let all = c.list::<BackupSpec>()?.1;
    let id = match Uuid::try_parse(&q.vm) {
        Ok(id) => Some(id),
        Err(_) => match c.get_by_name::<VmSpec>(&q.vm)? {
            Some(vm) => Some(vm.id),
            // 지운 VM: 그 이름으로 남은 가장 새 백업의 VM
            None => all
                .iter()
                .filter(|b| b.spec.vm_name == q.vm)
                .max_by_key(|b| b.status.created_at)
                .map(|b| b.spec.vm),
        },
    };
    let known = id.is_some_and(|id| {
        all.iter().any(|b| b.spec.vm == id) || c.get::<VmSpec>(id).is_ok_and(|v| v.is_some())
    });
    let Some(id) = id.filter(|_| known) else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "vm_not_found",
            format!("VM {:?} not found and no backups carry that name", q.vm),
        ));
    };
    let owners = Owners::load(c)?;
    let visible = state.authz.filter_by(&principal, all, |b| {
        Owned::object(owners.backup(b.spec.vm, b.spec.vm_spec.folder))
    })?;
    // 랜섬웨어 사건이 열려 있으면(계획 203) 의심이 시작되기 앞의 것부터 권한다.
    let before = [q.before, crate::ransomware::distrust_after(c, id)?];
    let before = before.into_iter().flatten().min();
    Ok(Json(recovery_points(&visible, id, before)))
}
