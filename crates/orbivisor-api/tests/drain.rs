//! 노드 비우기 API(`POST /nodes/{key}/drain`): 권한, 노드 확인, 끝나지 않은 비우기, 유지보수로 바꾸기,
//! 옛 노드. 이 노드 하나만 실제로 돌므로 비우기 Task는 옮기지 못하는 이유만 본다. 실제로 옮기는 것은
//! `two_nodes.rs`가 본다.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Client, Env, MOUNT_ROOT, set_pool_state, vm_request};
use orbivisor_cluster::types::{LeaderRequest, NodeId};
use orbivisor_driver::DirStorage;
use orbivisor_types::cloud_init::CloudInit;
use orbivisor_types::node::{FEATURES, Node, NodeSpec, NodeStatus, PoolState};
use orbivisor_types::placement::{LoadSummary, PlacementRule, PlacementRuleSpec, RuleKind};
use orbivisor_types::replication::{
    ReplicaStatus, ReplicaVolume, ReplicationState, ReplicationTarget,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::snapshot::{Snapshot, SnapshotSpec};
use orbivisor_types::storage::{
    PoolBackend, StoragePool, StoragePoolSpec, Volume, VolumeContent, VolumePhase, VolumeSpec,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::version::BUILD;
use orbivisor_types::vm::{Arch, CdromSpec, PowerState, RunningHardware, Vm, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 실행기도 reconciler도 없는 노드를 저장소에만 만든다. `edit`로 상태를 바꾼다.
async fn add_node(env: &Env, name: &str, edit: impl FnOnce(&mut Node)) -> Uuid {
    let mut node: Node = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.2:0".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    node.status = NodeStatus {
        ovn_pins: Vec::new(),
        os_patches: None,
        san: None,
        ha_profile: None,
        lease_losses: Vec::new(),
        unstable: None,
        crypto: None,
        lockdown: None,
        security: None,
        attestation: None,
        exec_watch: None,
        ca: None,
        confidential: None,
        containers: None,
        shares: None,
        ft: None,
        dhcp: None,
        sdn: None,
        qos: false,
        vhost_net: false,
        topology: None,
        cpu: None,
        online: true,
        cpus: 4,
        memory_mib: 8192,
        memory_installed_mib: None,
        memory_kdump_mib: None,
        ceph_key_gen: None,
        hypervisor: "mock".into(),
        bridges: vec![],
        arch: Some(Arch::Aarch64),
        pools: Default::default(),
        ha: None,
        underlay: None,
        firewall: false,
        version: Some(BUILD.into()),
        updates: None,
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        cluster_addresses: vec![],
        shutdown: None,
        fence_check: None,
        interfaces: vec![],
        checks: vec![],
        hotplug: None,
        firmware_caps: None,
        backup_stores: Vec::new(),
        file_restore: None,
        hardware: None,
        known_ports: Default::default(),
        flows: None,
        power: None,
        gpus: None,
        guest_tools: None,
        qemu_isolation: None,
        started_at: None,
        data_format: None,
        audit: None,
        components: Default::default(),
        wire: None,
        mirrors: Vec::new(),
        bgp: Vec::new(),
        evpn: None,
        usb: Vec::new(),
        boot_id: None,
    };
    edit(&mut node);
    env.cluster.create(&node).await.unwrap();
    node.id
}

async fn drain(client: &Client, node: &str) -> (StatusCode, Value) {
    client
        .post(&format!("/nodes/{node}/drain"), Value::Null)
        .await
}

/// 보호되지 않은 FT VM(계획 177)은 옮기지 않고 까닭을 남긴다.
#[tokio::test]
async fn an_unprotected_ft_vm_stops_the_drain() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "ft", "nas", true).await;
    let vm = env.cluster.get_by_name::<VmSpec>("ft").unwrap().unwrap();
    let mut spec = vm.spec;
    spec.ft = Some(Default::default());
    let write = env.cluster.update_spec(vm.id, None, vm.labels, &spec);
    write.await.unwrap();
    add_node(&env, "b", |_| {}).await;
    let (status, body) = drain(&admin, &env.node.to_string()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let task = admin.wait_task(&body).await;
    let error = task["status"]["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("ft (fault tolerant VM not handed over"),
        "{task}"
    );
}

/// 다시 이중화하는 중인 VM은 끝나기를 기다린다(업그레이드가 앞 노드를 막 올렸을 때). 다시 할 수 없게 되면 까닭을 남긴다.
#[tokio::test]
async fn the_drain_waits_for_an_ft_vm_that_is_being_protected_again() {
    use orbivisor_types::ft::{FtReason, FtState, FtStatus};
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "ft", "nas", true).await;
    let vm = env.cluster.get_by_name::<VmSpec>("ft").unwrap().unwrap();
    let put = async |state: FtState| {
        let mut status = env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap().status;
        let mut ft = FtStatus::new(env.node);
        ft.state = state;
        status.ft = Some(ft);
        let write = env.cluster.update_status::<VmSpec>(vm.id, &status);
        write.await.unwrap();
    };
    let mut spec = vm.spec.clone();
    spec.ft = Some(Default::default());
    let write = env
        .cluster
        .update_spec(vm.id, None, vm.labels.clone(), &spec);
    write.await.unwrap();
    put(FtState::Seeding).await;
    let (status, body) = drain(&admin, &env.node.to_string()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (_, task) = admin
        .get(&format!("/tasks/{}", body["id"].as_str().unwrap()))
        .await;
    assert_eq!(task["status"]["state"], "running", "{task}");
    let reason = FtReason::failed("no room");
    put(FtState::Unprotected { reason }).await;
    let task = admin.wait_task(&body).await;
    let error = task["status"]["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("ft (fault tolerant VM not handed over"),
        "{task}"
    );
}

/// 둘 노드가 없다고 적힌 뒤 그 노드가 돌아왔으면(업그레이드가 유지보수를 막 풀었을 때) 관리자가 다시 시작하기를 기다린다.
#[tokio::test]
async fn the_drain_waits_when_the_node_for_the_second_copy_is_back() {
    use orbivisor_types::ft::{FtReason, FtState, FtStatus, NodeFt};
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "ft", "nas", true).await;
    let ready = NodeFt {
        ready: true,
        qemu: Some("11.1.2-1".into()),
        ..Default::default()
    };
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.ft = Some(ready.clone());
    let write = env.cluster.update_status::<NodeSpec>(env.node, &me.status);
    write.await.unwrap();
    let mut other = me.status.clone();
    other.online = true;
    let b = add_node(&env, "b", |n| n.status = other).await;
    let vm = env.cluster.get_by_name::<VmSpec>("ft").unwrap().unwrap();
    let mut spec = vm.spec;
    spec.ft = Some(Default::default());
    let write = env.cluster.update_spec(vm.id, None, vm.labels, &spec);
    write.await.unwrap();
    let mut status = env.cluster.get::<VmSpec>(vm.id).unwrap().unwrap().status;
    let mut ft = FtStatus::new(env.node);
    let reason = FtReason::failed("no node can hold the standby of the VM");
    ft.state = FtState::Unprotected { reason };
    status.ft = Some(ft);
    let write = env.cluster.update_status::<VmSpec>(vm.id, &status);
    write.await.unwrap();
    let (status, body) = drain(&admin, &env.node.to_string()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (_, task) = admin
        .get(&format!("/tasks/{}", body["id"].as_str().unwrap()))
        .await;
    assert_eq!(task["status"]["state"], "running", "{task}");
    let mut gone = env.cluster.get::<NodeSpec>(b).unwrap().unwrap().status;
    gone.online = false;
    let write = env.cluster.update_status::<NodeSpec>(b, &gone);
    write.await.unwrap();
    let task = admin.wait_task(&body).await;
    let error = task["status"]["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("ft (fault tolerant VM not handed over"),
        "{task}"
    );
}

/// 409와 그 code를 확인한다.
fn assert_conflict((status, body): (StatusCode, Value), code: &str) {
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], code, "{body}");
}

fn maintenance(env: &Env, id: Uuid) -> bool {
    env.cluster
        .get::<NodeSpec>(id)
        .unwrap()
        .unwrap()
        .spec
        .maintenance
}

/// 풀 `pool`의 Ready 볼륨 `volume`을 디스크로 쓰는 VM `name`을 이 노드에서 실행한다.
async fn running_vm(env: &Env, admin: &Client, name: &str, pool: &str, shared: bool) {
    let (status, body) = admin
        .post(
            "/storage-pools",
            json!({
                "name": pool,
                "spec": {
                    "backend": { "kind": "dir", "path": env.dir.path().join(pool) },
                    "shared": shared
                }
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    env.pool_ready(pool).await;
    let mut volume: Volume = Resource::new(
        format!("{name}-root"),
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: pool.into(),
            size_bytes: 1 << 20,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    volume.status.node = Some(env.node);
    volume.status.phase = VolumePhase::Ready;
    env.cluster.create(&volume).await.unwrap();
    let mut req = vm_request(name);
    req["spec"]["disks"] = json!([{ "volume": volume.name, "bus": "virtio-blk" }]);
    req["spec"]["node"] = json!(env.node);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act(name, "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

#[tokio::test]
async fn drain_puts_the_node_in_maintenance_and_creates_a_task() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let viewer = env.user("viewer", "viewer").await;
    let operator = env.user("operator", "operator").await;
    // 실행기가 없는 노드라 Task가 끝나지 않는다.
    let node2 = add_node(&env, "node2", |_| {}).await;

    for client in [&viewer, &operator] {
        let (status, body) = drain(client, "node2").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    assert!(!maintenance(&env, node2));
    let (status, body) = drain(&admin, "nowhere").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, task) = drain(&admin, "node2").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["op"], json!({ "kind": "node-drain" }));
    assert_eq!(task["spec"]["target"], node2.to_string());
    assert_eq!(task["spec"]["node"], node2.to_string());
    assert!(maintenance(&env, node2));

    // 끝나지 않은 비우기가 있으면(id로 골라도) 409 node_busy다.
    assert_conflict(drain(&admin, &node2.to_string()).await, "node_busy");
}

#[tokio::test]
async fn drain_needs_an_online_node_that_is_not_a_witness() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let witness = add_node(&env, "witness", |n| n.spec.witness = true).await;
    let offline = add_node(&env, "offline", |n| n.status.online = false).await;

    let (status, body) = drain(&admin, "witness").await;
    assert_eq!(
        body["message"], "node \"witness\" is a witness node and runs no VMs",
        "{body}"
    );
    assert_conflict((status, body), "node_unavailable");
    let (status, body) = drain(&admin, "offline").await;
    assert_eq!(
        body["message"], "node \"offline\" is offline; HA recovers the HA VMs of an offline node",
        "{body}"
    );
    assert_conflict((status, body), "node_unavailable");
    assert!(!maintenance(&env, witness));
    assert!(!maintenance(&env, offline));
}

/// 비우기를 모르는 노드(위트니스 포함)가 남았으면 409 `cluster_upgrading`이다. 버전은 보지 않으므로
/// 롤링 업그레이드 중(버전이 섞여도) 모든 노드가 비우기를 알면 된다. 끝나지 않은 비우기는 먼저 본다.
#[tokio::test]
async fn drain_needs_every_node_to_support_it() {
    let env = Env::start().await;
    let admin = env.admin().await;
    // 실행기가 없는 노드라 비우기 Task가 끝나지 않는다.
    add_node(&env, "node2", |_| {}).await;
    let (status, task) = drain(&admin, "node2").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let old = add_node(&env, "old", |n| {
        n.spec.witness = true;
        n.status.version = Some(BUILD.into());
        n.status.features.clear();
    })
    .await;

    let (status, body) = drain(&admin, "node1").await;
    assert_eq!(
        body["message"], "some nodes do not support node drain yet (old); upgrade them first",
        "{body}"
    );
    assert_conflict((status, body), "cluster_upgrading");
    assert!(!maintenance(&env, env.node));
    assert_conflict(drain(&admin, "node2").await, "node_busy");

    // 옛 버전이어도 비우기를 알면 된다.
    let mut node = env.cluster.get::<NodeSpec>(old).unwrap().unwrap();
    node.status.version = Some("0.0.1".into());
    node.status.features = vec!["node-drain".into()];
    env.cluster
        .update_status::<NodeSpec>(old, &node.status)
        .await
        .unwrap();
    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
}

/// 이미 유지보수인 노드도 비운다. 옮길 VM이 없으면 바로 성공한다.
#[tokio::test]
async fn drain_of_an_empty_node_succeeds() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (_, node) = admin.get("/nodes/node1").await;
    let mut spec = node["spec"].clone();
    spec["maintenance"] = json!(true);
    let revision = node["revision"].as_u64();
    let (status, body) = admin
        .put("/nodes/node1", json!({ "spec": spec }), revision)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert!(maintenance(&env, env.node));
}

/// 옮기지 못한 VM은 이름 순으로 이유와 함께 실패 메시지에 남고, 노드는 유지보수로 남는다.
#[tokio::test]
async fn vms_that_cannot_move_are_reported() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "web", "nas", true).await;
    running_vm(&env, &admin, "db", "local", false).await;
    // 다른 노드에는 VM(256 MiB)이 들어갈 메모리가 없다.
    add_node(&env, "node2", |n| n.status.memory_mib = 128).await;

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert_eq!(
        task["status"]["error"],
        "2 VM(s) were not moved: db (no node with capacity), web (no node with capacity)"
    );
    assert!(maintenance(&env, env.node));

    // 이 노드가 HVF(macOS)면 옮기지 못한다.
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.hypervisor = "qemu-hvf".into();
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
    let (_, task) = drain(&admin, "node1").await;
    let task = admin.wait_task(&task).await;
    assert_eq!(
        task["status"]["error"],
        "2 VM(s) were not moved: db (hvf node), web (hvf node)"
    );
}

/// 대상은 VM을 받을 수 있는 노드 가운데 남은 메모리가 가장 많은 노드다. HVF(macOS) 노드는 메모리가
/// 더 많아도 고르지 않는다.
#[tokio::test]
async fn drain_skips_nodes_that_cannot_take_the_vm() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "web", "nas", true).await;
    add_node(&env, "mac", |n| {
        n.status.hypervisor = "qemu-hvf".into();
        n.status.memory_mib = 65536;
    })
    .await;
    let small = add_node(&env, "small", |_| {}).await;

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    // 시험 노드는 다른 노드에 닿지 못해 마이그레이션 Task가 실패한다.
    assert_eq!(
        task["status"]["error"],
        "1 VM(s) were not moved: web (this node cannot reach other nodes)"
    );
    let (_, tasks) = env.cluster.list::<TaskSpec>().unwrap();
    let migrations: Vec<&TaskOp> = tasks
        .iter()
        .map(|t| &t.spec.op)
        .filter(|op| matches!(op, TaskOp::VmMigrate { .. }))
        .collect();
    assert_eq!(
        migrations,
        [&TaskOp::VmMigrate {
            pools: Default::default(),
            node: small,
            pool: None
        }]
    );
}

