//! `/ai/settings`(admin — API 키는 쓰기 전용, 응답은 `has_api_key`만)와 `/ai/disclosure`(`assistant.use` — 무엇이 어디로
//! 나가는지). 모두 기능 `ai-assistant`를 모든 노드가 알 때만(409 `cluster_upgrading`). 꺼져 있으면 설정 끝점 밖의 `/ai/*`는
//! 404 `ai_disabled`다(계획 84 §8.1).

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use orbivisor_types::ai::{
    AI_ASSISTANT_NAME, AiAssistant, AiAssistantSpec, AiDisclosure, AiSettingsView,
};
use orbivisor_types::node::{AI_ASSISTANT, NodeSpec};
use orbivisor_types::resource::{Resource, ResourceSpec};

use crate::auth::{Action, Principal};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::if_match;
use crate::state::AppState;

fn stored(state: &AppState) -> Result<Option<AiAssistant>, ApiError> {
    Ok(state
        .cluster
        .get_by_name::<AiAssistantSpec>(AI_ASSISTANT_NAME)?)
}

fn view(stored: Option<&AiAssistant>) -> AiSettingsView {
    match stored {
        Some(s) => AiSettingsView::new(&s.spec, Some(s.revision)),
        None => AiSettingsView::new(&AiAssistantSpec::default(), None),
    }
}

/// 요청을 저장할 spec으로: 빠지거나 빈 API 키는 저장된 키를 두고, 주소·CA를 다듬고, 도구 묶음·egress 노드를 정렬한다.
fn settings_of(
    state: &AppState,
    mut spec: AiAssistantSpec,
    stored: Option<&AiAssistantSpec>,
) -> Result<AiAssistantSpec, ApiError> {
    if spec.api_key.as_deref().is_none_or(str::is_empty) {
        spec.api_key = stored.and_then(|s| s.api_key.clone());
    }
    spec.base_url = spec
        .base_url
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty());
    spec.ca_pem = spec
        .ca_pem
        .map(|pem| pem.replace("\r\n", "\n").trim().to_string())
        .filter(|pem| !pem.is_empty());
    spec.notice = spec.notice.filter(|n| !n.trim().is_empty());
    spec.tools.sort();
    spec.tools.dedup();
    spec.egress_nodes.sort();
    spec.egress_nodes.dedup();
    spec.validate().map_err(ApiError::bad_request)?;
    for name in &spec.egress_nodes {
        if state.cluster.get_by_name::<NodeSpec>(name)?.is_none() {
            return Err(ApiError::bad_request(format!(
                "egress_nodes: no node named {name:?}"
            )));
        }
    }
    Ok(spec)
}

/// AI 도우미 설정(API 키는 있는지만). 둔 적이 없으면 기본값(꺼짐, `revision` 없음)이다. admin만 읽는다.
#[utoipa::path(get, path = "/ai/settings", tag = "ai",
    responses((status = 200, body = AiSettingsView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_ai_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<AiSettingsView>, ApiError> {
    state.authorize(&principal, Action::Read, AiAssistantSpec::KIND)?;
    require_feature(&state.cluster, AI_ASSISTANT)?;
    Ok(Json(view(stored(&state)?.as_ref())))
}

/// AI 도우미 설정을 통째로 둔다. `api_key`를 빼거나 빈 글이면 저장된 키를 둔다(쓰기 전용 — 응답에는 `has_api_key`만).
/// `base_url`은 https만, `egress_nodes`는 있는 노드 이름이어야 한다(400). 모든 노드가 `ai-assistant`를 알아야 한다
/// (409 `cluster_upgrading`).
#[utoipa::path(put, path = "/ai/settings", tag = "ai",
    params(("If-Match" = Option<u64>, Header)),
    request_body = AiAssistantSpec,
    responses((status = 200, body = AiSettingsView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn put_ai_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    headers: HeaderMap,
    Json(req): Json<AiAssistantSpec>,
) -> Result<Json<AiSettingsView>, ApiError> {
    state.authorize(&principal, Action::Write, AiAssistantSpec::KIND)?;
    let expected = if_match(&headers)?;
    require_feature(&state.cluster, AI_ASSISTANT)?;
    let old = stored(&state)?;
    let spec = settings_of(&state, req, old.as_ref().map(|s| &s.spec))?;
    match old {
        Some(old) => {
            if spec != old.spec {
                state
                    .cluster
                    .update_spec(old.id, expected, old.labels, &spec)
                    .await?;
            }
        }
        None => {
            let created: AiAssistant = Resource::new(AI_ASSISTANT_NAME, spec);
            state.cluster.create(&created).await?;
        }
    }
    Ok(Json(view(stored(&state)?.as_ref())))
}

/// 무엇이 클러스터 밖으로 나가는지: 공급자 호스트·모델·켠 도구 묶음과 묶음마다 보내는 자료·가리기·보존·관리자 문구·보내지
/// 않는 것. `assistant.use`가 있으면 누구나 읽는다. 꺼져 있으면 404 `ai_disabled`.
#[utoipa::path(get, path = "/ai/disclosure", tag = "ai",
    responses((status = 200, body = AiDisclosure), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_ai_disclosure(
    State(state): State<Arc<AppState>>,
) -> Result<Json<AiDisclosure>, ApiError> {
    require_feature(&state.cluster, AI_ASSISTANT)?;
    let spec = stored(&state)?.map(|s| s.spec).unwrap_or_default();
    if !spec.enabled {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "ai_disabled",
            "the AI assistant is turned off; an administrator can turn it on in Settings",
        ));
    }
    Ok(Json(AiDisclosure::new(&spec)))
}
