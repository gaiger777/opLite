//! 노드 하드웨어(계획 82 §7): `GET /nodes/{key}/hardware` — 노드 상태의 요약(Raft, 부품별 건강 단계)과 노드에 직접 물은
//! 지금 값(센서 값·SMART 요약·원천 상태, 노드 사이 RPC `ReadHardware` — 이 노드면 직접).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use orbivisor_cluster::types::NodeId;
use orbivisor_types::hardware::{HardwareLive, HardwareStatus};
use orbivisor_types::node::{Node, NodeSpec};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;

/// 노드에 지금 값을 묻는 최대 시간
const LIVE_TIMEOUT: Duration = Duration::from_secs(5);

/// 지금 값을 얻지 못한 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveMissing {
    /// 노드가 오프라인이다.
    Offline,
    /// 그 노드가 하드웨어를 읽지 않는다(옛 노드·macOS·위트니스).
    Unsupported,
    /// 묻지 못했다(시간 넘김·연결 실패·노드의 오류).
    Unreachable,
}

/// `GET /nodes/{key}/hardware`
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct NodeHardwareInfo {
    /// 노드 이름
    pub node: String,
    /// 노드 상태의 요약(부품별 건강 단계 — 값 없음). 없으면 아직 모른다(옛 노드·macOS·위트니스·읽기 전).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub hardware: Option<HardwareStatus>,
    /// 노드에 직접 물은 지금 값(센서 값·SMART 요약·원천 상태·최근 이벤트)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub live: Option<HardwareLive>,
    /// 지금 값이 없는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub live_missing: Option<LiveMissing>,
}

/// 노드 하드웨어: 노드 상태의 요약(부품별 건강 단계 — 바뀔 때만 쓰인다)과 노드에 직접 물은 지금 값(온도·팬 RPM·전압 같은
/// 센서 값, 디스크 SMART 요약, 원천마다 마지막으로 읽은 시각, 최근 하드웨어 이벤트). 지금 값을 묻지 못하면 `live` 대신
/// `live_missing`(`offline`·`unsupported`·`unreachable`)이다.
#[utoipa::path(get, path = "/nodes/{key}/hardware", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 200, body = NodeHardwareInfo), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_node_hardware(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<NodeHardwareInfo>, ApiError> {
    let node: Node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let (live, live_missing) = match Box::pin(read_live(&state, &node)).await {
        Ok(live) => (Some(live), None),
        Err(missing) => (None, Some(missing)),
    };
    Ok(Json(NodeHardwareInfo {
        node: node.name.clone(),
        hardware: node.status.hardware.clone(),
        live,
        live_missing,
    }))
}

/// 노드의 지금 값: 이 노드면 직접, 아니면 노드 사이 RPC로.
async fn read_live(state: &AppState, node: &Node) -> Result<HardwareLive, LiveMissing> {
    if node.id == state.node {
        let source = state.hardware.clone().ok_or(LiveMissing::Unsupported)?;
        return match tokio::time::timeout(LIVE_TIMEOUT, source.live()).await {
            Ok(Ok(live)) => Ok(live),
            Ok(Err(e)) => {
                tracing::warn!(node = %node.name, error = %e, "cannot read the live hardware");
                Err(LiveMissing::Unreachable)
            }
            Err(_) => Err(LiveMissing::Unreachable),
        };
    }
    if node.spec.witness {
        return Err(LiveMissing::Unsupported);
    }
    if !node.status.online {
        return Err(LiveMissing::Offline);
    }
    let peers = state.peers.as_ref().ok_or(LiveMissing::Unreachable)?;
    let members = state.cluster.members();
    let addr = members
        .addr(NodeId(node.id))
        .ok_or(LiveMissing::Unreachable)?;
    let read = peers.read_hardware(NodeId(node.id), addr, LIVE_TIMEOUT);
    match tokio::time::timeout(LIVE_TIMEOUT, read).await {
        Ok(Ok(Some(live))) => Ok(live),
        Ok(Ok(None)) => Err(LiveMissing::Unsupported),
        Ok(Err(status)) => {
            tracing::warn!(node = %node.name, error = %status.message(), "cannot read the live hardware");
            Err(LiveMissing::Unreachable)
        }
        Err(_) => Err(LiveMissing::Unreachable),
    }
}
