//! 노드 로그(계획 138-1): `GET /nodes/{key}/logs/sources`·`GET /nodes/{key}/logs` — 노드의 journald를 정해 둔 출처로만 읽는다
//! (이 노드면 직접, 아니면 노드 사이 RPC `ReadLogs`·`LogSources`). 줄의 비밀 같은 값은 읽는 노드가 가린 뒤 보낸다
//! (`orbivisor_types::log_mask`). 권한은 경로표의 루트 `cluster.admin`(노드 설정 바꾸기와 같다 — 로그에 다른 사용자의 VM
//! 이름·IP·경로가 섞인다). 읽기마다 감사 `node.logs.read`(따라 보기 `after_cursor`는 적지 않는다), 사용자마다 초당 5번.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Extension;
use axum::extract::{OriginalUri, Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::types::NodeId;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::logs::{
    LogLevel, LogsError, NodeLogQuery, NodeLogSource, NodeLogSourceInfo, NodeLogs,
};
use orbivisor_types::node::{NODE_LOGS, Node, NodeSpec};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::ai::tools::dispatch::AiCallTag;
use crate::audit::{api_path, parse_time, record_action, via_assistant};
use crate::auth::Principal;
use crate::error::{ApiError, Json, Query};
use crate::limit::ClientIp;
use crate::resources::lookup;
use crate::state::AppState;

/// 다른 노드에 묻는 최대 시간(노드의 journalctl 한도 15초 + 여유)
const PEER_TIMEOUT: Duration = Duration::from_secs(20);

/// `GET /nodes/{key}/logs`의 조건
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct NodeLogParams {
    /// 출처(정해 둔 목록)
    pub source: NodeLogSource,
    /// 이 수준 이상(기본 `debug` — 전부)
    pub level: Option<LogLevel>,
    /// 이 시각부터: 유닉스 밀리초나 RFC 3339
    pub since: Option<String>,
    /// 이 시각까지: 유닉스 밀리초나 RFC 3339(기본 지금)
    pub until: Option<String>,
    /// 최대 줄 수(1~1000, 기본 200)
    pub limit: Option<u32>,
    /// 글에 이 글자가 그대로 든 줄만(대소문자 무시, 200자까지 — 정규식 아님)
    pub search: Option<String>,
    /// 더 앞 보기: 앞 답의 `cursor`(이 줄보다 앞, 새 것부터)
    pub before_cursor: Option<String>,
    /// 따라 보기: 가장 새 줄의 커서(이 줄 뒤). 이 요청은 감사에 적지 않는다.
    pub after_cursor: Option<String>,
}

/// `GET /nodes/{key}/logs/sources`
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct NodeLogSourcesInfo {
    /// 노드 이름
    pub node: String,
    pub sources: Vec<NodeLogSourceInfo>,
}

/// 노드 로그의 출처 목록과 그 노드가 출처의 유닛을 가졌는지(`available` — 커널은 늘). 그 노드가 `node-logs`를 모르면 409
/// `node_too_old`, journald가 없으면(macOS 개발 노드) 409 `logs_unavailable`, 꺼져 있으면 503 `node_unreachable`.
#[utoipa::path(get, path = "/nodes/{key}/logs/sources", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 200, body = NodeLogSourcesInfo), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn get_node_log_sources(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<NodeLogSourcesInfo>, ApiError> {
    let node: Node = lookup::<NodeSpec>(&state.cluster, &key)?;
    state.log_reads.check(principal.user)?;
    knows_logs(&node)?;
    let sources = if node.id == state.node {
        match state.node_logs.clone() {
            Some(source) => source.sources().await,
            None => Err(no_journal()),
        }
    } else {
        let (peers, addr) = peer_of(&state, &node)?;
        peers
            .log_sources(NodeId(node.id), &addr, PEER_TIMEOUT)
            .await
    }
    .map_err(|e| logs_error(&node, e))?;
    Ok(Json(NodeLogSourcesInfo {
        node: node.name,
        sources,
    }))
}

