//! 클러스터 사이 옮기기의 받는 쪽 예약과 원본 쪽 미리 보기(계획 90-5): `POST /fleet/incoming`(미리 보기·예약·검사 오류
//! 코드·진행 중 상한·권한·섞인 판), 예약의 기록(VM `incoming`·볼륨 `incoming`), 상태·늘리기·확정·되돌리기(멱등·
//! 다툼), 임대가 지난 예약을 리더 정리가 되돌림, 붙잡기(reconciler가 켜지 않음·API 동작 409 `vm_busy`), 원본 쪽
//! `POST /vms/{key}/fleet-migrate?dry_run=true`(원격 기능 409 `remote_upgrading`·원격 막힘 409 `remote_rejected`), 쓰는
//! 원격 지우기 409 `remote_in_use`.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Env, FakeStorage, TlsServer, WAIT, mark_pool_ready, vm_request};
use orbivisor_api::{ClusterJanitor, ClusterJanitorConfig};
use orbivisor_driver::{Hypervisor as _, RuntimeStatus};
use orbivisor_types::cpu::NodeCpu;
use orbivisor_types::fleet_move::{FleetMove, FleetMoveState};
use orbivisor_types::node::{FLEET_MIGRATE, NodeSpec, TRUST_PLACEMENT};
use orbivisor_types::storage::VolumeSpec;
use orbivisor_types::vm::{VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

fn code(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

/// 노드가 알린 CPU(라이브 예약의 QEMU·가속기 비교)
async fn set_cpu(env: &Env) {
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.status.cpu = Some(NodeCpu {
        catalog: String::new(),
        qemu: orbivisor_driver::mock::MOCK_QEMU_VERSION.into(),
        accel: "tcg".into(),
        vendor: None,
        model_id: None,
        probed_at: 1,
        error: None,
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &n.status)
        .await
        .unwrap();
}

/// 이 노드가 `fleet-migrate`를 알리는지 바꾼다(섞인 판 시험)
async fn set_feature(env: &Env, on: bool) {
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.status.features.retain(|f| f != FLEET_MIGRATE);
    if on {
        n.status.features.push(FLEET_MIGRATE.into());
    }
    env.cluster
        .update_status::<NodeSpec>(env.node, &n.status)
        .await
        .unwrap();
}

async fn target() -> Env {
    // 라이브 예약은 대상 노드의 받기를 부른다(계획 90-7).
    let env = common::fleet_target(Arc::new(FakeStorage::default())).await;
    set_cpu(&env).await;
    env
}

/// 예약 요청 본문(디스크 없음). `live`면 실행 중 VM의 CPU를 싣는다.
fn incoming(name: &str, vm: Uuid, task: Uuid, live: bool) -> Value {
    let mut spec = vm_request(name)["spec"].clone();
    spec["power"] = json!("running");
    let mut body = json!({
        "protocol": 1,
        "from": {
            "cluster": "src", "cluster_id": Uuid::now_v7(), "ca_fingerprint": "sha256:00",
            "vm": vm, "task": task, "user": "admin"
        },
        "vm": { "id": vm, "name": name, "spec": spec, "labels": {} },
    });
    if live {
        body["cpu_resolved"] = json!({ "model": "host" });
        common::add_running_hardware(&mut body);
        body["source_cpu"] = json!({ "qemu": orbivisor_driver::mock::MOCK_QEMU_VERSION, "accel": "tcg", "catalog": "" });
    }
    body
}

fn mac(body: &mut Value, mac: &str) {
    body["vm"]["spec"]["nics"][0]["mac"] = json!(mac);
    if body.get("hardware").is_some() {
        common::add_running_hardware(body);
    }
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 미리 보기는 아무것도 쓰지 않는다. 예약은 VM 기록(`incoming`·대상 노드)과 볼륨 기록(`incoming`, 복사 모드는 pending)을
/// 만들고 표·임대를 돌려준다. 같은 id·이름·MAC은 409. 되돌리면 기록이 사라지고 다시 되돌려도 200(`absent`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reservations_preview_record_conflict_and_abort() {
    let env = target().await;
    let admin = env.admin().await;
    let dir = env.dir.path().join("pool-b");
    let (status, pool) = admin
        .post(
            "/storage-pools",
            json!({ "name": "fast", "spec": { "backend": { "kind": "dir", "path": dir } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{pool}");
    mark_pool_ready(&env.cluster, env.node, "fast").await;

    let (vm, task, disk) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let mut body = incoming("web", vm, task, true);
    mac(&mut body, "52:54:00:aa:00:01");
    body["vm"]["spec"]["disks"] = json!([{ "volume": "web-root", "bus": "virtio-blk" }]);
    body["disks"] = json!([{
        "volume": disk, "name": "web-root", "size_bytes": 1u64 << 30, "format": "qcow2",
        "target_pool": "old"
    }]);
    common::add_running_hardware(&mut body);
    body["pools"] = Value::Null;
    body.as_object_mut().unwrap().remove("pools");
    // 맵이 없는 풀 이름 그대로면 409 pool_not_found
    code(
        &admin
            .post("/fleet/incoming?dry_run=true", body.clone())
            .await,
        StatusCode::CONFLICT,
        "pool_not_found",
    );
    body["disks"][0]["target_pool"] = json!("fast");
    let (status, preview) = admin
        .post("/fleet/incoming?dry_run=true", body.clone())
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["target_node"], env.node.to_string());
    assert_eq!(preview["disks"][0]["mode"], "copy");
    assert_eq!(preview["disks"][0]["format"], "qcow2");
    assert_eq!(preview["nics"][0]["l2"], "same");
    assert!(env.cluster.get::<VmSpec>(vm).unwrap().is_none());
    assert!(env.cluster.get::<VolumeSpec>(disk).unwrap().is_none());

    let (status, reserved) = admin.post("/fleet/incoming", body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{reserved}");
    assert!(reserved["ticket"].as_str().unwrap().starts_with("v1."));
    assert_eq!(reserved["lease_secs"], 120);
    assert_eq!(reserved["target_node"], env.node.to_string());
    let rec = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    assert_eq!(rec.status.phase, VmPhase::Incoming);
    assert_eq!(rec.status.node, Some(env.node));
    let inc = rec.status.incoming.clone().unwrap();
    assert_eq!(inc.from.task, task);
    assert_eq!(
        rec.spec.nics[0].mac.unwrap().to_string(),
        "52:54:00:aa:00:01"
    );
    let vol = env.cluster.get::<VolumeSpec>(disk).unwrap().unwrap();
    assert!(vol.status.incoming);
    assert_eq!(vol.spec.pool, "fast");

    let (status, got) = admin.get(&format!("/fleet/incoming/{vm}")).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["phase"], "ready");
    assert_eq!(got["task"], task.to_string());

    // 같은 id·같은 이름·같은 MAC
    code(
        &admin.post("/fleet/incoming", body.clone()).await,
        StatusCode::CONFLICT,
        "vm_exists",
    );
    let mut other = incoming("web", Uuid::now_v7(), Uuid::now_v7(), true);
    code(
        &admin
            .post("/fleet/incoming?dry_run=true", other.clone())
            .await,
        StatusCode::CONFLICT,
        "name_conflict",
    );
    other["vm"]["name"] = json!("web2");
    mac(&mut other, "52:54:00:aa:00:01");
    code(
        &admin.post("/fleet/incoming?dry_run=true", other).await,
        StatusCode::CONFLICT,
        "mac_conflict",
    );

    // 다른 Task로 되돌리기는 막힘, 그 Task로 되돌리면 기록이 사라짐
    code(
        &admin
            .post(
                &format!("/fleet/incoming/{vm}/abort"),
                json!({ "task": Uuid::now_v7() }),
            )
            .await,
        StatusCode::CONFLICT,
        "incoming_aborted",
    );
    let (status, got) = admin
        .post(
            &format!("/fleet/incoming/{vm}/abort"),
            json!({ "task": task }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["phase"], "absent");
    assert!(env.cluster.get::<VmSpec>(vm).unwrap().is_none());
    assert!(env.cluster.get::<VolumeSpec>(disk).unwrap().is_none());
    let (status, got) = admin
        .post(
            &format!("/fleet/incoming/{vm}/abort"),
            json!({ "task": task }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["phase"], "absent");
    let (_, got) = admin.get(&format!("/fleet/incoming/{vm}")).await;
    assert_eq!(got["phase"], "absent");
}

/// 확정은 revision 확인 쓰기 하나로 VM을 이 클러스터 것으로 만들고(멱등), 확정 뒤 되돌리기는 409 `incoming_committed`.
/// 늘리기는 임대를 민다. 확정 전에는 붙잡힌다: reconciler가 켜지 않고 API 동작은 409 `vm_busy`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reservations_hold_renew_and_commit_once() {
    let env = target().await;
    let admin = env.admin().await;
    let (vm, task) = (Uuid::now_v7(), Uuid::now_v7());
    let (status, body) = admin
        .post("/fleet/incoming", incoming("db", vm, task, true))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // 붙잡기: 원하는 상태가 running이어도 켜지 않는다 — 도는 것은 받기만 하는 QEMU(통로 소켓에서 듣는다)뿐이다.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let receiving = env.hv.inspect(vm).await.unwrap().map(|s| s.status);
    assert_ne!(receiving, Some(RuntimeStatus::Running));
    assert!(env.hv.incoming_listen(vm).is_some());
    assert_eq!(
        env.cluster.get::<VmSpec>(vm).unwrap().unwrap().status.phase,
        VmPhase::Incoming
    );
    code(
        &admin.delete(&format!("/vms/{vm}")).await,
        StatusCode::CONFLICT,
        "vm_busy",
    );
    code(
        &admin
            .post(&format!("/vms/{vm}/actions/stop"), Value::Null)
            .await,
        StatusCode::CONFLICT,
        "vm_busy",
    );

    let before = env
        .cluster
        .get::<VmSpec>(vm)
        .unwrap()
        .unwrap()
        .status
        .incoming
        .unwrap()
        .lease_until;
    let (status, got) = admin
        .post(
            &format!("/fleet/incoming/{vm}/renew"),
            json!({ "task": task }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert!(got["lease_until"].as_u64().unwrap() >= before);
    let (status, got) = admin
        .post(
            &format!("/fleet/incoming/{vm}/wait"),
            json!({ "task": task }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");

    // 다른 Task는 확정하지 못한다.
    let other = admin
        .post(
            &format!("/fleet/incoming/{vm}/commit"),
            json!({ "task": Uuid::now_v7() }),
        )
        .await;
    assert_eq!(other.0, StatusCode::CONFLICT, "{}", other.1);
    let (status, got) = admin
        .post(
            &format!("/fleet/incoming/{vm}/commit"),
            json!({ "task": task }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["phase"], "committed");
    let rec = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    assert!(rec.status.incoming.is_none());
    assert_ne!(rec.status.phase, VmPhase::Incoming);
    // 멱등
    let (status, got) = admin
        .post(
            &format!("/fleet/incoming/{vm}/commit"),
            json!({ "task": task }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    code(
        &admin
            .post(
                &format!("/fleet/incoming/{vm}/abort"),
                json!({ "task": task }),
            )
            .await,
        StatusCode::CONFLICT,
        "incoming_committed",
    );
    // 확정 뒤에는 이 클러스터의 VM: reconciler가 받은 QEMU를 이어 돌린다.
    let deadline = Instant::now() + WAIT;
    while env.hv.inspect(vm).await.unwrap().map(|s| s.status) != Some(RuntimeStatus::Running) {
        assert!(
            Instant::now() < deadline,
            "the committed VM did not start: {:?} {:?}",
            env.hv.inspect(vm).await,
            env.cluster.get::<VmSpec>(vm).unwrap().unwrap().status
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 임대가 지난 예약은 리더 정리가 `aborting`으로 쓴 뒤 기록을 지운다(IPAM·이름이 풀림). 늘리기는 409 `lease_expired`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_leases_are_rolled_back_by_the_janitor() {
    let env = target().await;
    let admin = env.admin().await;
    let (vm, task) = (Uuid::now_v7(), Uuid::now_v7());
    let (status, body) = admin
        .post("/fleet/incoming", incoming("old", vm, task, false))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut rec = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    // 꺼진 채 옮기기 예약은 꺼진 VM으로 기록한다.
    assert_eq!(rec.spec.power, orbivisor_types::vm::PowerState::Stopped);
    rec.status.incoming.as_mut().unwrap().lease_until = 1;
    env.cluster
        .update_status::<VmSpec>(vm, &rec.status)
        .await
        .unwrap();
    code(
        &admin
            .post(
                &format!("/fleet/incoming/{vm}/renew"),
                json!({ "task": task }),
            )
            .await,
        StatusCode::CONFLICT,
        "lease_expired",
    );
    code(
        &admin
            .post(
                &format!("/fleet/incoming/{vm}/commit"),
                json!({ "task": task }),
            )
            .await,
        StatusCode::CONFLICT,
        "lease_expired",
    );
    let janitor = ClusterJanitor::spawn(
        env.state.clone(),
        ClusterJanitorConfig {
            tick: Duration::from_millis(50),
            ..ClusterJanitorConfig::default()
        },
    );
    let cluster = env.cluster.clone();
    until("the expired reservation to go", || {
        cluster.get::<VmSpec>(vm).unwrap().is_none()
    })
    .await;
    janitor.shutdown().await;
    // 이름이 풀렸다.
    let (status, body) = admin
        .post(
            "/fleet/incoming?dry_run=true",
            incoming("old", Uuid::now_v7(), Uuid::now_v7(), false),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// 검사 오류 코드: 섞인 판 409 `cluster_upgrading`, 규약 판 409, 없는 네트워크 409 `network_not_found`, CPU(가속기·QEMU)
/// 409, `vm.fleet_move` 없는 토큰 403, 진행 중 8개면 409 `fleet_busy`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reservation_checks_refuse_with_codes() {
    let env = target().await;
    let admin = env.admin().await;
    let fresh = |name: &str| incoming(name, Uuid::now_v7(), Uuid::now_v7(), true);

    let mut body = fresh("a");
    body["protocol"] = json!(2);
    code(
        &admin.post("/fleet/incoming?dry_run=true", body).await,
        StatusCode::CONFLICT,
        "fleet_protocol_unsupported",
    );
    let mut body = fresh("a");
    body["vm"]["spec"]["nics"][0]["network"] = json!("prod");
    code(
        &admin
            .post("/fleet/incoming?dry_run=true", body.clone())
            .await,
        StatusCode::CONFLICT,
        "network_not_found",
    );
    // 맵으로 user에 이으면 통과
    body["networks"] = json!({ "prod": "user" });
    let (status, got) = admin.post("/fleet/incoming?dry_run=true", body).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let mut body = fresh("a");
    body["source_cpu"]["accel"] = json!("kvm");
    code(
        &admin.post("/fleet/incoming?dry_run=true", body).await,
        StatusCode::CONFLICT,
        "migration_unsupported",
    );
    let mut body = fresh("a");
    body["source_cpu"]["qemu"] = json!("8.2.0");
    code(
        &admin.post("/fleet/incoming?dry_run=true", body).await,
        StatusCode::CONFLICT,
        "migration_incompatible",
    );
    // 신뢰된 노드를 요구하는 VM(계획 205)은 호스트 신뢰가 꺼진 클러스터가 받지 않는다.
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.status.features.push(TRUST_PLACEMENT.into());
    (env.cluster)
        .update_status::<NodeSpec>(env.node, &n.status)
        .await
        .unwrap();
    let mut body = fresh("a");
    body["vm"]["spec"]["placement"] = json!({ "trusted_host": true });
    code(
        &admin.post("/fleet/incoming?dry_run=true", body).await,
        StatusCode::CONFLICT,
        "host_trust_off",
    );
    let operator = env.user("op", "operator").await;
    let got = operator
        .post("/fleet/incoming?dry_run=true", fresh("a"))
        .await;
    assert_eq!(got.0, StatusCode::FORBIDDEN, "{}", got.1);

    for i in 0..8 {
        let (status, got) = admin.post("/fleet/incoming", fresh(&format!("m{i}"))).await;
        assert_eq!(status, StatusCode::CREATED, "{got}");
    }
    code(
        &admin
            .post("/fleet/incoming?dry_run=true", fresh("m9"))
            .await,
        StatusCode::CONFLICT,
        "fleet_busy",
    );

    set_feature(&env, false).await;
    code(
        &admin.post("/fleet/incoming?dry_run=true", fresh("a")).await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
}

struct Pair {
    local: Env,
    remote: Env,
    _server: TlsServer,
}

/// 원본 클러스터(실행 중 VM `web`, 원격 `b` 등록)와 대상 클러스터
async fn pair() -> Pair {
    let local = Env::start().await;
    set_cpu(&local).await;
    let remote = target().await;
    let server = remote.serve_tls().await;
    let token = remote.admin().await.token.unwrap();
    let admin = local.admin().await;
    let (status, body) = admin
        .post(
            "/remotes",
            json!({
                "name": "b", "url": server.url, "ca_fingerprint": remote.ca_fingerprint(),
                "token": token
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut req = vm_request("web");
    req["spec"]["power"] = json!("running");
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let id: Uuid = serde_json::from_value(vm["id"].clone()).unwrap();
    let cluster = local.cluster.clone();
    until("the source VM to run", || {
        cluster
            .get::<VmSpec>(id)
            .unwrap()
            .is_some_and(|v| v.status.phase == VmPhase::Running)
    })
    .await;
    Pair {
        local,
        remote,
        _server: server,
    }
}

/// 원본 쪽 미리 보기: 대상의 미리 보기를 그대로(대상 노드·NIC), 대상이 막으면 409 `remote_rejected{code}`, 대상이 기능을
/// 모르면 409 `remote_upgrading`. 옮기기가 쓰는 원격은 지우지 못한다(409 `remote_in_use`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn source_preview_asks_the_remote_and_maps_its_refusals() {
    let p = pair().await;
    let admin = p.local.admin().await;
    let (status, preview) = admin
        .post(
            "/vms/web/fleet-migrate?dry_run=true",
            json!({ "remote": "b" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["target_node"], p.remote.node.to_string());
    assert_eq!(preview["nics"][0]["network"], "user");
    // 미리 보기는 대상에 아무것도 쓰지 않는다.
    assert!(
        p.remote
            .cluster
            .get_by_name::<VmSpec>("web")
            .unwrap()
            .is_none()
    );

    // 대상에 같은 이름이 있으면 대상의 코드를 실어 409 remote_rejected
    let remote_admin = p.remote.admin().await;
    let (status, body) = remote_admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let got = admin
        .post(
            "/vms/web/fleet-migrate?dry_run=true",
            json!({ "remote": "b" }),
        )
        .await;
    code(&got, StatusCode::CONFLICT, "remote_rejected");
    assert_eq!(got.1["details"]["code"], "name_conflict", "{}", got.1);
    // 이름을 바꾸면 통과
    let (status, body) = admin
        .post(
            "/vms/web/fleet-migrate?dry_run=true",
            json!({ "remote": "b", "name": "web-b" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // 원본 쪽 권한: operator에는 vm.fleet_move가 없다.
    let operator = p.local.user("op", "operator").await;
    let got = operator
        .post(
            "/vms/web/fleet-migrate?dry_run=true",
            json!({ "remote": "b" }),
        )
        .await;
    assert_eq!(got.0, StatusCode::FORBIDDEN, "{}", got.1);

    set_feature(&p.remote, false).await;
    let got = admin
        .post(
            "/vms/web/fleet-migrate?dry_run=true",
            json!({ "remote": "b", "name": "web-b" }),
        )
        .await;
    code(&got, StatusCode::CONFLICT, "remote_upgrading");
    assert_eq!(got.1["details"]["feature"], FLEET_MIGRATE);

    // 옮기는 중인 VM(보내는 쪽 표시)이 쓰는 원격은 지우지 못하고, 그 VM은 붙잡힌다.
    let mut vm = p
        .local
        .cluster
        .get_by_name::<VmSpec>("web")
        .unwrap()
        .unwrap();
    vm.status.fleet_move = Some(FleetMove {
        remote: "b".into(),
        cluster: "b".into(),
        task: Uuid::now_v7(),
        state: FleetMoveState::Copying,
        target_node: None,
        started_at: 1,
    });
    p.local
        .cluster
        .update_status::<VmSpec>(vm.id, &vm.status)
        .await
        .unwrap();
    code(
        &admin.delete("/remotes/b").await,
        StatusCode::CONFLICT,
        "remote_in_use",
    );
    code(
        &admin.post("/vms/web/actions/stop", Value::Null).await,
        StatusCode::CONFLICT,
        "vm_busy",
    );
    set_feature(&p.local, false).await;
    code(
        &admin
            .post(
                "/vms/web/fleet-migrate?dry_run=true",
                json!({ "remote": "b" }),
            )
            .await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
}

/// 원본 쪽 검사: 스냅샷이 있는 VM은 409 `migration_unsupported`, 꺼진 VM은 409 `vm_not_running`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn source_checks_refuse_snapshots_and_stopped_vms() {
    let p = pair().await;
    let admin = p.local.admin().await;
    let vm = p
        .local
        .cluster
        .get_by_name::<VmSpec>("web")
        .unwrap()
        .unwrap();
    let snap = orbivisor_types::resource::Resource::new(
        format!("{}-s1", vm.id),
        orbivisor_types::snapshot::SnapshotSpec {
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
    p.local.cluster.create(&snap).await.unwrap();
    code(
        &admin
            .post(
                "/vms/web/fleet-migrate?dry_run=true",
                json!({ "remote": "b" }),
            )
            .await,
        StatusCode::CONFLICT,
        "migration_unsupported",
    );
    let (status, body) = admin.post("/vms", vm_request("idle")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    code(
        &admin
            .post(
                "/vms/idle/fleet-migrate?dry_run=true",
                json!({ "remote": "b" }),
            )
            .await,
        StatusCode::CONFLICT,
        "vm_not_running",
    );
}

/// 계획 91-4 §9.3: 대상 풀이 원본과 같은 공유 VG(VG UUID)를 보면 — sanlock 정체가 같고 서로 등록했고 host_id가 겹치지
/// 않으면 같은 저장소(복사 0·형식 그대로), host_id가 겹치면 409 `lock_host_conflict`, dlm·원본 host_id 없음·등록 안 함은
/// 409 `same_volume_group`(복사가 같은 이름 LV에 부딪치기 전에). 다른 VG면 그대로 복사.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_lvm_reservations_hand_over_or_refuse_clearly() {
    use orbivisor_types::node::{PoolState, SharedVgState};
    let env = target().await;
    let admin = env.admin().await;
    let (status, pool) = admin
        .post(
            "/storage-pools",
            json!({ "name": "san", "spec": { "backend": { "kind": "lvm-shared", "vg": "san" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{pool}");
    let uuid = "Xk3pQ2-aB1c-dE2f-gH3i-jK4l-mN5o-pQ6r7s";
    let set_lock = |lock: &'static str| {
        let cluster = env.cluster.clone();
        let node = env.node;
        async move {
            let state = PoolState {
                ready: true,
                total_bytes: 1 << 40,
                available_bytes: 1 << 40,
                shared_vg: Some(SharedVgState {
                    uuid: uuid.into(),
                    lock_type: lock.into(),
                    host_id: Some(3),
                }),
                ..Default::default()
            };
            common::set_pool_state(&cluster, node, "san", state).await;
        }
    };
    set_lock("sanlock").await;
    let body = |identity: Option<&str>, vg: &str, hosts: Option<Vec<u16>>| {
        let vm = Uuid::now_v7();
        let mut b = incoming("web", vm, Uuid::now_v7(), false);
        b["vm"]["spec"]["disks"] = json!([{ "volume": "web-root", "bus": "virtio-blk" }]);
        let mut disk = json!({
            "volume": Uuid::now_v7(), "name": "web-root", "size_bytes": 1u64 << 30, "format": "qcow2",
            "target_pool": "san", "volume_group_uuid": vg
        });
        if let Some(i) = identity {
            disk["pool_identity"] = json!(i);
        }
        if let Some(h) = hosts {
            disk["lock_host_ids"] = json!(h);
        }
        b["disks"] = json!([disk]);
        b
    };
    let identity = format!("lvm-shared://{uuid}");
    let preview = |b: Value| {
        let admin = &admin;
        async move { admin.post("/fleet/incoming?dry_run=true", b).await }
    };

    // 등록하지 않은 원본 → same_volume_group
    let got = preview(body(Some(&identity), uuid, Some(vec![1, 2]))).await;
    code(&got, StatusCode::CONFLICT, "same_volume_group");
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("register the source cluster"),
        "{}",
        got.1
    );

    // 원본을 원격으로 등록(같은 CA 지문)
    let remote = orbivisor_types::resource::Resource::new(
        "a",
        orbivisor_types::remote::RemoteSpec {
            url: "https://127.0.0.1:1".into(),
            ca_fingerprint: "sha256:00".into(),
            token: "t".into(),
            ca_pem: String::new(),
            cluster_identity: None,
            next_ca_fingerprint: None,
        },
    );
    env.cluster.create(&remote).await.unwrap();

    let (status, got) = preview(body(Some(&identity), uuid, Some(vec![1, 2]))).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["disks"][0]["mode"], "shared", "{got}");
    assert_eq!(got["disks"][0]["bytes"], 0, "{got}");
    assert_eq!(got["disks"][0]["format"], "qcow2", "{got}");

    // host_id 겹침
    let got = preview(body(Some(&identity), uuid, Some(vec![3]))).await;
    code(&got, StatusCode::CONFLICT, "lock_host_conflict");
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("host_id 3 is used"),
        "{}",
        got.1
    );
    // 옛 원본(host_id 없음)
    let got = preview(body(Some(&identity), uuid, None)).await;
    code(&got, StatusCode::CONFLICT, "same_volume_group");
    // 다른 VG → 복사
    let (status, got) = preview(body(None, "Other-VG", Some(vec![1]))).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["disks"][0]["mode"], "copy", "{got}");

    // dlm: 정체가 없어도 같은 VG면 막는다
    set_lock("dlm").await;
    let got = preview(body(None, uuid, Some(vec![1]))).await;
    code(&got, StatusCode::CONFLICT, "same_volume_group");
    assert!(
        got.1["message"].as_str().unwrap().contains("only sanlock"),
        "{}",
        got.1
    );
}

/// 예약 본문의 평문 cloud-init 비밀번호도 VM 만들기처럼 crypt 해시로 저장한다(Q-546).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reservations_store_the_password_hashed() {
    let env = target().await;
    let admin = env.admin().await;
    let (vm, task) = (Uuid::now_v7(), Uuid::now_v7());
    let mut body = incoming("db", vm, task, false);
    body["vm"]["spec"]["cloud_init"] = json!({ "user": "demo", "password": "plain-secret" });
    let (status, got) = admin.post("/fleet/incoming", body).await;
    assert_eq!(status, StatusCode::CREATED, "{got}");
    let stored = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    let password = stored.spec.cloud_init.unwrap().password.unwrap();
    assert!(password.starts_with("$6$"), "{password}");
}
