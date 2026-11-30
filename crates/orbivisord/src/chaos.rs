//! 장애 주입 시험의 고리(계획 79, `chaos-it` 빌드에만). 제어 소켓에 경로 둘을 더한다.
//!
//! - `POST /v1/test/drop-peer` `{"node": id}`: 그 노드와의 노드 간 통신을 끊는다 — 그 노드의 링크(클러스터 멤버십에 적힌
//!   모든 링크)로 보내지 않고 그 노드에게서 받지 않는다(orbivisor-peer `fault-it`). 모르는 노드면 404. API와 제어 소켓은
//!   그대로다. 여러 노드를 끊어 클러스터를 나눈다.
//! - `POST /v1/test/restore-peer` `{"node": id}`: 다시 잇는다. `node`가 없으면 끊은 노드 모두.

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use orbivisor_cluster::types::NodeId;
use serde::Deserialize;
use uuid::Uuid;

#[derive(Deserialize)]
struct Peer {
    #[serde(default)]
    node: Option<Uuid>,
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/v1/test/drop-peer", post(drop_peer))
        .route("/v1/test/restore-peer", post(restore_peer))
}

async fn drop_peer(Json(peer): Json<Peer>) -> StatusCode {
    let Some(node) = peer.node else {
        return StatusCode::BAD_REQUEST;
    };
    let Some(cluster) = crate::starve::cluster() else {
        return StatusCode::NOT_FOUND;
    };
    let Some(links) = cluster.members().links.get(&NodeId(node)).cloned() else {
        return StatusCode::NOT_FOUND;
    };
    tracing::warn!(node = %node, links = ?links, "test hook: dropping the link to a peer");
    orbivisor_peer::fault::drop_peer(node, links);
    StatusCode::NO_CONTENT
}

async fn restore_peer(Json(peer): Json<Peer>) -> StatusCode {
    tracing::warn!(node = ?peer.node, "test hook: restoring the link to peers");
    orbivisor_peer::fault::restore_peer(peer.node);
    StatusCode::NO_CONTENT
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 멤버가 아니면(클러스터 저장소 없음) 끊을 노드를 찾지 못하고, 노드를 주지 않으면 잘못된 요청이다.
    #[tokio::test]
    async fn drop_peer_needs_a_known_node() {
        let node = Some(Uuid::new_v4());
        assert_eq!(drop_peer(Json(Peer { node })).await, StatusCode::NOT_FOUND);
        assert_eq!(
            drop_peer(Json(Peer { node: None })).await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            restore_peer(Json(Peer { node: None })).await,
            StatusCode::NO_CONTENT
        );
    }
}
