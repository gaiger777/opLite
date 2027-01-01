//! 주 노드의 관리자가 이따금 하는 일(계획 177): 보호되지 않은 VM을 다시 이중화하고, 끝난 Task가 풀어 둔 것을 되돌리고, 박동은 이어지는데 한쪽
//! 손님만 멈춘 짝과 덧씌움의 자리가 다 찬 짝을 푼다.

use orbivisor_types::task::{Task, TaskOp, TaskSpec, now_ms};
use orbivisor_types::vm::{PowerState, VmPhase};

use super::*;
use crate::scheduler::{Inventory, pick_ft_secondary};

const KEEP_EVERY: Duration = Duration::from_secs(5);
/// 상대를 잃은 뒤 그 노드가 돌아오기를 기다리는 시간. 지나면 다른 노드도 고른다.
const PARTNER_RETURNS: Duration = Duration::from_secs(60);
/// 막 죽은 노드가 아직 온라인으로 보이는 동안
const ONLINE_IS_STALE: Duration = Duration::from_secs(15);
/// 실패한 뒤 다시 하기까지. 이어 실패할 때마다 두 배로 는다.
const RETRY_FIRST: Duration = Duration::from_secs(60);
const RETRY_MAX: Duration = Duration::from_secs(30 * 60);
/// 한쪽 손님만 이만큼 나아가지 않으면 짝을 푼다.
const STALLED_FOR: Duration = Duration::from_secs(15);
/// 보조의 덧씌움에 남은 자리가 이보다 적으면 다 차기 전에 짝을 푼다.
const OVERLAY_LOW: u64 = 1 << 30;

/// 신뢰를 잃은 쪽
enum Side {
    Mine,
    Standby,
}

/// 한 회차를 지켜본 것
#[derive(Debug)]
pub(super) struct Kept {
    epoch: u64,
    /// 이 회차를 혼자 도는 것으로 처음 본 때
    alone: Option<Instant>,
    /// 이 노드와 보조의 손님이 마지막으로 나아간 만큼
    ran: Option<[u64; 2]>,
    /// 상대는 나아가는데 그대로인 쪽이 뒤처지기 시작한 때
    behind: [Option<Instant>; 2],
}

/// `vm`을 마지막으로 이중화한 뒤 이어서 실패한 `vm-ft-protect`의 수와 마지막으로 실패한 때(유닉스 ms). `since`(VM을 켠 때) 앞의 것은 세지
/// 않는다: 다시 켠 VM은 앞 실패의 까닭을 물려받지 않는다.
pub(crate) fn failed_starts(tasks: &[Task], vm: Uuid, since: u64) -> (u32, u64) {
    let mut ended: Vec<(u64, bool)> = tasks
        .iter()
        .filter(|t| t.spec.target == vm && t.spec.op == TaskOp::VmFtProtect)
        .filter(|t| t.status.state.is_finished())
        .map(|t| {
            let ok = t.status.state == orbivisor_types::task::TaskState::Succeeded;
            (t.status.finished_at.unwrap_or(0), ok)
        })
        .filter(|(at, _)| *at >= since)
        .collect();
    ended.sort_unstable();
    let failed = ended.iter().rev().take_while(|(_, ok)| !ok).count();
    (failed as u32, ended.last().map_or(0, |(at, _)| *at))
}

pub(crate) fn started_at(vm: &Vm) -> u64 {
    vm.status.started_at.unwrap_or(0)
}

impl FtManager {
    /// 데몬이 사는 동안 [`Self::keep`]을 되풀이한다.
    pub async fn keep_on(self: Arc<Self>, link: Arc<dyn FtLink>) {
        let mut every = tokio::time::interval(KEEP_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            self.keep(&*link, Instant::now()).await;
        }
    }

