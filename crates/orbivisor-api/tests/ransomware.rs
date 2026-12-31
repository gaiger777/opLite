//! 랜섬웨어 자동 대응(계획 203): 노드의 반복 작업이 가짜 하이퍼바이저의 디스크 계수와 표본으로 사건을 열고 VM을 막는다.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Env, FakeStorage, vm_request};
use orbivisor_api::{
    RansomwareResponder, RansomwareResponderConfig, RansomwareWatch, RansomwareWatchConfig,
    SnapshotScheduler, SnapshotSchedulerConfig, WriteWatchBook,
};
use orbivisor_driver::DiskCounters;
use orbivisor_qemu::qga::Decoys;
use orbivisor_types::backup::{Backup, BackupPhase, BackupSpec};
use orbivisor_types::backup_job::VmSelector;
use orbivisor_types::ransomware::writes::DecoyWatch;
use orbivisor_types::ransomware::{
    CanarySignal, Closed, ContainState, Containment, Evidence, RansomwareIncident,
    RansomwareIncidentSpec, RansomwareIncidentStatus, RansomwarePolicy, RansomwarePolicySpec,
    Restraint, TakenResult, ThreatLevel,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::snapshot::{Snapshot, SnapshotSpec};
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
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
            "baseline": { "bytes": bytes, "shares": vec![0; 10] } })
    };
    std::fs::write(&path, json!([learned(web), learned(db)]).to_string()).unwrap();
    env.hv.set_write_sample(web, 97);
    env.hv.set_write_sample(db, 20);
    let hv = env.hv.clone();
    let writing = tokio::spawn(async move {
        let mut total = 0;
        loop {
            total += 300 * MIB;
            let counters = DiskCounters {
                rd_bytes: total,
                wr_bytes: total,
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
            by: None,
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
    // 에이전트가 꺼진 동안 바뀌면 마지막으로 온전했던 때부터 의심한다.
    env.hv.clear_decoys(web);
    eventually("the silence", || {
        matches!(decoys(web), Some(DecoyWatch::Unavailable { .. }))
    })
    .await;
    let silent = unix_now();
    tokio::time::sleep(Duration::from_millis(2100)).await;
    env.hv.set_decoys(web, touched);
    eventually("the attack", || !incidents(&env).is_empty()).await;
    let incident = incidents(&env).remove(0);
    assert_eq!(
        (incident.spec.vm, incident.status.level),
        (web, ThreatLevel::Attack)
    );
    assert!(incident.spec.since <= silent, "{:?}", incident.spec);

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

fn unix_now() -> u64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    since.as_secs()
}

/// 디스크가 하나 있는 도는 VM
async fn vm_with_disk(env: &Env, name: &str) -> Uuid {
    let admin = env.admin().await;
    let disk = format!("{name}-root");
    let spec = json!({ "pool": "local", "size_bytes": 64 * MIB, "format": "qcow2" });
    let (status, task) = admin
        .post("/volumes", json!({ "name": disk, "spec": spec }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    let mut req = vm_request(name);
    req["spec"]["disks"] = json!([{ "volume": disk, "bus": "virtio-blk" }]);
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    admin.act(name, "start").await;
    vm["id"].as_str().unwrap().parse().unwrap()
}

async fn open(env: &Env, policy: &RansomwarePolicy, vm: Uuid, name: &str) -> Uuid {
    let now = unix_now();
    let spec = RansomwareIncidentSpec {
        vm,
        vm_name: name.into(),
        policy: policy.id,
        policy_name: policy.name.clone(),
        opened_at: now,
        since: now - 180,
    };
    let mut incident: RansomwareIncident = Resource::new(format!("{name}-{now}"), spec);
    let touched = CanarySignal {
        changed: vec!["/srv/.!accounts.docx".into()],
        missing: vec![],
    };
    let evidence = Evidence {
        canary: Some(touched),
        ..Default::default()
    };
    incident.status = RansomwareIncidentStatus::open(evidence, now);
    env.cluster.create(&incident).await.unwrap();
    incident.id
}

async fn backup(env: &Env, name: &str, vm: Uuid, at: u64) -> Uuid {
    let spec = json!({
        "vm": vm, "vm_name": "web", "pool": "local",
        "vm_spec": env.cluster.get::<VmSpec>(vm).unwrap().unwrap().spec,
    });
    let mut backup: Backup =
        Resource::new(name, serde_json::from_value::<BackupSpec>(spec).unwrap());
    backup.status.phase = BackupPhase::Ready;
    backup.status.created_at = Some(at);
    env.cluster.create(&backup).await.unwrap();
    backup.id
}

/// 리더: 한도까지만 막고, 의심 앞의 백업을 잠그고, 스냅샷을 만든다. 사람이 막기를 승인하고 풀고 닫는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_leader_contains_protects_and_waits_for_people() {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    let admin = env.admin().await;
    let path = env.dir.path().join("local");
    std::fs::create_dir_all(&path).unwrap();
    let spec = StoragePoolSpec {
        backend: PoolBackend::Dir { path },
        nodes: vec![],
        shared: false,
        backups: false,
        folder: None,
        backup_lock_days: None,
        wipe_on_delete: Default::default(),
    };
    env.cluster
        .create(&Resource::new("local", spec))
        .await
        .unwrap();
    env.pool_ready("local").await;
    let web = vm_with_disk(&env, "web").await;
    let db = vm_with_disk(&env, "db").await;
    for vm in [web, db] {
        eventually("the VM start", || phase(&env, vm) == VmPhase::Running).await;
    }

    let viewer = env.user("vera", "viewer").await;
    let spec = json!({ "vms": { "all": true }, "isolate": true, "max_contained": 1 });
    let body = json!({ "name": "all", "spec": spec });
    let (status, _) = viewer.post("/ransomware-policies", body.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, made) = admin.post("/ransomware-policies", body).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let (status, _) = admin
        .post(
            "/ransomware-policies",
            json!({ "name": "none", "spec": { "vms": { "names": [] } } }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let policy = env.cluster.get_by_name("all").unwrap().unwrap();

    let old = backup(&env, "web-old", web, unix_now() - 7200).await;
    let clean = backup(&env, "web-clean", web, unix_now() - 3600).await;
    // 의심이 시작되기 바로 앞이라 믿지 않는다.
    let late = backup(&env, "web-late", web, unix_now() - 300).await;
    let first = open(&env, &policy, web, "web").await;
    let second = open(&env, &policy, db, "db").await;
    let tick = Duration::from_millis(30);
    let responder =
        RansomwareResponder::spawn(env.state.clone(), RansomwareResponderConfig { tick });
    let get = |id: Uuid| {
        let incident = env.cluster.get::<RansomwareIncidentSpec>(id);
        incident.unwrap().unwrap()
    };
    eventually("the responses", || {
        [first, second].map(get).iter().all(|i| {
            let s = &i.status;
            s.containment.is_some() && s.lock.is_some() && s.snapshot.is_some()
        })
    })
    .await;
    let (a, b) = (get(first).status, get(second).status);
    let states = [&a, &b].map(|s| s.containment.as_ref().unwrap().state);
    assert_eq!(states, [ContainState::On, ContainState::Held]);
    let lock = a.lock.as_ref().unwrap();
    assert_eq!(
        (lock.result, lock.detail.as_str()),
        (TakenResult::Done, "web-clean")
    );
    assert_eq!(b.lock.as_ref().unwrap().result, TakenResult::Skipped);
    let locked = |id: Uuid| {
        let backup = env.cluster.get::<BackupSpec>(id).unwrap().unwrap();
        backup.status.locked_until.is_some()
    };
    assert_eq!([old, clean, late].map(locked), [false, true, false]);
    assert_eq!(
        a.snapshot.as_ref().unwrap().result,
        TakenResult::Done,
        "{a:?}"
    );
    let snapshots = |vm: Uuid| -> Vec<Snapshot> {
        let (_, mut all) = env.cluster.list::<SnapshotSpec>().unwrap();
        all.retain(|s| s.spec.vm == vm);
        all
    };
    assert_eq!(snapshots(web).len(), 1);

    // 복구 지점은 의심 앞의 것부터 권한다.
    let (_, points) = admin.get("/backups/recovery-points?vm=web").await;
    assert_eq!(points["recommended"], json!(clean), "{points}");

    // 볼 수 있는 사람은 사건을 보지만 막기·풀기·닫기는 못 한다.
    let (_, list) = viewer.get("/ransomware-incidents").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 2, "{list}");
    let act = |id: Uuid, action: &str| format!("/ransomware-incidents/{id}/actions/{action}");
    let close = json!({ "false_alarm": true, "note": "a planned re-encryption" });
    for (action, body) in [
        ("contain", json!({ "isolate": true })),
        ("release", json!(null)),
        ("close", close.clone()),
    ] {
        let (status, _) = viewer.post(&act(second, action), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{action}");
    }
    let (status, _) = admin.post(&act(second, "contain"), json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, got) = admin
        .post(&act(second, "contain"), json!({ "isolate": true }))
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["status"]["containment"]["state"], "on");
    let (status, got) = admin.post(&act(second, "release"), json!(null)).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (status, got) = admin.post(&act(second, "release"), json!(null)).await;
    assert_eq!(
        (status, got["code"].as_str()),
        (StatusCode::CONFLICT, Some("not_contained"))
    );

    // 사건이 열려 있는 동안 때가 된 스냅샷도 지우지 않는다. 오탐으로 닫으면 하루 뒤에 지우게 적는다.
    let label = "orbivisor.io/delete-after";
    let mut kept = snapshots(web).remove(0);
    kept.labels.insert(label.into(), "1".into());
    (env.cluster
        .update_spec(kept.id, None, kept.labels.clone(), &kept.spec)
        .await)
        .unwrap();
    let config = SnapshotSchedulerConfig {
        tick,
        ..Default::default()
    };
    let scheduler = SnapshotScheduler::spawn(env.state.clone(), config);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(snapshots(web).len(), 1);
    scheduler.shutdown().await;
    let (status, got) = admin.post(&act(first, "close"), close.clone()).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["status"]["closed"]["by"], "admin");
    let after: u64 = snapshots(web)[0].labels[label].parse().unwrap();
    assert!(after > unix_now() + 80_000, "{after}");
    let (status, got) = admin.post(&act(first, "close"), close).await;
    assert_eq!(
        (status, got["code"].as_str()),
        (StatusCode::CONFLICT, Some("incident_closed"))
    );
    let (_, points) = admin.get("/backups/recovery-points?vm=web").await;
    assert_eq!(points["recommended"], json!(late), "{points}");
    responder.shutdown().await;
}

/// VM마다 지켜보는 상태와, 지켜보지 않는 까닭
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_vm_shows_how_it_is_watched() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let web = running_vm(&env, "web").await;
    let (status, vm) = admin.post("/vms", vm_request("off")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let gaps = async || {
        let (status, list) = admin.get("/ransomware-watch").await;
        assert_eq!(status, StatusCode::OK, "{list}");
        let list = list.as_array().unwrap().clone();
        let gap = |v: &serde_json::Value| v["gap"].as_str().unwrap_or("none").to_string();
        list.iter().map(gap).collect::<Vec<_>>()
    };
    assert_eq!(gaps().await, ["no-policy", "no-policy"]);
    policy(&env, false).await;
    assert_eq!(gaps().await, ["not-running", "starting"]);
    let _ = web;
}

/// 막은 VM은 복제하거나 다른 클러스터로 옮기지 못한다. 새 VM에는 막은 것이 따라가지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_contained_vm_is_not_copied_out() {
    let env = Env::start().await;
    let policy = policy(&env, false).await;
    let web = running_vm(&env, "web").await;
    let incident = open(&env, &policy, web, "web").await;
    let admin = env.admin().await;
    let act = |action: &str| format!("/ransomware-incidents/{incident}/actions/{action}");
    let (status, got) = admin
        .post(&act("contain"), json!({ "isolate": true }))
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["status"]["containment"]["by"], "admin");
    let clone = json!({ "name": "copy" });
    let (status, got) = admin.post("/vms/web/clone", clone.clone()).await;
    assert_eq!(
        (status, got["code"].as_str()),
        (StatusCode::CONFLICT, Some("vm_contained")),
        "{got}"
    );
    let (status, got) = admin.post(&act("release"), json!(null)).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (_, got) = admin.post("/vms/web/clone", clone).await;
    assert_ne!(got["code"], "vm_contained", "{got}");
}
