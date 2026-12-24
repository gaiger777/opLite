//! 감사 로그 해시 사슬의 닻(계획 127-1): 모든 노드에서 돌며 1분마다 자기 사슬 머리(`seq`·해시)를 Raft 노드 상태
//! `audit`에 쓴다(바뀌었을 때만). 켤 때와 1시간마다 자기 로그 전체를 확인하고(지난 닻과도 견줌) 깨졌으면 `broken`에 까닭을
//! 적고 `audit.chain-broken` 항목을 남긴다 — 리더의 경보 조건 `audit_chain_broken`이 그것을 본다. 닻은 뒤로 가지 않고
//! 깨진 동안 기준을 바꾸지 않는다. 끌 때(감사 로그를 닫은 뒤) 마지막 머리를 한 번 더 쓴다. 닻은 다른 노드에도 남으므로
//! 이 노드의 root가 로그를 통째로 다시 써도 어긋난다. 모든 노드가 `audit-chain`을 알릴 때만 쓴다(옛 리더가 노드 상태를 다시
//! 쓰며 칸을 버리지 않게).

use std::sync::Arc;
use std::time::{Duration, Instant};

use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::audit_chain::{AuditAnchor, ChainReport};
use orbivisor_types::node::{AUDIT_CHAIN, AUDIT_HARDENING, NodeSpec, all_have};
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
    /// 저장 실패가 시작되거나 풀렸는지 보는 간격 — 바뀌었으면 `tick`을 기다리지 않고 쓴다.
    pub failing_every: Duration,
}

impl Default for AuditAnchorKeeperConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(60),
            check_every: Duration::from_secs(3600),
            failing_every: Duration::from_secs(5),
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
    /// 마지막으로 로그 전체를 읽은 확인. 그 사이의 확인은 새로 생긴 부분만 읽는다(몇 GB를 매시간 읽지 않게).
    last_full: Option<Instant>,
    /// 도는 확인. 큰 로그는 몇 분이 걸리므로 지킴이의 고리는 기다리지 않는다.
    checking: Option<JoinHandle<Option<std::io::Result<ChainReport>>>>,
}

impl AnchorState {
    fn check_ended(&self) -> bool {
        self.checking.as_ref().is_some_and(JoinHandle::is_finished)
    }
}

/// 로그 전체를 다시 읽는 간격
const FULL_CHECK: Duration = Duration::from_secs(24 * 3600);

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
            let mut watch = tokio::time::interval(config.failing_every);
            watch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut anchor = AnchorState::default();
            let mut failing = None;
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    _ = interval.tick() => {}
                    _ = watch.tick() => {
                        if state.audit.failing() == failing && !anchor.check_ended() {
                            continue;
                        }
                    }
                }
                failing = state.audit.failing();
                sync(&state, &mut anchor, Some(config.check_every), false).await;
            }
            // 도는 확인은 버린다(파일 읽기도 멈춘다). `checking`이 남아 있어 마지막 쓰기는 닻의 기준을 바꾸지 않는다.
            if let Some(task) = &anchor.checking {
                task.abort();
            }
            // 감사 로그를 닫은 뒤(member가 먼저 닫는다) 마지막 머리를 닻으로 남긴다 — 꺼져 있는 동안 꼬리를 잘라도 다음에 켤 때
            // 닻과 어긋난다.
            let last = sync(&state, &mut anchor, None, false);
            if tokio::time::timeout(FINAL_WRITE_TIMEOUT, last)
                .await
                .is_err()
            {
                tracing::debug!("cannot write the last audit chain anchor in time");
            }
        });
        Self { shutdown, task }
    }

    /// 돌기를 멈추고 마지막 닻을 쓴다. 감사 로그를 닫은 뒤에 부른다.
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// 끌 때 마지막 닻을 쓰는 데 기다리는 최대 시간
const FINAL_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// 닻 쓰기가 리비전이 어긋나 다시 시도하는 최대 수
const WRITE_ATTEMPTS: usize = 5;

/// 한 회차(시험이 직접 부른다): 확인할 때가 되었으면 지난 닻과 견주어 확인하고, 사슬 머리·확인 결과가 바뀌었으면 쓴다.
pub async fn sync_once(state: &Arc<AppState>, s: &mut AnchorState, check_every: Duration) {
    sync(state, s, Some(check_every), true).await;
}