/// 노드 `node`의 이름으로 리더(이 노드)에 리스를 갱신하며 CPU 사용률 `permille`‰의 부하 요약을 싣는다.
async fn renew_load(env: &Env, node: Uuid, permille: u16) {
    let load = LoadSummary {
        cpu1: Some(permille),
        cpu5: Some(permille),
        mem: Some(1024),
        vms: vec![],
    };
    env.cluster
        .execute_as_leader(LeaderRequest::RenewLease {
            node: NodeId(node),
            checks: vec![],
            load: Some(load),
        })
        .await
        .unwrap();
}

/// 메모리가 같으면 리더가 아는 부하로 CPU가 덜 바쁜 노드를 고른다(부하를 모르면 id가 작은 노드).
#[tokio::test]
async fn drain_picks_the_less_busy_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "web", "nas", true).await;
    let a = add_node(&env, "node2", |_| {}).await;
    let b = add_node(&env, "node3", |_| {}).await;
    let (busy, idle) = (a.min(b), a.max(b));
    renew_load(&env, busy, 900).await;
    renew_load(&env, idle, 100).await;

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    let (_, tasks) = env.cluster.list::<TaskSpec>().unwrap();
    let migrations: Vec<&TaskOp> = tasks
        .iter()
        .map(|t| &t.spec.op)
        .filter(|op| matches!(op, TaskOp::VmMigrate { .. }))
        .collect();
    assert_eq!(
        migrations,
        [&TaskOp::VmMigrate {
            pools: Default::default(),
            node: idle,
            pool: None
        }]
    );
}

