//! DPM API(계획 93 §13, 93-6): `GET /dpm`(설정·리더 전원 관리자의 마지막 판단과 추천·노드마다 단계·아낀 Wh), `POST /dpm/preview`
//! (바꿀 설정을 미리 넣어 본 판단 — 같은 순수 함수), `POST /dpm/recommendations/{id}/apply`(리더가 다시 확인한 뒤 실행).

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_types::dpm::{
    Asker, DpmActionKind, DpmBoard, DpmMembership, DpmMode, DpmPlan, DpmSettings, NodePowerSpec,
    PowerBy, PowerPhase, WakeKind, WakeMethod, WakeVerified, saved_wh,
};
use orbivisor_types::node::{DPM, NodeSpec};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::task::{Task, TaskSpec, TaskStatus};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal, unix_now};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::state::AppState;

/// 노드 하나의 전원 단계(전원 관리 설정이 있는 노드)
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DpmNodeView {
    pub node: Uuid,
    /// 노드 이름
    pub name: String,
    pub phase: PowerPhase,
    /// 이 단계에 들어온 때(유닉스 초, 모르면 0)
    pub since: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub by: Option<PowerBy>,
    pub dpm: DpmMembership,
    /// 깨우기 방법(차례대로)
    pub wake: Vec<WakeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub wake_verified: Option<WakeVerified>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub last_error: Option<String>,
    /// 최근 대기 기록(50개까지)의 대기 횟수
    pub cycles: u32,
    /// 그 기록의 아낀 Wh 합(대기 중이면 지금까지 근사)
    pub saved_wh: u64,
}

/// `GET /dpm`
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DpmStatus {
    /// 지금 DPM 설정(기본값 포함)
    pub settings: DpmSettings,
    /// 리더 전원 관리자의 마지막 판단·추천·최근 행동(리더가 아직 판단하지 않았거나 닿지 않으면 없다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub board: Option<DpmBoard>,
    /// 전원 관리 설정이 있는 노드(이름 순)
    pub nodes: Vec<DpmNodeView>,
    /// 대기(`standby`·`wake_failed`) 노드 수
    pub standby: u32,
    /// 모든 노드의 아낀 Wh 합(근사)
    pub saved_wh: u64,
}

fn settings_of(state: &AppState) -> Result<DpmSettings, ApiError> {
    Ok(crate::settings::current(&state.cluster)?
        .spec
        .energy
        .and_then(|e| e.dpm)
        .unwrap_or_default())
}

