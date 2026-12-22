//! `GET /usage/ledger`(계획 87 발견 2): 구성원마다 곁 장부 요약(FNV-1a 64)과 그 순간의 적용 위치·빈 구간 — 구성원의
//! 장부가 같은지 본다. 이 노드는 바로, 다른 구성원은 노드 사이 RPC `ReadLedgerDigest`로 함께 묻는다. 적용 위치는 다른
//! 쓰기로 계속 오르므로, 요약이 다르면 몇 번 다시 묻는다(그 사이 계량 쓰기가 있었을 수 있다).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use orbivisor_cluster::metering::LedgerDigest;
use orbivisor_types::node::NodeSpec;
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{ApiError, Json};
use crate::state::AppState;

/// 구성원 하나에 묻는 시간
const DIGEST_TIMEOUT: Duration = Duration::from_secs(10);
/// 요약이 다를 때 모두에게 다시 묻는 수(처음 포함)
const TRIES: usize = 3;

/// `GET /usage/ledger`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct UsageLedger {
    /// 모든 구성원이 답했고, 빈 구간이 없고, 요약이 모두 같다
    pub agree: bool,
    /// 노드 이름 차례
    pub members: Vec<UsageLedgerMember>,
}

/// 구성원 하나의 장부 요약
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct UsageLedgerMember {
    pub node: Uuid,
    /// 노드 이름(모르면 없음)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 요약을 잡은 순간 적용한 Raft index
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<u64>,
    /// 장부 요약(FNV-1a 64, 16진수 16자리)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// 아직 메우지 못한 Raft index 구간 `[from, to]`(이웃에서 메우는 중 — 있으면 요약이 다를 수 있다)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<[u64; 2]>,
    /// 어느 구성원에게도 없어 메울 수 없던 구간 `[from, to]`(그 구간의 사용량이 장부에 없다)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<[u64; 2]>,
    /// 답하지 못한 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[utoipa::path(get, path = "/usage/ledger", tag = "usage",
    responses((status = 200, body = UsageLedger), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn usage_ledger(
    State(state): State<Arc<AppState>>,
) -> Result<Json<UsageLedger>, ApiError> {
    // 한 번에 하나(보안 검토): 묻기마다 구성원마다 장부 전체를 훑으므로 겹친 요청은 앞 것을 기다린다.
    static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = BUSY.lock().await;
    let mut got = ask_all(&state).await;
    for _ in 1..TRIES {
        if got.agree
            || got
                .members
                .iter()
                .any(|m| m.error.is_some() || !m.gaps.is_empty())
        {
            break;
        }
        got = ask_all(&state).await;
    }
    Ok(Json(got))
}

async fn ask_all(state: &AppState) -> UsageLedger {
    let names: Vec<(Uuid, String)> = state
        .cluster
        .list::<NodeSpec>()
        .map(|l| l.1.into_iter().map(|n| (n.id, n.name)).collect())
        .unwrap_or_default();
    let members = state.cluster.members();
    let mut targets: Vec<(Uuid, Option<String>)> = members
        .voters
        .iter()
        .chain(&members.learners)
        .map(|(id, addr)| (id.0, Some(addr.clone())))
        .collect();
    // 이 노드가 구성원 목록에 아직 없더라도(시험 하나짜리 클러스터) 자기 장부는 본다.
    if !targets.iter().any(|(id, _)| *id == state.node) {
        targets.push((state.node, None));
    }
    let reads = targets
        .into_iter()
        .map(|(id, addr)| async move {
            let r = if id == state.node {
                state
                    .cluster
                    .metering_digest_at()
                    .await
                    .map_err(|e| e.to_string())
            } else {
                read_peer(state, id, addr.as_deref().unwrap_or_default()).await
            };
            (id, r)
        })
        .collect();
    let mut out: Vec<UsageLedgerMember> = crate::fan_out::gather(reads)
        .await
        .into_iter()
        .map(|(node, r)| {
            let name = names
                .iter()
                .find(|(id, _)| *id == node)
                .map(|(_, n)| n.clone());
            match r {
                Ok(d) => UsageLedgerMember {
                    node,
                    name,
                    index: Some(d.index),
                    digest: Some(format!("{:016x}", d.digest)),
                    gaps: d.gaps.into_iter().map(|(a, b)| [a, b]).collect(),
                    lost: d.lost.into_iter().map(|(a, b)| [a, b]).collect(),
                    error: None,
                },
                Err(error) => UsageLedgerMember {
                    node,
                    name,
                    index: None,
                    digest: None,
                    gaps: Vec::new(),
                    lost: Vec::new(),
                    error: Some(error),
                },
            }
        })
        .collect();
    out.sort_by(|a, b| (&a.name, a.node).cmp(&(&b.name, b.node)));
    let agree = out.iter().all(|m| m.error.is_none() && m.gaps.is_empty())
        && out.windows(2).all(|w| w[0].digest == w[1].digest);
    UsageLedger {
        agree,
        members: out,
    }
}

async fn read_peer(state: &AppState, node: Uuid, addr: &str) -> Result<LedgerDigest, String> {
    let Some(peers) = &state.peers else {
        return Err("this node has no peer client".into());
    };
    let id = orbivisor_cluster::types::NodeId(node);
    match tokio::time::timeout(
        DIGEST_TIMEOUT,
        peers.read_ledger_digest(id, addr, DIGEST_TIMEOUT),
    )
    .await
    {
        Ok(Ok(Some(d))) => Ok(d),
        Ok(Ok(None)) => Err("this node does not serve the ledger digest (older version)".into()),
        Ok(Err(s)) => Err(s.message().to_string()),
        Err(_) => Err("no answer in time".into()),
    }
}