/// 노드 로그: 출처 하나의 journald 줄(새 것부터, 비밀 같은 값은 `••••`로 가림, 글은 8 KiB까지 — 넘으면 `truncated`).
/// 커서 없이는 `until`(기본 지금)부터 앞으로 `limit`줄, `before_cursor`면 그 줄 앞으로(더 앞 보기), `after_cursor`면 그 줄 뒤로
/// (따라 보기). 답의 `cursor`는 그 방향으로 마지막에 본 줄(찾기로 걸러진 줄 포함)이고 `more`면 더 있을 수 있다. 오류는 출처 목록과
/// 같고, 사용자마다 초당 5번을 넘으면 429 `rate_limited`.
#[utoipa::path(get, path = "/nodes/{key}/logs", tag = "nodes",
    params(("key" = String, Path, description = "node id or name"), NodeLogParams),
    responses((status = 200, body = NodeLogs), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn get_node_logs(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    ClientIp(ip): ClientIp,
    OriginalUri(uri): OriginalUri,
    Path(key): Path<String>,
    Query(params): Query<NodeLogParams>,
    ai: Option<Extension<AiCallTag>>,
) -> Result<Json<NodeLogs>, ApiError> {
    let started = Instant::now();
    let node: Node = lookup::<NodeSpec>(&state.cluster, &key)?;
    state.log_reads.check(principal.user)?;
    let query = NodeLogQuery {
        source: params.source,
        level: params.level.unwrap_or_default(),
        since_ms: params
            .since
            .as_deref()
            .map(|s| parse_time("since", s))
            .transpose()?,
        until_ms: params
            .until
            .as_deref()
            .map(|s| parse_time("until", s))
            .transpose()?,
        limit: params.limit.unwrap_or(NodeLogQuery::DEFAULT_LIMIT),
        search: params.search.filter(|s| !s.is_empty()),
        before_cursor: params.before_cursor,
        after_cursor: params.after_cursor,
    };
    query.validate().map_err(ApiError::bad_request)?;
    let result = read(&state, &node, query.clone()).await;
    // 따라 보기(2초마다)는 처음 한 번만 적는다 — 처음 읽기는 커서가 없다.
    if query.after_cursor.is_none() {
        let status = match &result {
            Ok(_) => StatusCode::OK,
            Err(e) => e.status,
        };
        let range = |ms: Option<u64>| ms.map_or_else(|| "-".to_string(), |v| v.to_string());
        record_action(
            &state,
            &principal,
            ip,
            "node.logs.read".into(),
            Some(AuditTarget {
                kind: "nodes".into(),
                key: node.name.clone(),
            }),
            api_path(uri.path()).to_string(),
            status.as_u16(),
            started,
            format!(
                "node={} source={} level={} since={} until={}{}{}",
                node.name,
                query.source.as_str(),
                query.level.as_str(),
                range(query.since_ms),
                range(query.until_ms),
                if query.before_cursor.is_some() {
                    " older"
                } else {
                    ""
                },
                via_assistant(ai.as_ref()),
            ),
        );
    }
    result.map(Json)
}

pub(crate) async fn read(
    state: &AppState,
    node: &Node,
    query: NodeLogQuery,
) -> Result<NodeLogs, ApiError> {
    knows_logs(node)?;
    if node.id == state.node {
        return match state.node_logs.clone() {
            Some(source) => source.read(query).await,
            None => Err(no_journal()),
        }
        .map_err(|e| logs_error(node, e));
    }
    let (peers, addr) = peer_of(state, node)?;
    peers
        .read_logs(NodeId(node.id), &addr, query, PEER_TIMEOUT)
        .await
        .map_err(|e| logs_error(node, e))
}

/// 그 노드가 `node-logs`를 모르면(옛 노드) 묻지 않는다.
fn knows_logs(node: &Node) -> Result<(), ApiError> {
    if node.status.features.iter().any(|f| f == NODE_LOGS) {
        return Ok(());
    }
    Err(ApiError::conflict(
        "node_too_old",
        format!(
            "node {:?} runs an older Orbivisor that cannot show its logs; upgrade it first",
            node.name
        ),
    ))
}

fn no_journal() -> LogsError {
    LogsError::Unavailable("this node has no journald".into())
}

fn unreachable(node: &Node, why: &str) -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "node_unreachable",
        format!("cannot reach node {:?}: {why}", node.name),
    )
}

/// 다른 노드에 물을 연결과 주소. 꺼진 노드는 묻지 않는다(503).
pub(crate) fn peer_of(
    state: &AppState,
    node: &Node,
) -> Result<(Arc<orbivisor_peer::Peers>, String), ApiError> {
    if !node.status.online {
        return Err(unreachable(node, "the node is offline"));
    }
    let peers = state
        .peers
        .clone()
        .ok_or_else(|| unreachable(node, "no node-to-node connection"))?;
    let addr = state
        .cluster
        .members()
        .addr(NodeId(node.id))
        .map(|a| a.to_string())
        .ok_or_else(|| unreachable(node, "not a cluster member"))?;
    Ok((peers, addr))
}

fn logs_error(node: &Node, e: LogsError) -> ApiError {
    match e {
        LogsError::Unavailable(m) => ApiError::conflict(
            "logs_unavailable",
            format!("node {:?} cannot show its logs: {m}", node.name),
        ),
        LogsError::Invalid(m) => ApiError::bad_request(m),
        LogsError::Failed(m) => {
            tracing::warn!(node = %node.name, error = %m, "cannot read the node logs");
            ApiError::new(StatusCode::BAD_GATEWAY, "logs_failed", m)
        }
        LogsError::Unreachable(m) => unreachable(node, &m),
    }
}