    /// 이 노드가 주인 VM마다 할 일을 한 번 한다. `now`는 지금(시험은 앞당긴다).
    pub async fn keep(&self, link: &dyn FtLink, now: Instant) {
        // VM을 먼저 읽는다. 기록에 적힌 Task는 늘 그 기록보다 먼저 만들어졌으므로, 목록에 없으면 지워진 것이다.
        let read = self.cluster.list::<VmSpec>();
        let read = read.and_then(|(_, vms)| Ok((vms, self.cluster.list::<TaskSpec>()?.1)));
        let (vms, tasks) = match read {
            Ok(read) => read,
            Err(e) => {
                tracing::error!(error = %e, "cannot list the fault tolerant VMs");
                return;
            }
        };
        let mine = |vm: &&Vm| vm.spec.ft.is_some() && self.leads(vm);
        let mine: Vec<&Vm> = vms.iter().filter(mine).collect();
        let kept = |id: &Uuid| mine.iter().any(|vm| vm.id == *id);
        self.kept.lock().unwrap().retain(|id, _| kept(id));
        futures_util::future::join_all(mine.iter().map(|vm| async {
            if let Err(e) = self.keep_vm(vm, &tasks, link, now).await {
                tracing::warn!(vm = %vm.id, error = %e, "cannot look after a fault tolerant VM");
            }
        }))
        .await;
    }

    fn leads(&self, vm: &Vm) -> bool {
        let primary = vm.status.ft.as_ref().map(|ft| ft.primary);
        primary.or(vm.spec.node) == Some(self.cluster.id().0)
    }

    async fn keep_vm(
        &self,
        vm: &Vm,
        tasks: &[Task],
        link: &dyn FtLink,
        now: Instant,
    ) -> Result<(), String> {
        let Some(ft) = &vm.status.ft else {
            // 켜진 뒤 처음이다. 다음 차례에 이 기록을 보고 시작한다.
            if self.guest(vm.id).is_some() {
                self.first_record(vm.id).await.map_err(|e| e.to_string())?;
            }
            return Ok(());
        };
        match &ft.state {
            FtState::Protected => match self.distrusted(vm, ft)? {
                // 보조가 메모리와 디스크를 계속 받지 않게 풀고, 신뢰된 노드를 다시 고른다.
                Some(Side::Standby) => {
                    let why = FtReason::failed("the node of the standby is not trusted");
                    self.part(vm.id, ft.epoch, why).await
                }
                // 이중화한 VM은 라이브로 옮길 수 없으므로 상대에게 넘긴다.
                Some(Side::Mine) => {
                    tracing::warn!(vm = %vm.id, "this node is not trusted; handing the VM over to its standby");
                    self.yield_to_partner(vm.id)
                        .await
                        .map_err(|e| e.to_string())
                }
                None => self.look(vm.id, ft, link, now).await,
            },
            FtState::Paused { task: Some(task) } => {
                let going = |t: &Task| t.id == *task && !t.status.state.is_finished();
                if tasks.iter().any(going) {
                    return Ok(());
                }
                let resume = FtEvent::Resume { task: Some(*task) };
                let resumed = self.record(vm.id, ft.epoch, resume).await;
                resumed.map(drop).map_err(|e| e.to_string())
            }
            FtState::Unprotected { reason } | FtState::Solo { reason, .. } => {
                self.protect_again(vm, ft, reason, tasks, now).await
            }
            // 못 쓴 줄 안 기록이 시작을 그만둔 뒤에 적혔다. 다룰 Task가 없으면 끝나지 않는다.
            FtState::Seeding => {
                let start = |t: &Task| {
                    t.spec.target == vm.id
                        && t.spec.op == TaskOp::VmFtProtect
                        && !t.status.state.is_finished()
                };
                if !tasks.iter().any(start) {
                    let why = FtReason::failed("the start was interrupted");
                    self.fail_start(vm.id, why).await;
                }
                Ok(())
            }
            FtState::Paused { task: None } => Ok(()),
        }
    }

