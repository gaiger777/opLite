//! 감사 로그 해시 사슬의 닻(계획 127-1): 모든 노드에서 돌며 1분마다 자기 사슬 머리(`seq`·해시)를 Raft 노드 상태
//! `audit`에 쓴다(바뀌었을 때만). 켤 때와 1시간마다 자기 로그 전체를 확인하고(지난 닻과도 견줌) 깨졌으면 `broken`에 까닭을
//! 적고 `audit.chain-broken` 항목을 남긴다 — 리더의 경보 조건 `audit_chain_broken`이 그것을 본다. 닻은 다른 노드에도 남으므로
//! 이 노드의 root가 로그를 통째로 다시 써도 어긋난다. 모든 노드가 `audit-chain`을 알릴 때만 쓴다(옛 리더가 노드 상태를 다시
//! 쓰며 칸을 버리지 않게).

use std::sync::Arc;
use std::time::{Duration, Instant};

use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::audit_chain::AuditAnchor;
use orbivisor_types::node::{AUDIT_CHAIN, NodeSpec, all_have};
use orbivisor_types::task::now_ms;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::state::AppState;

#[derive(Debug, Clone)]
pub struct AuditAnchorKeeperConfig {
    /// 닻을 쓰는 간격
    pub tick: Duration,
    /// 로그 전체를 확인하는 간격(켤 때는 곧바로)
    pub check_every: Duration,
}

impl Default for AuditAnchorKeeperConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(60),
            check_every: Duration::from_secs(3600),
        }
    }
}

/// 닻 쓰기·자기 확인의 상태(돌 때마다 이어 간다)
#[derive(Debug, Default)]
pub struct AnchorState {
    /// 마지막 확인(이 프로세스에서). 없으면 다음 회차에 확인한다.
    last_check: Option<Instant>,
    checked_at: u64,
    broken: Option<String>,
}

pub struct AuditAnchorKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl AuditAnchorKeeper {
    pub fn spawn(state: Arc<AppState>, config: AuditAnchorKeeperConfig) -> Self {
        let (shutdown, mut rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(config.tick);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut anchor = AnchorState::default();
            loop {
                tokio::select! {
                    _ = &mut rx => return,
                    _ = interval.tick() => {}
                }
                sync_once(&state, &mut anchor, config.check_every).await;
            }
        });
        Self { shutdown, task }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// 한 회차(시험이 직접 부른다): 확인할 때가 되었으면 지난 닻과 견주어 확인하고, 사슬 머리·확인 결과가 바뀌었으면 쓴다.
pub async fn sync_once(state: &AppState, s: &mut AnchorState, check_every: Duration) {
    if !state.audit.is_enabled() {
        return;
    }
    let Ok((_, nodes)) = state.cluster.list::<NodeSpec>() else {
        return;
    };
    if !all_have(&nodes, AUDIT_CHAIN) {
        return;
    }
    let Some(me) = nodes.iter().find(|n| n.id == state.node) else {
        return;
    };
    let stored = me.status.audit.clone();
    if s.last_check.is_none_or(|t| t.elapsed() >= check_every) {
        s.last_check = Some(Instant::now());
        match state.audit.verify(stored.as_ref()).await {
            Some(Ok(report)) => {
                let broken = report.summary();
                if let Some(why) = &broken
                    && s.broken.as_ref() != Some(why)
                {
                    tracing::error!(reason = %why, "the audit log hash chain of this node is broken");
                    state.audit.record(crate::audit::system_entry(
                        "audit.chain-broken",
                        AuditTarget {
                            kind: "nodes".into(),
                            key: me.name.clone(),
                        },
                        why.clone(),
                    ));
                }
                s.broken = broken;
                s.checked_at = now_ms();
            }
            Some(Err(e)) => {
                tracing::warn!(error = %e, "cannot verify the audit log of this node");
            }
            None => return,
        }
    }
    let Some((seq, hash)) = state.audit.head() else {
        return;
    };
    let same_head = stored
        .as_ref()
        .is_some_and(|a| a.seq == seq && a.hash == hash);
    let next = AuditAnchor {
        at: match &stored {
            Some(a) if same_head => a.at,
            _ => now_ms(),
        },
        seq,
        hash,
        checked_at: s.checked_at,
        broken: s.broken.clone(),
    };
    if stored.as_ref() == Some(&next) {
        return;
    }
    if let Err(e) = write_anchor(state, next).await {
        tracing::debug!(error = %e, "cannot write the audit chain anchor");
    }
}

async fn write_anchor(state: &AppState, anchor: AuditAnchor) -> Result<(), ClusterError> {
    loop {
        let Some(node) = state.cluster.get::<NodeSpec>(state.node)? else {
            return Ok(());
        };
        if node.status.audit.as_ref() == Some(&anchor) {
            return Ok(());
        }
        let mut status = node.status;
        status.audit = Some(anchor.clone());
        match state
            .cluster
            .update_status_checked::<NodeSpec>(state.node, node.revision, &status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e),
        }
    }
}
