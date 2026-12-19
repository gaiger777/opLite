//! `/ai/settings`(admin — API 키는 쓰기 전용, 응답은 `has_api_key`만)·`/ai/settings/test`(연결 시험)와 `/ai/disclosure`(`assistant.use` — 무엇이 어디로
//! 나가는지), 대화(`/ai/conversations` — 목록·만들기·보기·지우기·`sent`·`messages`·`stream`(SSE)·`cancel`)와 `/ai/usage`.
//! 모두 기능 `ai-assistant`를 모든 노드가 알 때만(409 `cluster_upgrading`). 꺼져 있으면 설정 끝점 밖의 `/ai/*`는
//! 404 `ai_disabled`다(계획 84 §8.1).
//!
//! 대화는 집 노드의 로컬 파일이다(§4.4): 받은 노드가 인증·`assistant.use`를 보고, 집이 다른 노드면 노드 사이 RPC
//! (`AiCall`·`AiStream`)로 묻는다. 집 노드는 대화 주인을 다시 맞춘다 — 남의 대화는 없는 것처럼 404, admin은 메타만.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::{Stream, StreamExt};
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::{AiAnswer, AiOp, AiRecord, AiStreamRequest};
use orbivisor_types::ai::{
    AI_ASSISTANT_NAME, AiAccepted, AiApprove, AiAsk, AiAssistant, AiAssistantSpec, AiCancelled,
    AiContextRef, AiConversationList, AiConversationView, AiDisclosure, AiMcpTest, AiMessage,
    AiProposalState, AiProposalView, AiProviderError, AiSentView, AiSeqEvent, AiSettingsTest,
    AiSettingsView, AiUsageView, AiUserUsage,
};
use orbivisor_types::auth::UserSpec;
use orbivisor_types::node::{
    AI_ASSISTANT, AI_LOG_TOOLS, AI_MCP_CLIENT, AI_MCP_SERVER, AI_OPENAI_COMPATIBLE, NodeSpec,
};
use orbivisor_types::resource::{Resource, ResourceSpec};
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::client::{ClientConfig, ModelError, ModelRequest, check_ca_pem};
use super::proposal;
use super::redact::truncate_chars;
use super::service::{
    Home, PEER_TIMEOUT, enabled_spec, from_fault, is_admin, node_name, peer_call, peer_nodes,
    stored_spec,
};
use super::store;
use super::tools::dispatch::Caller;
use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::limit::ClientIp;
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

/// 공급자 주소를 견줄 꼴로(풀리면 정규화한 URL에서 끝의 `/`를 뗀 것)
fn endpoint(spec: &AiAssistantSpec) -> String {
    let raw = spec.base_url().trim();
    let url = reqwest::Url::parse(raw).map_or_else(|_| raw.to_string(), String::from);
    url.trim_end_matches('/').to_string()
}

