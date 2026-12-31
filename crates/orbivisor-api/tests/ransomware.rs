//! 랜섬웨어 자동 대응(계획 203): 노드의 반복 작업이 가짜 하이퍼바이저의 디스크 계수와 표본으로 사건을 열고 VM을 막는다.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Env, vm_request};
use orbivisor_api::{RansomwareWatch, RansomwareWatchConfig, WriteWatchBook};
use orbivisor_driver::DiskCounters;
use orbivisor_qemu::qga::Decoys;
use orbivisor_types::backup_job::VmSelector;
use orbivisor_types::ransomware::writes::DecoyWatch;
use orbivisor_types::ransomware::{
    Closed, ContainState, Containment, RansomwareIncident, RansomwareIncidentSpec,
    RansomwarePolicy, RansomwarePolicySpec, Restraint, ThreatLevel,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::{VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::json;
use uuid::Uuid;

const MIB: u64 = 1 << 20;

async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what} did not happen");
}

fn incidents(env: &Env) -> Vec<RansomwareIncident> {
    env.cluster.list::<RansomwareIncidentSpec>().unwrap().1
}

async fn running_vm(env: &Env, name: &str) -> Uuid {
    let admin = env.admin().await;
    let (status, vm) = admin.post("/vms", vm_request(name)).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    admin.act(name, "start").await;
    let id = vm["id"].as_str().unwrap().parse().unwrap();
    eventually("the VM start", || phase(env, id) == VmPhase::Running).await;
    id
}

fn phase(env: &Env, id: Uuid) -> VmPhase {
    let vm = env.cluster.get::<VmSpec>(id).unwrap().unwrap();
    vm.status.phase
}

async fn policy(env: &Env, canary: bool) -> RansomwarePolicy {
    let spec = RansomwarePolicySpec {
        vms: VmSelector::All,
        enabled: true,
        snapshot: true,
        canary,
        isolate: true,
        limit_writes: false,
        contain_at: ThreatLevel::Attack,
        max_contained: 3,
    };
    let policy: RansomwarePolicy = Resource::new("all", spec);
    env.cluster.create(&policy).await.unwrap();
    policy
}

fn quick() -> RansomwareWatchConfig {
    RansomwareWatchConfig {
        tick: Duration::from_millis(20),
        period: Duration::from_millis(100),
        decoy_period: Duration::from_millis(50),
        window: Duration::ZERO,
        ..Default::default()
    }
}