/// 로컬 디스크 VM의 대상은 같은 이름의 풀을 쓸 수 있는 노드 가운데 남은 메모리가 가장 많은 노드다.
/// 풀을 지정하지 않는다(같은 이름 규칙).
#[tokio::test]
async fn local_disk_vms_go_to_a_node_that_can_use_the_same_pool() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "db", "local", false).await;
    // 메모리가 더 많아도 그 풀이 준비되지 않은 노드는 고르지 않는다.
    let big = add_node(&env, "big", |n| n.status.memory_mib = 65536).await;
    set_pool_state(&env.cluster, big, "local", PoolState::default()).await;
    let small = add_node(&env, "small", |_| {}).await;

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let (_, tasks) = env.cluster.list::<TaskSpec>().unwrap();
    let migrations: Vec<&TaskOp> = tasks
        .iter()
        .map(|t| &t.spec.op)
        .filter(|op| matches!(op, TaskOp::VmMigrate { .. }))
        .collect();
    assert_eq!(
        migrations,
        [&TaskOp::VmMigrate {
            pools: Default::default(),
            node: small,
            pool: None
        }]
    );
}

/// 로컬 디스크 VM은 점수까지 같으면 쓸 수 있는 복제본이 있는 노드로 옮긴다(마지막 복제 뒤 바뀐 것만 보낸다).
#[tokio::test]
async fn local_disk_vms_go_to_their_replica_node_first() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "db", "local", false).await;
    let a = add_node(&env, "node2", |_| {}).await;
    let b = add_node(&env, "node3", |_| {}).await;
    // 복제본이 없으면 id가 작은 노드로 간다.
    let replica = a.max(b);
    let volume = env
        .cluster
        .get_by_name::<VolumeSpec>("db-root")
        .unwrap()
        .unwrap();
    loop {
        let vm = env.cluster.get_by_name::<VmSpec>("db").unwrap().unwrap();
        let mut spec = vm.spec.clone();
        spec.replication = vec![ReplicationTarget {
            node: replica,
            schedule: "*/15".into(),
            pool: None,
        }];
        let Ok(revision) = env
            .cluster
            .update_spec(vm.id, Some(vm.revision), vm.labels.clone(), &spec)
            .await
        else {
            continue;
        };
        let mut status = vm.status.clone();
        status.replication = vec![ReplicaStatus {
            state: ReplicationState::Ready,
            generation: Some(Uuid::now_v7()),
            synced_at: Some(100),
            volumes: vec![ReplicaVolume {
                id: volume.id,
                size_bytes: volume.spec.size_bytes,
            }],
            ..ReplicaStatus::pending(replica)
        }];
        if env
            .cluster
            .update_status_checked::<VmSpec>(vm.id, revision, &status)
            .await
            .is_ok()
        {
            break;
        }
    }

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    assert_eq!(migrations(&env), [("db".to_string(), replica)]);
}