/// 요청을 저장할 spec으로: 빠지거나 빈 API 키는 저장된 키를 두고, 주소·CA를 다듬고, 도구 묶음·egress 노드를 정렬한다.
/// 저장된 키가 있는데 주소(`base_url` — 스킴·호스트·포트·경로 어느 것이든)나 `ca_pem`이나 공급자를 바꾸면 같은 요청에
/// `api_key`가 있어야 한다(400) — 저장된 키가 새 주소로 조용히 따라가지 않는다. 키가 선택인 OpenAI 호환 공급자(계획 125)는
/// 400 대신 저장된 키를 버린다(로컬 모델로 옮기며 키를 지우는 길).
fn settings_of(
    state: &AppState,
    mut spec: AiAssistantSpec,
    stored: Option<&AiAssistantSpec>,
) -> Result<AiAssistantSpec, ApiError> {
    let key_given = spec.api_key.as_deref().is_some_and(|k| !k.is_empty());
    if !key_given {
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
    if let Some(old) = stored.filter(|old| old.api_key.is_some())
        && !key_given
        && (endpoint(old) != endpoint(&spec)
            || old.ca_pem != spec.ca_pem
            || old.provider != spec.provider)
    {
        if spec.needs_api_key() {
            return Err(ApiError::bad_request(
                "changing base_url, ca_pem or provider needs api_key in the same request; the stored key is not sent to a new address",
            ));
        }
        spec.api_key = None;
    }
    mcp_secrets_of(&mut spec, stored)?;
    spec.validate().map_err(ApiError::bad_request)?;
    if let Some(pem) = &spec.ca_pem {
        check_ca_pem(pem).map_err(|e| ApiError::bad_request(format!("ca_pem {e}")))?;
    }
    for name in &spec.egress_nodes {
        if state.cluster.get_by_name::<NodeSpec>(name)?.is_none() {
            return Err(ApiError::bad_request(format!(
                "egress_nodes: no node named {name:?}"
            )));
        }
    }
    Ok(spec)
}

/// 바깥 MCP 서버의 비밀(계획 125-3 — 쓰기 전용): 준 값은 쓰고 빈 글은 지우며, 빠진 이름은 저장된 값을 둔다. 다만 주소나
/// 머리 이름이 바뀐 서버의 비밀은 따라가지 않는다(400 — 다시 준다, API 키와 같은 규칙). 없는 서버 이름의 비밀은 400.
fn mcp_secrets_of(
    spec: &mut AiAssistantSpec,
    stored: Option<&AiAssistantSpec>,
) -> Result<(), ApiError> {
    let given = std::mem::take(&mut spec.mcp_secrets);
    for server in &mut spec.mcp_servers {
        server.url = server.url.trim().to_string();
        server.header = server
            .header
            .take()
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty());
        server.tools.sort();
        server.tools.dedup();
    }
    for name in given.keys() {
        if !spec.mcp_servers.iter().any(|s| &s.name == name) {
            return Err(ApiError::bad_request(format!(
                "mcp_secrets: there is no server named {:?}",
                truncate_chars(name, 32)
            )));
        }
    }
    for server in &spec.mcp_servers {
        match given.get(&server.name) {
            Some(secret) if secret.is_empty() => {}
            Some(secret) => {
                spec.mcp_secrets.insert(server.name.clone(), secret.clone());
            }
            None => {
                let Some(old) = stored else { continue };
                let Some(secret) = old.mcp_secrets.get(&server.name) else {
                    continue;
                };
                let same = old.mcp_servers.iter().any(|o| {
                    o.name == server.name && o.url == server.url && o.header() == server.header()
                });
                if !same {
                    return Err(ApiError::bad_request(format!(
                        "mcp_secrets[{}]: changing the url or header of a server needs its secret again; the stored secret is not sent to a new address",
                        server.name
                    )));
                }
                spec.mcp_secrets.insert(server.name.clone(), secret.clone());
            }
        }
    }
    Ok(())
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
/// 저장된 키가 있을 때 `base_url`이나 `ca_pem`을 바꾸려면 같은 요청에 `api_key`를 다시 줘야 한다(400 — 저장된 키가 새
/// 주소로 가지 않게 — OpenAI 호환 공급자는 키를 버린다). `base_url`은 https(`allow_http`면 루프백·사설 IP의 http — 키는
/// 루프백에만), `ca_pem`은 풀리는 PEM 인증서만, `egress_nodes`는 있는 노드 이름이어야 한다(400). 모든 노드가 `ai-assistant`를
/// 알아야 하고, 공급자 `openai_compatible`·`allow_http`는 `ai-openai-compatible`도, `mcp_server`는 `ai-mcp-server`도 알아야
/// 한다(409 `cluster_upgrading`).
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
    // 옛 노드는 새 공급자·`allow_http`를 풀지 못한다(계획 125).
    if req.provider != orbivisor_types::ai::AiProvider::Anthropic || req.allow_http {
        require_feature(&state.cluster, AI_OPENAI_COMPATIBLE)?;
    }
    // 옛 노드는 `mcp_server`를 풀지 못한다(계획 125-2).
    if req.mcp_server {
        require_feature(&state.cluster, AI_MCP_SERVER)?;
    }
    // 옛 노드는 `mcp_servers`·`mcp_secrets`를 풀지 못한다(계획 125-3).
    if !req.mcp_servers.is_empty() || !req.mcp_secrets.is_empty() {
        require_feature(&state.cluster, AI_MCP_CLIENT)?;
    }
    // 옛 노드는 묶음 `logs`를 풀지 못한다(계획 138-4).
    if req.tools.contains(&orbivisor_types::ai::AiToolGroup::Logs) {
        require_feature(&state.cluster, AI_LOG_TOOLS)?;
    }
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

/// AI 도우미 설정을 지운다(API 키 포함) — 한 번도 저장하지 않은 상태로 돌아간다(꺼짐, `GET`은 기본값). 키를 클러스터에서
/// 없애는 길이고(키만 지우는 PUT은 없다), 노드를 앞 판으로 내리기 전에 하는 일이다. `If-Match`를 지킨다(412). 이 노드에서
/// 도는 질문은 멈추고, 다른 노드의 질문은 다음 모델 호출에서 끝난다. 대화 파일은 그대로다(주인이 지우거나 보존 기간 뒤에
/// 지워진다). 둔 적이 없어도 204다.
#[utoipa::path(delete, path = "/ai/settings", tag = "ai",
    params(("If-Match" = Option<u64>, Header)),
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_ai_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, AiAssistantSpec::KIND)?;
    let expected = if_match(&headers)?;
    require_feature(&state.cluster, AI_ASSISTANT)?;
    audit.detail("ai.settings.delete".to_string());
    if let Some(old) = stored(&state)? {
        state
            .cluster
            .delete::<AiAssistantSpec>(old.id, expected)
            .await?;
        state.ai.cancel_all();
    }
    Ok(StatusCode::NO_CONTENT)
}

