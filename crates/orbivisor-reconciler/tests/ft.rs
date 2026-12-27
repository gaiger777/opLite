//! 무중단 이중화(계획 177) VM을 켜기 직전의 확인([`FtGuard`]).

mod common;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::{Env, vm};
use orbivisor_reconciler::FtGuard;
use orbivisor_types::ft::{FtState, FtStatus, VmFt};
use orbivisor_types::runtime::VmRuntimeSpec;
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};

/// `refuse`에 남은 까닭을 앞에서부터 하나씩 돌려준다.
#[derive(Default)]
struct Guard {
    asked: Mutex<Vec<uuid::Uuid>>,
    refuse: Mutex<Vec<String>>,
    told: Mutex<Vec<uuid::Uuid>>,
    /// 켜기 직전에 바꿔 쓸 기록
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
    fn running(&self, vm: &VmRuntimeSpec) {
        self.told.lock().unwrap().push(vm.id);
    }
    fn knows(&self, vm: uuid::Uuid) -> bool {
        self.told.lock().unwrap().contains(&vm)
    }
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
