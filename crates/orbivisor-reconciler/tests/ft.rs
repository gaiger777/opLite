//! 무중단 이중화(계획 177) VM을 켜기 직전의 확인([`FtGuard`]).

mod common;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::{Env, vm};
use orbivisor_reconciler::FtGuard;
use orbivisor_types::ft::{FtOverlay, FtReason, FtState, FtStatus, VmFt};
use orbivisor_types::runtime::VmRuntimeSpec;
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};

/// `refuse`에 남은 까닭을 앞에서부터 하나씩 돌려준다.
#[derive(Default)]
struct Guard {
    asked: Mutex<Vec<uuid::Uuid>>,
    refuse: Mutex<Vec<String>>,
    told: Mutex<Vec<uuid::Uuid>>,
    /// 끄기 전에 짝을 풀라는 부름
    stops: Mutex<Vec<uuid::Uuid>>,
    /// 켜거나 끄기 직전에 바꿔 쓸 기록
    writes: Mutex<Option<(Arc<orbivisor_cluster::Cluster>, FtStatus)>>,
}

#[async_trait]
impl FtGuard for Guard {
    async fn before_start(&self, vm: &VmRuntimeSpec) -> Result<(), String> {
        self.asked.lock().unwrap().push(vm.id);
        let writes = self.writes.lock().unwrap().take();
        if let Some((cluster, ft)) = writes {
            let mut status = cluster.get::<VmSpec>(vm.id).unwrap().unwrap().status;
            status.ft = Some(ft);
            let write = cluster.update_status::<VmSpec>(vm.id, &status);
            write.await.map_err(|e| e.to_string())?;
        }
        self.refuse.lock().unwrap().pop().map_or(Ok(()), Err)
    }
    async fn before_stop(&self, vm: uuid::Uuid) -> Result<(), String> {
        self.stops.lock().unwrap().push(vm);
        if let Some(why) = self.refuse.lock().unwrap().pop() {
            return Err(why);
        }
        let writes = self.writes.lock().unwrap().take();
        let (cluster, ft) = writes.expect("한 번만 풀어야 한다");
        record(&cluster, vm, ft).await;
        Ok(())
    }
    fn running(&self, vm: &VmRuntimeSpec) {
        self.told.lock().unwrap().push(vm.id);
    }
    fn in_touch(&self, _: uuid::Uuid) -> bool {
        true
    }
    fn held_back(&self, _: uuid::Uuid) -> bool {
        false
    }
    fn knows(&self, vm: uuid::Uuid) -> bool {
        self.told.lock().unwrap().contains(&vm)
    }
}

/// 관리자처럼 기록을 바꾼다.
async fn record(cluster: &orbivisor_cluster::Cluster, vm: uuid::Uuid, ft: FtStatus) {
    loop {
        let current = cluster.get::<VmSpec>(vm).unwrap().unwrap();
        let mut status = current.status;
        status.ft = Some(ft.clone());
        let write = cluster.update_status_checked::<VmSpec>(vm, current.revision, &status);
        if write.await.is_ok() {
            return;
        }
    }
}

fn protected(env: &Env) -> FtStatus {
    FtStatus {
        epoch: 4,
        state: FtState::Protected,
        secondary: Some(uuid::Uuid::now_v7()),
        ..FtStatus::new(env.node)
    }
}

/// 상대가 이긴 기록. 합칠 것이 남았다.
fn lost(ft: &FtStatus) -> FtStatus {
    let winner = ft.secondary.unwrap();
    FtStatus {
        epoch: ft.epoch + 1,
        state: FtState::Solo {
            node: winner,
            reason: FtReason::PeerLost,
        },
        primary: winner,
        secondary: Some(ft.primary),
        overlay: Some(FtOverlay {
            node: winner,
            disks: vec![],
        }),
        ..ft.clone()
    }
}

fn alone(ft: &FtStatus) -> FtStatus {
    FtStatus {
        epoch: ft.epoch + 1,
        state: FtState::Solo {
            node: ft.primary,
            reason: FtReason::Stopped,
        },
        ..ft.clone()
    }
}

/// 보호된 채 도는 VM. 손님이 죽으면 다시 켜지 않는 재시작 정책이다.
async fn running_pair() -> (Env, Arc<Guard>, Vm, FtStatus) {
    let guard = Arc::new(Guard::default());
    let g = guard.clone();
    let env = Env::start_with(|c| c.ft = Some(g)).await;
    let vm = ft_vm(&env);
    env.create(&vm).await;
    env.wait(vm.id, "running", |v| v.status.phase == VmPhase::Running)
        .await;
    let ft = protected(&env);
    record(&env.cluster, vm.id, ft.clone()).await;
    (env, guard, vm, ft)
}

async fn settle() {
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
}

