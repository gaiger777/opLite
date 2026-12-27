use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use orbivisor_cluster::watch::{Watch, WatchError, WatchEvent};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::{EventKind, Hypervisor};
use orbivisor_types::resource::Kind;
use orbivisor_types::vm::VmSpec;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::config::ReconcilerConfig;
use crate::ha::LeaseState;
use crate::worker::{
    Trigger, Worker, forget_not_running, is_secondary, needs_fencing, note_running_here,
};

/// 한 노드의 조정 루프. `spawn`으로 시작하고 `shutdown`으로 멈춘다.
///
/// 멈춰도 VM은 건드리지 않는다. 다시 시작하면(하이퍼바이저 드라이버가 살아 있는 VM에 다시 붙은 뒤)
/// 현재 실제 상태에서부터 이어서 맞춘다.
pub struct Reconciler {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    commands: mpsc::UnboundedSender<Command>,
    restores: Restores,
    held: Held,
}

/// VM별로 다음 시작에 불러올 스냅샷 태그. 이 노드의 메모리에만 있어 opld가 재시작하면 사라진다.
pub(crate) type Restores = Arc<Mutex<HashMap<Uuid, String>>>;

/// 이 노드의 마이그레이션 Task가 다루는 중인 VM(`ReconcilerHandle::begin_migration`). 작업자는
/// 이 VM에 손대지 않는다. 메모리에만 있으므로 opld가 재시작하면 풀린다.
pub(crate) type Held = Arc<Mutex<HashSet<Uuid>>>;

/// 작업자에게 보내는 일회성 명령
enum Command {
    ForceStop(Uuid),
    /// 그 VM의 작업자가 지금 하던 단계를 마치면 알린다.
    Barrier(Uuid, oneshot::Sender<()>),
    Sync(Uuid),
}

/// 실행 중인 reconciler에 VM별 일회성 명령을 보낸다. 명령은 그 VM의 작업자 큐를 거치므로
/// 같은 VM에 대한 드라이버 호출이 겹치지 않는다.
#[derive(Clone)]
pub struct ReconcilerHandle {
    commands: mpsc::UnboundedSender<Command>,
    restores: Restores,
    held: Held,
}

impl ReconcilerHandle {
    /// 원하는 상태가 stopped인 VM을 ACPI 응답을 기다리지 않고 곧바로 끈다. 원하는 상태를 먼저
    /// stopped로 기록한 뒤에 부른다. 이 노드에 배정되지 않은 VM이거나 원하는 상태가 running이면
    /// 아무것도 하지 않는다. 결과는 VM status로 확인한다.
    pub fn force_stop(&self, id: Uuid) {
        let _ = self.commands.send(Command::ForceStop(id));
    }

    /// 이 노드에서 VM을 다음에 새로 띄울 때 한 번만 이 스냅샷 태그를 불러와 이어서 실행한다.
    /// 원하는 상태를 running으로 기록하기 전에 부른다. 시작이 실패해도 태그는 쓴 것으로 치고,
    /// 그 시작은 다시 시도하지 않는다(VM은 failed). 이미 맡긴 태그는 바꾼다.
    pub fn restore_on_start(&self, id: Uuid, tag: String) {
        self.restores.lock().unwrap().insert(id, tag);
    }

    /// 맡긴 태그를 쓰지 않고 버린다(시작하기 전에 되돌리기가 실패했을 때).
    pub fn clear_restore(&self, id: Uuid) {
        self.restores.lock().unwrap().remove(&id);
    }

    /// 라이브 마이그레이션을 보내는 동안 작업자가 이 VM에 손대지 않게 한다(status를 덮어쓰거나, 멈춘
    /// 원본을 이어서 실행하거나, 이벤트로 다시 시작하지 않는다). 작업자가 하던 단계를 마칠 때까지
    /// 기다린 뒤 돌아오므로, 돌아온 뒤에 쓴 status를 작업자가 덮지 않는다. 반드시
    /// [`end_migration`](Self::end_migration)으로 푼다.
    pub async fn begin_migration(&self, id: Uuid) {
        self.held.lock().unwrap().insert(id);
        let (tx, rx) = oneshot::channel();
        if self.commands.send(Command::Barrier(id, tx)).is_ok() {
            // 작업자가 없으면 보낸 쪽이 버려져 곧바로 돌아온다.
            let _ = rx.await;
        }
    }

    /// [`begin_migration`](Self::begin_migration)을 풀고 작업자가 VM을 다시 맞추게 한다.
    pub fn end_migration(&self, id: Uuid) {
        self.held.lock().unwrap().remove(&id);
        let _ = self.commands.send(Command::Sync(id));
    }
}