/// 복제 대상 노드는 복제본이 아직 온전하지 않아도 마이그레이션이 옮길 그대로(그 대상의 풀)로 맞는지 본다.
#[tokio::test]
async fn a_replication_target_fits_with_its_replica_pool() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "db", "local", false).await;
    // node2는 메모리가 많지만 같은 이름의 풀 `local`을 쓸 수 없고 복제본 풀 `rp`만 쓴다.
    let target = add_node(&env, "node2", |n| n.status.memory_mib = 65536).await;
    add_node(&env, "node3", |_| {}).await;
    set_pool_state(&env.cluster, target, "local", PoolState::default()).await;
    let rp: StoragePool = Resource::new(
        "rp",
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: env.dir.path().join("rp"),
            },
            nodes: vec![target],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&rp).await.unwrap();
    let ready = PoolState {
        ready: true,
        ..Default::default()
    };
    set_pool_state(&env.cluster, target, "rp", ready).await;
    loop {
        let vm = env.cluster.get_by_name::<VmSpec>("db").unwrap().unwrap();
        let mut spec = vm.spec.clone();
        spec.replication = vec![ReplicationTarget {
            node: target,
            schedule: "*/15".into(),
            pool: Some("rp".into()),
        }];
        if env
            .cluster
            .update_spec(vm.id, Some(vm.revision), vm.labels.clone(), &spec)
            .await
            .is_ok()
        {
            break;
        }
    }

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    assert_eq!(migrations(&env), [("db".to_string(), target)]);
}