/// 평소를 배운 두 VM. 하나는 읽고 눌리지 않는 것을 쓰고, 하나는 같은 양의 눌리는 것을 쓴다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_encrypting_vm_opens_one_incident_and_stays_restrained() {
    let env = Env::start().await;
    let policy = policy(&env, false).await;
    let web = running_vm(&env, "web").await;
    let db = running_vm(&env, "db").await;
    let path = env.dir.path().join("write-watch.json");
    let learned = |vm: Uuid| {
        let mut bytes = [0; 20];
        bytes[0] = 100;
        json!({ "vm": vm, "at": 1, "watch": { "state": "watching" },
            "baseline": { "bytes": bytes, "shares": [0; 10] } })
    };
    std::fs::write(&path, json!([learned(web), learned(db)]).to_string()).unwrap();
    env.hv.set_write_sample(web, 97);
    env.hv.set_write_sample(db, 20);
    let hv = env.hv.clone();
    let writing = tokio::spawn(async move {
        for n in 1.. {
            let counters = DiskCounters {
                rd_bytes: n * 300 * MIB,
                wr_bytes: n * 300 * MIB,
                ..Default::default()
            };
            hv.set_disk_stats(web, counters);
            hv.set_disk_stats(db, counters);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    let book = Arc::new(WriteWatchBook::open(path.clone()));
    let config = quick();
    let watch = RansomwareWatch::spawn(env.state.clone(), book.clone(), config.clone());
    eventually("the incident", || !incidents(&env).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let all = incidents(&env);
    assert_eq!(all.len(), 1, "one open incident per VM: {all:?}");
    let incident = &all[0];
    assert_eq!((incident.spec.vm, incident.spec.policy), (web, policy.id));
    assert_eq!(incident.status.level, ThreatLevel::Suspected);
    let writes = incident.status.evidence.writes.as_ref().unwrap();
    assert_eq!(writes.incompressible, 97);
    assert!(writes.written_bytes > 256 * MIB, "{writes:?}");
    assert_eq!(env.hv.restraint(web), Restraint::default());
    assert!(env.hv.decoy_calls(web).is_empty());

    // 쓰는 동안 에이전트가 꺼지면 공격이다.
    env.hv.close_guest_agent(web, true);
    eventually("the attack", || {
        incidents(&env)[0].status.level == ThreatLevel::Attack
    })
    .await;
    assert!(incidents(&env)[0].status.evidence.agent_stopped);

    // 막으라고 적히면 노드가 막고, 막은 때를 적는다.
    let contain = |state: ContainState, limit_writes: bool| {
        let mut status = incidents(&env)[0].status.clone();
        status.containment = Some(Containment {
            state,
            at: 1,
            isolate: true,
            limit_writes,
            applied_at: None,
            error: None,
        });
        status
    };
    let id = incident.id;
    let status = contain(ContainState::On, false);
    (env.cluster
        .update_status::<RansomwareIncidentSpec>(id, &status)
        .await)
        .unwrap();
    eventually("the isolation", || env.hv.restraint(web).isolate).await;
    eventually("the record of the isolation", || {
        let status = &incidents(&env)[0].status;
        status.containment.as_ref().unwrap().applied_at.is_some()
    })
    .await;
    assert_eq!(env.hv.restraint(db), Restraint::default());

    // 노드의 반복이 없어도 켤 때 이미 막혀 있다.
    watch.shutdown().await;
    writing.abort();
    let admin = env.admin().await;
    admin.act("web", "stop").await;
    eventually("the VM stop", || phase(&env, web) == VmPhase::Stopped).await;
    let status = contain(ContainState::On, true);
    (env.cluster
        .update_status::<RansomwareIncidentSpec>(id, &status)
        .await)
        .unwrap();
    admin.act("web", "start").await;
    eventually("the VM start", || phase(&env, web) == VmPhase::Running).await;
    let both = Restraint {
        isolate: true,
        limit_writes: true,
    };
    assert_eq!(env.hv.restraint(web), both);

    // 배운 것은 파일에 남는다. 사람이 풀면 노드가 푼다.
    let reopened = Arc::new(WriteWatchBook::open(path));
    assert_eq!(reopened.records().len(), 2);
    let status = contain(ContainState::Released, true);
    (env.cluster
        .update_status::<RansomwareIncidentSpec>(id, &status)
        .await)
        .unwrap();
    let watch = RansomwareWatch::spawn(env.state.clone(), reopened, config);
    eventually("the release", || {
        env.hv.restraint(web) == Restraint::default()
    })
    .await;
    watch.shutdown().await;
}

/// 미끼: 건드려지면 바로 공격이고, 닫은 뒤에는 새 번호로 묻는다. 옛 에이전트는 까닭을 보이고, 정책을 끄면 치운다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn touched_decoys_open_an_attack_and_are_placed_again_after_closing() {
    let env = Env::start().await;
    let policy = policy(&env, true).await;
    let web = running_vm(&env, "web").await;
    let old = running_vm(&env, "old").await;
    let fine = Decoys {
        placed: 6,
        ..Default::default()
    };
    env.hv.set_decoys(web, fine.clone());
    let book = Arc::new(WriteWatchBook::open(
        env.dir.path().join("write-watch.json"),
    ));
    let watch = RansomwareWatch::spawn(env.state.clone(), book.clone(), quick());
    let decoys = |vm: Uuid| {
        let records = book.records();
        records.into_iter().find(|r| r.vm == vm)?.decoys
    };
    eventually("the decoys", || {
        decoys(web) == Some(DecoyWatch::Placed { files: 6 })
    })
    .await;
    eventually("the reason", || {
        matches!(decoys(old), Some(DecoyWatch::Unavailable { reason }) if reason.contains("update"))
    })
    .await;
    assert!(incidents(&env).is_empty());

    let touched = Decoys {
        placed: 6,
        changed: vec!["/home/ann/.!accounts.docx".into()],
        missing: vec![],
    };
    env.hv.set_decoys(web, touched);
    eventually("the attack", || !incidents(&env).is_empty()).await;
    let incident = incidents(&env).remove(0);
    assert_eq!(
        (incident.spec.vm, incident.status.level),
        (web, ThreatLevel::Attack)
    );

    let mut status = incident.status.clone();
    status.closed = Some(Closed {
        at: 77,
        by: "admin".into(),
        false_alarm: true,
        note: String::new(),
    });
    // 새 번호를 받은 에이전트는 건드려진 것을 잊는다.
    env.hv.set_decoys(web, fine);
    (env.cluster
        .update_status::<RansomwareIncidentSpec>(incident.id, &status)
        .await)
        .unwrap();
    eventually("the new epoch", || {
        env.hv.decoy_calls(web).last() == Some(&(true, 77))
    })
    .await;
    assert_eq!(incidents(&env).len(), 1);

    let mut spec = policy.spec.clone();
    spec.canary = false;
    (env.cluster
        .update_spec(policy.id, None, Default::default(), &spec)
        .await)
        .unwrap();
    eventually("the removal", || decoys(web).is_none()).await;
    assert_eq!(env.hv.decoy_calls(web).last(), Some(&(false, 77)));
    let calls = env.hv.decoy_calls(web).len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(env.hv.decoy_calls(web).len(), calls, "removed once");
    watch.shutdown().await;
}