/// DPM 상태: 설정, 리더 전원 관리자의 마지막 판단(끄기를 멈춘 까닭·노드마다 후보 아닌 까닭·추천·최근 행동), 전원 관리 설정이
/// 있는 노드의 단계와 아낀 Wh. 루트 `cluster.read`.
#[utoipa::path(get, path = "/dpm", tag = "nodes",
    responses((status = 200, body = DpmStatus), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_dpm(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<DpmStatus>, ApiError> {
    state.authorize(&principal, Action::Read, NodeSpec::KIND)?;
    let settings = settings_of(&state)?;
    let board = match crate::score::status(&state).await {
        Ok(s) => s.dpm,
        Err(e) => {
            tracing::debug!(error = %e.message, "cannot read the DPM board from the leader");
            None
        }
    };
    let now = unix_now();
    let (_, powers) = state.cluster.list::<NodePowerSpec>()?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let mut views: Vec<DpmNodeView> = powers
        .iter()
        .map(|p| {
            let node = nodes.iter().find(|n| n.id == p.id);
            let idle = node.and_then(crate::node_power::idle_w);
            let s = &p.status;
            DpmNodeView {
                node: p.id,
                name: p.name.clone(),
                phase: s.phase,
                since: s.since,
                by: s.by,
                dpm: p.spec.dpm,
                wake: p.spec.wake.iter().map(WakeMethod::kind).collect(),
                wake_verified: s.wake_verified.clone(),
                last_error: s.last_error.clone(),
                cycles: u32::try_from(s.cycles.len()).unwrap_or(u32::MAX),
                saved_wh: s
                    .cycles
                    .iter()
                    .filter_map(|c| {
                        c.saved_wh
                            .or_else(|| saved_wh(c, idle, p.spec.standby_w, now))
                    })
                    .sum(),
            }
        })
        .collect();
    views.sort_by(|a, b| a.name.cmp(&b.name));
    let standby = views
        .iter()
        .filter(|v| matches!(v.phase, PowerPhase::Standby | PowerPhase::WakeFailed))
        .count();
    Ok(Json(DpmStatus {
        settings,
        board,
        saved_wh: views.iter().map(|v| v.saved_wh).sum(),
        standby: u32::try_from(standby).unwrap_or(u32::MAX),
        nodes: views,
    }))
}

/// 지금 DPM 설정에 `patch`(준 칸만 — `PATCH /settings`의 `energy.dpm`과 같음)를 얹고 검사한다(400).
pub(crate) fn merge_settings(
    current: &DpmSettings,
    patch: &serde_json::Map<String, serde_json::Value>,
) -> Result<DpmSettings, ApiError> {
    let mut value = serde_json::to_value(current).map_err(ApiError::internal)?;
    if let Some(obj) = value.as_object_mut() {
        for (k, v) in patch {
            obj.insert(k.clone(), v.clone());
        }
    }
    let next: DpmSettings = serde_json::from_value(value)
        .map_err(|e| ApiError::bad_request(format!("energy.dpm: {e}")))?;
    next.validate()
        .map_err(|e| ApiError::bad_request(format!("energy.dpm: {e}")))?;
    Ok(next)
}

/// `POST /dpm/preview`의 몸
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DpmPreviewRequest {
    /// 지금 설정에 얹어 볼 DPM 설정(준 칸만 — `PATCH /settings`의 `energy.dpm`과 같은 꼴). 없으면 지금 설정
    #[serde(default)]
    #[schema(value_type = Option<Object>, nullable = false, default)]
    pub settings: Option<serde_json::Map<String, serde_json::Value>>,
}

/// `POST /dpm/preview`의 답
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct DpmPreview {
    /// 본 설정(얹은 뒤)
    pub settings: DpmSettings,
    pub plan: DpmPlan,
}

/// DPM 미리 보기: 지금 클러스터를 설정(`settings`를 얹은 것)으로 판단해 본다 — 리더의 전원 관리자와 같은 순수 함수이고 아무것도
/// 바꾸지 않는다. 끌 노드와 계획(`off`), 깨울 노드(`wake`), 끄기를 멈춘 까닭(`hold`), 노드마다 후보가 아닌 첫 까닭(`skipped`). 설정이
/// 틀리면 400, 모든 노드가 `dpm`을 알아야 한다(409 `cluster_upgrading`). 루트 `cluster.read`.
#[utoipa::path(post, path = "/dpm/preview", tag = "nodes",
    request_body = DpmPreviewRequest,
    responses((status = 200, body = DpmPreview), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn preview_dpm(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<DpmPreviewRequest>,
) -> Result<Json<DpmPreview>, ApiError> {
    state.authorize(&principal, Action::Read, NodeSpec::KIND)?;
    require_feature(&state.cluster, DPM)?;
    let current = settings_of(&state)?;
    let settings = match &req.settings {
        Some(patch) => merge_settings(&current, patch)?,
        None => current,
    };
    let prepared =
        crate::power_manager::prepare(&state, unix_now(), Some(settings.clone())).await?;
    let plan = tokio::task::spawn_blocking(move || prepared.plan())
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(DpmPreview { settings, plan }))
}

/// 추천을 적용한다(모드 `recommend`): 리더가 지금 상태로 다시 확인한 뒤 끄기(비우기 Task, 202)나 깨우기(첫 깨우기 시도 Task,
/// 202)를 시작한다. 리더가 아니면 409 `recommendation_stale`(리더에 보낼 것), 없는 추천 404 `recommendation_not_found`, 모드가
/// 바뀌었거나 노드 단계가 바뀌었으면 409 `recommendation_stale`, 다시 본 판정이 거절하면 409 `dpm_refused`(`details.code`). admin.
#[utoipa::path(post, path = "/dpm/recommendations/{id}/apply", tag = "nodes",
    params(("id" = String, Path, description = "recommendation id")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn apply_dpm_recommendation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Operate, NodePowerSpec::KIND)?;
    require_feature(&state.cluster, DPM)?;
    let cluster = &state.cluster;
    let leader = cluster.members().leader;
    if leader != Some(cluster.id()) {
        let name = leader
            .and_then(|id| cluster.get::<NodeSpec>(id.0).ok().flatten())
            .map_or_else(
                || "the leader node".to_string(),
                |n| format!("node {:?}", n.name),
            );
        return Err(ApiError::conflict(
            "recommendation_stale",
            format!(
                "DPM recommendations are applied on the leader node, which checks them again; send the request to {name}"
            ),
        ));
    }
    let _one = state.dpm.apply.lock().await;
    let id = Uuid::parse_str(&id).ok();
    let found = state
        .placement
        .read()
        .dpm
        .and_then(|b| b.recommendations.into_iter().find(|r| Some(r.id) == id));
    let Some(rec) = found else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "recommendation_not_found",
            "the recommendation is gone; recommendations are recomputed every run",
        ));
    };
    let stale = |why: String| {
        ApiError::conflict(
            "recommendation_stale",
            format!(
                "the recommendation is stale ({why}); recommendations are recomputed every run"
            ),
        )
    };
    let now = unix_now();
    let prepared = crate::power_manager::prepare(&state, now, None).await?;
    if prepared.collected.settings.mode != DpmMode::Recommend {
        return Err(stale("DPM is no longer in recommend mode".into()));
    }
    let node = crate::resources::lookup::<NodeSpec>(cluster, &rec.node.to_string())?;
    let task = match rec.action {
        DpmActionKind::Standby => {
            let target = rec.node;
            let (hold, verdict) = tokio::task::spawn_blocking(move || {
                (prepared.plan().hold, prepared.judge(target, Asker::Dpm))
            })
            .await
            .map_err(ApiError::internal)?;
            if let Some(hold) = hold {
                let code = serde_json::to_value(hold)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default();
                let mut e = ApiError::conflict(
                    "dpm_refused",
                    format!("the cluster cannot put a node in standby now ({code})"),
                );
                e.details = Some(serde_json::json!({ "code": code, "detail": "cluster hold" }));
                return Err(e);
            }
            verdict.map_err(|skip| crate::node_power::refused(&node, &skip))?;
            crate::node_power::begin_standby(&state, &node, PowerBy::Dpm, None, now).await?
        }
        DpmActionKind::Wake => {
            let phase = prepared
                .collected
                .nodes
                .iter()
                .find(|n| n.id == rec.node)
                .map(|n| n.status.phase);
            if phase != Some(PowerPhase::Standby) {
                return Err(stale(format!(
                    "node {:?} is no longer in standby",
                    node.name
                )));
            }
            crate::node_power::begin_wake(&state, &node, PowerBy::Dpm, now).await?
        }
        DpmActionKind::Revert => return Err(stale("not an action to apply".into())),
    };
    audit.detail(format!("dpm recommendation {}", rec.id));
    state.placement.update(|b| {
        if let Some(d) = b.dpm.as_mut() {
            d.recommendations.retain(|r| r.id != rec.id);
            d.push_action(orbivisor_types::dpm::DpmAction {
                at: now,
                node: node.id,
                name: node.name.clone(),
                action: rec.action,
                detail: format!("recommendation applied by {}", principal.name),
            });
        }
    });
    Ok((StatusCode::ACCEPTED, Json(task)))
}