/// 진 쪽의 QEMU가 어떻게 끝나도 이긴 쪽 VM의 전원과 상태는 그대로다.
#[tokio::test]
async fn the_loser_writes_nothing() {
    for crash in [true, false] {
        let (env, guard, vm, ft) = running_pair().await;
        record(&env.cluster, vm.id, lost(&ft)).await;
        settle().await;
        let before = env.get(vm.id);
        match crash {
            true => env.hv.crash(vm.id),
            false => env.hv.guest_shutdown(vm.id),
        }
        settle().await;
        assert_eq!(env.get(vm.id), before);
        assert_eq!(before.spec.power, PowerState::Running);
        assert_eq!(env.hv.launches().len(), 1, "다시 켜지 않는다");
        assert!(guard.stops.lock().unwrap().is_empty());

        // 사용자가 끄라고 해도 진 쪽의 일이 아니다.
        env.set_power(vm.id, PowerState::Stopped).await;
        settle().await;
        assert_eq!(env.get(vm.id).status, before.status);
        assert!(guard.stops.lock().unwrap().is_empty());
    }
}

/// 보호된 주가 죽으면 상대가 이어 갈 일이다. 끄거나 실패로 세지 않고, 관리자가 켜도 된다고 할 때까지 묻는다.
#[tokio::test]
async fn a_protected_crash_waits_for_the_other_node() {
    let (env, guard, vm, ft) = running_pair().await;
    let refuse = vec!["waiting for the other node".to_string(); 1000];
    *guard.refuse.lock().unwrap() = refuse;
    env.hv.crash(vm.id);
    env.wait(vm.id, "waiting", |v| {
        v.status.last_error.as_deref() == Some("waiting for the other node")
    })
    .await;
    assert_eq!(env.get(vm.id).spec.power, PowerState::Running);
    record(&env.cluster, vm.id, lost(&ft)).await;
    settle().await;
    let asked = guard.asked.lock().unwrap().len();
    settle().await;
    assert_eq!(guard.asked.lock().unwrap().len(), asked, "손을 뗀다");
    assert_eq!(env.get(vm.id).spec.power, PowerState::Running);
}