    /// 신뢰된 노드에서만 돌 VM(계획 205)의 짝 가운데 신뢰를 잃은 쪽. 둘 다면 보조다.
    fn distrusted(&self, vm: &Vm, ft: &FtStatus) -> Result<Option<Side>, String> {
        let lost = |node: Uuid| -> Result<bool, orbivisor_cluster::ClusterError> {
            let refused = self.cluster.trust_refusal(node, None, Some(&vm.spec))?;
            Ok(refused.is_some() && self.cluster.trust_lost(node, now_ms() as i64)?)
        };
        let lost = |node: Uuid| lost(node).map_err(|e| e.to_string());
        if ft.secondary.map(lost).transpose()? == Some(true) {
            return Ok(Some(Side::Standby));
        }
        Ok(lost(ft.primary)?.then_some(Side::Mine))
    }

    /// 때가 됐으면 이중화를 시작하는 Task를 만든다. 둘 노드가 없으면 만들지 않고 까닭만 적으므로, 노드가 돌아오면 곧 시작한다.
    async fn protect_again(
        &self,
        vm: &Vm,
        ft: &FtStatus,
        reason: &FtReason,
        tasks: &[Task],
        now: Instant,
    ) -> Result<(), String> {
        let since = {
            let mut kept = self.kept.lock().unwrap();
            let seen = kept.entry(vm.id).or_insert(Kept::new(ft.epoch));
            if seen.epoch != ft.epoch {
                *seen = Kept::new(ft.epoch);
            }
            *seen.alone.get_or_insert(now)
        };
        let waited = now.saturating_duration_since(since);
        let runs = vm.spec.power == PowerState::Running && vm.status.phase == VmPhase::Running;
        let settled = |g: Guest| g.settled == Some(ft.epoch);
        if !runs || ft.overlay.is_some() || !self.guest(vm.id).is_some_and(settled) {
            return Ok(());
        }
        let busy = |t: &Task| t.spec.target == vm.id && !t.status.state.is_finished();
        if tasks.iter().any(busy) {
            return Ok(());
        }
        let wait = match reason {
            // 처음이거나 사용자가 되돌렸다. 앞서 실패했어도 곧 한다.
            FtReason::Waiting => Duration::ZERO,
            FtReason::PeerLost
            | FtReason::LinkLost
            | FtReason::Stopped
            | FtReason::Restarted
            | FtReason::NoRoom
            | FtReason::GuestStalled
            | FtReason::Drained
            | FtReason::Failed { .. } => {
                let (failed, last) = failed_starts(tasks, vm.id, started_at(vm));
                let ahead = now.saturating_duration_since(Instant::now());
                let ago = (now_ms() + ahead.as_millis() as u64).saturating_sub(last);
                backoff(failed).saturating_sub(Duration::from_millis(ago))
            }
        };
        // 이어 간 까닭이 노드가 아니라 짝 자체에 있으면, 디스크를 다 복사하고 곧 다시 풀리기를 쉬지 않고 되풀이하지 않는다.
        let pair_broke = matches!(
            reason,
            FtReason::LinkLost | FtReason::NoRoom | FtReason::GuestStalled
        );
        if !wait.is_zero()
            || (pair_broke && waited < RETRY_FIRST)
            || self.partner_may_return(ft, reason, waited)?
        {
            return Ok(());
        }
        // 도는 VM에 켰다. 다시 시작할 때까지 기다린다.
        if !self
            .driver
            .can_pair(vm.id)
            .await
            .map_err(|e| e.to_string())?
        {
            self.note(vm.id, FtReason::Waiting).await;
            return Ok(());
        }
        let me = self.cluster.id().0;
        let inv = Inventory::load(&self.cluster).map_err(|e| e.to_string())?;
        if let Err(e) = pick_ft_secondary(vm, &inv, me) {
            if self.note(vm.id, FtReason::failed(e.why)).await {
                tracing::warn!(vm = %vm.id, reason = %e.detail, "no node can hold the standby of a fault tolerant VM");
            }
            return Ok(());
        }
        tracing::info!(vm = %vm.id, ?reason, "protecting a fault tolerant VM again");
        let make = crate::tasks::create_task(&self.cluster, TaskOp::VmFtProtect, vm.id, me).await;
        make.map(drop).map_err(|e| e.message)
    }

