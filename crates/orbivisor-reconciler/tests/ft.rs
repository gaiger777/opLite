//! 무중단 이중화(계획 177) VM을 켜기 직전의 확인([`FtGuard`]).

mod common;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::{Env, vm};
use orbivisor_reconciler::FtGuard;
use orbivisor_types::ft::VmFt;
use orbivisor_types::runtime::VmRuntimeSpec;
use orbivisor_types::vm::{Vm, VmPhase};

/// `refuse`에 남은 까닭을 앞에서부터 하나씩 돌려준다.
#[derive(Default)]
struct Guard {
    asked: Mutex<Vec<uuid::Uuid>>,
    refuse: Mutex<Vec<String>>,
}

#[async_trait]
impl FtGuard for Guard {
    async fn before_start(&self, vm: &VmRuntimeSpec) -> Result<(), String> {
        self.asked.lock().unwrap().push(vm.id);
        self.refuse.lock().unwrap().pop().map_or(Ok(()), Err)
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
    let env = Env::start_with(|c| c.ft = Some(g)).await;
    let (ft, plain) = (ft_vm(&env), vm("plain", env.node));
    env.create(&ft).await;
    env.create(&plain).await;
    for id in [plain.id, ft.id] {
        env.wait(id, "running", |v| v.status.phase == VmPhase::Running)
            .await;
    }
    assert_eq!(*guard.asked.lock().unwrap(), vec![ft.id; 6]);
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
