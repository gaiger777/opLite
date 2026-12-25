//! 시점을 찍는 QMP 앞뒤의 게스트 파일 시스템 얼리기(계획 59 §9). [`Freezer`]는 얼리기부터 녹이기까지만 VM의
//! 에이전트 잠금([`VmHandle::agent`](super::VmHandle))을 쥔다. 백업·복제 작업 전체가 아니라 그 창만 쥐어야
//! 작업자의 ping·정보 수집·에이전트 종료가 몇 시간씩 기다리지 않는다.

use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_qemu::RuntimePaths;
use orbivisor_qemu::qga::{self, FREEZE_TIMEOUT, SYNC_TIMEOUT, Session};
use std::sync::Arc;

use tokio::sync::{Mutex, OwnedMutexGuard};
use uuid::Uuid;

use crate::hypervisor::{GuestFreeze, Quiesced};

/// 얼린 동안 실행 디렉터리에 두는 표시. opld가 그사이 죽으면 다시 붙을 때 녹인다.
pub(super) const FSFROZEN_MARK: &str = "fsfrozen";
/// 녹이기를 다시 해 보는 최소 횟수(세션마다 새로 맞춘다)
const THAW_TRIES: u32 = 3;
/// 녹이기를 다시 해 보는 시간. 시간이 넘은 freeze나 `post-thaw` 훅(모두 60초)을 에이전트가 아직 하고 있을 수 있으므로
/// [`FREEZE_TIMEOUT`]보다 길다.
pub(super) const THAW_WINDOW: Duration = FREEZE_TIMEOUT.saturating_add(Duration::from_secs(5));
/// 남은 얼림([`thaw_left`])을 녹여 보는 시간. 작업자가 기다리므로 짧다. 못 녹이면 다음 ping이 다시 한다.
const THAW_LEFT_WINDOW: Duration = Duration::from_secs(15);
/// 실패한 녹이기 사이의 쉼
const THAW_PAUSE: Duration = Duration::from_millis(500);

pub(super) struct Freezer {
    want: bool,
    /// Orbivisor 에이전트 포트다(훅 결과를 물을 수 있다).
    hooks: bool,
    sock: PathBuf,
    mark: PathBuf,
    lock: Option<Arc<Mutex<()>>>,
    /// 얼리기부터 녹이기까지 쥐는 에이전트 잠금. 버려진 뒤 띄운 녹이기도 끝날 때까지 쥔다(리뷰 2 #4).
    guard: Option<OwnedMutexGuard<()>>,
    session: Option<Session>,
    outcome: Quiesced,
    /// 얼렸고 아직 녹이지 않았다(떨어뜨리면 녹이기를 띄운다).
    frozen: bool,
}

impl Freezer {
    /// 얼리지 않는다.
    pub(super) fn off() -> Self {
        Self {
            want: false,
            hooks: false,
            sock: PathBuf::new(),
            mark: PathBuf::new(),
            lock: None,
            guard: None,
            session: None,
            outcome: Quiesced::No,
            frozen: false,
        }
    }
}

impl Freezer {
    /// `want`면 이 VM의 게스트 에이전트 채널 `sock`(qemu-ga 포트나 Orbivisor 에이전트 포트 — 계획 96)으로 얼린다.
    /// `lock`은 VM의 에이전트 잠금이다.
    pub(super) fn new(
        want: bool,
        paths: &RuntimePaths,
        lock: &Arc<Mutex<()>>,
        sock: PathBuf,
    ) -> Self {
        Self {
            want,
            hooks: sock == paths.agent_socket,
            sock,
            mark: paths.dir.join(FSFROZEN_MARK),
            lock: Some(lock.clone()),
            guard: None,
            session: None,
            outcome: Quiesced::No,
            frozen: false,
        }
    }

    /// 얼린다(`guest-fsfreeze-freeze`). 얼리지 못하면 이유를 남기고 계속한다(crash-consistent). 얼리다 시간이 넘으면
    /// 얼었을 수 있으므로 녹여 둔다.
    pub(super) async fn freeze(&mut self, id: Uuid) {
        if !self.want {
            return;
        }
        if !self.sock.exists() {
            self.outcome = Quiesced::Skipped("the VM has no guest agent channel".into());
            return;
        }
        if let Some(lock) = &self.lock {
            self.guard = Some(lock.clone().lock_owned().await);
        }
        if let Err(e) = std::fs::write(&self.mark, b"") {
            self.outcome = Quiesced::Skipped(format!("cannot write the freeze mark: {e}"));
            self.guard = None;
            return;
        }
        let mut session = match Session::connect(&self.sock, SYNC_TIMEOUT).await {
            Ok(s) => s,
            Err(e) => {
                self.outcome = Quiesced::Skipped(e.to_string());
                remove_mark(&self.mark);
                self.guard = None;
                return;
            }
        };
        // 여기서부터 이 future가 버려져도(취소) 떨어뜨릴 때 녹인다.
        self.frozen = true;
        match qga::freeze(&mut session).await {
            Ok(n) => {
                tracing::debug!(%id, filesystems = n, "froze guest file systems");
                self.session = Some(session);
                self.outcome = Quiesced::Yes;
            }
            Err(e) => {
                tracing::warn!(%id, error = %e, "guest agent did not freeze file systems");
                self.outcome = Quiesced::Skipped(e.to_string());
                // 실패한 freeze는 에이전트가 녹이지만, 시간 초과면 얼었을 수 있다.
                let session = e.is_command().then_some(session);
                if thaw_tries(&self.sock, session, THAW_WINDOW).await.is_some() {
                    remove_mark(&self.mark);
                } else {
                    tracing::error!(%id, "cannot thaw guest file systems after a failed freeze; will try again");
                }
                self.frozen = false;
                self.guard = None;
            }
        }
    }