/// `check_every`가 없으면 확인하지 않고 닻만 쓴다(끌 때). `wait`면 시작한 확인이 끝나기를 기다린다.
async fn sync(
    state: &Arc<AppState>,
    s: &mut AnchorState,
    check_every: Option<Duration>,
    wait: bool,
) {
    let Ok((_, nodes)) = state.cluster.list::<NodeSpec>() else {
        return;
    };
    let Some(me) = nodes.iter().find(|n| n.id == state.node) else {
        return;
    };
    // 이 노드가 클러스터에 있는 것을 본 뒤에만 보존 설정을 믿는다 — 아직 따라잡지 못한 저장소를 "기간 없음"으로 읽고 지우지 않게.
    if let Ok(settings) = crate::settings::current(&state.cluster) {
        state.audit.set_policy(&settings.spec.audit());
    }
    if !all_have(&nodes, AUDIT_CHAIN) {
        return;
    }
    let stored = me.status.audit.clone();
    let hardened = all_have(&nodes, AUDIT_HARDENING);
    let failing = state.audit.failing().filter(|_| hardened);
    if !state.audit.is_enabled() {
        // 꺼진 노드: 있던 닻은 그대로 두고 꺼졌다고만 알린다.
        if failing.is_some() {
            let kept = stored.clone().unwrap_or(AuditAnchor {
                seq: 0,
                hash: String::new(),
                oldest_seq: None,
                at: now_ms(),
                checked_at: 0,
                broken: None,
                key: None,
                failing: None,
                retention: None,
            });
            let next = AuditAnchor { failing, ..kept };
            if stored.as_ref().is_none_or(|a| a.failing.is_none())
                && let Err(e) = write_anchor(state, next).await
            {
                tracing::debug!(error = %e, "cannot write the audit log state");
            }
        }
        return;
    }
    // 이 프로세스가 처음 확인을 끝내기 전에는 지난 결과를 그대로 둔다 — 다시 켠 것만으로 깨짐 경보가 풀리지 않게.
    if s.last_check.is_none()
        && let Some(a) = &stored
    {
        s.broken.clone_from(&a.broken);
        s.checked_at = a.checked_at;
    }
    let head = state.audit.head();
    // 로그 머리가 닻보다 뒤다(꼬리를 잘라 냄 — 켤 때 흔히 본다): 확인 때를 기다리지 않는다.
    let behind = stored
        .as_ref()
        .is_some_and(|a| head.as_ref().is_none_or(|h| h.seq < a.seq));
    if let Some(every) = check_every
        && s.checking.is_none()
        && (s.last_check.is_none_or(|t| t.elapsed() >= every) || (behind && s.broken.is_none()))
    {
        s.last_check = Some(Instant::now());
        let full = s.last_full.is_none_or(|t| t.elapsed() >= FULL_CHECK);
        if full {
            s.last_full = Some(Instant::now());
        }
        let (log, anchor) = (state.audit.clone(), stored.clone());
        s.checking = Some(tokio::spawn(async move {
            log.check(anchor.as_ref(), full).await
        }));
    }
    if check_every.is_some()
        && (wait || s.check_ended())
        && let Some(task) = s.checking.take()
    {
        match task.await {
            Ok(Some(Ok(report))) => {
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
            Ok(Some(Err(e))) => {
                tracing::warn!(error = %e, "cannot verify the audit log of this node");
            }
            Err(e) => {
                tracing::warn!(error = %e, "the check of this node's audit log stopped");
            }
            Ok(None) => return,
        }
    }
    let Some(head) = head else {
        return;
    };
    let retention = state.audit.retention().filter(|_| hardened);
    // 확인이 끝나기 전이나 깨진 동안, 로그 머리가 닻보다 뒤면 닻의 기준(줄·가장 오래된 줄)을 그대로 둔다: 닻을 덮어써 깨짐이 저절로 풀리거나
    // 닻이 뒤로 가지 않게. 깨짐은 그 기준과 견준 확인이 다시 맞을 때(예: 회전으로 그 줄이 지워짐) 풀린다.
    let next = match stored
        .clone()
        .filter(|a| s.checking.is_some() || s.broken.is_some() || head.seq < a.seq)
    {
        Some(kept) => AuditAnchor {
            checked_at: s.checked_at,
            broken: s.broken.clone(),
            failing,
            retention,
            ..kept
        },
        None => AuditAnchor {
            at: match &stored {
                Some(a) if a.seq == head.seq && a.hash == head.hash => a.at,
                _ => now_ms(),
            },
            seq: head.seq,
            hash: head.hash,
            oldest_seq: Some(head.oldest),
            checked_at: s.checked_at,
            broken: s.broken.clone(),
            key: head.key.filter(|_| hardened),
            failing,
            retention,
        },
    };
    if stored.as_ref() == Some(&next) {
        return;
    }
    if let Err(e) = write_anchor(state, next).await {
        tracing::debug!(error = %e, "cannot write the audit chain anchor");
    }
}

/// 리비전이 어긋나면 [`WRITE_ATTEMPTS`]번까지 다시 읽어 쓴다(그래도 안 되면 다음 회차에).
async fn write_anchor(state: &AppState, anchor: AuditAnchor) -> Result<(), ClusterError> {
    for _ in 0..WRITE_ATTEMPTS {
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
    tracing::debug!(
        "the node status kept changing; the audit chain anchor waits for the next round"
    );
    Ok(())
}