    /// 잃은 짝이 곧 돌아올 수 있으면 기다린다. 그 노드의 디스크를 그대로 쓰고, 돌아오자마자 자리가 모자라지도 않는다.
    fn partner_may_return(
        &self,
        ft: &FtStatus,
        reason: &FtReason,
        waited: Duration,
    ) -> Result<bool, String> {
        let Some(id) = ft.secondary.filter(|_| waited < PARTNER_RETURNS) else {
            return Ok(false);
        };
        let node = self.cluster.get::<NodeSpec>(id);
        let node = node.map_err(|e| e.to_string())?;
        Ok(node.is_some_and(|n| {
            let stale = *reason == FtReason::PeerLost && waited < ONLINE_IS_STALE;
            !n.spec.maintenance && (!n.status.online || stale)
        }))
    }

    /// 이중화를 시작하지 못한 까닭을 적는다. 같은 까닭은 다시 적지 않고 거짓을 돌려준다.
    pub async fn note(&self, vm: Uuid, why: FtReason) -> bool {
        let me = self.cluster.id().0;
        let Ok(Some(ft)) = self.ft(vm) else {
            return false;
        };
        let (FtState::Unprotected { reason } | FtState::Solo { reason, .. }) = &ft.state else {
            return false;
        };
        if ft.primary != me || reason.to_string() == why.to_string() {
            return false;
        }
        if let Err(e) = self.record(vm, ft.epoch, FtEvent::Fail(why)).await {
            tracing::warn!(%vm, error = %e, "cannot record why a VM is not protected");
        }
        true
    }

    /// 보호되는 짝의 두 쪽이 함께 나아가는지, 보조의 덧씌움에 자리가 있는지 본다.
    async fn look(
        &self,
        vm: Uuid,
        ft: &FtStatus,
        link: &dyn FtLink,
        now: Instant,
    ) -> Result<(), String> {
        let Some(secondary) = ft.secondary else {
            return Ok(());
        };
        let round = FtRound {
            vm,
            epoch: ft.epoch,
        };
        let (mine, theirs) =
            tokio::join!(self.driver.progress(vm), link.progress(secondary, round));
        // 물어보지 못한 것은 멈춘 것이 아니다. 상대가 없어졌으면 박동이 안다.
        let (mine, theirs) = (mine.map_err(|e| e.to_string())?, theirs?);
        if theirs.overlay_left.is_some_and(|left| left < OVERLAY_LOW) {
            return self.part(vm, ft.epoch, FtReason::NoRoom).await;
        }
        let stalled = {
            let mut kept = self.kept.lock().unwrap();
            let seen = kept.entry(vm).or_insert(Kept::new(ft.epoch));
            if seen.epoch != ft.epoch {
                *seen = Kept::new(ft.epoch);
            }
            let ran = [mine.vcpu_ns, theirs.vcpu_ns];
            let before = seen.ran.replace(ran).unwrap_or(ran);
            let moved = [0, 1].map(|i| ran[i] != before[i]);
            // 두 쪽 다 그대로면 쉬는 손님이다.
            [0, 1]
                .into_iter()
                .find(|&i| match (moved[i], moved[1 - i]) {
                    (true, _) => {
                        seen.behind[i] = None;
                        false
                    }
                    (false, true) => {
                        let since = *seen.behind[i].get_or_insert(now);
                        now.saturating_duration_since(since) >= STALLED_FOR
                    }
                    (false, false) => false,
                })
        };
        match stalled {
            // 멈춘 것이 이 노드의 손님이면 나아가는 쪽이 이어 간다.
            Some(0) => {
                tracing::warn!(%vm, "the guest on this node stands still while its standby goes on; handing over");
                self.yield_to_partner(vm).await.map_err(|e| e.to_string())
            }
            Some(_) => self.part(vm, ft.epoch, FtReason::GuestStalled).await,
            None => Ok(()),
        }
    }

