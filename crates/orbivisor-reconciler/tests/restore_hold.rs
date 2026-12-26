//! 복구 보류(계획 143-3): 상태 백업에서 되살린 클러스터는 확인 전까지 VM을 켜지도, 멈춘 QEMU를 이어서 실행하지도 않는다
//! (백업 뒤 다른 노드로 옮겨 도는 VM일 수 있다). 관리자가 보류 중 손으로 켠 VM(`started`)만 켠다.

mod common;

use std::time::Duration;

use common::{Env, vm};
use orbivisor_driver::{Hypervisor, RuntimeStatus};
use orbivisor_reconciler::RESTORE_HOLD_NOT_STARTED;
use orbivisor_types::cluster::{ClusterInfo, ClusterSpec, RestoreHold};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::{Vm, VmPhase};
use uuid::Uuid;

/// 클러스터 정보의 복구 보류를 바꾼다(없으면 만든다).
async fn set_hold(env: &Env, hold: Option<RestoreHold>) {
    match env
        .cluster
        .list::<ClusterSpec>()
        .unwrap()
        .1
        .into_iter()
        .next()
    {
        Some(c) => {
            let mut spec = c.spec.clone();
            spec.restore_hold = hold;
            env.cluster
                .update_spec(c.id, Some(c.revision), c.labels.clone(), &spec)
                .await
                .unwrap();
        }
        None => {
            let c: ClusterInfo = Resource::new(
                "cluster",
                ClusterSpec {
                    ca_cert_pem: "cert".into(),
                    ca_key_pem: "key".into(),
                    restore_hold: hold,
                    ..Default::default()
                },
            );
            env.cluster.create(&c).await.unwrap();
        }
    }
}

fn hold(started: Vec<Uuid>) -> RestoreHold {
    RestoreHold {
        file: "state-1.obk".into(),
        created_at: 1,
        restored_at: 2,
        as_node: None,
        audited: true,
        started,
        running_on: Default::default(),
    }
}

fn running(v: &Vm) -> bool {
    v.status.phase == VmPhase::Running
}

fn held(v: &Vm) -> bool {
    v.status.last_error.as_deref() == Some(RESTORE_HOLD_NOT_STARTED)
}

async fn qemu(env: &Env, id: Uuid) -> Option<RuntimeStatus> {
    env.hv.inspect(id).await.unwrap().map(|s| s.status)
}

#[tokio::test]
async fn a_restored_cluster_neither_starts_nor_resumes_vms_until_confirmed() {
    let mut env = Env::start().await;
    // 보류 전부터 돌던 VM
    let a = vm("a", env.node);
    env.create(&a).await;
    env.wait(a.id, "a running", running).await;

    // 복구 뒤 데몬이 다시 켜지면 opld가 멈춘 채 둔 QEMU(기동 도중 cont 전 등)를 본다 — 이어서 실행하지 않는다.
    env.stop_reconciler().await;
    set_hold(&env, Some(hold(vec![]))).await;
    env.hv.leave_paused(a.id);
    env.start_reconciler();
    let got = env.wait(a.id, "a held", held).await;
    assert_eq!(got.status.phase, VmPhase::Starting);
    // 새로 켜야 할 VM도 켜지 않는다.
    let b = vm("b", env.node);
    env.create(&b).await;
    let got = env.wait(b.id, "b held", held).await;
    assert_eq!(got.status.phase, VmPhase::Stopped);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(qemu(&env, a.id).await, Some(RuntimeStatus::Paused));
    assert_eq!(qemu(&env, b.id).await, None);

    // 관리자가 보류 중 손으로 켠 VM만 켠다.
    set_hold(&env, Some(hold(vec![b.id]))).await;
    env.wait(b.id, "b started by hand", running).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(qemu(&env, a.id).await, Some(RuntimeStatus::Paused));

    // 확인하면(보류를 지우면) 이어서 실행한다.
    set_hold(&env, None).await;
    let got = env
        .wait(a.id, "a resumed", |v| {
            running(v) && v.status.last_error.is_none()
        })
        .await;
    assert!(got.status.pid.is_some());
    assert_eq!(qemu(&env, a.id).await, Some(RuntimeStatus::Running));
}