    /// 얼렸으면 녹인다(`guest-fsfreeze-thaw`)고 에이전트 잠금을 놓는다. 녹이지 못하면 표시를 남긴다. 표시는 다음
    /// ping·정보 수집([`thaw_left`])이나 다시 붙을 때 녹인다.
    pub(super) async fn thaw(&mut self, id: Uuid) {
        if self.outcome == Quiesced::Yes {
            if let Some(mut session) =
                thaw_tries(&self.sock, self.session.take(), THAW_WINDOW).await
            {
                remove_mark(&self.mark);
                if self.hooks
                    && let Ok(h) = qga::hooks(&mut session).await
                    && (h.pre_freeze || !h.failed_thaw.is_empty())
                {
                    self.outcome = Quiesced::Hooks {
                        pre_freeze: h.pre_freeze,
                        failed_thaw: h.failed_thaw,
                    };
                }
            } else {
                tracing::error!(%id, "cannot thaw guest file systems; will try again");
                self.outcome = Quiesced::NotThawed;
            }
        }
        self.frozen = false;
        self.guard = None;
    }

    pub(super) fn outcome(mut self) -> Quiesced {
        std::mem::take(&mut self.outcome)
    }
}

/// 저장소로 찍는 블록 스냅샷이 쥐는 얼린 게스트(계획 160)
pub(super) struct Frozen {
    pub(super) id: Uuid,
    pub(super) freezer: Freezer,
}

#[async_trait::async_trait]
impl GuestFreeze for Frozen {
    async fn thaw(mut self: Box<Self>) -> Quiesced {
        self.freezer.thaw(self.id).await;
        self.freezer.outcome()
    }
}

impl Drop for Freezer {
    /// 얼린 뒤 녹이기 전에 버려졌으면(호출한 future가 취소됨) 녹이기를 띄운다. 띄운 녹이기가 에이전트 잠금을 넘겨받아
    /// 끝날 때까지 쥔다(리뷰 2 #4): 그사이 다음 회차가 얼린 것을 이 녹이기가 녹이거나 그 표시를 지우지 않게. 띄울
    /// 런타임이 없으면 표시가 남아 다음 ping·정보 수집이 녹인다.
    fn drop(&mut self) {
        if !self.frozen {
            return;
        }
        let (sock, mark, session) = (self.sock.clone(), self.mark.clone(), self.session.take());
        let guard = self.guard.take();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            tracing::warn!(
                ?sock,
                "freeze abandoned before thawing; thawing in the background"
            );
            rt.spawn(async move {
                if thaw_tries(&sock, session, THAW_WINDOW).await.is_some() {
                    remove_mark(&mark);
                }
                drop(guard);
            });
        }
    }
}

/// 얼림 표시가 남았으면(녹이기 실패, 얼린 채 opld가 죽음) 녹이고 표시를 지운다. 다시 붙을 때와 에이전트 잠금을
/// 쥔 ping·정보 수집이 부른다(잠금을 쥐었으니 얼리는 중인 [`Freezer`]는 없다).
pub(super) async fn thaw_left(id: Uuid, paths: &RuntimePaths) {
    let mark = paths.dir.join(FSFROZEN_MARK);
    if !mark.exists() {
        return;
    }
    tracing::warn!(%id, "guest file systems were left frozen; thawing");
    // 어느 포트의 에이전트로 얼렸는지 모른다(다시 붙음): 있는 포트를 차례로(qemu-ga, Orbivisor 에이전트 — 계획 96).
    for sock in [&paths.qga_socket, &paths.agent_socket] {
        if sock.exists() && thaw_tries(sock, None, THAW_LEFT_WINDOW).await.is_some() {
            remove_mark(&mark);
            return;
        }
    }
    tracing::error!(%id, "cannot thaw guest file systems left frozen; will try again");
}

/// `session`(없으면 새 세션)으로 녹이고, 안 되면 새 세션으로 다시 해 본다. 적어도 [`THAW_TRIES`]번, `window`가
/// 지날 때까지 해 본다. 채널 소켓이 없으면(QEMU가 끝남) 곧바로 그만둔다. 녹였으면 그 세션이다.
async fn thaw_tries(
    sock: &Path,
    mut session: Option<Session>,
    window: Duration,
) -> Option<Session> {
    let start = tokio::time::Instant::now();
    let mut tries = 0;
    while tries < THAW_TRIES || start.elapsed() < window {
        tries += 1;
        let s = match session.take() {
            Some(s) => Some(s),
            None if !sock.exists() => return None,
            None => Session::connect(sock, SYNC_TIMEOUT).await.ok(),
        };
        if let Some(mut s) = s
            && qga::thaw(&mut s).await.is_ok()
        {
            return Some(s);
        }
        tokio::time::sleep(THAW_PAUSE).await;
    }
    None
}

fn remove_mark(mark: &Path) {
    if let Err(e) = std::fs::remove_file(mark)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(?mark, error = %e, "cannot remove the freeze mark");
    }
}
