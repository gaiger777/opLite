//! 무중단 이중화(계획 177)를 켜고 끄는 API와, FT VM에 막는 작업

mod common;

use std::sync::Arc;

use async_trait::async_trait;
use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_api::ft::{FtDriver, FtManager};
use orbivisor_driver::DriverError;
use orbivisor_driver::ft_gate::Gate;
use orbivisor_driver::migration::MirrorOptions;
use orbivisor_driver::qemu::ft::{FtLinks, FtProgress, FtSeat};
use orbivisor_types::ft::{FtOverlay, FtReason, FtState, FtStatus};
use orbivisor_types::node::{FEATURES, Node, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::{ImageFormat, VmRuntimeSpec};
use orbivisor_types::storage::{
    StoragePoolSpec, Volume, VolumePhase, VolumeSnapshotSpec, VolumeSpec,
};
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const FT_VM: &str = "orbivisor.io/ft-vm";

/// 도는 손님이 없는 노드의 QEMU
struct Idle;

#[async_trait]
impl FtDriver for Idle {
    async fn gate(&self, _: &VmRuntimeSpec, _: Gate) -> Result<(), DriverError> {
        Ok(())
    }
    fn has_left(&self, vm: Uuid) -> Result<bool, DriverError> {
        Err(DriverError::NotRunning(vm))
    }
    async fn reattach(&self, _: Uuid) -> Result<(), DriverError> {
        Ok(())
    }
    async fn take_over(&self, _: &VmRuntimeSpec) -> Result<(), DriverError> {
        Ok(())
    }
    async fn merge(&self, _: Uuid) -> Result<(), DriverError> {
        Ok(())
    }
    async fn merge_offline(&self, _: &VmRuntimeSpec) -> Result<(), DriverError> {
        Ok(())
    }
    fn discard_overlays(&self, _: Uuid) -> Result<(), DriverError> {
        Ok(())
    }
    async fn kill(&self, _: Uuid) -> Result<(), DriverError> {
        Ok(())
    }
    async fn ungate(&self, _: &VmRuntimeSpec) -> Result<(), DriverError> {
        Ok(())
    }
    async fn can_pair(&self, _: Uuid) -> Result<bool, DriverError> {
        Ok(true)
    }
    async fn refresh(&self, _: &[String], _: std::time::Duration) -> Result<(), DriverError> {
        Ok(())
    }
    fn seats(&self) -> Vec<FtSeat> {
        vec![]
    }
    async fn start_secondary(
        &self,
        _: &FtSeat,
        _: Uuid,
        _: &dyn orbivisor_api::ft::FtRoom,
    ) -> Result<FtLinks, DriverError> {
        unreachable!()
    }
    async fn protect(
        &self,
        _: Uuid,
        _: &str,
        _: &FtLinks,
        _: &MirrorOptions,
    ) -> Result<(), DriverError> {
        unreachable!()
    }
    async fn unprotect(&self, _: Uuid) -> Result<(), DriverError> {
        Ok(())
    }
    async fn progress(&self, _: Uuid) -> Result<FtProgress, DriverError> {
        unreachable!()
    }
}

/// 모든 노드가 `vm-ft`를 아는 클러스터. 풀 `local`과 디스크 `a`·`b`, 보조의 것 `a-ft`, 그리고 `a`를 쓰는 VM `web`
async fn setup() -> (Env, Client, Uuid) {
    let mut env = Env::start().await;
    let pool = json!({ "backend": { "kind": "dir", "path": "/fake" } });
    let pool: StoragePoolSpec = serde_json::from_value(pool).unwrap();
    env.cluster
        .create(&Resource::new("local", pool))
        .await
        .unwrap();
    env.pool_ready("local").await;
    for name in ["a", "b", "a-ft"] {
        volume(&env, name).await;
    }
    env.stop_runner().await;
    let ft = Arc::new(FtManager::new(env.cluster.clone(), Arc::new(Idle)));
    env.start_runner_config(Arc::new(FakeStorage::default()), |c| c.ft = Some(ft))
        .await;
    let admin = env.admin().await;
    let mut req = vm_request("web");
    req["spec"]["disks"] = json!([{ "volume": "a", "bus": "virtio-blk" }]);
    req["spec"]["node"] = json!(env.node);
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let id = vm["id"].as_str().unwrap().parse().unwrap();
    (env, admin, id)
}

async fn volume(env: &Env, name: &str) -> Volume {
    let spec = json!({ "pool": "local", "size_bytes": 1 << 20, "format": ImageFormat::Qcow2 });
    let mut v: Volume = Resource::new(name, serde_json::from_value(spec).unwrap());
    v.status.phase = VolumePhase::Ready;
    v.status.node = Some(env.node);
    env.cluster.create(&v).await.unwrap();
    v
}

fn vm(env: &Env, id: Uuid) -> Vm {
    env.cluster.get::<VmSpec>(id).unwrap().unwrap()
}

fn volume_id(env: &Env, name: &str) -> Uuid {
    let v = env.cluster.get_by_name::<VolumeSpec>(name);
    v.unwrap().unwrap().id
}

/// `web`의 기록을 쓴다. 보조의 볼륨은 `a-ft`다.
async fn record(env: &Env, id: Uuid, state: FtState) -> FtStatus {
    let ft = FtStatus {
        epoch: 7,
        state,
        secondary: Some(Uuid::from_u128(2)),
        replicas: vec![volume_id(env, "a-ft")],
        ..FtStatus::new(env.node)
    };
    let mut status = vm(env, id).status;
    status.ft = Some(ft.clone());
    let write = env.cluster.update_status::<VmSpec>(id, &status);
    write.await.unwrap();
    ft
}

fn refused(reply: (StatusCode, Value), code: &str) -> Value {
    assert_eq!(reply.0, StatusCode::CONFLICT, "{}", reply.1);
    assert_eq!(reply.1["code"], code, "{}", reply.1);
    reply.1
}

async fn on(admin: &Client) {
    let (status, body) = admin.put("/vms/web/ft", json!({}), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// 끈 동안 다른 노드로 옮긴 VM을 다시 이중화하면 기록도 지금 노드를 가리킨다. 옛 노드를 가리킨 채면 도는 VM을 진 쪽으로 보고 끝낸다.
#[tokio::test]
async fn enabling_after_a_move_points_to_the_node_of_the_vm() {
    let (env, admin, id) = setup().await;
    let mut status = vm(&env, id).status;
    status.ft = Some(FtStatus {
        epoch: 3,
        ..FtStatus::new(Uuid::from_u128(2))
    });
    let write = env.cluster.update_status::<VmSpec>(id, &status);
    write.await.unwrap();
    let want = FtStatus {
        epoch: 4,
        ..FtStatus::new(env.node)
    };
    // 이 노드의 기록은 다시 쓰지 않는다.
    for _ in 0..2 {
        on(&admin).await;
        assert_eq!(vm(&env, id).status.ft, Some(want.clone()));
    }
}

/// 함께 쓸 수 없는 것을 이름으로 알린다: 스펙에 보이는 것과, 볼륨과 스냅샷에서만 보이는 것
#[tokio::test]
async fn conflicts_are_named() {
    let (env, admin, id) = setup().await;
    let mut current = vm(&env, id);
    current.spec.tpm = true;
    let sealed = json!({ "provider": "m", "kek_id": "k" });
    let mut a = env.cluster.get_by_name::<VolumeSpec>("a").unwrap().unwrap();
    a.spec.encryption = Some(serde_json::from_value(sealed).unwrap());
    let write = env.cluster.update_spec(a.id, None, a.labels, &a.spec);
    write.await.unwrap();
    let snapshot = json!({ "volume": a.id });
    let snapshot: VolumeSnapshotSpec = serde_json::from_value(snapshot).unwrap();
    env.cluster
        .create(&Resource::new("s", snapshot))
        .await
        .unwrap();
    let write = env
        .cluster
        .update_spec(id, None, current.labels, &current.spec);
    write.await.unwrap();
    let body = refused(
        admin.put("/vms/web/ft", json!({}), None).await,
        "ft_conflict",
    );
    let want = json!(["tpm", "encryption", "snapshots"]);
    assert_eq!(body["details"]["conflicts"], want, "{body}");
    let (status, _) = admin
        .put("/vms/web/ft", json!({ "secondary_node": env.node }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let gone = json!({ "pool": Uuid::from_u128(5) });
    let (status, _) = admin.put("/vms/web/ft", gone, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(vm(&env, id).spec.ft, None);
}

/// 디스크나 장치를 바꾸는 고치기는 거절하고, 레이블·HA·전원은 바꾼다. 보통 고치기로는 이중화가 꺼지지 않는다.
#[tokio::test]
async fn only_names_and_power_can_change() {
    let (env, admin, id) = setup().await;
    on(&admin).await;
    let put = async |tweak: &dyn Fn(&mut Value)| {
        let mut spec = serde_json::to_value(vm(&env, id).spec).unwrap();
        tweak(&mut spec);
        let body = json!({ "spec": spec, "labels": { "team": "x" } });
        admin.put("/vms/web", body, None).await
    };
    refused(put(&|s| s["memory_mib"] = 512.into()).await, "ft_active");
    let more = |s: &mut Value| {
        let b = json!({ "volume": "b", "bus": "virtio-blk" });
        s["disks"].as_array_mut().unwrap().push(b);
    };
    refused(put(&more).await, "ft_active");
    let (status, body) = put(&|s| {
        s.as_object_mut().unwrap().remove("ft");
    })
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let now = vm(&env, id);
    assert!(now.spec.ft.is_some(), "보통 고치기가 이중화를 껐다");
    assert_eq!(now.labels["team"], "x");
    // Task로 하는 것도 막는다: VM으로 온 것과 디스크로 온 것
    let clone = json!({ "name": "copy" });
    refused(admin.post("/vms/web/clone", clone).await, "ft_active");
    let size = json!({ "size_bytes": 1 << 21 });
    refused(admin.post("/volumes/a/resize", size).await, "ft_active");
    let (_, body) = admin.post("/vms/web/ha", json!({ "enabled": true })).await;
    assert_ne!(body["code"], "ft_active", "{body}");
    let (status, body) = admin.post("/vms/web/actions/start", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
}

/// 보조의 디스크는 다른 VM에 붙이지도 지우지도 못한다. 기록에 아직 없는(만드는 중인) 것도 붙이지 못한다.
#[tokio::test]
async fn a_replica_volume_cannot_be_attached() {
    let (env, admin, id) = setup().await;
    on(&admin).await;
    record(&env, id, FtState::Protected).await;
    let attach = async |volume: &str| {
        let mut req = vm_request("thief");
        req["spec"]["disks"] = json!([{ "volume": volume, "bus": "virtio-blk" }]);
        admin.post("/vms", req).await
    };
    refused(attach("a-ft").await, "volume_in_use");
    refused(admin.delete("/volumes/a-ft").await, "volume_in_use");
    let size = json!({ "size_bytes": 1 << 21 });
    refused(admin.post("/volumes/a-ft/resize", size).await, "ft_active");
    let b = env.cluster.get_by_name::<VolumeSpec>("b").unwrap().unwrap();
    let labels = [(FT_VM.to_string(), id.to_string())].into_iter().collect();
    let write = env.cluster.update_spec(b.id, None, labels, &b.spec);
    write.await.unwrap();
    refused(attach("b").await, "volume_in_use");
}

/// 끄면 설정과 짝을 지우고 보조의 디스크를 그것이 있는 노드에서 지운다. 회차는 남는다. 합칠 것이 남았으면 까닭을 알리고 그대로 둔다.
#[tokio::test]
async fn disabling_removes_the_replica() {
    let (env, admin, id) = setup().await;
    refused(admin.delete("/vms/web/ft").await, "ft_off");
    on(&admin).await;
    let (status, body) = admin.delete("/vms/web/ft").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(vm(&env, id).spec.ft, None);

    on(&admin).await;
    let replica = env.cluster.get_by_name::<VolumeSpec>("a-ft");
    let mut replica = replica.unwrap().unwrap();
    // 꺼져 있는 노드에 있다.
    let gone = Uuid::from_u128(2);
    replica.status.node = Some(gone);
    let write = env
        .cluster
        .update_status::<VolumeSpec>(replica.id, &replica.status);
    write.await.unwrap();
    let labels = [(FT_VM.to_string(), id.to_string())].into_iter().collect();
    let write = env
        .cluster
        .update_spec(replica.id, None, labels, &replica.spec);
    write.await.unwrap();

    let mut ft = record(&env, id, FtState::Protected).await;
    ft.overlay = Some(FtOverlay {
        node: env.node,
        disks: vec![volume_id(&env, "a")],
    });
    let mut status = vm(&env, id).status;
    status.ft = Some(ft);
    let write = env.cluster.update_status::<VmSpec>(id, &status);
    write.await.unwrap();
    let (code, task) = admin.delete("/vms/web/ft").await;
    assert_eq!(code, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    let why = task["status"]["error"].as_str().unwrap_or_default();
    assert!(why.contains("not merged"), "{task}");
    assert!(vm(&env, id).spec.ft.is_some());

    record(&env, id, FtState::Protected).await;
    let (_, task) = admin.delete("/vms/web/ft").await;
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let now = vm(&env, id);
    let clean = FtStatus {
        epoch: 7,
        ..FtStatus::new(env.node)
    };
    assert_eq!((now.spec.ft, now.status.ft), (None, Some(clean)));
    let (_, tasks) = env.cluster.list::<TaskSpec>().unwrap();
    let deletes = tasks.iter().filter(|t| t.spec.op == TaskOp::VolumeDelete);
    let deletes: Vec<_> = deletes.map(|t| (t.spec.target, t.spec.node)).collect();
    assert_eq!(deletes, [(replica.id, gone)]);
}

/// 보호되는 동안에도 백업을 받는다. Task가 그 VM의 이중화를 자기 이름으로 푼다.
#[tokio::test]
async fn a_backup_pauses_the_pair_itself() {
    let (env, admin, id) = setup().await;
    let pool = json!({ "backend": { "kind": "dir", "path": "/bk" }, "backups": true });
    let (status, body) = admin
        .post("/storage-pools", json!({ "name": "bk", "spec": pool }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    env.pool_ready("bk").await;
    on(&admin).await;
    record(&env, id, FtState::Protected).await;
    let body = json!({ "pool": "bk" });
    let (status, task) = admin.post("/vms/web/backups", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    let by = task["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        vm(&env, id).status.ft.unwrap().state,
        FtState::Paused { task: Some(by) },
        "{task}"
    );
}

/// 사용자가 푼 것은 사용자가 되돌린다. 넘겨 보기는 보호될 때만 한다.
#[tokio::test]
async fn pausing_and_testing_follow_the_record() {
    let (env, admin, id) = setup().await;
    let post = async |what: &str| {
        let path = format!("/vms/web/ft/{what}");
        admin.post(&path, Value::Null).await
    };
    for what in ["pause", "resume", "test-failover"] {
        refused(post(what).await, "ft_off");
    }
    // 켠 적이 없어 노드도 없는 VM
    let (status, body) = admin.post("/vms", vm_request("new")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    refused(admin.post("/vms/new/ft/pause", Value::Null).await, "ft_off");
    on(&admin).await;
    refused(post("resume").await, "ft_state");
    refused(post("test-failover").await, "ft_state");
    record(&env, id, FtState::Protected).await;
    let (status, body) = post("test-failover").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    // 이 노드에는 손님이 없다.
    let task = admin.wait_task(&body).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let (status, body) = post("pause").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let state = || vm(&env, id).status.ft.unwrap().state;
    assert_eq!(state(), FtState::Paused { task: None });
    refused(post("pause").await, "ft_state");
    let (status, body) = post("resume").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let waiting = FtReason::Waiting;
    assert_eq!(state(), FtState::Unprotected { reason: waiting });
}

/// 켜기는 `vm.config`만으로 되지 않는다: 보조의 디스크를 둘 풀과, 노드를 고르면 `vm.migrate`가 있어야 한다. 넘겨 보기는 `vm.power`다.
#[tokio::test]
async fn ft_needs_the_right_to_the_other_node() {
    let (env, admin, id) = setup().await;
    let other = json!({ "address": "127.0.0.1:1" });
    let mut other: Node = Resource::new("other", serde_json::from_value(other).unwrap());
    other.status.features = FEATURES.iter().map(|f| f.to_string()).collect();
    env.cluster.create(&other).await.unwrap();
    let write = env
        .cluster
        .update_status::<NodeSpec>(other.id, &other.status)
        .await;
    write.unwrap();
    let with = async |name: &str, privileges: Value| {
        let scope = json!({ "privileges": privileges, "targets": [{ "type": "root" }] });
        let token = json!({ "name": name, "scope": scope });
        let (status, body) = admin.post("/tokens", token).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        Client {
            base: admin.base.clone(),
            http: reqwest::Client::new(),
            token: Some(body["secret"].as_str().unwrap().into()),
        }
    };
    let config = with("config", json!(["vm.config"])).await;
    let (status, body) = config.put("/vms/web/ft", json!({}), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let pool = with("pool", json!(["vm.config", "storage.allocate"])).await;
    let there = json!({ "secondary_node": other.id });
    let (status, body) = pool.put("/vms/web/ft", there.clone(), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(vm(&env, id).spec.ft, None);
    let (status, body) = pool.put("/vms/web/ft", json!({}), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let all = json!(["vm.config", "storage.allocate", "vm.migrate"]);
    let all = with("all", all).await;
    let (status, body) = all.put("/vms/web/ft", there, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = all.post("/vms/web/ft/test-failover", Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let power = with("power", json!(["vm.power"])).await;
    refused(
        power.post("/vms/web/ft/test-failover", Value::Null).await,
        "ft_state",
    );
    for what in ["pause", "resume"] {
        let path = format!("/vms/web/ft/{what}");
        let (status, _) = power.post(&path, Value::Null).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, _) = power.delete("/vms/web/ft").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // 이중화를 시작하는 Task는 `vm.config`로 그만둔다.
    env.cluster
        .create(&Resource::new(
            "protect",
            TaskSpec {
                op: TaskOp::VmFtProtect,
                target: id,
                node: other.id,
            },
        ))
        .await
        .unwrap();
    let (status, body) = power.post("/tasks/protect/cancel", Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = config.post("/tasks/protect/cancel", Value::Null).await;
    assert_ne!(status, StatusCode::FORBIDDEN, "{body}");
}

/// 두 쪽이 다 꺼지고 주 노드가 돌아오지 않는다: 풀거나 끄면 보조가 이어 갈 길이 없어지므로 거절하고, 확인을 받아 보조의 디스크로 이어 간다.
#[tokio::test]
async fn an_administrator_goes_on_with_the_second_copy() {
    let (env, admin, id) = setup().await;
    let spec: NodeSpec = serde_json::from_value(json!({ "address": "127.0.0.1:1" })).unwrap();
    let mut other: Node = Resource::new("other", spec);
    other.status.features = FEATURES.iter().map(|f| f.to_string()).collect();
    env.cluster.create(&other).await.unwrap();
    let mut up = Resource {
        id: Uuid::from_u128(5),
        name: "up".into(),
        ..other.clone()
    };
    up.status.online = true;
    env.cluster.create(&up).await.unwrap();
    on(&admin).await;
    let (primary, second) = (other.id, env.node);
    let put = async |state: FtState, primary: Uuid, secondary: Uuid| {
        let mut status = vm(&env, id).status;
        status.ft = Some(FtStatus {
            epoch: 7,
            state,
            secondary: Some(secondary),
            replicas: vec![volume_id(&env, "a-ft")],
            ..FtStatus::new(primary)
        });
        let write = env.cluster.update_status::<VmSpec>(id, &status);
        write.await.unwrap();
    };
    let go = async |confirm: &str| {
        let body = json!({ "confirm": confirm });
        admin.post("/vms/web/ft/take-over", body).await
    };
    // 이중화한 적이 없거나, 보호되지 않던 때의 사본은 오래된 것이다.
    refused(go("web").await, "ft_state");
    put(FtState::Paused { task: None }, primary, second).await;
    refused(go("web").await, "ft_state");
    // 주 노드가 켜져 있으면 스스로 정한다.
    put(FtState::Protected, up.id, second).await;
    refused(go("web").await, "ft_state");

    put(FtState::Protected, primary, second).await;
    let gone = admin.post("/vms/web/ft/pause", Value::Null).await;
    refused(gone, "ft_primary_lost");
    refused(admin.delete("/vms/web/ft").await, "ft_primary_lost");
    assert_eq!(vm(&env, id).status.ft.unwrap().state, FtState::Protected);
    let (status, body) = go("wrong").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = go("web").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ft = vm(&env, id).status.ft.unwrap();
    let solo = FtState::Solo {
        node: second,
        reason: FtReason::Restarted,
    };
    assert_eq!((ft.epoch, ft.state, ft.primary), (8, solo, second));
    assert_eq!(ft.replicas, [volume_id(&env, "a")]);
    let overlay = FtOverlay {
        node: second,
        disks: vec![volume_id(&env, "a-ft")],
    };
    assert_eq!(ft.overlay, Some(overlay));
    let last = ft.last_failover.unwrap();
    assert_eq!((last.from, last.to), (primary, second));
    refused(go("web").await, "ft_state");

    // 노드를 클러스터에서 뺐어도 된다. 보조의 노드도 꺼져 있으면 켤 곳이 없다.
    let gone = Uuid::from_u128(77);
    put(FtState::Protected, gone, second).await;
    let (status, body) = go("web").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    put(FtState::Protected, gone, primary).await;
    refused(go("web").await, "ft_state");
}

/// 보조라는 표시는 서버만 달고 뗀다. 떼면 풀을 쓸 수 있는 누구나 남의 디스크 사본을 붙이거나 복사한다.
#[tokio::test]
async fn nobody_else_moves_the_label_of_a_replica() {
    let (env, admin, id) = setup().await;
    let label = || {
        let v = env.cluster.get_by_name::<VolumeSpec>("a-ft");
        v.unwrap().unwrap().labels.get(FT_VM).cloned()
    };
    let spec = json!({ "pool": "local", "size_bytes": 1 << 20, "format": ImageFormat::Qcow2 });
    let new = json!({ "name": "c", "labels": { FT_VM: id }, "spec": spec });
    let (status, body) = admin.post("/volumes", new).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let apply = async |labels: Value| {
        let doc = json!({
            "apiVersion": "orbivisor.io/v1", "kind": "Volume", "spec": spec,
            "metadata": { "name": "a-ft", "labels": labels },
        });
        let body = json!({ "documents": [doc], "apply_set": "mine" });
        let (status, task) = admin.post("/apply", body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        let task = admin.wait_task(&task["task"]).await;
        assert_eq!(task["status"]["state"], "succeeded", "{task}");
    };
    // 없는 표시를 달지 못한다.
    apply(json!({ FT_VM: id, "x": "1" })).await;
    assert_eq!(label(), None);
    let v = env.cluster.get_by_name::<VolumeSpec>("a-ft");
    let v = v.unwrap().unwrap();
    let mut labels = v.labels.clone();
    labels.insert(FT_VM.into(), id.to_string());
    let write = env.cluster.update_spec(v.id, None, labels, &v.spec);
    write.await.unwrap();
    for labels in [
        json!({ FT_VM: Uuid::nil(), "x": "2" }),
        json!({ FT_VM: id }),
        json!({}),
    ] {
        apply(labels).await;
        assert_eq!(label(), Some(id.to_string()));
    }
    // 기록에서 막 빠져 아직 지우지 않은 사본도 복사하지 못한다.
    let copy = json!({ "name": "copy", "spec": spec, "source": { "volume": "a-ft" } });
    refused(admin.post("/volumes", copy).await, "volume_in_use");
    assert!(
        env.cluster
            .get_by_name::<VolumeSpec>("copy")
            .unwrap()
            .is_none()
    );
}

/// 끄기와 넘겨 보기의 Task는 그 VM을 읽는 사람이 따라간다.
#[tokio::test]
async fn the_tasks_belong_to_the_vm() {
    let (env, admin, id) = setup().await;
    let scope = json!({ "privileges": ["vm.power"], "targets": [{ "type": "root" }] });
    let token = json!({ "name": "reader", "scope": scope });
    let (status, body) = admin.post("/tokens", token).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let reader = Client {
        base: admin.base.clone(),
        http: reqwest::Client::new(),
        token: Some(body["secret"].as_str().unwrap().into()),
    };
    for (name, op) in [
        ("protect", TaskOp::VmFtProtect),
        ("disable", TaskOp::VmFtDisable),
        ("test", TaskOp::VmFtTestFailover),
    ] {
        let spec = TaskSpec {
            op,
            target: id,
            node: Uuid::from_u128(9),
        };
        env.cluster
            .create(&Resource::new(name, spec))
            .await
            .unwrap();
        let (status, body) = reader.get(&format!("/tasks/{name}")).await;
        assert_eq!(status, StatusCode::OK, "{name}: {body}");
    }
}