impl Reconciler {
    pub fn spawn(cluster: Arc<Cluster>, hv: Arc<dyn Hypervisor>, config: ReconcilerConfig) -> Self {
        let (shutdown, rx) = oneshot::channel();
        let (commands, command_rx) = mpsc::unbounded_channel();
        let restores = Restores::default();
        let held = Held::default();
        let dispatcher = Dispatcher {
            cluster,
            hv,
            config: Arc::new(config),
            restores: restores.clone(),
            held: held.clone(),
            workers: HashMap::new(),
            retired: HashMap::new(),
            noting: Arc::default(),
        };
        Self {
            shutdown,
            task: tokio::spawn(dispatcher.run(rx, command_rx)),
            commands,
            restores,
            held,
        }
    }

    pub fn handle(&self) -> ReconcilerHandle {
        ReconcilerHandle {
            commands: self.commands.clone(),
            restores: self.restores.clone(),
            held: self.held.clone(),
        }
    }

    /// 진행 중인 단계가 끝나기를 기다린 뒤 돌아온다.
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

#[derive(Debug, thiserror::Error)]
enum SyncError {
    #[error(transparent)]
    Cluster(#[from] ClusterError),
    #[error(transparent)]
    Watch(#[from] WatchError),
}

struct WorkerHandle {
    tx: mpsc::UnboundedSender<Trigger>,
    task: JoinHandle<()>,
}

/// 리스 상태가 바뀔 때까지 기다린다. guard가 없으면 끝나지 않는다.
async fn lease_changed(rx: &mut Option<watch::Receiver<LeaseState>>) {
    if let Some(r) = rx.as_mut()
        && r.changed().await.is_ok()
    {
        return;
    }
    *rx = None;
    std::future::pending().await
}

/// 복구 보류의 `running_on` 적기를 모아 보는 기다림
const NOTE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

/// 저장소 변경, 하이퍼바이저 이벤트, 주기적 재동기화를 VM별 작업자에게 나눠 준다.
struct Dispatcher {
    cluster: Arc<Cluster>,
    hv: Arc<dyn Hypervisor>,
    config: Arc<ReconcilerConfig>,
    restores: Restores,
    held: Held,
    /// 이 노드에 배정된 VM의 작업자
    workers: HashMap<Uuid, WorkerHandle>,
    /// 내보냈지만 아직 끝나지 않았을 수 있는 작업자. 같은 VM이 다시 배정되면 새 작업자가 기다린다.
    retired: HashMap<Uuid, JoinHandle<()>>,
    /// 복구 보류의 `running_on` 적기([`Dispatcher::note_foreign`]): (도는 중, 다시 볼 것). 다시 붙은 노드가 VM 기록을 많이
    /// 받아도 한 번에 하나만 돈다.
    noting: Arc<Mutex<(bool, bool)>>,
}

impl Dispatcher {
    async fn run(
        mut self,
        mut shutdown: oneshot::Receiver<()>,
        mut commands: mpsc::UnboundedReceiver<Command>,
    ) {
        // 목록을 읽기 전에 구독해야 그 사이에 난 이벤트를 놓치지 않는다.
        let mut events = self.hv.subscribe();
        // 리스가 살아나거나 끝나면 모든 작업자를 깨운다(HA VM을 켜거나 끈다).
        let mut lease = self.config.ha.as_ref().map(|g| g.subscribe());
        'sync: loop {
            let mut watch = match self.full_sync().await {
                Ok(watch) => watch,
                Err(e) => {
                    tracing::warn!(error = %e, "full sync failed; will retry");
                    tokio::select! {
                        _ = &mut shutdown => break,
                        () = tokio::time::sleep(self.config.retry_interval) => continue,
                    }
                }
            };
            let resync = tokio::time::sleep(self.config.resync_interval);
            tokio::pin!(resync);
            loop {
                tokio::select! {
                    _ = &mut shutdown => break 'sync,
                    () = &mut resync => continue 'sync,
                    ev = watch.next() => match ev {
                        Ok(WatchEvent::Put { kind: Kind::Vm, resource })
                        | Ok(WatchEvent::Deleted { kind: Kind::Vm, resource, .. }) => {
                            self.vm_changed(resource.id);
                        }
                        // 복구 보류가 켜졌거나 바뀌었다: 이 노드에서 돌지만 다른 노드에 배정된 VM을 적는다.
                        Ok(WatchEvent::Put { kind: Kind::Cluster, .. }) => self.note_foreign(),
                        Ok(WatchEvent::Reset { .. }) | Err(_) => continue 'sync,
                        Ok(_) => {}
                    },
                    ev = events.recv() => match ev {
                        Ok(ev) => {
                            if !self.notify(ev.id, Trigger::Event(ev.kind)) {
                                tracing::debug!(vm = %ev.id, "event for a VM not assigned to this node");
                                // 복구 보류 중 다른 노드에 배정된 VM이 여기서 꺼졌으면 `running_on`에서 지운다.
                                self.note_foreign();
                                // 옮겨 간 HA VM의 원본처럼 작업자가 물러난 뒤 멈춘 QEMU다.
                                if matches!(ev.kind, EventKind::Stopped { .. } | EventKind::Crashed)
                                    && let Some(guard) = &self.config.ha
                                {
                                    guard.set_running(ev.id, false);
                                }
                            }
                        }
                        // 이벤트를 놓쳤다. 실제 상태를 전부 다시 맞춘다.
                        Err(broadcast::error::RecvError::Lagged(_)) => continue 'sync,
                        Err(broadcast::error::RecvError::Closed) => break 'sync,
                    },
                    () = lease_changed(&mut lease) => {
                        for &id in self.workers.keys() {
                            self.notify(id, Trigger::Sync);
                        }
                        self.claim_watchdog().await;
                    }
                    Some(command) = commands.recv() => match command {
                        Command::ForceStop(id) => {
                            if !self.notify(id, Trigger::ForceStop) {
                                tracing::warn!(vm = %id, "force stop for a VM not assigned to this node");
                            }
                        }
                        // 작업자가 없으면 보낸 쪽이 버려진다(기다릴 단계가 없다).
                        Command::Barrier(id, done) => {
                            self.notify(id, Trigger::Barrier(done));
                        }
                        Command::Sync(id) => {
                            self.notify(id, Trigger::Sync);
                        }
                    },
                }
            }
        }
        let workers = self.workers.drain().map(|(_, w)| w.task);
        let tasks: Vec<_> = workers
            .chain(self.retired.drain().map(|(_, t)| t))
            .collect();
        for task in tasks {
            let _ = task.await;
        }
    }

    /// 목록을 다시 읽어 작업자를 맞추고, 그 revision부터 구독한다.
    async fn full_sync(&mut self) -> Result<Watch, SyncError> {
        self.retired.retain(|_, task| !task.is_finished());
        let (revision, vms) = self.cluster.list::<VmSpec>()?;
        let mine: HashSet<Uuid> = vms
            .iter()
            .filter(|vm| vm.spec.node == Some(self.config.node))
            .map(|vm| vm.id)
            .collect();
        let gone: Vec<Uuid> = self
            .workers
            .keys()
            .filter(|id| !mine.contains(id))
            .copied()
            .collect();
        for id in gone {
            self.retire(id);
        }
        for &id in &mine {
            self.sync(id);
        }
        // 경고를 남기고 도는 HA VM 목록을 정리하려는 것뿐이므로 실패해도 동기화는 이어 간다.
        match self.hv.list().await {
            Ok(states) => {
                let seated: HashSet<Uuid> = vms
                    .iter()
                    .filter(|vm| is_secondary(vm, self.config.node))
                    .map(|vm| vm.id)
                    .collect();
                for state in &states {
                    if !mine.contains(&state.id) && !seated.contains(&state.id) {
                        tracing::warn!(vm = %state.id, "VM is running on this node but not assigned to it; leaving it alone");
                    }
                }
                if states.iter().any(|s| !mine.contains(&s.id)) {
                    self.note_foreign();
                }
                // 이벤트를 놓쳐 남은 것을 뺀다. 작업자가 있는 VM은 작업자가 맞춘다(켜는 중일 수 있다).
                if let Some(guard) = &self.config.ha {
                    let mut keep: HashSet<Uuid> = states
                        .iter()
                        .map(|s| s.id)
                        .chain(self.workers.keys().copied())
                        .chain(self.retired.keys().copied())
                        .collect();
                    // `list`는 도는지 알 수 없는 VM을 빼고 답하므로, 꺼진 것을 확인한 VM만 뺀다.
                    for id in guard.running() {
                        if !keep.contains(&id) && !matches!(self.hv.inspect(id).await, Ok(None)) {
                            keep.insert(id);
                        }
                    }
                    guard.retain_running(&keep);
                }
            }
            Err(e) => tracing::warn!(error = %e, "cannot list VMs on this node"),
        }
        self.claim_watchdog().await;
        Ok(self.cluster.watch(revision)?)
    }

    /// 앞 데몬이 켜 둔 watchdog를 받았는데 도는 HA VM이 없으면(데몬이 없는 사이 꺼짐) 켤 작업자가 없어 기한이 지나 노드가
    /// 재시작된다. 그때만 여기서 이어 쓴다. HA VM이 돌거나 볼 수 없으면 작업자에게 맡긴다: 도는 HA VM을 guard가 알기 전에
    /// 이어 쓰면 리스를 잃어도 쓰다듬는다.
    async fn claim_watchdog(&self) {
        let Some(guard) = &self.config.ha else { return };
        if !guard.unclaimed() || !guard.fresh() {
            return;
        }
        let Ok(states) = self.hv.list().await else {
            return;
        };
        let unused = states.iter().all(
            |s| matches!(self.cluster.get::<VmSpec>(s.id), Ok(Some(vm)) if !needs_fencing(&vm, self.config.node)),
        );
        // `list`는 도는지 알 수 없는 VM을 빼고 답하므로, HA VM은 하나씩 꺼졌는지 확인한다.
        let Ok((_, vms)) = self.cluster.list::<VmSpec>() else {
            return;
        };
        let node = self.config.node;
        for vm in vms.iter().filter(|vm| unused && needs_fencing(vm, node)) {
            if !matches!(self.hv.inspect(vm.id).await, Ok(None)) {
                return;
            }
        }
        if unused && let Err(e) = guard.arm() {
            tracing::warn!(error = %e, "cannot take over the watchdog of the previous orbivisord");
        }
    }

    fn vm_changed(&mut self, id: Uuid) {
        match self.cluster.get::<VmSpec>(id) {
            Ok(Some(vm)) if vm.spec.node == Some(self.config.node) => self.sync(id),
            Ok(Some(_)) => {
                self.retire(id);
                // 저장소를 비우고 다시 붙은 노드: 되살린 상태의 VM 기록이 이제 왔다.
                self.note_foreign();
            }
            Ok(None) => self.retire(id),
            Err(e) => {
                tracing::warn!(vm = %id, error = %e, "cannot read VM");
                self.notify(id, Trigger::Sync);
            }
        }
    }

    /// 복구 보류 중이면 이 노드에서 도는데 되살린 상태에서는 다른 노드에 배정된 VM을 보류의 `running_on`에 적는다
    /// ([`note_running_here`]). 보류가 아니면 아무것도 하지 않는다(따로 돌린다 — 디스패처를 막지 않는다).
    fn note_foreign(&self) {
        if !matches!(self.cluster.restore_hold(), Ok(Some(_))) {
            return;
        }
        {
            let mut noting = self.noting.lock().unwrap();
            if noting.0 {
                noting.1 = true;
                return;
            }
            *noting = (true, false);
        }
        let (cluster, hv, node) = (self.cluster.clone(), self.hv.clone(), self.config.node);
        let noting = self.noting.clone();
        tokio::spawn(async move {
            loop {
                // 다시 붙은 노드가 VM 기록을 몰아 받을 때 한 번에 모아 본다.
                tokio::time::sleep(NOTE_DELAY).await;
                if let Ok(states) = hv.list().await {
                    let running: HashSet<Uuid> = states
                        .iter()
                        .filter(|s| s.status == orbivisor_driver::RuntimeStatus::Running)
                        .map(|s| s.id)
                        .collect();
                    for &id in &running {
                        if matches!(cluster.get::<VmSpec>(id), Ok(Some(vm)) if vm.spec.node != Some(node))
                        {
                            note_running_here(&cluster, node, id).await;
                        }
                    }
                    forget_not_running(&cluster, node, &running).await;
                }
                let mut noting = noting.lock().unwrap();
                if !noting.1 {
                    noting.0 = false;
                    return;
                }
                noting.1 = false;
            }
        });
    }

    fn notify(&self, id: Uuid, trigger: Trigger) -> bool {
        self.workers
            .get(&id)
            .is_some_and(|w| w.tx.send(trigger).is_ok())
    }

    fn sync(&mut self, id: Uuid) {
        if self.notify(id, Trigger::Sync) {
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = Worker::new(
            id,
            self.cluster.clone(),
            self.hv.clone(),
            self.config.clone(),
            self.restores.clone(),
            self.held.clone(),
        );
        let previous = self.retired.remove(&id);
        let task = tokio::spawn(worker.run(previous, rx));
        let _ = tx.send(Trigger::Sync);
        self.workers.insert(id, WorkerHandle { tx, task });
    }

    /// 삭제되었거나 다른 노드로 배정된 VM의 작업자를 내보낸다. 작업자는 마지막으로 한 번 확인하고 끝난다.
    fn retire(&mut self, id: Uuid) {
        // 다시 배정되었을 때 묵은 태그로 시작하지 않게 한다.
        self.restores.lock().unwrap().remove(&id);
        if let Some(w) = self.workers.remove(&id) {
            let _ = w.tx.send(Trigger::Sync);
            self.retired.insert(id, w.task);
        }
    }
}