/// 로컬 디스크 VM을 옮기지 못하는 이유: 같은 이름의 풀을 쓸 수 있는 노드가 없음, 디스크 복사를 모르는
/// 노드(위트니스 포함), 스냅샷.
#[tokio::test]
async fn local_disk_vms_that_cannot_move_are_reported() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "db", "local", false).await;
    let node2 = add_node(&env, "node2", |_| {}).await;
    set_pool_state(&env.cluster, node2, "local", PoolState::default()).await;

    let error = |task: Value| task["status"]["error"].as_str().unwrap().to_string();
    let (_, task) = drain(&admin, "node1").await;
    assert_eq!(
        error(admin.wait_task(&task).await),
        "1 VM(s) were not moved: db (no node can take its local disks)"
    );

    let old = add_node(&env, "old", |n| {
        n.spec.witness = true;
        n.status.features.retain(|f| f != "storage-migration");
    })
    .await;
    let (_, task) = drain(&admin, "node1").await;
    assert_eq!(
        error(admin.wait_task(&task).await),
        "1 VM(s) were not moved: db (disks on a local pool (some nodes do not support storage migration yet))"
    );
    env.cluster.delete::<NodeSpec>(old, None).await.unwrap();

    let vm = env
        .cluster
        .get_by_name::<orbivisor_types::vm::VmSpec>("db")
        .unwrap()
        .unwrap();
    let mut snapshot: Snapshot = Resource::new(
        "",
        SnapshotSpec {
            vm: vm.id,
            name: "s1".into(),
            parent: None,
            memory: false,
            description: String::new(),
            scheduled: false,
            vm_spec: vm.spec.clone(),
            hardware: None,
        },
    );
    snapshot.name = snapshot.id.to_string();
    env.cluster.create(&snapshot).await.unwrap();
    let (_, task) = drain(&admin, "node1").await;
    assert_eq!(
        error(admin.wait_task(&task).await),
        "1 VM(s) were not moved: db (disks on a local pool and snapshots)"
    );
}

