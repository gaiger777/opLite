//! 클러스터 정리 작업: 오프라인 노드의 `pending` 스냅샷 Task가 유예 뒤 실패해 VM 조작이 풀리고
//! `running` Task는 남는지, 제거된 노드의 Task가 곧바로 실패하는지, 만들 Task 없이 남은 `pending`
//! 스냅샷을 지우는지, 끝낸 예약 스냅샷 만들기를 `schedule_error`에 남기는지, 끝난 Task를 기간·개수
//! 기준으로 지우고 끝나지 않은 Task는 남기는지, 오래 받는 중인 백업을 지우는지, 끝난 세션을 지우는지.

mod common;

use std::time::{Duration, Instant, SystemTime};

use common::{Env, WAIT, vm_request};
use orbivisor_api::{ClusterJanitor, ClusterJanitorConfig};
use orbivisor_types::auth::{Session, SessionSpec, UserSpec};
use orbivisor_types::backup::BackupSpec;
use orbivisor_types::node::{NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::snapshot::{Snapshot, SnapshotSpec};
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{ScheduleError, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const GRACE: Duration = Duration::from_millis(500);

/// 50ms마다 보고 유예(오프라인·고아 스냅샷·끝난 Task)가 0.5초인 정리 작업
fn fast_janitor(env: &Env) -> ClusterJanitor {
    ClusterJanitor::spawn(
        env.state.clone(),
        ClusterJanitorConfig {
            tick: Duration::from_millis(50),
            offline_grace: GRACE,
            orphan_grace: GRACE,
            finished_grace: GRACE,
            ..ClusterJanitorConfig::default()
        },
    )
}

/// 노드 `name`을 저장소에 직접 만든다(멤버십에는 없다).
async fn other_node(env: &Env, name: &str, online: bool) -> Uuid {
    let mut node = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    env.cluster.create(&node).await.unwrap();
    node.status = NodeStatus {
        online,
        ..Default::default()
    };
    env.cluster
        .update_status::<NodeSpec>(node.id, &node.status)
        .await
        .unwrap();
    node.id
}

/// VM `vm`의 `pending` 스냅샷과 노드 `node`에 배정된 만들기 Task를 직접 만든다.
async fn snapshot_task(env: &Env, vm: Uuid, name: &str, node: Uuid, state: TaskState) -> Task {
    snapshot_task_of(env, vm, name, false, node, state).await
}

/// [`snapshot_task`]에 예약 스냅샷인지(`scheduled`)를 더한 것
async fn snapshot_task_of(
    env: &Env,
    vm: Uuid,
    name: &str,
    scheduled: bool,
    node: Uuid,
    state: TaskState,
) -> Task {
    let spec = env.cluster.get::<VmSpec>(vm).unwrap().unwrap().spec;
    let mut snapshot: Snapshot = Resource::new(
        "",
        SnapshotSpec {
            vm,
            name: name.into(),
            parent: None,
            memory: false,
            description: String::new(),
            scheduled,
            vm_spec: spec,
            hardware: None,
        },
    );
    snapshot.name = snapshot.id.to_string();
    env.cluster.create(&snapshot).await.unwrap();
    task(
        env,
        TaskOp::SnapshotCreate {
            snapshot: snapshot.id,
        },
        vm,
        node,
        state,
    )
    .await
}

async fn task(env: &Env, op: TaskOp, target: Uuid, node: Uuid, state: TaskState) -> Task {
    task_with_id(env, Uuid::now_v7(), op, target, node, state).await
}

/// `ago` 전에 만든 것처럼 id의 시각을 정한 Task
async fn old_task(env: &Env, ago: Duration, node: Uuid, state: TaskState) -> Task {
    let at = (SystemTime::now() - ago)
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap();
    let id = Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        at.as_secs(),
        at.subsec_nanos(),
    ));
    task_with_id(env, id, TaskOp::VmStart, Uuid::now_v7(), node, state).await
}

async fn task_with_id(
    env: &Env,
    id: Uuid,
    op: TaskOp,
    target: Uuid,
    node: Uuid,
    state: TaskState,
) -> Task {
    let mut t: Task = Resource::new("", TaskSpec { op, target, node });
    t.id = id;
    t.name = t.id.to_string();
    env.cluster.create(&t).await.unwrap();
    if state != TaskState::Pending {
        t.status = TaskStatus {
            state,
            error: None,
            progress: None,
            ..Default::default()
        };
        env.cluster
            .update_status::<TaskSpec>(t.id, &t.status)
            .await
            .unwrap();
    }
    t
}

