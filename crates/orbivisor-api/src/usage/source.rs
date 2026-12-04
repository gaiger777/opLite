//! 사용량 질의가 읽는 곳(계획 87-4): 이 노드의 곁 장부, 또는 — 관찰 노드이거나 장부에 메우지 못한 빈 구간이 있으면 —
//! 빈틈 없는 구성원(리더 먼저)의 장부를 노드 사이 RPC `ReadLedger`로. "지금 시간"의 열린 칸은 노드마다 `ReadOpenUsage`로
//! 모은다(`fan_out`).

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::metering::{LedgerRead, LedgerReply, LedgerState, SubjectInfo};
use orbivisor_cluster::store::NodeMode;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::{OpenUsageRequest, Peers};
use orbivisor_types::metering::{MeterEvent, SubjectKind, UsageSlot, UsageTotals};
use orbivisor_types::node::NodeSpec;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

/// 다른 구성원의 장부 한 쪽을 읽는 시간
const LEDGER_TIMEOUT: Duration = Duration::from_secs(30);
/// 노드 하나의 열린 칸을 읽는 시간
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// 사건을 한 번에 묻는 주체 수
const EVENT_CHUNK: usize = 256;
/// 시간 칸을 VM으로 골라 읽는 VM 수 한도(넘으면 날 범위 전체를 훑는다)
const PICK_VMS: usize = 64;

pub(crate) fn unavailable(why: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "metering_unavailable", why)
}

/// 장부를 읽는 곳
pub(crate) enum Source {
    Local(Arc<Cluster>),
    Peer {
        peers: Arc<Peers>,
        node: NodeId,
        addr: String,
    },
}

/// 주체 요약과 장부 상태(질의의 첫 읽기)
pub(crate) struct Subjects {
    pub index: u64,
    pub state: LedgerState,
    pub subjects: Vec<(SubjectKind, Uuid, SubjectInfo)>,
}

impl Source {
    async fn read(&self, req: LedgerRead, budget: usize) -> Result<LedgerReply, ApiError> {
        match self {
            Source::Local(cluster) => {
                let cluster = cluster.clone();
                tokio::task::spawn_blocking(move || cluster.metering_read(&req, budget))
                    .await
                    .map_err(|e| ApiError::internal(e.to_string()))?
                    .map_err(ApiError::from)
            }
            Source::Peer { peers, node, addr } => {
                match peers.read_ledger(*node, addr, req, LEDGER_TIMEOUT).await {
                    Ok(Some(reply)) => Ok(reply),
                    Ok(None) => Err(unavailable(format!(
                        "node {} does not serve the metering ledger",
                        node.0
                    ))),
                    Err(s) => Err(unavailable(s.message().to_string())),
                }
            }
        }
    }

    fn budget(&self) -> usize {
        match self {
            Source::Peer { .. } => orbivisor_peer::MAX_METERING_PAGE_BYTES,
            _ => usize::MAX,
        }
    }

    pub async fn subjects(&self) -> Result<Subjects, ApiError> {
        match self.read(LedgerRead::Subjects, self.budget()).await? {
            LedgerReply::Subjects {
                index,
                state,
                subjects,
            } => Ok(Subjects {
                index,
                state,
                subjects,
            }),
            _ => Err(ApiError::internal("unexpected ledger reply")),
        }
    }

    /// 주체들의 사건(주체 차례 그대로 — 사건이 없는 주체는 빈 목록)
    pub async fn events(
        &self,
        kind: SubjectKind,
        ids: &[Uuid],
    ) -> Result<Vec<(Uuid, Vec<MeterEvent>)>, ApiError> {
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(EVENT_CHUNK) {
            let req = LedgerRead::Events {
                kind,
                ids: chunk.to_vec(),
            };
            match self.read(req, self.budget()).await? {
                LedgerReply::Events { events } => out.extend(events),
                _ => return Err(ApiError::internal("unexpected ledger reply")),
            }
        }
        Ok(out)
    }

    /// 날 범위의 시간 칸을 줄마다 `each`에 넘긴다(쪽으로 이어 읽음). `vms`가 적으면 그 VM만 찾는다.
    pub async fn usage(
        &self,
        days: (u32, u32),
        vms: &[Uuid],
        mut each: impl FnMut(Uuid, Vec<UsageSlot>),
    ) -> Result<(), ApiError> {
        let vms = if vms.len() <= PICK_VMS {
            vms.to_vec()
        } else {
            Vec::new()
        };
        let mut after = None;
        loop {
            let req = LedgerRead::Usage {
                from_day: days.0,
                to_day: days.1,
                vms: vms.clone(),
                after,
            };
            match self.read(req, self.budget()).await? {
                LedgerReply::Usage { rows, next } => {
                    for (_, vm, slots) in rows {
                        each(vm, slots);
                    }
                    match next {
                        Some(n) => after = Some(n),
                        None => return Ok(()),
                    }
                }
                _ => return Err(ApiError::internal("unexpected ledger reply")),
            }
        }
    }