/// CD-ROM에 노드 로컬 풀의 ISO가 든 VM은 옮기지 않고 마이그레이션의 `cdrom_local`과 같은 문구로 알린다.
#[tokio::test]
async fn vms_with_a_local_iso_are_reported() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "web", "nas", true).await;
    add_node(&env, "node2", |_| {}).await;
    let mut iso: Volume = Resource::new(
        "installer",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "nas".into(),
            size_bytes: 1 << 20,
            format: ImageFormat::Raw,
            content: VolumeContent::Iso,
            base: None,
            replica_of: None,
        },
    );
    iso.status.node = Some(env.node);
    iso.status.phase = VolumePhase::Ready;
    env.cluster.create(&iso).await.unwrap();
    // 도는 VM의 스펙과 기록에 ISO를 직접 넣고(실행 중에는 드라이브를 더할 수 없다) 그 풀을 노드 로컬로 바꾼다.
    let vm = env.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    let mut spec = vm.spec.clone();
    spec.cdroms = vec![CdromSpec {
        iso: Some("installer".into()),
        boot_order: None,
    }];
    env.cluster
        .update_spec(vm.id, None, vm.labels.clone(), &spec)
        .await
        .unwrap();
    let mut status = vm.status.clone();
    if let Some(hw) = &mut status.hardware {
        hw.cdroms = spec.cdroms.clone();
    }
    env.cluster
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();
    let mut pool = env
        .cluster
        .get_by_name::<StoragePoolSpec>("nas")
        .unwrap()
        .unwrap();
    pool.spec.shared = false;
    env.cluster
        .update_spec(pool.id, None, pool.labels.clone(), &pool.spec)
        .await
        .unwrap();

    // 비우기 미리 보기(시뮬레이션)도 같은 문구와, 화면이 번역할 code·값(계획 84-9)
    let (status, sim) = admin
        .post(
            "/simulate",
            serde_json::json!({ "steps": [{ "drain": { "node": "node1" } }], "use_load": false }),
        )
        .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{sim}");
    let blocked = &sim["steps"][0]["drain"]["blocked"][0];
    assert_eq!(blocked["code"], "local_cdrom", "{sim}");
    assert_eq!(
        blocked["params"],
        serde_json::json!({ "vm": "web", "iso": "installer", "pool": "nas" })
    );
    assert!(
        blocked["reason"]
            .as_str()
            .unwrap()
            .starts_with("VM \"web\" has ISO \"installer\""),
        "{sim}"
    );

    let (_, task) = drain(&admin, "node1").await;
    let task = admin.wait_task(&task).await;
    assert_eq!(
        task["status"]["error"],
        "1 VM(s) were not moved: web (VM \"web\" has ISO \"installer\" from node-local pool \"nas\" in a CD-ROM drive; eject it or keep ISOs in a shared pool)"
    );
}

/// 실행 중 cloud-init을 바꾼 VM은 옮기지 않고(다시 켜야 풀림) 마이그레이션의 `restart_required` 문구를 그대로 알린다.
#[tokio::test]
async fn vms_with_a_changed_cloud_init_are_reported() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "web", "nas", true).await;
    add_node(&env, "node2", |_| {}).await;
    // 도는 QEMU는 다른 씨앗(기록의 instance-id)으로 켜졌다.
    let vm = env.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    let mut spec = vm.spec.clone();
    spec.cloud_init = Some(CloudInit {
        hostname: Some("web2".into()),
        ..CloudInit::default()
    });
    env.cluster
        .update_spec(vm.id, None, vm.labels.clone(), &spec)
        .await
        .unwrap();
    let mut status = vm.status.clone();
    status
        .hardware
        .get_or_insert_with(|| RunningHardware::legacy(&vm.spec))
        .cloud_init = Some("iid-0000000000000000".into());
    env.cluster
        .update_status::<VmSpec>(vm.id, &status)
        .await
        .unwrap();

    let (_, task) = drain(&admin, "node1").await;
    let task = admin.wait_task(&task).await;
    assert_eq!(
        task["status"]["error"],
        "1 VM(s) were not moved: web (cannot migrate VM \"web\": cloud-init changed while running; restart the VM before migrating it)"
    );
}