/// 무엇이 클러스터 밖으로 나가는지: 공급자 호스트·모델·켠 도구 묶음과 묶음마다 보내는 자료·가리기·보존·관리자 문구·보내지
/// 않는 것. `assistant.use`가 있으면 누구나 읽는다. 꺼져 있으면 404 `ai_disabled`.
#[utoipa::path(get, path = "/ai/disclosure", tag = "ai",
    responses((status = 200, body = AiDisclosure), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_ai_disclosure(
    State(state): State<Arc<AppState>>,
) -> Result<Json<AiDisclosure>, ApiError> {
    require_feature(&state.cluster, AI_ASSISTANT)?;
    Ok(Json(AiDisclosure::new(&enabled_spec(&state)?)))
}

/// 연결 시험의 응답 토큰(생각 + 글)
const TEST_MAX_TOKENS: u32 = 16;

/// 연결 시험의 오류: 분류·HTTP 상태와 **서버가 쓴** 고정 문구뿐이다 — 공급자의 응답 몸은 돌려주지 않는다(시험 끝점이
/// 임의 주소의 응답을 읽어 주는 길이 되지 않게).
fn provider_error(e: &ModelError) -> AiProviderError {
    AiProviderError {
        code: e.code().into(),
        status: e.status,
        message: e.summary().into(),
    }
}

/// 이 노드가 공급자에 연결해도 되나(`egress_nodes`가 비었거나 이 노드가 그 안에 있다)
fn egress_here(state: &AppState, spec: &AiAssistantSpec) -> bool {
    spec.egress_nodes.is_empty() || spec.egress_nodes.contains(&node_name(state))
}

/// 답할 수 있는 egress 노드(이름 순)
fn egress_peers(state: &AppState, spec: &AiAssistantSpec) -> Vec<(NodeId, String, String)> {
    peer_nodes(state)
        .into_iter()
        .filter(|(_, _, name)| spec.egress_nodes.contains(name))
        .collect()
}

/// `op`를 egress 노드에 넘긴다(이름 순 — 닿지 않으면 다음 노드). 하나도 닿지 않으면 503 `node_unreachable`.
async fn forward_to_egress(
    state: &AppState,
    spec: &AiAssistantSpec,
    op: AiOp,
) -> Result<AiAnswer, ApiError> {
    let mut last = None;
    for (node, addr, _) in egress_peers(state, spec) {
        match peer_call(state, node, &addr, op.clone()).await {
            Err(fault) if fault.status == 503 => last = Some(fault),
            reply => return reply.map_err(from_fault),
        }
    }
    Err(match last {
        Some(fault) => from_fault(fault),
        None => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "node_unreachable",
            format!(
                "none of the egress nodes is reachable ({})",
                spec.egress_nodes.join(", ")
            ),
        ),
    })
}

