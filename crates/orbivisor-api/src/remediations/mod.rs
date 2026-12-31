//! 승인형 AI 운영(계획 204). 리더가 울리는 경보로 조치 제안을 열고 결과를 확인하고, 맡은 노드가 도우미로 조사한다([`run`]).
//! 여기는 정책과 조치 제안의 API다.
//!
//! 권한: 정책은 루트 `cluster.read`·`cluster.admin`, 조치 제안 보기는 루트 `alert.read`(요약은 조사 계정의 눈으로 쓴 글이라 대상만 볼 수
//! 있는 사람에게 보이면 다른 폴더의 이름이 샌다), 거절은 루트 `alert.manage`. 승인은 거기에 더해 그 조치를 직접 할 수 있는 사람만이다 —
//! 승인하는 사람의 주체로 미리 보기를 다시 돌리고 실행한다.

mod run;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::ai::{AiApprove, AiProposalKind, AiWarning};
use orbivisor_types::auth::UserSpec;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::node::AI_REMEDIATION;
use orbivisor_types::remediation::{
    self as types, Approval, Approved, ProposedAction, Remediation, RemediationPolicy,
    RemediationPolicySpec, RemediationPolicyStatus, RemediationSpec, RemediationState,
    RemediationStatus,
};
use orbivisor_types::resource::Resource;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::ai::proposal;
use crate::ai::tools::dispatch::AiCallTag;
use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::backups::now;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::limit::ClientIp;
use crate::resources::{CreateRequest, List, UpdateRequest, check_name, if_match, lookup};
use crate::state::AppState;

pub use run::{RemediationRunner, RemediationRunnerConfig};

const MAX_NOTE_CHARS: usize = 500;
/// 실행한 결과를 적다 실패하면 1초마다 이만큼 다시 한다.
const RECORD_TRIES: usize = 30;

type Policy = Resource<RemediationPolicySpec, RemediationPolicyStatus>;
type Item = Resource<RemediationSpec, RemediationStatus>;

// ---- 정책 ----

fn check_spec(state: &AppState, spec: &RemediationPolicySpec) -> Result<String, ApiError> {
    require_feature(&state.cluster, AI_REMEDIATION)?;
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let account = state.cluster.get::<UserSpec>(spec.account)?;
    account
        .map(|u| u.name)
        .ok_or_else(|| ApiError::bad_request("the account does not exist"))
}