fn get_task(env: &Env, id: Uuid) -> Task {
    env.cluster.get::<TaskSpec>(id).unwrap().unwrap()
}

fn task_ids(env: &Env) -> Vec<Uuid> {
    let (_, items) = env.cluster.list::<TaskSpec>().unwrap();
    items.into_iter().map(|t| t.id).collect()
}

fn snapshot_ids(env: &Env) -> Vec<Uuid> {
    let (_, items) = env.cluster.list::<SnapshotSpec>().unwrap();
    items.into_iter().map(|s| s.id).collect()
}

/// 조건이 맞을 때까지 기다린다.
async fn until(why: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting: {why}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn offline_node_tasks_fail_after_the_grace_and_free_the_vm() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, vm) = admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let vm: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
    let away = other_node(&env, "node2", false).await;
    let pending = snapshot_task(&env, vm, "p", away, TaskState::Pending).await;
    // 네트워크만 끊긴 노드는 아직 실행하고 있을 수 있으므로 `running`은 남는다(다른 VM 대상).
    let running = task(
        &env,
        TaskOp::VmStart,
        Uuid::now_v7(),
        away,
        TaskState::Running,
    )
    .await;

    // 끝나지 않은 스냅샷 Task가 VM 조작을 막는다.
    let (status, body) = admin.post("/vms/web/actions/start", Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "vm_busy", "{body}");

    let janitor = fast_janitor(&env);
    let started = Instant::now();
    until("offline failure", || {
        get_task(&env, pending.id).status.state == TaskState::Failed
    })
    .await;
    assert!(started.elapsed() >= GRACE, "{:?}", started.elapsed());
    assert_eq!(
        get_task(&env, pending.id).status.error,
        Some(format!("node {away} is offline"))
    );
    // 원인 코드와 노드 이름(계획 77-2)
    let failure = get_task(&env, pending.id).status.failure.unwrap();
    assert_eq!(failure.code, "node_offline");
    assert_eq!(failure.params["node"], "node2");
    assert!(failure.retryable);
    // Task 없이 남은 pending 스냅샷도 지운다.
    until("orphan snapshot", || snapshot_ids(&env).is_empty()).await;
    janitor.shutdown().await;
    assert_eq!(get_task(&env, running.id).status.state, TaskState::Running);

    // VM 조작이 풀린다.
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

#[tokio::test]
async fn removed_node_tasks_fail_at_once() {
    let env = Env::start().await;
    let gone = Uuid::now_v7();
    let target = Uuid::now_v7();
    let pending = task(&env, TaskOp::VmStart, target, gone, TaskState::Pending).await;
    let running = task(&env, TaskOp::VmStop, target, gone, TaskState::Running).await;
    // 유예가 길어도 제거된 노드는 기다리지 않는다.
    let janitor = ClusterJanitor::spawn(
        env.state.clone(),
        ClusterJanitorConfig {
            tick: Duration::from_millis(50),
            offline_grace: Duration::from_secs(3600),
            orphan_grace: Duration::from_secs(3600),
            ..ClusterJanitorConfig::default()
        },
    );
    let error = Some(format!("node {gone} was removed"));
    until("removed", || {
        [&pending, &running].iter().all(|t| {
            let t = get_task(&env, t.id);
            t.status.state == TaskState::Failed && t.status.error == error
        })
    })
    .await;
    janitor.shutdown().await;
    // 목록에 없는 노드는 id로(계획 77-2)
    let failure = get_task(&env, pending.id).status.failure.unwrap();
    assert_eq!(failure.code, "node_removed");
    assert_eq!(failure.params["node"], gone.to_string());
}

#[tokio::test]
async fn pending_snapshots_with_a_live_task_stay() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, vm) = admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let vm: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
    // 온라인 노드(이 노드는 아니다)의 끝나지 않은 만들기 Task가 있으면 지우지 않는다.
    let node = other_node(&env, "node2", true).await;
    let live = snapshot_task(&env, vm, "live", node, TaskState::Pending).await;
    let janitor = fast_janitor(&env);
    tokio::time::sleep(GRACE).await;
    janitor.shutdown().await;
    assert_eq!(snapshot_ids(&env).len(), 1);
    assert_eq!(get_task(&env, live.id).status.state, TaskState::Pending);
}