    /// 날 범위의 날 합(보존이 접은 날)
    pub async fn daily(
        &self,
        days: (u32, u32),
        vms: &[Uuid],
        mut each: impl FnMut(u32, Uuid, UsageTotals),
    ) -> Result<(), ApiError> {
        let vms = if vms.len() <= PICK_VMS {
            vms.to_vec()
        } else {
            Vec::new()
        };
        let mut after = None;
        loop {
            let req = LedgerRead::Daily {
                from_day: days.0,
                to_day: days.1,
                vms: vms.clone(),
                after,
            };
            match self.read(req, self.budget()).await? {
                LedgerReply::Daily { rows, next } => {
                    for (day, vm, t) in rows {
                        each(day, vm, t);
                    }
                    match next {
                        Some(n) => after = Some(n),
                        None => return Ok(()),
                    }
                }
                _ => return Err(ApiError::internal("unexpected ledger reply")),
            }
        }
    }
}

/// 질의할 장부를 고르고 주체 요약을 읽는다: 빈 구간 없는 구성원이면 이 노드, 아니면 다른 구성원(리더 먼저)에서 처음 답한
/// 곳(그 뒤 읽기도 그곳에서).
pub(crate) async fn open(state: &AppState) -> Result<(Source, Subjects), ApiError> {
    let cluster = &state.cluster;
    let mut why;
    if cluster.mode() == NodeMode::Member {
        match cluster.metering_state() {
            Ok(s) if s.gaps.is_empty() => {
                let source = Source::Local(cluster.clone());
                let subjects = source.subjects().await?;
                return Ok((source, subjects));
            }
            Ok(_) => why = "this member's metering ledger is still being filled".into(),
            Err(e) => why = e.to_string(),
        }
    } else {
        why = "an observer node has no metering ledger".into();
    }
    let Some(peers) = &state.peers else {
        return Err(unavailable(why));
    };
    let members = cluster.members();
    let mut order: Vec<(NodeId, String)> = Vec::new();
    if let Some(leader) = members.leader
        && let Some(addr) = members.voters.get(&leader)
    {
        order.push((leader, addr.clone()));
    }
    for (id, addr) in members.voters.iter().chain(&members.learners) {
        if !order.iter().any(|(o, _)| o == id) {
            order.push((*id, addr.clone()));
        }
    }
    order.retain(|(id, _)| id.0 != state.node);
    for (node, addr) in order {
        let source = Source::Peer {
            peers: peers.clone(),
            node,
            addr,
        };
        match source.subjects().await {
            Ok(subjects) => return Ok((source, subjects)),
            Err(e) => why = e.message,
        }
    }
    Err(unavailable(format!(
        "no member can answer from a complete metering ledger: {why}"
    )))
}

/// 모든 노드(위트니스 빼고)의 열린 칸. 답하지 않은 노드의 칸은 빠지고 `coverage`로 드러난다. `vms`가 비면 모든 VM.
pub(crate) async fn open_usage(state: &AppState, vms: &[Uuid]) -> Vec<UsageSlot> {
    let nodes = state
        .cluster
        .list::<NodeSpec>()
        .map(|l| l.1)
        .unwrap_or_default();
    let members = state.cluster.members();
    let request = OpenUsageRequest { vms: vms.to_vec() };
    let reads = members
        .voters
        .iter()
        .chain(&members.learners)
        .chain(&members.observers)
        .filter_map(|(id, addr)| {
            let node = nodes.iter().find(|n| n.id == id.0);
            if node.is_some_and(|n| n.spec.witness) {
                return None;
            }
            let offline = id.0 != state.node && node.is_some_and(|n| !n.status.online);
            let request = request.clone();
            Some(async move {
                if offline {
                    return Vec::new();
                }
                if id.0 == state.node {
                    return state
                        .open_usage
                        .as_ref()
                        .map(|s| s.open_usage(&request.vms))
                        .unwrap_or_default();
                }
                let Some(peers) = &state.peers else {
                    return Vec::new();
                };
                match tokio::time::timeout(
                    OPEN_TIMEOUT,
                    peers.read_open_usage(*id, addr, request, OPEN_TIMEOUT),
                )
                .await
                {
                    Ok(Ok(Some(reply))) => reply.slots,
                    _ => Vec::new(),
                }
            })
        });
    let mut out: Vec<UsageSlot> = crate::fan_out::gather(reads.collect())
        .await
        .into_iter()
        .flatten()
        .collect();
    // 이 노드가 구성원 목록에 아직 없더라도(시험 하나짜리 클러스터) 자기 열린 칸은 센다.
    if !members
        .voters
        .keys()
        .chain(members.learners.keys())
        .chain(members.observers.keys())
        .any(|id| id.0 == state.node)
        && let Some(s) = &state.open_usage
    {
        out.extend(s.open_usage(vms));
    }
    out
}