/// 이 노드에서 저장된 설정으로 작은 요청 하나를 보내 본다. 켜기 전에도 된다(관리자가 키를 시험한다).
pub(crate) async fn run_settings_test(state: &AppState) -> Result<AiSettingsTest, ApiError> {
    let spec = stored_spec(state)?;
    if spec.needs_api_key() && spec.api_key.is_none() {
        return Err(ApiError::bad_request("no API key is stored"));
    }
    if !egress_here(state, &spec) {
        return Err(ApiError::conflict(
            "ai_egress_node",
            format!(
                "this node does not connect to the provider; egress nodes: {}",
                spec.egress_nodes.join(", ")
            ),
        ));
    }
    let config = ClientConfig {
        first_byte: Duration::from_secs(20),
        total: Duration::from_secs(30),
        retries: 0,
        ..ClientConfig::default()
    };
    let request = ModelRequest {
        max_tokens: TEST_MAX_TOKENS,
        messages: vec![serde_json::json!({ "role": "user", "content": "ping" })],
        ..ModelRequest::new(&spec)
    };
    let started = Instant::now();
    let result = match super::client::from_spec(&spec, config) {
        Ok(client) => client.call(&request, &mut |_| {}).await,
        Err(e) => Err(e),
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    Ok(match result {
        Ok(response) => AiSettingsTest {
            ok: true,
            model: Some(response.model),
            latency_ms,
            error: None,
            // 로컬 모델(Ollama)이면 올라간 문맥 길이 — 작으면 웹이 늘리라고 알린다(계획 125).
            context_tokens: match spec.provider {
                orbivisor_types::ai::AiProvider::OpenaiCompatible => {
                    super::openai::ollama_context(&spec).await
                }
                orbivisor_types::ai::AiProvider::Anthropic => None,
            },
        },
        Err(e) => AiSettingsTest {
            ok: false,
            model: None,
            latency_ms,
            error: Some(provider_error(&e)),
            context_tokens: None,
        },
    })
}

/// 저장된 설정(주소·CA·키·모델)으로 `max_tokens: 16`짜리 요청 하나를 보내 본다. 답한 모델·걸린 시간·오류 분류만 돌려준다
/// (공급자가 답하지 않아도 200 — `ok: false`와 `error`; `error.message`는 분류마다 서버가 쓴 고정 문구이고 공급자의
/// 응답 글은 돌려주지 않는다). **꺼져 있어도 된다** — 관리자가 켜기 전에 키를 시험하는 일이고
/// 감사에 남는다. 키가 없으면 400. `egress_nodes`가 있는데 이 노드가 그 안에 없으면 egress 노드로 넘겨 거기서 보낸다
/// (하나도 닿지 않으면 503 `node_unreachable`).
#[utoipa::path(post, path = "/ai/settings/test", tag = "ai",
    responses((status = 200, body = AiSettingsTest), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn test_ai_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<Json<AiSettingsTest>, ApiError> {
    state.authorize(&principal, Action::Write, AiAssistantSpec::KIND)?;
    require_feature(&state.cluster, AI_ASSISTANT)?;
    let spec = stored_spec(&state)?;
    if spec.needs_api_key() && spec.api_key.is_none() {
        return Err(ApiError::bad_request("no API key is stored"));
    }
    let result = if egress_here(&state, &spec) {
        run_settings_test(&state).await?
    } else {
        match forward_to_egress(&state, &spec, AiOp::Test).await? {
            AiAnswer::Tested(result) => result,
            _ => return Err(ApiError::internal("unexpected answer to the settings test")),
        }
    };
    audit.detail(match &result.error {
        None => "ai.settings.test ok".to_string(),
        Some(e) => format!("ai.settings.test failed code={}", e.code),
    });
    Ok(Json(result))
}

/// 이 노드에서 등록한 바깥 MCP 서버 하나를 열고 도구 목록을 읽어 본다(계획 125-3). 없는 이름은 404.
pub(crate) async fn run_mcp_test(state: &AppState, name: &str) -> Result<AiMcpTest, ApiError> {
    let spec = stored_spec(state)?;
    if !egress_here(state, &spec) {
        return Err(ApiError::conflict(
            "ai_egress_node",
            format!(
                "this node does not connect outside; egress nodes: {}",
                spec.egress_nodes.join(", ")
            ),
        ));
    }
    super::mcp_client::test(&spec, name).await.ok_or_else(|| {
        ApiError::not_found(format!(
            "no MCP server named {:?}",
            truncate_chars(name, 32)
        ))
    })
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct McpTestRequest {
    /// 등록한 서버 이름
    pub name: String,
}

/// 등록한 바깥 MCP 서버를 시험한다(admin, 계획 125-3): egress 노드에서 열고(`initialize`) 도구 목록을 읽는다. 답은 서버가 내놓은
/// 도구 이름(허용 목록을 고를 때)이거나 오류 글이다. 감사에 남는다.
#[utoipa::path(post, path = "/ai/mcp-servers/test", tag = "ai",
    request_body = McpTestRequest,
    responses((status = 200, body = AiMcpTest), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn test_mcp_server(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<McpTestRequest>,
) -> Result<Json<AiMcpTest>, ApiError> {
    state.authorize(&principal, Action::Write, AiAssistantSpec::KIND)?;
    require_feature(&state.cluster, AI_ASSISTANT)?;
    require_feature(&state.cluster, AI_MCP_CLIENT)?;
    let spec = stored_spec(&state)?;
    let result = if egress_here(&state, &spec) {
        run_mcp_test(&state, &req.name).await?
    } else {
        match forward_to_egress(
            &state,
            &spec,
            AiOp::McpTest {
                name: req.name.clone(),
            },
        )
        .await?
        {
            AiAnswer::McpTested(result) => result,
            _ => {
                return Err(ApiError::internal(
                    "unexpected answer to the MCP server test",
                ));
            }
        }
    };
    audit.detail(format!(
        "ai.mcp.test server={} ok={} tools={}",
        truncate_chars(&req.name, 32),
        result.ok,
        result.tools.len()
    ));
    Ok(Json(result))
}

// ---- 대화 ----

/// 기능과 켜짐을 본다(대화 끝점 공통): 409 `cluster_upgrading`, 404 `ai_disabled`.
fn ready(state: &AppState) -> Result<AiAssistantSpec, ApiError> {
    require_feature(&state.cluster, AI_ASSISTANT)?;
    enabled_spec(state)
}

fn unexpected() -> ApiError {
    ApiError::internal("unexpected answer from the assistant's node")
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ConversationsParams {
    /// admin만: 이 사용자(이름이나 id)의 대화 메타
    pub user: Option<String>,
    /// admin만: 모든 사용자의 대화 메타
    pub all: Option<bool>,
}

/// 내 대화 목록(메타 — 고친 시각이 새 것부터). 모든 노드의 것을 모은다. admin은 `?user=`·`?all=true`로 남의 대화
/// 메타도 본다(내용은 아니다). 답하지 않은 노드는 `unreachable`에.
#[utoipa::path(get, path = "/ai/conversations", tag = "ai", params(ConversationsParams),
    responses((status = 200, body = AiConversationList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_conversations(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(params): Query<ConversationsParams>,
) -> Result<Json<AiConversationList>, ApiError> {
    // 꺼져 있어도 목록은 본다(사용자가 자기 기록을 찾아 지울 수 있게).
    require_feature(&state.cluster, AI_ASSISTANT)?;
    let user = if params.all == Some(true) || params.user.is_some() {
        if !is_admin(&state, &principal) {
            return Err(ApiError::forbidden());
        }
        match &params.user {
            None => None,
            Some(who) => Some(match who.parse::<Uuid>() {
                Ok(id) => id,
                Err(_) => state
                    .cluster
                    .get_by_name::<UserSpec>(who)?
                    .map(|u| u.id)
                    .ok_or_else(|| ApiError::not_found("user not found"))?,
            }),
        }
    } else {
        Some(principal.user)
    };
    let op = AiOp::List {
        user,
        viewer: principal.user,
        token: principal.token,
    };
    let mut conversations = match state.ai.local_call(&state, op.clone()).await? {
        AiAnswer::Conversations(list) => list,
        _ => return Err(unexpected()),
    };
    let mut unreachable = Vec::new();
    let peers = peer_nodes(&state);
    let asks = peers.iter().map(|(node, addr, name)| {
        let (state, op) = (&state, op.clone());
        async move { (name.clone(), peer_call(state, *node, addr, op).await) }
    });
    for (name, reply) in crate::fan_out::gather(asks.collect()).await {
        match reply {
            Ok(AiAnswer::Conversations(list)) => conversations.extend(list),
            _ => unreachable.push(name),
        }
    }
    conversations.sort_by_key(|c| std::cmp::Reverse((c.updated, c.id)));
    Ok(Json(AiConversationList {
        conversations,
        unreachable,
    }))
}

/// 질문 하나를 집 노드에 적는다: 새 대화면 이 노드(또는 egress 노드)가 집이 된다.
async fn record_ask(
    state: &Arc<AppState>,
    spec: &AiAssistantSpec,
    caller: Caller,
    conversation: Option<Uuid>,
    question: String,
    context: Option<AiContextRef>,
) -> Result<AiAccepted, ApiError> {
    let answer = match conversation {
        Some(id) => {
            let op = AiOp::Record(AiRecord::Ask {
                conversation,
                asker: caller.to_asker(),
                question,
                context,
            });
            state.ai.conversation_call(state, id, op).await?
        }
        None if egress_here(state, spec) => {
            let (id, turn) = state.ai.ask(state, caller, None, question, context).await?;
            AiAnswer::Accepted {
                conversation: id,
                turn,
            }
        }
        None => {
            let op = AiOp::Record(AiRecord::Ask {
                conversation: None,
                asker: caller.to_asker(),
                question,
                context,
            });
            forward_to_egress(state, spec, op).await?
        }
    };
    match answer {
        AiAnswer::Accepted { conversation, turn } => Ok(AiAccepted {
            id: conversation,
            turn,
        }),
        _ => Err(unexpected()),
    }
}

/// 새 대화를 시작한다(첫 질문). 202와 대화 id·차례 번호를 돌려주고, 답은 `stream`으로 온다. 대화는 이 노드에 산다
/// (`egress_nodes`가 있고 이 노드가 그 안에 없으면 egress 노드에). 한도: 사용자당 동시 둘·노드당 여덟(429 `ai_busy`),
/// 하루 토큰 예산(429 `ai_budget`).
#[utoipa::path(post, path = "/ai/conversations", tag = "ai", request_body = AiAsk,
    responses((status = 202, body = AiAccepted), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_conversation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    ClientIp(ip): ClientIp,
    audit: AuditNote,
    headers: HeaderMap,
    Json(req): Json<AiAsk>,
) -> Result<(StatusCode, Json<AiAccepted>), ApiError> {
    let spec = ready(&state)?;
    let caller = Caller::from_request(&state, &principal, &headers, ip)?;
    let chars = req.question.chars().count();
    let accepted = record_ask(&state, &spec, caller, None, req.question, req.context).await?;
    audit.detail(format!(
        "ai.conversation.create conversation={} chars={chars}",
        accepted.id
    ));
    Ok((StatusCode::ACCEPTED, Json(accepted)))
}

/// 대화의 화면 기록(가명을 푼 글 — `stream`과 같은 이벤트열). 주인만 본다 — 남의 대화는 404. admin은 남의 대화의
/// 메타만 받는다(`meta_only: true`; `admin_transcripts`가 켜져 있으면 내용도).
#[utoipa::path(get, path = "/ai/conversations/{id}", tag = "ai", params(("id" = Uuid, Path)),
    responses((status = 200, body = AiConversationView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_conversation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(id): Path<Uuid>,
) -> Result<Json<AiConversationView>, ApiError> {
    ready(&state)?;
    let op = AiOp::Get {
        conversation: id,
        user: principal.user,
        token: principal.token,
        admin: is_admin(&state, &principal),
        sent: false,
    };
    match state.ai.conversation_call(&state, id, op).await? {
        AiAnswer::Conversation(view) => Ok(Json(*view)),
        _ => Err(unexpected()),
    }
}

/// 대화를 바로 지운다(주인만 — 도는 차례는 멈춘다). 감사 줄은 남는다.
#[utoipa::path(delete, path = "/ai/conversations/{id}", tag = "ai", params(("id" = Uuid, Path)),
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_conversation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    // 꺼져 있어도 자기 대화는 지울 수 있다.
    require_feature(&state.cluster, AI_ASSISTANT)?;
    let op = AiOp::Delete {
        conversation: id,
        user: principal.user,
        token: principal.token,
    };
    state.ai.conversation_call(&state, id, op).await?;
    audit.detail(format!("ai.conversation.delete conversation={id}"));
    Ok(StatusCode::NO_CONTENT)
}

/// 이 대화에서 공급자에 실제로 보낸 요청 몸들(가린 뒤 — API 키는 없다). 무엇이 클러스터 밖으로 나갔는지 직접 본다.
/// 주인만(`admin_transcripts`가 켜져 있으면 admin도).
#[utoipa::path(get, path = "/ai/conversations/{id}/sent", tag = "ai", params(("id" = Uuid, Path)),
    responses((status = 200, body = AiSentView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_conversation_sent(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(id): Path<Uuid>,
) -> Result<Json<AiSentView>, ApiError> {
    ready(&state)?;
    let op = AiOp::Get {
        conversation: id,
        user: principal.user,
        token: principal.token,
        admin: is_admin(&state, &principal),
        sent: true,
    };
    match state.ai.conversation_call(&state, id, op).await? {
        AiAnswer::Sent(view) => Ok(Json(view)),
        _ => Err(unexpected()),
    }
}

/// 대화에 이어 묻는다(주인만). 202와 차례 번호를 돌려준다. 앞 질문이 아직 돌고 있으면 429 `ai_busy`, 대화가 크기
/// 한도에 이르렀으면 409 `ai_conversation_full`(새 대화를 시작한다).
#[utoipa::path(post, path = "/ai/conversations/{id}/messages", tag = "ai",
    params(("id" = Uuid, Path)), request_body = AiMessage,
    responses((status = 202, body = AiAccepted), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn post_message(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    ClientIp(ip): ClientIp,
    audit: AuditNote,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(req): Json<AiMessage>,
) -> Result<(StatusCode, Json<AiAccepted>), ApiError> {
    let spec = ready(&state)?;
    let caller = Caller::from_request(&state, &principal, &headers, ip)?;
    let chars = req.text.chars().count();
    let accepted = record_ask(&state, &spec, caller, Some(id), req.text, req.context).await?;
    audit.detail(format!(
        "ai.conversation.message conversation={id} turn={} chars={chars}",
        accepted.turn
    ));
    Ok((StatusCode::ACCEPTED, Json(accepted)))
}

/// 도는 차례를 멈춘다(주인만). 멈춘 차례는 API 기록에서 빠지고 다음 질문은 깨끗하게 이어진다.
#[utoipa::path(post, path = "/ai/conversations/{id}/cancel", tag = "ai", params(("id" = Uuid, Path)),
    responses((status = 200, body = AiCancelled), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn cancel_conversation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(id): Path<Uuid>,
) -> Result<Json<AiCancelled>, ApiError> {
    ready(&state)?;
    let op = AiOp::Record(AiRecord::Cancel {
        conversation: id,
        user: principal.user,
        token: principal.token,
    });
    match state.ai.conversation_call(&state, id, op).await? {
        AiAnswer::Cancelled { cancelled } => Ok(Json(AiCancelled { cancelled })),
        _ => Err(unexpected()),
    }
}

// ---- 제안 ----

/// 제안 하나(계획 카드): 승인 때 부를 요청과 **서버가 계산한** 미리 보기, 상태. 만료는 읽을 때 판정한다(만든 뒤 15분).
/// 그 대화의 주인만 본다 — 남의 제안·없는 제안은 같은 404다.
#[utoipa::path(get, path = "/ai/proposals/{id}", tag = "ai", params(("id" = String, Path)),
    responses((status = 200, body = AiProposalView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_proposal(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(id): Path<String>,
) -> Result<Json<AiProposalView>, ApiError> {
    ready(&state)?;
    Ok(Json(proposal::get(&state, &id, &principal).await?))
}

/// 제안을 승인해 적용한다(그 대화의 주인만 — 남의 제안은 404; API 토큰은 그 토큰이 만든 대화의 제안만). 몸의
/// `preview_hash`는 **사람이 본 카드**(`AiProposalView.preview_hash`)의 것이어야 한다 — 지금 제안의 것과 다르면 아무것도
/// 하지 않고 409 `proposal_stale`(`details`가 지금 카드). 서버가 **이 요청의 주체로** 미리 보기를 다시 돌려 제안 때의
/// 것과 견준다: 달라졌으면 아무것도 하지 않고 409 `proposal_stale`(`details`가 새 미리 보기를 담은 제안 — 보고 다시
/// 승인한다). 같으면 저장된 요청을 이 요청의 세션·토큰과 **지금 권한**으로 보통 API에 보낸다(그 끝점의 권한·검사·할당량이
/// 그대로 든다) — 변경 출처 `assistant`, 변경 이유 `AI proposal <id> approved`. 답은 결과를 적은 제안이다: `state`가
/// `applied`(`result.task`가 Task id)거나 `failed`(`result.code`·`result.message`). 제안한 뒤 권한을 잃었으면 403(대상이
/// 안 보이면 404)이고 제안은 그대로 남는다. 막힌 제안은 400 `proposal_blocked`, 만료는 409 `proposal_expired`, 이미
/// 끝난 제안은 409 `proposal_resolved`, 다른 승인이 진행 중이면 409 `proposal_busy`.
#[utoipa::path(post, path = "/ai/proposals/{id}/approve", tag = "ai", params(("id" = String, Path)),
    request_body = AiApprove,
    responses((status = 200, body = AiProposalView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn approve_proposal(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    ClientIp(ip): ClientIp,
    audit: AuditNote,
    Path(id): Path<String>,
    Json(req): Json<AiApprove>,
) -> Result<Json<AiProposalView>, ApiError> {
    ready(&state)?;
    let shown: String = id.chars().take(64).collect();
    audit.detail(format!("ai.proposal.approve proposal={shown}"));
    let view = proposal::approve(&state, &principal, ip, &id, &req.preview_hash)
        .await
        .inspect_err(|e| {
            audit.detail(format!(
                "ai.proposal.approve proposal={shown} refused={}",
                e.code
            ));
        })?;
    let result = view.result.as_ref();
    audit.detail(format!(
        "ai.proposal.approve proposal={} conversation={} kind={} state={} status={} task={}",
        view.id,
        view.conversation,
        proposal::kind_str(view.kind),
        if view.state == AiProposalState::Applied {
            "applied"
        } else {
            "failed"
        },
        result.map_or(0, |r| r["status"].as_u64().unwrap_or(0)),
        result.and_then(|r| r["task"].as_str()).unwrap_or("-"),
    ));
    Ok(Json(view))
}

/// 제안을 거절한다(그 대화의 주인만 — 남의 제안은 404). 아무것도 바꾸지 않는다. 만료·끝난 제안은 409.
#[utoipa::path(post, path = "/ai/proposals/{id}/reject", tag = "ai", params(("id" = String, Path)),
    responses((status = 200, body = AiProposalView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn reject_proposal(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(id): Path<String>,
) -> Result<Json<AiProposalView>, ApiError> {
    ready(&state)?;
    let view = proposal::reject(&state, &id, &principal).await?;
    audit.detail(format!(
        "ai.proposal.reject proposal={} conversation={}",
        view.id, view.conversation
    ));
    Ok(Json(view))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct StreamParams {
    /// 이 `seq`보다 뒤의 이벤트부터(기본 0 — 처음부터). `Last-Event-ID` 머리가 있으면 그 값이 이긴다.
    pub after: Option<u64>,
}

fn sse_event(e: &AiSeqEvent) -> Event {
    let data = serde_json::to_value(&e.event).unwrap_or_default();
    Event::default()
        .id(e.seq.to_string())
        .event(data["type"].as_str().unwrap_or("message"))
        .data(data.to_string())
}

/// 대화의 흐름(SSE): 기록을 다시 보낸 뒤 실시간으로 잇는다. 이벤트 이름은 `turn_start`·`user`·`progress`·`text`·
/// `tool_call`·`tool_result`·`evidence`·`proposal`·`proposal_update`·`notice`·`usage`·`turn_end`·`error`, `data`는 그
/// 이벤트의 JSON(`AiEvent`), `id`는 `seq`다. 끊기면 `Last-Event-ID`(또는 `?after=`)로 다시 잇는다. `notice`의
/// `stream_reset`을 받으면 마지막 `usage`(없으면 `turn_start`) 뒤의 `text`·`progress`를 버린다. 주인만.
#[utoipa::path(get, path = "/ai/conversations/{id}/stream", tag = "ai",
    params(("id" = Uuid, Path), StreamParams, ("Last-Event-ID" = Option<u64>, Header)),
    responses((status = 200, content_type = "text/event-stream", body = String,
               description = "server-sent events; each data line is an AiEvent"),
              (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn stream_conversation(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    ClientIp(ip): ClientIp,
    Path(id): Path<Uuid>,
    Query(params): Query<StreamParams>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    ready(&state)?;
    let caller = Caller::from_request(&state, &principal, &headers, ip)?;
    // 사용자당 열린 흐름 수(429 `ai_busy`) — 흐름이 닫히면 자리를 놓는다.
    let slot = state.ai.stream_slot(principal.user)?;
    let after = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .or(params.after)
        .unwrap_or(0);
    let req = AiStreamRequest {
        conversation: id,
        user: principal.user,
        token: principal.token,
        admin: is_admin(&state, &principal),
        after,
    };
    let home = state.ai.home(&state, id).await?;
    let events = match &home {
        Home::Local => state.ai.local_stream(&state, &req).await?,
        Home::Remote(node, addr) => {
            let peers = state.peers.clone().ok_or_else(|| {
                ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "node_unreachable",
                    "no node-to-node connection",
                )
            })?;
            peers
                .ai_stream(*node, addr, req, PEER_TIMEOUT)
                .await
                .map_err(from_fault)?
        }
    };
    // 남의 대화를 보는 admin인가(그러면 `admin_transcripts`가 켜져 있는 동안만 본다)
    let owner = match state
        .ai
        .conversation_call(&state, id, AiOp::Locate { conversation: id })
        .await?
    {
        AiAnswer::Located { owner } => owner,
        _ => return Err(unexpected()),
    };
    let guard = StreamGuard {
        state: state.clone(),
        caller,
        foreign: owner != principal.user,
        _slot: slot,
    };
    Ok(
        Sse::new(guarded(events, guard).map(|e| Ok(sse_event(&e))))
            .keep_alive(KeepAlive::default()),
    )
}

/// 열린 흐름을 다시 확인하는 틈(차례가 시작할 때마다도 본다)
const STREAM_RECHECK: Duration = Duration::from_secs(30);

/// 열린 흐름의 권한: 차례가 시작할 때마다, 그리고 [`STREAM_RECHECK`]마다 다시 본다 — 로그아웃·토큰 지움·`assistant.use`
/// 잃음·도우미 끔·(남의 대화면) `admin_transcripts` 끔이면 흐름을 닫는다.
struct StreamGuard {
    state: Arc<AppState>,
    caller: Caller,
    foreign: bool,
    _slot: super::service::StreamSlot,
}

impl StreamGuard {
    fn allowed(&self) -> bool {
        let Ok(principal) = self.state.live_principal(&self.caller) else {
            return false;
        };
        let Ok(spec) = ready(&self.state) else {
            return false;
        };
        let route =
            crate::authz_routes::rule(&axum::http::Method::GET, "/ai/conversations/{id}/stream");
        if !route.is_some_and(|rule| {
            crate::authz_routes::check(&self.state, &principal, rule, None).is_ok()
        }) {
            return false;
        }
        !self.foreign || (spec.admin_transcripts && is_admin(&self.state, &principal))
    }
}

/// `events`를 그대로 내보내되 [`StreamGuard`]가 막으면 끝낸다.
fn guarded(
    events: orbivisor_peer::AiEventStream,
    guard: StreamGuard,
) -> impl Stream<Item = AiSeqEvent> {
    let tick =
        tokio::time::interval_at(tokio::time::Instant::now() + STREAM_RECHECK, STREAM_RECHECK);
    futures_util::stream::unfold(
        (events, guard, tick),
        |(mut events, guard, mut tick)| async move {
            loop {
                tokio::select! {
                    next = events.next() => {
                        let event = next?;
                        if matches!(event.event, orbivisor_types::ai::AiEvent::TurnStart { .. })
                            && !guard.allowed()
                        {
                            return None;
                        }
                        return Some((event, (events, guard, tick)));
                    }
                    _ = tick.tick() => {
                        if !guard.allowed() {
                            return None;
                        }
                    }
                }
            }
        },
    )
}

/// 오늘(UTC) 쓴 토큰과 한도: 내 것과 클러스터 합(모든 노드). admin은 사용자별·노드별 표도 받는다.
#[utoipa::path(get, path = "/ai/usage", tag = "ai",
    responses((status = 200, body = AiUsageView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_ai_usage(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<AiUsageView>, ApiError> {
    let spec = ready(&state)?;
    let day = store::day_of(store::now_ms());
    let (by_node, unreachable) = state.ai.usage_by_node(&state, &day, true).await;
    let mut users: BTreeMap<Uuid, AiUserUsage> = BTreeMap::new();
    for (node, tokens) in &by_node {
        for (user, tokens) in tokens {
            let row = users.entry(*user).or_insert_with(|| AiUserUsage {
                user: *user,
                name: None,
                tokens: 0,
                nodes: BTreeMap::new(),
            });
            row.tokens += tokens;
            row.nodes.insert(node.clone(), *tokens);
        }
    }
    let table = if is_admin(&state, &principal) {
        let mut rows: Vec<AiUserUsage> = users.values().cloned().collect();
        for row in &mut rows {
            row.name = state.cluster.get::<UserSpec>(row.user)?.map(|u| u.name);
        }
        rows.sort_by(|a, b| b.tokens.cmp(&a.tokens).then(a.user.cmp(&b.user)));
        Some(rows)
    } else {
        None
    };
    Ok(Json(AiUsageView {
        day,
        tokens: users.get(&principal.user).map_or(0, |u| u.tokens),
        daily_tokens_per_user: spec.limits.daily_tokens_per_user,
        cluster_tokens: users.values().map(|u| u.tokens).sum(),
        daily_tokens_cluster: spec.limits.daily_tokens_cluster,
        users: table,
        unreachable,
    }))
}
