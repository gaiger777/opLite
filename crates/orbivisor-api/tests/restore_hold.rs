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
        running_on: Default::default(),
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

async fn audit_entries(env: &Env, admin: &common::Client) -> Vec<Value> {
    env.audit_written().await;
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
    let restores: Vec<Value> = audit_entries(&env, &admin)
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
        audit_entries(&env, &admin).await.iter().any(|e| e["detail"]
            .as_str()
            .is_some_and(|d| d.starts_with("restore-confirm: restored from 20261222T023000Z.osb"))),
        "no restore-confirm audit"
    );
}

/// 되살린 백업에 있던(id의 만든 때가 복구보다 앞선) 끝나지 않은 Task를 `node`에 만든다.
async fn restored_task(env: &Env, op: TaskOp, target: Uuid) -> Uuid {
    let made = uuid::Timestamp::from_unix(uuid::NoContext, 1_766_370_000, 0);
    let mut task: orbivisor_types::task::Task = Resource::new(
        "",
        TaskSpec {
            op,
            target,
            node: env.node,
        },
    );
    task.id = Uuid::new_v7(made);
    task.name = task.id.to_string();
    env.cluster.create(&task).await.unwrap();
    task.id
}

fn task_status(env: &Env, id: Uuid) -> orbivisor_types::task::TaskStatus {
    env.cluster.get::<TaskSpec>(id).unwrap().unwrap().status
}

/// 되살린 Task(여기서는 강제 끄기)는 실행기가 돌리지 않고 리더가 실패로 끝낸다. 보류 중 새로 만든 Task는 돈다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restored_tasks_are_ended_not_run() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/vms", vm_request("keep")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("keep", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let vm = env.cluster.get_by_name::<VmSpec>("keep").unwrap().unwrap();
    set_hold(&env).await;

    let old = restored_task(&env, TaskOp::VmForceStop, vm.id).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        task_status(&env, old).state,
        orbivisor_types::task::TaskState::Pending,
        "the restored task ran"
    );
    let jobs = fast_jobs(&env);
    eventually("the restored task is ended", || {
        task_status(&env, old).state == orbivisor_types::task::TaskState::Failed
    })
    .await;
    drop(jobs);
    assert_eq!(
        task_status(&env, old).error.as_deref(),
        Some(orbivisor_api::restore_hold::RESTORED_TASK)
    );
    let vm = env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    assert_eq!(vm.status.phase, VmPhase::Running, "the VM was stopped");

    // 보류 중 관리자가 새로 요청한 Task는 돈다.
    let task = admin.act("keep", "stop").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