/// "no node can take its local disks"는 풀 때문일 때만이다: 옮길 디스크를 빼면 받을 노드가 있을 때.
/// 메모리가 모자란 노드뿐이면 풀과 상관없이 "no node with capacity"다.
#[tokio::test]
async fn local_disk_vms_without_room_anywhere_lack_capacity() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "db", "local", false).await;
    let small = add_node(&env, "small", |n| n.status.memory_mib = 1).await;
    let error = |task: Value| task["status"]["error"].as_str().unwrap().to_string();

    // 풀은 쓸 수 있지만 메모리가 모자란다.
    let (_, task) = drain(&admin, "node1").await;
    assert_eq!(
        error(admin.wait_task(&task).await),
        "1 VM(s) were not moved: db (no node with capacity)"
    );
    // 풀도 쓸 수 없지만 메모리부터 모자란다.
    set_pool_state(&env.cluster, small, "local", PoolState::default()).await;
    let (_, task) = drain(&admin, "node1").await;
    assert_eq!(
        error(admin.wait_task(&task).await),
        "1 VM(s) were not moved: db (no node with capacity)"
    );
}

/// 끝나지 않은 Task가 있는 VM은 `migration_timeout`까지 기다린 뒤 `busy`로 남긴다.
#[tokio::test]
async fn a_vm_that_stays_busy_is_reported() {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.start_runner_config(Arc::new(DirStorage::new("qemu-img", MOUNT_ROOT)), |c| {
        c.migration_timeout = Duration::from_millis(500)
    })
    .await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "web", "nas", true).await;
    add_node(&env, "node2", |_| {}).await;
    let vm = env
        .cluster
        .get_by_name::<orbivisor_types::vm::VmSpec>("web")
        .unwrap()
        .unwrap();
    // 실행기가 없는 노드의 Task라 끝나지 않는다.
    let mut stuck: Task = Resource::new(
        "stuck",
        TaskSpec {
            op: TaskOp::VmStop,
            target: vm.id,
            node: Uuid::now_v7(),
        },
    );
    stuck.status.state = TaskState::Running;
    env.cluster.create(&stuck).await.unwrap();

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(
        task["status"]["error"],
        "1 VM(s) were not moved: web (busy)"
    );
}

/// 배치 규칙을 저장소에 바로 만든다.
async fn add_rule(env: &Env, name: &str, kind: RuleKind, vms: &[&str], nodes: &[&str]) {
    let rule: PlacementRule = Resource::new(
        name,
        PlacementRuleSpec {
            kind,
            vms: vms.iter().map(|v| v.to_string()).collect(),
            vm_tag: None,
            nodes: nodes.iter().map(|n| n.to_string()).collect(),
            node_tag: None,
            weight: None,
            enabled: true,
            ha_may_violate: false,
            node_group: None,
        },
    );
    env.cluster.create(&rule).await.unwrap();
}

/// 비우기가 만든 마이그레이션 Task의 (VM 이름, 대상 노드), 이름 순
fn migrations(env: &Env) -> Vec<(String, Uuid)> {
    let (_, tasks) = env.cluster.list::<TaskSpec>().unwrap();
    let (_, vms) = env.cluster.list::<VmSpec>().unwrap();
    let mut found: Vec<(String, Uuid)> = tasks
        .iter()
        .filter_map(|t| match t.spec.op {
            TaskOp::VmMigrate { node, .. } => {
                let vm = vms.iter().find(|v| v.id == t.spec.target).unwrap();
                Some((vm.name.clone(), node))
            }
            _ => None,
        })
        .collect();
    found.sort();
    found
}

/// 비우기는 hard anti-affinity를 지킨다: 상대가 도는 노드는 메모리가 더 많아도 고르지 않는다.
#[tokio::test]
async fn drain_keeps_anti_affinity() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "web", "nas", true).await;
    let big = add_node(&env, "big", |n| n.status.memory_mib = 65536).await;
    let small = add_node(&env, "small", |_| {}).await;
    // 실행기가 없는 노드에서 도는 VM을 저장소에 바로 둔다.
    let mut cache: Vm = Resource::new(
        "cache",
        serde_json::from_value(vm_request("cache")["spec"].clone()).unwrap(),
    );
    cache.spec.node = Some(big);
    cache.spec.power = PowerState::Running;
    env.cluster.create(&cache).await.unwrap();
    add_rule(
        &env,
        "apart",
        RuleKind::AntiAffinity,
        &["web", "cache"],
        &[],
    )
    .await;

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    assert_eq!(migrations(&env), [("web".to_string(), small)]);
}

