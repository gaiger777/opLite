//! 복구 보류(계획 143-3): `ClusterSpec.restore_hold`가 켜져 있으면 HA 다시 켜기·노드의 자동 시작·예약 작업(VM 백업 작업·상태
//! 백업)이 돌지 않고, 손으로 켜는 VM은 켜진다. 리더는 처음 볼 때 감사 `cluster.restore`를 한 번 남긴다. 관리자가
//! `POST /cluster/restore-confirm`으로 풀면(감사) 다음 회차부터 다시 돈다. 저장소는 가짜(qemu 도구가 필요 없다).

mod common;

use std::time::Duration;

use common::{Env, WAIT, vm_request};
use orbivisor_api::{BackupJobScheduler, BackupJobSchedulerConfig, HaManager, HaManagerConfig};
use orbivisor_reconciler::RESTORE_HOLD_NOT_STARTED;
use orbivisor_store::fake_s3::FakeS3;
use orbivisor_types::backup_job::{BackupJob, BackupJobSpec};
use orbivisor_types::backup_store::{BackupStore, BackupStoreSpec, StorePhase};
use orbivisor_types::cluster::{ClusterSpec, RestoreHold};
use orbivisor_types::node::{Fencing, NodeHa, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::{PowerState, Vm, VmHa, VmPhase, VmSpec, VmStatus};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

fn hold_of(env: &Env) -> Option<RestoreHold> {
    env.cluster.restore_hold().unwrap()
}

/// `orbivisord restore-state`가 하는 것처럼 클러스터 정보에 복구 보류를 쓴다.
async fn set_hold(env: &Env) {
    let (_, list) = env.cluster.list::<ClusterSpec>().unwrap();
    let info = list.into_iter().next().unwrap();
    let mut spec = info.spec.clone();
    spec.restore_hold = Some(RestoreHold {
        file: "20261222T023000Z.osb".into(),
        created_at: 1_766_370_600,
        restored_at: 1_766_400_000,
        as_node: Some("node-b".into()),
        audited: false,
        started: Vec::new(),
    });
    env.cluster
        .update_spec(info.id, None, info.labels, &spec)
        .await
        .unwrap();
}

async fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + WAIT;
    while !ok() {
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn fast_jobs(env: &Env) -> BackupJobScheduler {
    BackupJobScheduler::spawn(
        env.state.clone(),
        BackupJobSchedulerConfig {
            tick: Duration::from_millis(50),
            max_concurrent: 1,
        },
    )
}

async fn audit_entries(admin: &common::Client) -> Vec<Value> {
    let (status, audit) = admin.get("/audit?limit=500").await;
    assert_eq!(status, StatusCode::OK, "{audit}");
    audit["entries"].as_array().unwrap().clone()
}

/// 리더는 보류를 처음 볼 때 감사 `cluster.restore`(파일·때·맡은 노드)를 한 번만 남긴다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audits_restore_once() {
    let env = Env::start().await;
    let admin = env.admin().await;
    set_hold(&env).await;
    let jobs = fast_jobs(&env);
    eventually("the restore is audited", || {
        hold_of(&env).is_some_and(|h| h.audited)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    drop(jobs);
    let restores: Vec<Value> = audit_entries(&admin)
        .await
        .into_iter()
        .filter(|e| e["action"] == "cluster.restore")
        .collect();
    assert_eq!(restores.len(), 1, "{restores:?}");
    let detail = restores[0]["detail"].as_str().unwrap();
    assert!(
        detail.contains("20261222T023000Z.osb") && detail.contains("node-b"),
        "{detail}"
    );
    // 보류는 그대로(감사 표시만)
    assert!(hold_of(&env).is_some());
}

/// 노드 `name`을 저장소에 직접 만든다(리스를 갱신하지 않는다). `recover_after`가 있으면 HA 가능 노드다.
async fn ha_node(env: &Env, name: &str, recover_after: u64) -> Uuid {
    let mut node = Resource::new(
        name,
        serde_json::from_value::<NodeSpec>(json!({ "address": "127.0.0.1:1" })).unwrap(),
    );
    node.status = NodeStatus {
        online: true,
        cpus: 4,
        memory_mib: 8192,
        hypervisor: "mock".into(),
        arch: Some(orbivisor_types::vm::Arch::Aarch64),
        ha: Some(NodeHa {
            fencing: Fencing::Process,
            recover_after_secs: recover_after,
            fence_after_secs: None,
        }),
        ..Default::default()
    };
    env.cluster.create(&node).await.unwrap();
    node.id
}

/// 리스가 끝난 노드의 HA VM은 보류 중에 옮겨 켜지 않는다. 확인하면 옮긴다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hold_blocks_ha_restart() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let failed = ha_node(&env, "failed", 1).await;
    ha_node(&env, "good", 60).await;
    let mut spec: VmSpec = serde_json::from_value(vm_request("ha-vm")["spec"].clone()).unwrap();
    spec.nics.clear();
    spec.node = Some(failed);
    spec.ha = Some(VmHa::default());
    spec.power = PowerState::Running;
    let mut vm: Vm = Resource::new("ha-vm", spec);
    vm.status = VmStatus {
        phase: VmPhase::Running,
        node: Some(failed),
        pid: Some(4242),
        firmware_node: Some(failed),
        ..Default::default()
    };
    env.cluster.create(&vm).await.unwrap();
    set_hold(&env).await;

    let manager = HaManager::spawn(
        env.state.clone(),
        HaManagerConfig {
            tick: Duration::from_millis(100),
            ..Default::default()
        },
    );
    tokio::time::sleep(Duration::from_secs(3)).await;
    let now = env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    assert_eq!(now.spec.node, Some(failed), "moved during the hold");

    let (status, body) = admin.post("/cluster/restore-confirm", json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    eventually("the HA VM moves after the confirm", || {
        env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap().spec.node != Some(failed)
    })
    .await;
    drop(manager);
}

/// 이 노드에 배정되어 원하는 상태가 켜짐인 VM(되살린 옛 상태)은 노드가 켜지 않는다. 손으로 켠 VM은 켜지고, 확인하면 나머지도
/// 켜진다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hold_blocks_autostart_and_manual_start_allowed() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for name in ["stale", "manual"] {
        let (status, body) = admin.post("/vms", vm_request(name)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    set_hold(&env).await;
    // 백업 때 켜져 있던 VM: 원하는 상태만 켜짐(노드가 켜야 할 것)
    let stale = env.cluster.get_by_name::<VmSpec>("stale").unwrap().unwrap();
    let mut spec = stale.spec.clone();
    spec.power = PowerState::Running;
    spec.node = Some(env.node);
    env.cluster
        .update_spec(stale.id, None, stale.labels.clone(), &spec)
        .await
        .unwrap();
    let phase = |name: &str| {
        let vm = env.cluster.get_by_name::<VmSpec>(name).unwrap().unwrap();
        (vm.status.phase, vm.status.last_error)
    };
    eventually("the stale VM waits for the confirm", || {
        phase("stale").1.as_deref() == Some(RESTORE_HOLD_NOT_STARTED)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_ne!(phase("stale").0, VmPhase::Running);

    // 손으로 켜는 VM은 켜진다.
    let task = admin.act("manual", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(phase("manual").0, VmPhase::Running);
    assert_ne!(phase("stale").0, VmPhase::Running);

    let (status, _) = admin.post("/cluster/restore-confirm", json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    eventually("the stale VM starts after the confirm", || {
        phase("stale").0 == VmPhase::Running
    })
    .await;
}

/// VM 백업 작업(시각이 지나도 돌지 않음)과 상태 백업(Task 없음)은 보류 중 돌지 않는다. 확인 뒤 다음 회차에 돈다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hold_blocks_scheduled_jobs_and_confirm_resumes() {
    let mut env = Env::start().await;
    env.stop_runner().await;
    let admin = env.admin().await;
    let mut job: BackupJob = Resource::new(
        "nightly",
        serde_json::from_value::<BackupJobSpec>(json!({
            "vms": { "all": true }, "pool": "bk", "schedule": { "at": "02:30" }
        }))
        .unwrap(),
    );
    // 실행 시각이 이미 지났다(되살린 옛 상태).
    job.status.next_run = Some(1);
    env.cluster.create(&job).await.unwrap();
    // 상태 백업: 저장소·키·일정
    let s3 = FakeS3::start("bkt", "AKID", "secret-key-123").await;
    let spec: BackupStoreSpec = serde_json::from_value(
        json!({ "backend": { "s3": serde_json::to_value(s3.target(Some("prod"))).unwrap() } }),
    )
    .unwrap();
    let mut store: BackupStore = Resource::new("s3", spec);
    store.status.phase = StorePhase::Ready;
    store.status.store_id = Some(store.id);
    env.cluster.create(&store).await.unwrap();
    let (status, body) = admin
        .put(
            "/cluster/state-backup",
            json!({ "store": "s3", "schedule": { "at": "02:30" }, "keep": 3 }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = admin.post("/cluster/state-backup/key", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    set_hold(&env).await;
    let state_tasks = || {
        env.cluster
            .list::<TaskSpec>()
            .unwrap()
            .1
            .iter()
            .filter(|t| t.spec.op == TaskOp::StateBackup)
            .count()
    };
    let next_run = || {
        env.cluster
            .get::<BackupJobSpec>(job.id)
            .unwrap()
            .unwrap()
            .status
            .next_run
    };
    let jobs = fast_jobs(&env);
    let now = 1_900_000_000;
    for t in [now, now + 86_400, now + 2 * 86_400] {
        orbivisor_api::state_backup::tick(&env.state, t).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(next_run(), Some(1), "the job ran during the hold");
    assert_eq!(state_tasks(), 0);
    let (_, view) = admin.get("/cluster/state-backup").await;
    assert!(view["status"].get("next_run").is_none(), "{view}");

    let (status, _) = admin.post("/cluster/restore-confirm", json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    eventually("the backup job runs again", || next_run() != Some(1)).await;
    orbivisor_api::state_backup::tick(&env.state, now).await;
    let (_, view) = admin.get("/cluster/state-backup").await;
    let next = view["status"]["next_run"].as_u64().unwrap();
    orbivisor_api::state_backup::tick(&env.state, next).await;
    assert_eq!(state_tasks(), 1);
    drop(jobs);
}

/// 확인은 관리자만(운영자·보기 403), 보류가 아니면 409, 풀면 `GET /cluster`에서 사라지고 감사에 남는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirm_requires_admin_and_audits() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let operator = env.user("op1", "operator").await;
    let viewer = env.user("viewer1", "viewer").await;
    let (status, body) = admin.post("/cluster/restore-confirm", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "not_in_restore_hold", "{body}");

    set_hold(&env).await;
    let (_, cluster) = viewer.get("/cluster").await;
    assert_eq!(cluster["restore_hold"]["as_node"], "node-b", "{cluster}");
    for c in [&operator, &viewer] {
        let (status, _) = c.post("/cluster/restore-confirm", json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    assert!(hold_of(&env).is_some());
    let (status, _) = admin.post("/cluster/restore-confirm", json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(hold_of(&env).is_none());
    let (_, cluster) = admin.get("/cluster").await;
    assert!(cluster.get("restore_hold").is_none(), "{cluster}");
    assert!(
        audit_entries(&admin).await.iter().any(|e| e["detail"]
            .as_str()
            .is_some_and(|d| d.starts_with("restore-confirm: restored from 20261222T023000Z.osb"))),
        "no restore-confirm audit"
    );
}