/// 이 노드를 모든 기능과 함께 적는다(`restore-running-on`은 모든 노드가 알릴 때만 쓴다).
async fn register_node(env: &Env) {
    let mut node: orbivisor_types::node::Node = Resource::new(
        "n1",
        orbivisor_types::node::NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "a".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    node.id = env.node;
    node.status.features = orbivisor_types::node::FEATURES
        .iter()
        .map(|f| f.to_string())
        .collect();
    env.cluster.create(&node).await.unwrap();
}

/// 되살린 상태가 다른 노드에 배정한 VM을 이 노드에서 돌리고 있으면(백업 뒤 옮김) 보류의 `running_on`에 이 노드를 적는다.
/// 관리자가 보류 중 손으로 켠 VM(`started`)이면 적지 않는다(둘 중 하나만).
#[tokio::test]
async fn a_vm_running_here_but_restored_elsewhere_is_recorded() {
    let mut env = Env::start().await;
    register_node(&env).await;
    let a = vm("a", env.node);
    let b = vm("b", env.node);
    env.create(&a).await;
    env.create(&b).await;
    env.wait(a.id, "a running", running).await;
    env.wait(b.id, "b running", running).await;

    // 복구: 되살린 상태는 두 VM을 다른 노드에 둔다. b는 관리자가 보류 중 그 노드에서 켰다.
    env.stop_reconciler().await;
    let elsewhere = Uuid::now_v7();
    for id in [a.id, b.id] {
        let current = env.get(id);
        let mut spec = current.spec.clone();
        spec.node = Some(elsewhere);
        env.cluster
            .update_spec(id, Some(current.revision), current.labels.clone(), &spec)
            .await
            .unwrap();
    }
    set_hold(&env, Some(hold(vec![b.id]))).await;
    env.start_reconciler();

    let deadline = std::time::Instant::now() + common::WAIT;
    loop {
        let h = env.cluster.restore_hold().unwrap().unwrap();
        if h.running_on.get(&a.id) == Some(&env.node) {
            assert!(!h.running_on.contains_key(&b.id), "{h:?}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "not recorded: {h:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // 끄지 않는다.
    assert_eq!(qemu(&env, a.id).await, Some(RuntimeStatus::Running));
    assert_eq!(qemu(&env, b.id).await, Some(RuntimeStatus::Running));

    // 여기서 꺼지면 지운다(남기면 확인이 꺼진 VM을 켜 배정한다).
    env.hv.crash(a.id);
    let deadline = std::time::Instant::now() + common::WAIT;
    loop {
        let h = env.cluster.restore_hold().unwrap().unwrap();
        if !h.running_on.contains_key(&a.id) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "not forgotten: {h:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 다른 노드가 이미 적은 VM은 덮지 않는다(두 노드에서 돈다 — 서로 덮으면 쓰기가 끝없이 오간다).
#[tokio::test]
async fn another_nodes_record_is_not_overwritten() {
    let mut env = Env::start().await;
    register_node(&env).await;
    let a = vm("a", env.node);
    env.create(&a).await;
    env.wait(a.id, "a running", running).await;
    env.stop_reconciler().await;
    let elsewhere = Uuid::now_v7();
    let current = env.get(a.id);
    let mut spec = current.spec.clone();
    spec.node = Some(elsewhere);
    env.cluster
        .update_spec(a.id, Some(current.revision), current.labels.clone(), &spec)
        .await
        .unwrap();
    let other = Uuid::now_v7();
    let mut h = hold(vec![]);
    h.running_on.insert(a.id, other);
    set_hold(&env, Some(h)).await;
    env.start_reconciler();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let h = env.cluster.restore_hold().unwrap().unwrap();
    assert_eq!(h.running_on.get(&a.id), Some(&other));
}
