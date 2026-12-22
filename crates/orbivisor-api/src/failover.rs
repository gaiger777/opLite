//! 노드 2대 자동 넘겨받기(계획 142). 멤버십이 노드 둘(투표 하나 + learner 하나)일 때 노드마다 돈다.
//!
//! - **대기 노드(learner):** 2초마다 주 노드에 `failover_view`를 묻는다. 이 감시가 시작된 뒤 주 노드가 한 번이라도 답했으면
//!   (옛 버전 주 노드에는 켜질 때 확인이 없고, 오래 꺼졌던 대기 노드는 기록이 낡았다 — 둘 다 손으로만) 주 노드 HA
//!   `fence_after`에 30초를 더한 시간(아무리 짧아도 60초) 동안 답이 없으면 주 노드의 `NodeFence` 방법으로 전원을 끄고 꺼진 것을 확인한 뒤 올라감 표시를 쓰고 데몬을
//!   다시 시작한다(다시 열 때 이 노드만 투표 멤버로 고친다, [`orbivisor_cluster::twonode`]). 펜싱이 없거나 실패하면
//!   올라가지 않고 상태에 까닭을 적는다(손으로 올리기 `POST /cluster/promote`). 주 노드의 HA가 대기 노드를 먼저 끄도록
//!   기다림을 HA보다 30초 길게 둔다(갈라짐에서 서로 끄는 경주를 피함).
//! - **붙잡힌 주 노드:** 다시 켜질 때 상대를 확인하지 못해 선거를 끈 채 연 노드다. 상대가 답하면
//!   [`held_step`](orbivisor_cluster::twonode::held_step)대로 선거를 켜거나 물러나고(데몬을 다시 시작해 저장소를 옆으로
//!   옮김), 답이 없으면 대기 노드와 같은 기다림 뒤 상대 전원을 끄고 확인한 뒤에만 선거를 켠다.
//! - 주 노드(붙잡히지 않음)는 상태를 알리고, 상대가 이미 단독 투표 노드라고 답하면(넘겨받은 뒤) 데몬을 다시 시작해
//!   켜질 때 확인으로 물러난다.
//! - 답이 없음(꺼짐)은 연결 실패·시간 초과뿐이다. 상대가 거절로 답하면(권한 없음 — 빠진 노드 등) 살아 있는 것으로 본다.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::twonode::{self, HeldStep, PromoteMark};
use orbivisor_cluster::types::{FailoverView, NodeId};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::failover::{FailoverProblem, FailoverRole, FailoverStatus, PromoteRequest};
use orbivisor_types::fence::NodeFenceSpec;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::ResourceSpec;
use tokio::task::JoinHandle;

use crate::audit::{AuditLog, system_entry};
use crate::auth::{Action, Principal};
use crate::error::ApiError;
use crate::power_fence::{PowerFence, PowerOff, power_off_within};
use crate::state::AppState;

/// 상대에게 묻는 간격
pub const CHECK_EVERY: Duration = Duration::from_secs(2);
/// 묻기 하나를 기다리는 시간
pub const ASK_TIMEOUT: Duration = Duration::from_secs(2);
/// HA `fence_after`보다 더 기다리는 여유
pub const TAKEOVER_MARGIN: Duration = Duration::from_secs(30);
/// 넘겨받기 전 가장 짧은 기다림
pub const MIN_TAKEOVER: Duration = Duration::from_secs(60);
/// 상대의 `fence_after`를 모를 때(HA 기록 없음)
const DEFAULT_FENCE_AFTER: Duration = Duration::from_secs(30);
/// 펜싱이 실패하면 다시 해 보는 간격
pub const FENCE_RETRY: Duration = Duration::from_secs(60);
/// 손으로 올리기는 상대가 이만큼 답하지 않은 뒤에만(묻기 한두 번이 빠진 것으로 올리지 않게)
pub const PROMOTE_AFTER: Duration = Duration::from_secs(10);

/// 상대 노드에 묻기(시험은 가짜를 넣는다)
#[async_trait]
pub trait PeerAsk: Send + Sync {
    async fn view(&self, peer: NodeId, addr: &str) -> Result<FailoverView, AskError>;
}