/// 사용자가 끄든 손님이 스스로 꺼지든 강제로 끄든, 짝을 풀었다고 적은 뒤에 끈다.
#[tokio::test]
async fn stopping_ends_the_pair_first() {
    let stopped = |v: &Vm| v.status.phase == VmPhase::Stopped;
    for how in ["user", "force", "guest"] {
        let (env, guard, vm, ft) = running_pair().await;
        *guard.writes.lock().unwrap() = Some((env.cluster.clone(), alone(&ft)));
        *guard.refuse.lock().unwrap() = vec!["no quorum".into(); 2];
        if how == "guest" {
            env.hv.guest_shutdown(vm.id);
        } else {
            env.set_power(vm.id, PowerState::Stopped).await;
        }
        if how == "force" {
            env.force_stop(vm.id);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        if how != "guest" {
            assert!(env.pid(vm.id).await.is_some(), "{how}: 풀기 전에 껐다");
        }
        let got = env.wait(vm.id, how, stopped).await;
        assert_eq!(got.spec.power, PowerState::Stopped, "{how}");
        assert_eq!(got.status.ft, Some(alone(&ft)), "{how}");
        assert_eq!(guard.stops.lock().unwrap().len(), 3, "{how}");
    }
}

/// 풀려는 사이 상대가 이어 갔으면 끄지 않는다.
#[tokio::test]
async fn losing_while_stopping_leaves_the_winner_running() {
    let (env, guard, vm, ft) = running_pair().await;
    *guard.writes.lock().unwrap() = Some((env.cluster.clone(), lost(&ft)));
    env.hv.guest_shutdown(vm.id);
    settle().await;
    let got = env.get(vm.id);
    assert_eq!(got.spec.power, PowerState::Running);
    assert_eq!(got.status.phase, VmPhase::Running);
    assert_eq!(guard.stops.lock().unwrap().len(), 1);
}

fn ft_vm(env: &Env) -> Vm {
    let mut vm = vm("ft", env.node);
    vm.spec.ft = Some(VmFt::default());
    vm
}

/// 기록이 상대의 것인 동안은 켜지 않고, 실패로 세지도 않는다(하네스는 3번 실패하면 포기한다).
#[tokio::test]
async fn an_ft_vm_starts_only_when_the_guard_agrees() {
    let guard = Arc::new(Guard::default());
    *guard.refuse.lock().unwrap() = vec!["the other node goes on".into(); 5];
    let g = guard.clone();
    let mut env = Env::start_with(|c| c.ft = Some(g)).await;
    let (ft, plain) = (ft_vm(&env), vm("plain", env.node));
    env.create(&ft).await;
    env.create(&plain).await;
    for id in [plain.id, ft.id] {
        env.wait(id, "running", |v| v.status.phase == VmPhase::Running)
            .await;
    }
    assert_eq!(*guard.asked.lock().unwrap(), vec![ft.id; 6]);
    assert_eq!(env.hv.launches().len(), 2);
    assert_eq!(*guard.told.lock().unwrap(), vec![ft.id]);

    // 데몬이 다시 떴다: 새 관리자에게 도는 FT VM을 알린다. 다시 켜지 않는다.
    env.stop_reconciler().await;
    guard.told.lock().unwrap().clear();
    env.start_reconciler();
    let limit = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while !guard.knows(ft.id) {
        assert!(
            tokio::time::Instant::now() < limit,
            "관리자에게 알리지 않음"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(*guard.told.lock().unwrap(), vec![ft.id]);
    assert_eq!(env.hv.launches().len(), 2);
}

#[tokio::test]
async fn a_node_without_the_guard_does_not_start_ft_vms() {
    let env = Env::start().await;
    let vm = ft_vm(&env);
    env.create(&vm).await;
    let got = env
        .wait(vm.id, "refused", |v| v.status.last_error.is_some())
        .await;
    let why = got.status.last_error.unwrap();
    assert!(why.contains("fault tolerant"), "{why}");
    assert!(env.hv.launches().is_empty());
}

/// 이중화를 끈 VM에 남은 기록은 이중화를 못 하는 노드에서도 켜는 것을 막지 않는다. 합칠 것이 남았으면 막는다.
#[tokio::test]
async fn a_vm_with_fault_tolerance_off_starts_anywhere() {
    let env = Env::start_with(|_| {}).await;
    for (merge_left, name) in [(false, "off"), (true, "left")] {
        let mut vm = vm(name, env.node);
        let mut ft = FtStatus::new(uuid::Uuid::now_v7());
        ft.overlay = merge_left.then(|| FtOverlay {
            node: ft.primary,
            disks: vec![],
        });
        vm.status.ft = Some(ft);
        env.create(&vm).await;
        settle().await;
        let runs = env.get(vm.id).status.phase == VmPhase::Running;
        assert_eq!(runs, !merge_left, "{name}");
    }
}

/// 이중화를 끈 VM은 보통 VM이다. 관리자가 있는 노드에서도 묻지 않고 켠다(관리자는 과반이 있어야 답한다). 합칠 것이 남았거나, 다른 노드에서
/// 옮겨 와 기록을 고쳐야 하면 묻는다.
#[tokio::test]
async fn a_vm_with_fault_tolerance_off_does_not_ask_the_guard() {
    let guard = Arc::new(Guard::default());
    *guard.refuse.lock().unwrap() = vec!["no quorum".into(); 1000];
    let g = guard.clone();
    let env = Env::start_with(|c| c.ft = Some(g)).await;
    let other = uuid::Uuid::now_v7();
    for (asks, merge_left, primary, name) in [
        (false, false, env.node, "off"),
        (true, true, env.node, "left"),
        (true, false, other, "moved"),
    ] {
        let mut vm = vm(name, env.node);
        let mut ft = FtStatus::new(primary);
        ft.overlay = merge_left.then(|| FtOverlay {
            node: ft.primary,
            disks: vec![],
        });
        vm.status.ft = Some(ft);
        env.create(&vm).await;
        settle().await;
        let runs = env.get(vm.id).status.phase == VmPhase::Running;
        assert_eq!(runs, !asks, "{name}");
        assert_eq!(guard.asked.lock().unwrap().contains(&vm.id), asks);
    }
}

/// 기록은 관리자의 것이다. 켜기 직전에 바뀐 기록을 작업자가 걸음 처음에 읽은 것으로 되돌리지 않는다.
#[tokio::test]
async fn the_worker_never_writes_the_record_back() {
    let guard = Arc::new(Guard::default());
    let g = guard.clone();
    let mut env = Env::start_with(|c| c.ft = Some(g)).await;
    let mut vm = ft_vm(&env);
    let protected = FtStatus {
        epoch: 4,
        state: FtState::Protected,
        secondary: Some(uuid::Uuid::now_v7()),
        ..FtStatus::new(env.node)
    };
    vm.status.ft = Some(protected.clone());
    let won = FtStatus {
        epoch: 5,
        state: FtState::Paused { task: None },
        ..protected
    };
    *guard.writes.lock().unwrap() = Some((env.cluster.clone(), won.clone()));
    env.create(&vm).await;
    let got = env
        .wait(vm.id, "running", |v| v.status.phase == VmPhase::Running)
        .await;
    assert_eq!(got.status.ft, Some(won.clone()));
    env.stop_reconciler().await;
    assert_eq!(env.get(vm.id).status.ft, Some(won));
}