#[tokio::test]
async fn failed_scheduled_snapshot_creation_is_recorded() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, vm) = admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let vm: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
    let away = other_node(&env, "node2", false).await;
    let pending = snapshot_task_of(&env, vm, "auto", true, away, TaskState::Pending).await;
    let janitor = fast_janitor(&env);
    // 실행기가 실패로 끝낸 예약 만들기처럼 Task 실패로 남긴다.
    let expected = ScheduleError {
        code: "task_failed".into(),
        message: format!("node {away} is offline"),
    };
    until("schedule error", || {
        env.cluster
            .get::<VmSpec>(vm)
            .unwrap()
            .unwrap()
            .status
            .schedule_error
            .as_ref()
            == Some(&expected)
    })
    .await;
    janitor.shutdown().await;
    assert_eq!(get_task(&env, pending.id).status.state, TaskState::Failed);
}

#[tokio::test]
async fn old_finished_tasks_go_and_unfinished_ones_stay() {
    let env = Env::start().await;
    // 실행기가 집어 가지 않도록 다른 온라인 노드에 배정한다.
    let node = other_node(&env, "node2", true).await;
    let day = Duration::from_secs(24 * 3600);
    let succeeded = old_task(&env, 8 * day, node, TaskState::Succeeded).await;
    let failed = old_task(&env, 9 * day, node, TaskState::Failed).await;
    let young = old_task(&env, 6 * day, node, TaskState::Succeeded).await;
    let pending = old_task(&env, 30 * day, node, TaskState::Pending).await;
    let running = old_task(&env, 30 * day, node, TaskState::Running).await;
    let janitor = fast_janitor(&env);
    let started = Instant::now();
    until("old finished tasks deleted", || {
        let ids = task_ids(&env);
        !ids.contains(&succeeded.id) && !ids.contains(&failed.id)
    })
    .await;
    // 오래됐어도 끝난 것을 처음 본 뒤 유예를 기다린다.
    assert!(started.elapsed() >= GRACE, "{:?}", started.elapsed());
    // 몇 tick 더 지나도 남은 것은 그대로다.
    tokio::time::sleep(Duration::from_millis(200)).await;
    janitor.shutdown().await;
    let mut left = task_ids(&env);
    left.sort();
    let mut expected = vec![young.id, pending.id, running.id];
    expected.sort();
    assert_eq!(left, expected);
    assert_eq!(get_task(&env, pending.id).status.state, TaskState::Pending);
}

#[tokio::test]
async fn finished_tasks_over_the_limit_go_oldest_first() {
    let env = Env::start().await;
    let node = other_node(&env, "node2", true).await;
    let min = Duration::from_secs(60);
    let mut finished = vec![];
    for i in (1..=5).rev() {
        finished.push(old_task(&env, i * min, node, TaskState::Succeeded).await);
    }
    let pending = old_task(&env, 10 * min, node, TaskState::Pending).await;
    let janitor = ClusterJanitor::spawn(
        env.state.clone(),
        ClusterJanitorConfig {
            tick: Duration::from_millis(50),
            task_max_finished: 3,
            finished_grace: GRACE,
            ..ClusterJanitorConfig::default()
        },
    );
    until("over the limit", || task_ids(&env).len() == 4).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    janitor.shutdown().await;
    // 가장 최근 3개와 끝나지 않은 Task가 남는다.
    let mut left = task_ids(&env);
    left.sort();
    let mut expected: Vec<Uuid> = finished[2..].iter().map(|t| t.id).collect();
    expected.push(pending.id);
    expected.sort();
    assert_eq!(left, expected);
}