/// 확인은 리더 회차를 기다리지 않고 남은 되살린 Task를 먼저 끝낸다(확인 뒤 돌지 않게).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirm_ends_restored_tasks_first() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/vms", vm_request("vm1")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let vm = env.cluster.get_by_name::<VmSpec>("vm1").unwrap().unwrap();
    set_hold(&env).await;
    let old = restored_task(&env, TaskOp::VmStart, vm.id).await;
    let (status, body) = admin.post("/cluster/restore-confirm", json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let s = task_status(&env, old);
    assert_eq!(s.state, orbivisor_types::task::TaskState::Failed, "{s:?}");
    assert_eq!(
        s.error.as_deref(),
        Some(orbivisor_api::restore_hold::RESTORED_TASK)
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    let vm = env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    assert_ne!(vm.status.phase, VmPhase::Running);
}

/// 보류 중 켜기(동작·PUT·켜진 채 만들기)는 루트 `cluster.admin`만: 운영자는 409 `restore_hold`이고 아무것도 바뀌지 않는다.
/// 관리자의 켜기는 쓴 뒤에 `started`에 적힌다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_cluster_admin_starts_during_hold() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let operator = env.user("op1", "operator").await;
    for name in ["a", "b"] {
        let (status, body) = admin.post("/vms", vm_request(name)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    set_hold(&env).await;
    let spec_of = |name: &str| env.cluster.get_by_name::<VmSpec>(name).unwrap().unwrap();

    let (status, body) = operator.post("/vms/a/actions/start", Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "restore_hold", "{body}");
    let mut put = serde_json::to_value(spec_of("a")).unwrap();
    put["spec"]["power"] = json!("running");
    let body_put = json!({ "spec": put["spec"], "labels": put["labels"] });
    let (status, body) = operator.put("/vms/a", body_put.clone(), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "restore_hold", "{body}");
    let mut req = vm_request("c");
    req["spec"]["power"] = json!("running");
    let (status, body) = operator.post("/vms", req.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "restore_hold", "{body}");
    assert_eq!(spec_of("a").spec.power, PowerState::Stopped);
    assert!(env.cluster.get_by_name::<VmSpec>("c").unwrap().is_none());
    assert!(hold_of(&env).unwrap().started.is_empty());

    // 관리자: PUT으로 켜기·켜진 채 만들기는 적힌다.
    let (status, body) = admin.put("/vms/a", body_put, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let started = hold_of(&env).unwrap().started;
    assert!(started.contains(&spec_of("a").id), "{started:?}");
    assert!(started.contains(&spec_of("c").id), "{started:?}");
    assert!(!started.contains(&spec_of("b").id), "{started:?}");
}

/// 켜기가 거절되면(켤 노드 없음) `started`에 적지 않는다(켜기를 쓴 뒤에만 적는다).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_start_is_not_recorded() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/vms", vm_request("t")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let vm = env.cluster.get_by_name::<VmSpec>("t").unwrap().unwrap();
    // 하나뿐인 노드에 고정하고 그 노드를 유지보수로 둬 켤 수 없게 한다(409 `node_unavailable`).
    let mut spec = vm.spec.clone();
    spec.node = Some(env.node);
    env.cluster
        .update_spec(vm.id, None, vm.labels.clone(), &spec)
        .await
        .unwrap();
    let node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    let mut node_spec = node.spec.clone();
    node_spec.maintenance = true;
    env.cluster
        .update_spec(node.id, None, node.labels.clone(), &node_spec)
        .await
        .unwrap();
    set_hold(&env).await;
    let (status, body) = admin.post("/vms/t/actions/start", Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "node_unavailable", "{body}");
    assert!(hold_of(&env).unwrap().started.is_empty());
}

/// 보류 중 다시 뜬 실행기는 Task 없는 Pending 볼륨을 고아로 지우지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hold_keeps_orphan_volumes() {
    let mut env = Env::start().await;
    env.stop_runner().await;
    let mut volume: orbivisor_types::storage::Volume = Resource::new(
        "pending-disk",
        serde_json::from_value(json!({ "pool": "gone", "size_bytes": 1048576, "format": "qcow2" }))
            .unwrap(),
    );
    volume.status.node = Some(env.node);
    env.cluster.create(&volume).await.unwrap();
    set_hold(&env).await;
    env.start_runner().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        env.cluster
            .get::<orbivisor_types::storage::VolumeSpec>(volume.id)
            .unwrap()
            .is_some(),
        "the volume was removed during the hold"
    );
    // 확인 뒤 다시 뜬 실행기는 지운다(위 확인이 헛것이 아님).
    let admin = env.admin().await;
    let (status, _) = admin.post("/cluster/restore-confirm", json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    env.stop_runner().await;
    env.start_runner().await;
    eventually("the orphan is removed after the confirm", || {
        env.cluster
            .get::<orbivisor_types::storage::VolumeSpec>(volume.id)
            .unwrap()
            .is_none()
    })
    .await;
}

/// 백업 뒤 다른 노드로 옮겨 도는 VM(노드가 `running_on`에 적음): 보류 중 손으로 켜지 못하고(409 `vm_running_elsewhere`, 아무것도
/// 적지 않음), 확인하면 도는 노드에 켜진 채 배정된다(옛 기록대로면 배정된 노드가 켜 두 노드에서 돈다).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_vm_running_on_another_node_is_assigned_there_on_confirm() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/vms", vm_request("moved")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let vm = env.cluster.get_by_name::<VmSpec>("moved").unwrap().unwrap();
    let (status, body) = admin.post("/vms", vm_request("gone-node")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let stale = env
        .cluster
        .get_by_name::<VmSpec>("gone-node")
        .unwrap()
        .unwrap();
    let survivor = ha_node(&env, "survivor", 60).await;
    set_hold(&env).await;
    let (_, list) = env.cluster.list::<ClusterSpec>().unwrap();
    let info = list.into_iter().next().unwrap();
    let mut spec = info.spec.clone();
    spec.restore_hold
        .as_mut()
        .unwrap()
        .running_on
        .extend([(vm.id, survivor), (stale.id, Uuid::now_v7())]);
    env.cluster
        .update_spec(info.id, None, info.labels, &spec)
        .await
        .unwrap();

    let (status, body) = admin.post("/vms/moved/actions/start", Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "vm_running_elsewhere", "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("survivor"),
        "{body}"
    );
    let current = env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    assert_eq!(current.spec.power, PowerState::Stopped);
    assert!(hold_of(&env).unwrap().started.is_empty());

    let (status, body) = admin.post("/cluster/restore-confirm", Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let current = env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
    assert_eq!(current.spec.node, Some(survivor));
    assert_eq!(current.spec.power, PowerState::Running);
    assert!(hold_of(&env).is_none());
    // 없는 노드에 적힌 VM은 건너뛴다(그대로 꺼진 채).
    let untouched = env.cluster.get::<VmSpec>(stale.id).unwrap().unwrap();
    assert_eq!(untouched.spec.power, PowerState::Stopped);
    assert_eq!(untouched.spec.node, stale.spec.node);
    assert!(
        audit_entries(&env, &admin)
            .await
            .iter()
            .any(|e| e["detail"].as_str().is_some_and(|d| {
                d.starts_with("restore-confirm:")
                    && d.contains("assigned 1 VM(s)")
                    && d.contains("moved→survivor")
            })),
        "no restore-confirm audit with the assigned VM"
    );
}