/// 상대에게 자리를 묻지 못한 까닭
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskError {
    /// 상대가 답했지만 `failover_view`를 모른다(옛 버전 — 롤링 업그레이드 중). 살아 있으므로 넘겨받지 않고, 옛 노드는
    /// 넘겨받기를 하지 않으므로 붙잡힌 주 노드는 선거를 켠다.
    Old,
    /// 상대가 거절로 답했다(권한 없음 — 이 노드가 클러스터에서 빠졌거나 주소가 다른 노드 등). 살아 있으므로 넘겨받지도
    /// 선거를 켜지도 않는다.
    Refused(String),
    /// 답이 없다(연결 실패·시간 초과 — 꺼졌거나 닿지 않음).
    Down(String),
}

impl AskError {
    /// gRPC 상태를 가른다: 연결 실패·시간 초과만 답 없음이다.
    pub fn from_status(code: tonic::Code, message: &str) -> Self {
        match code {
            tonic::Code::Unimplemented => AskError::Old,
            tonic::Code::Unavailable
            | tonic::Code::DeadlineExceeded
            | tonic::Code::Cancelled
            | tonic::Code::Unknown => AskError::Down(message.to_string()),
            _ => AskError::Refused(message.to_string()),
        }
    }
}

impl std::fmt::Display for AskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AskError::Old => f.write_str("the other node runs an older version"),
            AskError::Refused(e) => write!(f, "the other node refused: {e}"),
            AskError::Down(e) => f.write_str(e),
        }
    }
}

#[async_trait]
impl PeerAsk for orbivisor_peer::Peers {
    async fn view(&self, peer: NodeId, addr: &str) -> Result<FailoverView, AskError> {
        self.failover_view(peer, addr, ASK_TIMEOUT)
            .await
            .map_err(|e| AskError::from_status(e.code(), e.message()))
    }
}

/// 시간(시험이 줄인다)
#[derive(Debug, Clone, Copy)]
pub struct FailoverTiming {
    pub check_every: Duration,
    pub margin: Duration,
    pub min_takeover: Duration,
    pub fence_retry: Duration,
    /// 끄기 뒤 꺼진 것을 확인하기까지 기다리는 시간
    pub confirm: Duration,
    /// 손으로 올리기를 받기 전 상대가 답하지 않은 시간
    pub promote_after: Duration,
}

impl Default for FailoverTiming {
    fn default() -> Self {
        Self {
            check_every: CHECK_EVERY,
            margin: TAKEOVER_MARGIN,
            min_takeover: MIN_TAKEOVER,
            fence_retry: FENCE_RETRY,
            confirm: crate::power_fence::FENCE_CONFIRM_TIMEOUT,
            promote_after: PROMOTE_AFTER,
        }
    }
}

/// 데몬을 다시 시작하게 하는 것(까닭을 받는다)
pub type Restart = Box<dyn Fn(String) + Send + Sync>;

#[derive(Default)]
struct Inner {
    status: FailoverStatus,
    unreachable_since: Option<Instant>,
    last_fence: Option<Instant>,
    restarting: bool,
    /// 이 감시가 시작된 뒤 상대가 `failover_view`에 답한 적이 있다(대기 노드의 자동 넘겨받기 조건)
    seen: bool,
    /// 거절 답을 로그에 남겼다(같은 거절을 2초마다 되풀이하지 않게)
    refused_logged: bool,
    /// 돌아오는 노드가 따르는 리더가 옛 버전이라는 것을 로그에 남겼다
    rejoin_logged: bool,
    /// 돌아오기 표시를 지우지 못한 것을 로그에 남겼다
    mark_logged: bool,
}

/// 노드 하나의 넘겨받기 감시
pub struct Failover {
    cluster: Arc<Cluster>,
    /// 클러스터 저장소 디렉터리(올라감 표시를 둔다)
    dir: PathBuf,
    fence: Arc<dyn PowerFence>,
    ask: Arc<dyn PeerAsk>,
    audit: Arc<AuditLog>,
    restart: Restart,
    timing: FailoverTiming,
    inner: Mutex<Inner>,
}