/// 보내던 쪽이 끝내지 못해 오래 `receiving`인 백업은 지우기 Task로 파일과 함께 지운다. 받은 백업은
/// 남는다.
#[tokio::test]
async fn backups_left_receiving_are_deleted_with_their_files() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let path = env.dir.path().join("dr");
    std::fs::create_dir_all(&path).unwrap();
    let pool = Resource::new(
        "dr",
        StoragePoolSpec {
            backend: PoolBackend::Dir { path: path.clone() },
            nodes: vec![],
            shared: false,
            backups: true,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    env.pool_ready("dr").await;
    let receive = |m: Value| {
        let admin = admin.clone();
        async move {
            let body = serde_json::json!({
                "pool": "dr",
                "manifest": m,
                "origin": { "cluster": "main", "ca_fingerprint": "sha256:00", "backup": m["backup"] }
            });
            let (status, got) = admin.post("/backups/receive", body).await;
            assert_eq!(status, StatusCode::CREATED, "{got}");
            got["id"].as_str().unwrap().parse::<Uuid>().unwrap()
        }
    };
    let manifest = || {
        serde_json::json!({
            "version": 1, "backup": Uuid::now_v7(), "vm": Uuid::now_v7(), "vm_name": "web",
            "vm_spec": vm_request("web")["spec"], "disks": [], "uefi_vars": false, "created_at": 1
        })
    };
    let left = receive(manifest()).await;
    let done = receive(manifest()).await;
    let (status, got) = admin
        .post(&format!("/backups/{done}/actions/complete"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let dir = orbivisor_types::backup::backup_dir(&path, left);
    assert!(dir.is_dir());

    let janitor = ClusterJanitor::spawn(
        env.state.clone(),
        ClusterJanitorConfig {
            tick: Duration::from_millis(50),
            receiving_max_age: GRACE,
            ..ClusterJanitorConfig::default()
        },
    );
    until("receiving backup deleted", || {
        env.cluster.get::<BackupSpec>(left).unwrap().is_none()
    })
    .await;
    janitor.shutdown().await;
    assert!(!dir.exists());
    assert!(env.cluster.get::<BackupSpec>(done).unwrap().is_some());
}

#[tokio::test]
async fn expired_sessions_are_deleted() {
    let env = Env::start().await;
    let admin = env
        .cluster
        .get_by_name::<UserSpec>("admin")
        .unwrap()
        .unwrap();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let session = |name: &str, expires_at: u64| {
        Resource::new(
            name,
            SessionSpec {
                user: admin.id,
                epoch: admin.spec.session_epoch,
                expires_at,
                pending: None,
            },
        )
    };
    let expired: Session = session("expired", now - 1);
    let live: Session = session("live", now + 3600);
    env.cluster.create(&expired).await.unwrap();
    env.cluster.create(&live).await.unwrap();
    let janitor = fast_janitor(&env);
    until("expired session deleted", || {
        env.cluster
            .get::<SessionSpec>(expired.id)
            .unwrap()
            .is_none()
    })
    .await;
    assert!(env.cluster.get::<SessionSpec>(live.id).unwrap().is_some());
    janitor.shutdown().await;
}

/// 계획 87 §8.2: 모든 노드가 `metering`을 알면 리더가 한 번 켜고, 그 엔트리가 있는 VM의 `baseline`이 된다. 사람이 끈 것은
/// 다시 켜지 않는다. 기능을 모르는 노드가 있으면 켜지 않는다.
#[tokio::test]
async fn the_leader_turns_metering_on_once_every_node_can_meter() {
    use orbivisor_types::metering::{EventKind, SubjectKind};
    use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, vm) = admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let vm: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
    let metering = || {
        env.cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .unwrap()
            .and_then(|s| s.spec.metering)
    };
    // 기능을 모르는 노드가 있다(옛 판): 켜지 않는다.
    let old = other_node(&env, "old-node", true).await;
    let janitor = fast_janitor(&env);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(metering().is_none());
    // 그 노드가 올라왔다.
    let mut node = env.cluster.get::<NodeSpec>(old).unwrap().unwrap();
    node.status.features = orbivisor_types::node::FEATURES
        .iter()
        .map(|f| f.to_string())
        .collect();
    env.cluster
        .update_status::<NodeSpec>(old, &node.status)
        .await
        .unwrap();
    until("metering on", || metering().is_some_and(|m| m.enabled)).await;
    let events = env.cluster.metering_events(SubjectKind::Vm, vm).unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].kind, EventKind::Baseline);
    // 사람이 끄면 그대로 둔다(시험 노드는 판 칸이 없어 API가 옛 노드로 본다 — 지운다).
    env.cluster.delete::<NodeSpec>(old, None).await.unwrap();
    let (status, got) = admin
        .patch(
            "/settings",
            json!({ "metering": { "enabled": false } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(metering().is_some_and(|m| !m.enabled));
    janitor.shutdown().await;
}