/// hard affinity로 묶인 VM은 묶음 전체를 받을 수 있는 같은 노드로 간다: 한 구성원이 `node-affinity`로 묶인
/// 노드면 메모리가 더 많은 노드를 두고 그리로 간다. 첫 VM이 옮겨지지 못하면 상대는 혼자 옮기지 않는다.
#[tokio::test]
async fn drain_moves_an_affinity_bundle_to_one_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "web", "nas", true).await;
    running_vm(&env, &admin, "db", "nas2", true).await;
    add_node(&env, "big", |n| n.status.memory_mib = 65536).await;
    let b = add_node(&env, "b", |_| {}).await;
    add_rule(&env, "db-on-b", RuleKind::NodeAffinity, &["db"], &["b"]).await;
    add_rule(&env, "together", RuleKind::Affinity, &["web", "db"], &[]).await;

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    // 시험 노드는 다른 노드에 닿지 못해 마이그레이션 Task가 실패한다.
    assert_eq!(
        task["status"]["error"],
        "2 VM(s) were not moved: db (this node cannot reach other nodes), web (affinity partner db could not move)"
    );
    assert_eq!(migrations(&env), [("db".to_string(), b)]);
}

/// 묶음의 어느 구성원이라도 디스크를 옮길 수 없으면(로컬 풀 디스크와 스냅샷) 첫 VM도 옮기지 않고 묶음 전체를
/// 남긴다. 막은 구성원은 그 이유로, 나머지는 `affinity partner <막은 구성원>: <이유>`로 남긴다.
#[tokio::test]
async fn drain_keeps_a_bundle_whose_partner_cannot_move_its_disks() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "db", "nas", true).await;
    running_vm(&env, &admin, "web", "local", false).await;
    add_node(&env, "node2", |_| {}).await;
    add_rule(&env, "together", RuleKind::Affinity, &["db", "web"], &[]).await;
    let web = env.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    let mut snapshot: Snapshot = Resource::new(
        "",
        SnapshotSpec {
            vm: web.id,
            name: "s1".into(),
            parent: None,
            memory: false,
            description: String::new(),
            scheduled: false,
            vm_spec: web.spec.clone(),
            hardware: None,
        },
    );
    snapshot.name = snapshot.id.to_string();
    env.cluster.create(&snapshot).await.unwrap();

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(
        task["status"]["error"],
        "2 VM(s) were not moved: db (affinity partner web: disks on a local pool and snapshots), web (disks on a local pool and snapshots)"
    );
    assert_eq!(migrations(&env), []);
}

/// 앞 구성원이 이미 옮겨 간 노드(규칙에 맞는 유일한 노드)에 자리가 없으면 혼자 남은 짝은 규칙이 아니라 자리
/// 탓(`no node with capacity`)으로 남긴다. 다른 노드는 메모리가 넉넉해도 affinity 때문에 고르지 않는다.
#[tokio::test]
async fn a_partner_left_behind_without_room_lacks_capacity() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "web", "nas", true).await;
    add_node(&env, "big", |n| n.status.memory_mib = 65536).await;
    let b = add_node(&env, "b", |n| n.status.memory_mib = 384).await;
    // 실행기가 없는 노드 b로 먼저 옮겨 간 짝을 저장소에 바로 둔다.
    let mut db: Vm = Resource::new(
        "db",
        serde_json::from_value(vm_request("db")["spec"].clone()).unwrap(),
    );
    db.spec.node = Some(b);
    db.spec.power = PowerState::Running;
    env.cluster.create(&db).await.unwrap();
    add_rule(&env, "together", RuleKind::Affinity, &["web", "db"], &[]).await;

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(
        task["status"]["error"],
        "1 VM(s) were not moved: web (no node with capacity)"
    );
    assert_eq!(migrations(&env), []);
}

/// hard 규칙 때문에 받을 노드가 없으면 그 규칙을 이유로 남긴다.
#[tokio::test]
async fn drain_reports_the_rules_that_leave_no_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    running_vm(&env, &admin, "web", "nas", true).await;
    add_node(&env, "node2", |_| {}).await;
    add_rule(
        &env,
        "never",
        RuleKind::NodeAntiAffinity,
        &["web"],
        &["node2"],
    )
    .await;

    let (status, task) = drain(&admin, "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(
        task["status"]["error"],
        "1 VM(s) were not moved: web (placement rule never)"
    );
    assert_eq!(migrations(&env), []);
}