/// 손으로 올리기를 거절한 까닭
#[derive(Debug, PartialEq, Eq)]
pub enum PromoteRefusal {
    /// 넘겨받기 자리가 아니거나 상대가 답한다.
    NotNow(String),
    /// 확인 이름이 상대 노드 이름과 다르다.
    Confirm,
}

impl Failover {
    pub fn new(
        cluster: Arc<Cluster>,
        dir: PathBuf,
        fence: Arc<dyn PowerFence>,
        ask: Arc<dyn PeerAsk>,
        audit: Arc<AuditLog>,
        restart: Restart,
        timing: FailoverTiming,
    ) -> Self {
        Self {
            cluster,
            dir,
            fence,
            ask,
            audit,
            restart,
            timing,
            inner: Mutex::default(),
        }
    }

    /// 다시 시작하며 고친 올라감 표시가 있으면 감사 기록을 남기고, 주기 감시를 띄운다.
    pub fn spawn(self: &Arc<Self>) -> JoinHandle<()> {
        self.record_promoted();
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                me.tick().await;
                tokio::time::sleep(me.timing.check_every).await;
            }
        })
    }

    fn record_promoted(&self) {
        let Some(mark) = twonode::take_promoted(&self.dir) else {
            return;
        };
        let peer = self.name_of(mark.peer);
        let detail = match &mark.by {
            Some(by) => format!("took over from {peer} ({}, by {by})", mark.how),
            None => format!("took over from {peer} ({})", mark.how),
        };
        tracing::warn!(peer = %peer, how = %mark.how, "this node took over as the only voter");
        // 넘겨받기 전 스냅숏(옛 주 노드가 단독 투표)을 새 멤버십의 것으로 바꾼다: 빈 저장소로 돌아오는 옛 주 노드가 옛
        // 멤버십을 받아 혼자 이기지 않게(돌아오는 중 표시가 없을 때도).
        let cluster = self.cluster.clone();
        tokio::spawn(async move {
            if let Err(e) = cluster
                .snapshot_after_takeover(std::time::Duration::from_secs(300))
                .await
            {
                tracing::warn!(error = %e, "could not take a snapshot after the takeover");
            }
        });
        self.audit.record(system_entry(
            "cluster.takeover",
            AuditTarget {
                kind: "nodes".into(),
                key: self.name_of(self.cluster.id()),
            },
            detail,
        ));
    }

    pub fn status(&self) -> FailoverStatus {
        let inner = self.inner.lock().unwrap();
        let mut status = inner.status.clone();
        status.unreachable_secs = inner.unreachable_since.map(|t| t.elapsed().as_secs());
        status
    }

    fn name_of(&self, id: NodeId) -> String {
        self.cluster
            .get::<NodeSpec>(id.0)
            .ok()
            .flatten()
            .map(|n| n.name)
            .unwrap_or_else(|| id.to_string())
    }

    /// 지금 자리와 상대
    fn role(&self) -> (FailoverRole, Option<(NodeId, String)>) {
        let me = self.cluster.id();
        let members = self.cluster.members();
        let ids: Vec<NodeId> = members
            .voters
            .keys()
            .chain(members.learners.keys())
            .copied()
            .collect();
        if ids.len() != 2 || !ids.contains(&me) {
            return (FailoverRole::Off, None);
        }
        let peer = *ids.iter().find(|id| **id != me).unwrap();
        let voters: Vec<NodeId> = members.voters.keys().copied().collect();
        let role = if voters == [peer] {
            FailoverRole::Standby
        } else if voters == [me] {
            if self.cluster.failover_view().held {
                FailoverRole::Held
            } else {
                FailoverRole::Primary
            }
        } else {
            return (FailoverRole::Off, None);
        };
        let addr = members.addr(peer).unwrap_or_default().to_string();
        (role, Some((peer, addr)))
    }

    /// 상대가 이만큼 답하지 않으면 넘겨받는다: 상대 HA `fence_after` + 여유, 아무리 짧아도 `min_takeover`
    fn takeover_after(&self, peer: NodeId) -> Duration {
        let fence_after = self
            .cluster
            .get::<NodeSpec>(peer.0)
            .ok()
            .flatten()
            .and_then(|n| n.status.ha.and_then(|ha| ha.fence_after_secs))
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_FENCE_AFTER);
        (fence_after + self.timing.margin).max(self.timing.min_takeover)
    }

    fn restart(&self, why: String) {
        let mut inner = self.inner.lock().unwrap();
        if inner.restarting {
            return;
        }
        inner.restarting = true;
        drop(inner);
        tracing::warn!(reason = %why, "restarting orbivisord for the two-node takeover");
        (self.restart)(why);
    }

    /// 한 번 본다(주기 감시가 부른다, 시험이 바로 부른다).
    pub async fn tick(&self) {
        if self.inner.lock().unwrap().restarting {
            return;
        }
        if twonode::rejoining(&self.dir) {
            self.tick_rejoin().await;
            return;
        }
        let (role, peer) = self.role();
        let Some((peer, addr)) = peer else {
            *self.inner.lock().unwrap() = Inner::default();
            return;
        };
        let takeover_after = self.takeover_after(peer);
        let asked = self.ask.view(peer, &addr).await;
        // 옛 버전이라 RPC를 모르는 상대도 살아 있다
        let answered = !matches!(asked, Err(AskError::Down(_)));
        let now = Instant::now();
        let waiting = {
            let mut inner = self.inner.lock().unwrap();
            if inner.status.role != role {
                inner.unreachable_since = None;
                inner.last_fence = None;
                inner.status.problem = None;
            }
            inner.status.role = role;
            inner.status.peer = Some(self.name_of(peer));
            inner.status.peer_reachable = Some(answered);
            inner.status.takeover_after_secs = Some(takeover_after.as_secs());
            if asked.is_ok() {
                inner.seen = true;
            }
            if answered {
                inner.unreachable_since = None;
                inner.last_fence = None;
                inner.status.problem = None;
            } else {
                inner.unreachable_since.get_or_insert(now);
            }
            let acting = matches!(role, FailoverRole::Standby | FailoverRole::Held);
            let silent_for = inner.unreachable_since.map(|t| now.duration_since(t));
            inner.status.can_promote =
                acting && silent_for.is_some_and(|d| d >= self.timing.promote_after);
            // 대기 노드는 이 감시가 시작된 뒤 주 노드가 답한 적이 있어야 저절로 넘겨받는다: 옛 버전 주 노드는 켜질 때
            // 확인이 없어 다시 켜지면 함께 주 노드가 되고, 오래 꺼졌다 켜진 대기 노드의 기록은 낡았다(손으로만).
            let armed = role == FailoverRole::Held || inner.seen;
            if acting && !answered && !armed {
                inner.status.problem = Some(FailoverProblem::NotSeen);
            }
            let due = acting
                && armed
                && inner
                    .unreachable_since
                    .is_some_and(|t| now.duration_since(t) >= takeover_after)
                && inner
                    .last_fence
                    .is_none_or(|t| now.duration_since(t) >= self.timing.fence_retry);
            if due {
                inner.last_fence = Some(now);
            }
            due
        };
        match (role, asked) {
            (FailoverRole::Held, Ok(view)) => {
                let term = self.cluster.failover_view().term;
                match twonode::held_step(self.cluster.id(), term, &view) {
                    HeldStep::Release => {
                        tracing::info!(peer = %peer, "the other node follows this node; electing");
                        self.cluster.set_elect(true);
                    }
                    HeldStep::Yield => self.restart(format!(
                        "two-node takeover: node {} is the voter now; this node joins it with an empty store",
                        self.name_of(peer)
                    )),
                    HeldStep::Wait => {}
                }
            }
            (FailoverRole::Held, Err(AskError::Old)) => {
                tracing::info!(peer = %peer, "the other node runs an older version without the two-node takeover; electing");
                self.cluster.set_elect(true);
            }
            // 상대가 이미 단독 투표 노드다(넘겨받았다): 다시 시작해 켜질 때 확인으로 물러난다.
            (FailoverRole::Primary, Ok(view)) if view.voters == [view.node] && !view.held => {
                self.restart(format!(
                    "two-node takeover: node {} took over; this node joins it with an empty store",
                    self.name_of(peer)
                ));
            }
            (_, Err(AskError::Refused(e))) => {
                let mut inner = self.inner.lock().unwrap();
                if !inner.refused_logged {
                    inner.refused_logged = true;
                    tracing::warn!(peer = %peer, error = %e, "the other node refuses this node; not taking over (rejoin this node if it was removed)");
                }
            }
            (FailoverRole::Standby | FailoverRole::Held, Err(e @ AskError::Down(_))) if waiting => {
                tracing::warn!(peer = %peer, error = %e, "the other node does not answer; powering it off to take over");
                self.fence_and_take_over(role, peer).await;
            }
            _ => {}
        }
    }

    /// 저장소를 옆으로 옮기고 돌아오는 중(선거 꺼짐): 옛 멤버십 스냅숏으로 잠깐 단독 투표 노드처럼 보여도 아무것도 하지
    /// 않는다(끄기·물러나기 없음). 리더에게 물어 그 멤버십 로그 위치까지 learner로 따라잡았으면
    /// ([`twonode::rejoin_done`]) 표시를 지우고 선거를 켠다.
    async fn tick_rejoin(&self) {
        let mine = self.cluster.failover_view();
        let Some(leader) = mine.leader.filter(|l| *l != mine.node) else {
            return;
        };
        let addr = self
            .cluster
            .members()
            .addr(leader)
            .unwrap_or_default()
            .to_string();
        let asked = self.ask.view(leader, &addr).await;
        // 옛 버전 리더는 따라잡았는지 알려 주지 못한다: 선거를 끈 채 기다리되 까닭을 알린다(리더 노드를 올리면 이어짐).
        // 그 밖(따라잡는 중, 리더가 답하지 않음)에는 알릴 것이 없다.
        let old = matches!(&asked, Err(AskError::Old))
            || matches!(&asked, Ok(view) if view.membership.is_none());
        {
            let mut inner = self.inner.lock().unwrap();
            if old {
                inner.status.role = FailoverRole::Standby;
                inner.status.peer = Some(self.name_of(leader));
                inner.status.peer_reachable = Some(true);
                inner.status.problem = Some(FailoverProblem::RejoinOldLeader);
                if !inner.rejoin_logged {
                    inner.rejoin_logged = true;
                    tracing::warn!(leader = %leader, "rejoining: the leader runs an older version and cannot confirm this node caught up; elections stay off until it is upgraded");
                }
            } else {
                inner.status = FailoverStatus::default();
            }
        }
        let Ok(view) = asked else {
            return;
        };
        if !old && twonode::rejoin_done(&mine, &view) {
            if let Err(e) = twonode::rejoined(&self.dir) {
                let mut inner = self.inner.lock().unwrap();
                if !inner.mark_logged {
                    inner.mark_logged = true;
                    tracing::error!(error = %e, "rejoining: cannot remove the rejoin mark; elections stay off");
                }
                return;
            }
            self.cluster.set_elect(true);
            *self.inner.lock().unwrap() = Inner::default();
            tracing::info!("rejoined the other node as a standby; elections on");
        }
    }

    async fn fence_and_take_over(&self, role: FailoverRole, peer: NodeId) {
        // 복구 보류(계획 143-3) 중에는 전원 관리를 하지 않는다: 되살린 옛 상태의 강제 차단(펜싱) 설정으로 상대를 끄지 않는다(손으로
        // 올리기는 된다).
        if crate::restore_hold::active(&self.cluster) {
            tracing::warn!(peer = %peer, "the cluster is in restore hold; not powering off the other node");
            return;
        }
        let node = self.cluster.get::<NodeSpec>(peer.0).ok().flatten();
        let spec = self.cluster.get::<NodeFenceSpec>(peer.0).ok().flatten();
        let (Some(node), Some(spec)) = (node, spec) else {
            tracing::warn!(peer = %peer, "the other node has no power fencing; not taking over (promote by hand once it is off)");
            self.inner.lock().unwrap().status.problem = Some(FailoverProblem::NoFencing);
            return;
        };
        match power_off_within(self.fence.as_ref(), &node, &spec.spec, self.timing.confirm).await {
            PowerOff::Off { method } => {
                let how = format!("power:{}", method.as_str());
                tracing::warn!(peer = %node.name, how = %how, "the other node is off");
                self.take_over(role, peer, how, None);
            }
            PowerOff::Failed(errors) => {
                tracing::warn!(peer = %node.name, errors = ?errors, "cannot power off the other node; not taking over");
                self.inner.lock().unwrap().status.problem = Some(FailoverProblem::FenceFailed);
            }
        }
    }

    /// 대기 노드: 올라감 표시를 쓰고 다시 시작한다. 붙잡힌 주 노드: 고친 표시(감사용)를 쓰고 선거를 켠다.
    fn take_over(&self, role: FailoverRole, peer: NodeId, how: String, by: Option<String>) {
        let mark = PromoteMark {
            peer,
            how,
            by,
            at: unix_now(),
        };
        match role {
            FailoverRole::Standby => match twonode::write_promote(&self.dir, &mark) {
                Ok(()) => self.restart(format!(
                    "two-node takeover: node {} is off; this node becomes the only voter",
                    self.name_of(peer)
                )),
                Err(e) => tracing::error!(error = %e, "cannot write the takeover mark"),
            },
            FailoverRole::Held => {
                if let Err(e) = twonode::write_promoted(&self.dir, &mark) {
                    tracing::warn!(error = %e, "cannot write the takeover record");
                }
                self.record_promoted();
                self.cluster.set_elect(true);
                self.inner.lock().unwrap().status.problem = None;
            }
            _ => {}
        }
    }

    /// 운영자가 상대가 꺼졌다고 보증하고 올린다. `confirm`은 상대 노드 이름이어야 한다.
    pub fn promote(&self, by: &str, confirm: &str) -> Result<(), PromoteRefusal> {
        let status = self.status();
        if !status.can_promote {
            return Err(PromoteRefusal::NotNow(match status.role {
                FailoverRole::Off | FailoverRole::Primary => {
                    "this node is not a standby or a held voter of a two-node cluster".into()
                }
                _ => "the other node answers; nothing to take over".into(),
            }));
        }
        if status.peer.as_deref() != Some(confirm) {
            return Err(PromoteRefusal::Confirm);
        }
        let (role, Some((peer, _))) = self.role() else {
            return Err(PromoteRefusal::NotNow("the membership changed".into()));
        };
        if role != status.role {
            return Err(PromoteRefusal::NotNow("the membership changed".into()));
        }
        tracing::warn!(by = %by, peer = %confirm, "promoting this node by hand");
        self.take_over(role, peer, "manual".into(), Some(by.to_string()));
        Ok(())
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 이 노드의 넘겨받기 상태(응답한 노드의 것). 노드가 둘이 아니면 `role: off`.
#[utoipa::path(get, path = "/cluster/failover", tag = "cluster",
    responses((status = 200, body = FailoverStatus), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_failover(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<FailoverStatus>, ApiError> {
    state.authorize(&principal, Action::Read, ClusterSpec::KIND)?;
    Ok(Json(
        state
            .failover
            .as_ref()
            .map(|f| f.status())
            .unwrap_or_default(),
    ))
}

/// 노드 2대 클러스터에서 상대 노드가 꺼졌다고 운영자가 보증하고 이 노드(응답한 노드)를 단독 투표 노드로 올린다. 대기 노드는
/// 데몬이 다시 시작하며 올라가고(몇 초 동안 API가 끊긴다), 붙잡힌 주 노드는 선거를 켠다. 상대가 답하거나 넘겨받기 자리가
/// 아니면 409 `failover_not_now`, `confirm`이 상대 노드 이름이 아니면 400.
#[utoipa::path(post, path = "/cluster/promote", tag = "cluster",
    request_body = PromoteRequest,
    responses((status = 202, description = "Taking over"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn promote(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<PromoteRequest>,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, ClusterSpec::KIND)?;
    let failover = state.failover.as_ref().ok_or_else(|| {
        ApiError::conflict(
            "failover_not_now",
            "this node does not run the two-node takeover",
        )
    })?;
    match failover.promote(&principal.name, &req.confirm) {
        Ok(()) => Ok(StatusCode::ACCEPTED),
        Err(PromoteRefusal::NotNow(why)) => Err(ApiError::conflict("failover_not_now", why)),
        Err(PromoteRefusal::Confirm) => Err(ApiError::bad_request(
            "confirm must be the name of the other node",
        )),
    }
}