    /// 주가 짝을 풀고 혼자 이어 간다.
    async fn part(&self, vm: Uuid, epoch: u64, why: FtReason) -> Result<(), String> {
        let _turn = self.turn(vm).await;
        let ft = self.ft(vm).map_err(|e| e.to_string())?;
        let same = |ft: &FtStatus| ft.epoch == epoch && ft.state == FtState::Protected;
        let (Some(guest), Some(ft)) = (self.guest(vm), ft.filter(same)) else {
            return Ok(());
        };
        self.claim(&guest, &ft, why)
            .await
            .map_err(|e| e.to_string())
    }

    /// Task `task`가 디스크를 읽을 수 있게 이중화를 풀고, 이 노드의 디스크가 온전해지기를 기다린다. Task가 끝나면 [`Self::keep`]이 되돌린다.
    /// 사용자가 이미 풀었으면 그대로 둔다.
    pub async fn pause_for(&self, vm: Uuid, task: Uuid) -> Result<(), FtReason> {
        loop {
            let current = self.cluster.get::<VmSpec>(vm).map_err(FtReason::failed)?;
            let ft = current.and_then(|vm| vm.spec.ft.and(vm.status.ft));
            let Some(ft) = ft else { return Ok(()) };
            let state = match ft.state {
                FtState::Paused { task: None } => ft.state,
                _ => {
                    let task = Some(task);
                    match self.record(vm, ft.epoch, FtEvent::Pause { task }).await {
                        Ok(paused) => paused.state,
                        // 그 사이 상대를 잃어 회차가 바뀌었다.
                        Err(RecordError::Refused(FtRefusal::Stale { .. })) => continue,
                        Err(e) => return Err(FtReason::failed(e)),
                    }
                }
            };
            let _turn = self.turn(vm).await;
            return self.alone(vm, &state).await.map(drop);
        }
    }
}

impl Kept {
    fn new(epoch: u64) -> Self {
        Self {
            epoch,
            alone: None,
            ran: None,
            behind: [None; 2],
        }
    }
}

/// `failed`번 이어 실패한 뒤 기다리는 시간
fn backoff(failed: u32) -> Duration {
    match failed.checked_sub(1) {
        None => Duration::ZERO,
        Some(n) => (RETRY_FIRST * 2u32.pow(n.min(5))).min(RETRY_MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 다시 켠 VM은 앞에서 실패한 만큼 기다리지 않는다.
    #[test]
    fn failures_before_the_vm_started_do_not_count() {
        use orbivisor_types::resource::Resource;
        use orbivisor_types::task::TaskState;
        let vm = Uuid::from_u128(1);
        let failed = |at: u64| -> Task {
            let mut t: Task = Resource::new(
                format!("t{at}"),
                TaskSpec {
                    op: TaskOp::VmFtProtect,
                    target: vm,
                    node: vm,
                },
            );
            t.status.state = TaskState::Failed;
            t.status.finished_at = Some(at);
            t
        };
        let tasks = [failed(10), failed(20), failed(40)];
        assert_eq!(failed_starts(&tasks, vm, 0), (3, 40));
        assert_eq!(failed_starts(&tasks, vm, 30), (1, 40));
        assert_eq!(failed_starts(&tasks, vm, 50), (0, 0));
    }

    #[test]
    fn retries_slow_down_to_half_an_hour() {
        let minutes = [0, 1, 2, 3, 4, 5, 6, 60].map(|n| backoff(n).as_secs() / 60);
        assert_eq!(minutes, [0, 1, 2, 4, 8, 16, 30, 30]);
    }
}
