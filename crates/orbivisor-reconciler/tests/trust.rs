//! 신뢰 기반 배치(계획 205 §4): 신뢰된 노드를 요구하는 VM은 이 노드의 **이번 부팅**이 확인된 뒤에만 켠다. 이미 도는 VM은 신뢰를 잃어도
//! 건드리지 않는다.

mod common;

use common::{Env, vm};
use orbivisor_driver::Hypervisor;
use orbivisor_reconciler::TRUST_NOT_STARTED;
use orbivisor_types::host_trust::{
    HostTrustMode, HostTrustSettings, NodeTrust, NodeTrustSpec, TrustVerdict,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::{SETTINGS_NAME, Settings, SettingsSpec};
use orbivisor_types::vm::{Vm, VmPhase, VmPlacement};

fn running(v: &Vm) -> bool {
    v.status.phase == VmPhase::Running
}

/// 신뢰된 노드를 기다린다. 노드의 판정은 VM에 적지 않는다.
fn held(v: &Vm) -> bool {
    v.status.phase == VmPhase::Stopped && v.status.last_error.as_deref() == Some(TRUST_NOT_STARTED)
}

/// 이 노드가 `v`를 켜지 않는 까닭
fn refusal(env: &Env, v: &Vm) -> String {
    let boot = Some("boot-1");
    let why = env.cluster.trust_refusal(env.node, boot, Some(&v.spec));
    why.unwrap().unwrap()
}

async fn trust(env: &Env, verdict: TrustVerdict, boot: &str) {
    let mut t: NodeTrust = Resource::new("n1", NodeTrustSpec::default());
    t.id = env.node;
    t.status.verdict = verdict;
    t.status.boot_id = Some(boot.into());
    if env
        .cluster
        .get::<NodeTrustSpec>(env.node)
        .unwrap()
        .is_some()
    {
        (env.cluster
            .update_status::<NodeTrustSpec>(env.node, &t.status)
            .await)
            .unwrap();
    } else {
        env.cluster.create(&t).await.unwrap();
    }
}

#[tokio::test]
async fn a_vm_that_requires_trust_starts_only_after_this_boot_is_verified() {
    let env = Env::start().await;
    let need = |name: &str| {
        let mut v = vm(name, env.node);
        v.spec.placement = Some(VmPlacement {
            trusted_host: true,
            ..Default::default()
        });
        v
    };
    // 호스트 신뢰가 꺼져 있으면 켜지 않는다. 요구가 없는 VM은 켠다.
    let (a, free) = (need("a"), vm("free", env.node));
    env.create(&a).await;
    env.create(&free).await;
    env.wait(a.id, "off", held).await;
    assert_eq!(refusal(&env, &a), "host trust is off");
    env.wait(free.id, "free running", running).await;

    let settings = SettingsSpec {
        host_trust: Some(HostTrustSettings {
            mode: HostTrustMode::Audit,
            ..Default::default()
        }),
        ..Default::default()
    };
    let settings: Settings = Resource::new(SETTINGS_NAME, settings);
    env.cluster.create(&settings).await.unwrap();
    assert_eq!(refusal(&env, &a), "unknown");
    // 앞 부팅의 증명으로는 켜지 않는다.
    trust(&env, TrustVerdict::Trusted, "boot-0").await;
    assert!(refusal(&env, &a).contains("has not verified this boot"));
    assert!(held(&env.get(a.id)));
    trust(&env, TrustVerdict::Trusted, "boot-1").await;
    env.wait(a.id, "a running", running).await;

    // 신뢰를 잃어도 도는 VM은 그대로다. 새로 켜는 VM은 기다린다.
    trust(&env, TrustVerdict::Untrusted, "boot-1").await;
    let b = need("b");
    env.create(&b).await;
    env.wait(b.id, "b held", held).await;
    assert_eq!(refusal(&env, &b), "untrusted");
    assert!(running(&env.wait(a.id, "a still running", running).await));
    assert!(env.hv.inspect(a.id).await.unwrap().is_some());
}