/// 만들면 경보가 울릴 때 클러스터의 자료가 도우미의 공급자로 간다. `enabled`는 기본으로 꺼져 있다.
#[utoipa::path(post, path = "/remediation-policies", tag = "alerts",
    request_body = CreateRequest<RemediationPolicySpec>,
    responses((status = 201, body = Resource<RemediationPolicySpec, RemediationPolicyStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_remediation_policy(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Json(req): Json<CreateRequest<RemediationPolicySpec>>,
) -> Result<(StatusCode, Json<Policy>), ApiError> {
    check_name(&req.name)?;
    let account = check_spec(&state, &req.spec)?;
    let mut policy: RemediationPolicy = Resource::new(req.name, req.spec);
    policy.labels = req.labels;
    policy.revision = state.cluster.create(&policy).await?;
    audit.detail(format!(
        "remediation-policy create {} account={account} enabled={}",
        policy.name, policy.spec.enabled
    ));
    Ok((StatusCode::CREATED, Json(policy)))
}

/// 이름 차례. 경보 하나에 여럿이 맞으면 켜진 것 가운데 첫째가 조사한다.
#[utoipa::path(get, path = "/remediation-policies", tag = "alerts",
    responses((status = 200, body = List<Resource<RemediationPolicySpec, RemediationPolicyStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_remediation_policies(
    State(state): State<Arc<AppState>>,
) -> Result<Json<List<Policy>>, ApiError> {
    let (revision, mut items) = state.cluster.list::<RemediationPolicySpec>()?;
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(List { revision, items }))
}

#[utoipa::path(get, path = "/remediation-policies/{key}", tag = "alerts",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<RemediationPolicySpec, RemediationPolicyStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_remediation_policy(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<Policy>, ApiError> {
    Ok(Json(lookup::<RemediationPolicySpec>(&state.cluster, &key)?))
}

/// 스펙 전체를 바꾼다. 끄거나 계정을 바꾸면 하던 조사는 다음 도구 호출에서 멈춘다. 이미 올라온 제안은 남는다.
#[utoipa::path(put, path = "/remediation-policies/{key}", tag = "alerts",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = UpdateRequest<RemediationPolicySpec>,
    responses((status = 200, body = Resource<RemediationPolicySpec, RemediationPolicyStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn update_remediation_policy(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateRequest<RemediationPolicySpec>>,
) -> Result<Json<Policy>, ApiError> {
    let policy = lookup::<RemediationPolicySpec>(&state.cluster, &key)?;
    let account = check_spec(&state, &req.spec)?;
    state
        .cluster
        .update_spec(policy.id, if_match(&headers)?, req.labels, &req.spec)
        .await?;
    audit.detail(format!(
        "remediation-policy update {} account={account} enabled={}",
        policy.name, req.spec.enabled
    ));
    let id = policy.id.to_string();
    Ok(Json(lookup::<RemediationPolicySpec>(&state.cluster, &id)?))
}

/// 정책을 지운다. 그 정책이 연 조치 제안은 남는다.
#[utoipa::path(delete, path = "/remediation-policies/{key}", tag = "alerts",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_remediation_policy(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let policy = lookup::<RemediationPolicySpec>(&state.cluster, &key)?;
    state
        .cluster
        .delete::<RemediationPolicySpec>(policy.id, if_match(&headers)?)
        .await?;
    audit.detail(format!("remediation-policy delete {}", policy.name));
    Ok(StatusCode::NO_CONTENT)
}

// ---- 조치 제안 ----

/// `principal`에게 보일 것. 조사 계정이 로그나 감사 기록을 읽고 쓴 요약은 그 권한이 없는 사람에게 비워서 준다
/// (`status.needs`는 남는다).
fn shown(state: &AppState, principal: &Principal, mut r: Remediation) -> Remediation {
    let may = |p: &_| state.authz.allows(principal, *p, AuthzTarget::Root);
    if !r.status.needs.iter().all(may) {
        r.status.summary.clear();
        r.status.evidence.clear();
    }
    r
}

/// 최근에 연 것부터. 끝난 것은 90일 뒤에 지운다. 근거와, 끝난 것의 요청 본문은 뺀다(하나를 읽으면 있다).
#[utoipa::path(get, path = "/remediations", tag = "alerts",
    responses((status = 200, body = List<Resource<RemediationSpec, RemediationStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_remediations(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<List<Item>>, ApiError> {
    let (revision, items) = state.cluster.list::<RemediationSpec>()?;
    let mut items: Vec<_> = (items.into_iter())
        .map(|r| shown(&state, &principal, r))
        .collect();
    for r in &mut items {
        r.status.evidence.clear();
        if let (Some(_), Some(p)) = (r.status.closed_at, &mut r.status.proposal) {
            p.request.body = None;
        }
    }
    items.sort_by(|a, b| (b.spec.opened, &b.name).cmp(&(a.spec.opened, &a.name)));
    Ok(Json(List { revision, items }))
}

#[utoipa::path(get, path = "/remediations/{key}", tag = "alerts",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<RemediationSpec, RemediationStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_remediation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<Item>, ApiError> {
    let r = lookup::<RemediationSpec>(&state.cluster, &key)?;
    Ok(Json(shown(&state, &principal, r)))
}

/// 제안한 조치를 지금 실행하면 달라질 것. 부른 사람의 권한으로 서버가 계산한다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct RemediationPreview {
    /// 도우미의 제안 카드와 같은 꼴(`AiProposalView.preview`)
    pub preview: Value,
    /// 지금은 실행할 수 없다.
    pub blocked: bool,
    /// 승인할 때 그대로 돌려보낸다.
    pub preview_hash: String,
    /// 서버가 요청과 미리 보기에서 계산한 경고
    pub warnings: Vec<AiWarning>,
}

fn waiting(r: &Remediation) -> Result<&ProposedAction, ApiError> {
    (r.status.proposal.as_ref())
        .filter(|p| {
            r.status.state == RemediationState::Proposed && p.at + types::PROPOSAL_SECS > now()
        })
        .ok_or_else(|| {
            ApiError::conflict(
                "remediation_not_waiting",
                format!("remediation {:?} is not waiting for approval", r.name),
            )
        })
}

async fn preview(
    state: &AppState,
    principal: &Principal,
    ip: IpAddr,
    r: &Remediation,
    p: &ProposedAction,
) -> Result<RemediationPreview, ApiError> {
    let tag = AiCallTag::new(r.id, 0, "remediation");
    let done = proposal::recheck(state, principal, ip, p.kind, &p.request, tag).await?;
    let mut warnings = proposal::warnings(p.kind, &p.request, p.action.vm_action(), &done.preview);
    // 이름에 숨긴 글이 모델을 속여 엉뚱한 대상을 고르게 했을 수 있다.
    let one = matches!(p.kind, AiProposalKind::VmAction | AiProposalKind::NodeDrain);
    let mut alerts = std::iter::once(&r.spec.alert).chain(&r.spec.related);
    if one && !alerts.any(|a| a.subject.name == p.target) {
        let message = format!(
            "{} is not the target of any alert in this investigation; check why it was chosen.",
            p.target
        );
        warnings.push(AiWarning::new("target_without_alert", message).with("object", &*p.target));
    }
    Ok(RemediationPreview {
        preview_hash: proposal::preview_hash(p.kind, &done.preview),
        warnings,
        blocked: done.blocked,
        preview: done.preview,
    })
}

/// 승인하기 전에 볼 것. 그 조치를 직접 할 권한이 없으면 403이고, 승인도 할 수 없다. 승인을 기다리는 것이 아니면 409
/// `remediation_not_waiting`.
#[utoipa::path(get, path = "/remediations/{key}/preview", tag = "alerts",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = RemediationPreview), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn preview_remediation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    ClientIp(ip): ClientIp,
    Path(key): Path<String>,
) -> Result<Json<RemediationPreview>, ApiError> {
    let r = lookup::<RemediationSpec>(&state.cluster, &key)?;
    let p = waiting(&r)?;
    Ok(Json(preview(&state, &principal, ip, &r, p).await?))
}

/// 조치 제안의 상태를 `edit`으로 바꿔 쓴다(그사이 다른 노드가 썼으면 다시 읽어).
async fn mark(
    cluster: &Cluster,
    key: &str,
    edit: impl Fn(&Remediation) -> Result<RemediationStatus, ApiError>,
) -> Result<Remediation, ApiError> {
    for _ in 0..10 {
        let r = lookup::<RemediationSpec>(cluster, key)?;
        let status = edit(&r)?;
        match cluster
            .update_status_checked::<RemediationSpec>(r.id, r.revision, &status)
            .await
        {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => return lookup::<RemediationSpec>(cluster, &r.id.to_string()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the remediation kept changing; try again",
    ))
}

/// 승인한다. 필요한 수가 차면 저장된 요청을 **마지막에 승인한 사람의 주체로** 실행한다. 몸의 `preview_hash`는 그 사람이 본
/// 미리 보기의 것이어야 한다. 실행 직전에 다시 계산한 것과 다르면 아무것도 하지 않고 409 `proposal_stale`(`details`가 새 미리 보기).
/// API 토큰과 조사 계정으로는 승인할 수 없다(403 `person_required`). 같은 사람이 두 번 승인하면 409 `already_approved`.
#[utoipa::path(post, path = "/remediations/{key}/approve", tag = "alerts",
    params(("key" = String, Path, description = "id or name")),
    request_body = AiApprove,
    responses((status = 200, body = Resource<RemediationSpec, RemediationStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn approve_remediation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    ClientIp(ip): ClientIp,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<AiApprove>,
) -> Result<Json<Item>, ApiError> {
    require_feature(&state.cluster, AI_REMEDIATION)?;
    let r = lookup::<RemediationSpec>(&state.cluster, &key)?;
    let p = waiting(&r)?;
    if principal.token.is_some() || principal.user == r.spec.account {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "person_required",
            "a signed-in person other than the investigation account must approve this",
        ));
    }
    let now_shown = preview(&state, &principal, ip, &r, p).await?;
    if now_shown.preview_hash != req.preview_hash {
        let mut e = ApiError::conflict(
            "proposal_stale",
            "the cluster changed since you saw the preview; review the new one and approve again",
        );
        e.details = serde_json::to_value(&now_shown).ok();
        return Err(e);
    }
    if now_shown.blocked {
        return Err(ApiError::bad_request(
            "this action is blocked (see its preview) and cannot be approved",
        )
        .with_code("proposal_blocked"));
    }
    let mut status = r.status.clone();
    // 앞서 승인한 사람이 지금도 같은 미리 보기를 승인할 수 있어야 센다(그사이 권한을 잃었을 수 있다).
    status.approvals.clear();
    for a in &r.status.approvals {
        let Some(who) = state.principal_for(a.user)? else {
            continue;
        };
        let again = preview(&state, &who, Ipv4Addr::LOCALHOST.into(), &r, p).await;
        if again.is_ok_and(|s| !s.blocked && s.preview_hash == a.preview_hash) {
            status.approvals.push(a.clone());
        }
    }
    let mine = Approval {
        user: principal.user,
        name: principal.name.clone(),
        at: now(),
        preview_hash: req.preview_hash,
    };
    let what = format!(
        "remediation approve {} {} {}",
        r.name,
        p.action.as_str(),
        p.target
    );
    let ready = match types::approve(&mut status.approvals, mine, r.spec.approvals) {
        Approved::Already => {
            return Err(ApiError::conflict(
                "already_approved",
                "you already approved this; another person must approve it too",
            ));
        }
        Approved::Waiting => false,
        Approved::Ready => {
            status.applied_at = Some(now());
            // 승인하기 전에 잠깐 풀린 것은 이 조치가 고친 것이 아니다.
            status.clear_since = None;
            status.enter(RemediationState::Applying, now(), "");
            true
        }
    };
    // 리비전을 보고 쓴다: 둘이 함께 승인해도 실행은 한 번이다.
    state
        .cluster
        .update_status_checked::<RemediationSpec>(r.id, r.revision, &status)
        .await
        .map_err(|e| match e {
            ClusterError::Rejected(Rejection::RevisionMismatch { .. }) => ApiError::conflict(
                "busy",
                "the remediation changed while you approved it; look at it again",
            ),
            e => e.into(),
        })?;
    let id = r.id.to_string();
    if !ready {
        audit.detail(format!("{what} (waiting for another approval)"));
        let r = lookup::<RemediationSpec>(&state.cluster, &id)?;
        return Ok(Json(shown(&state, &principal, r)));
    }
    audit.detail(what);
    let reason = format!("AI remediation {} approved", r.name);
    let request = proposal::apply_request(&principal, ip, &r.name, reason, &p.request)?;
    // 승인한 사람이 화면을 닫아도 결과는 적는다.
    let done = tokio::spawn({
        let state = state.clone();
        async move {
            let (applied, result) = proposal::send(&state, request).await;
            let edit = |r: &Remediation| {
                let mut status = r.status.clone();
                status.task = (result["task"].as_str()).and_then(|t| Uuid::parse_str(t).ok());
                if status.state != RemediationState::Applying {
                    // 결과를 기다리던 리더가 이미 닫았다.
                } else if applied {
                    status.enter(RemediationState::Verifying, now(), "");
                } else {
                    let why = format!(
                        "{}: {}",
                        result["code"].as_str().unwrap_or("error"),
                        result["message"].as_str().unwrap_or_default()
                    );
                    status.enter(RemediationState::Unresolved, now(), &why);
                }
                Ok(status)
            };
            // 조치는 이미 실행했다. 잠깐의 오류(선거)로 결과를 잃지 않게 다시 쓴다.
            for _ in 0..RECORD_TRIES {
                match mark(&state.cluster, &id, edit).await {
                    Err(e) if e.status.is_server_error() => {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    done => return done,
                }
            }
            mark(&state.cluster, &id, edit).await
        }
    });
    let r = done.await.map_err(ApiError::internal)??;
    Ok(Json(shown(&state, &principal, r)))
}

/// `POST /remediations/{key}/reject` 본문
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RejectRemediation {
    /// 까닭(500자까지)
    #[serde(default)]
    #[schema(default)]
    pub note: String,
}

/// 승인을 기다리는 제안을 거절한다. 아무것도 바꾸지 않는다. 같은 대상은 6시간 동안 다시 조사하지 않는다.
#[utoipa::path(post, path = "/remediations/{key}/reject", tag = "alerts",
    params(("key" = String, Path, description = "id or name")),
    request_body = RejectRemediation,
    responses((status = 200, body = Resource<RemediationSpec, RemediationStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn reject_remediation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<RejectRemediation>,
) -> Result<Json<Item>, ApiError> {
    if req.note.chars().count() > MAX_NOTE_CHARS {
        return Err(ApiError::bad_request(format!(
            "note must be at most {MAX_NOTE_CHARS} characters"
        )));
    }
    let r = mark(&state.cluster, &key, |r| {
        waiting(r)?;
        let mut status = r.status.clone();
        status.rejected_by = Some(principal.name.clone());
        status.enter(RemediationState::Rejected, now(), &req.note);
        Ok(status)
    })
    .await?;
    audit.detail(format!("remediation reject {}", r.name));
    Ok(Json(shown(&state, &principal, r)))
}
