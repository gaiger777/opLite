//! 클러스터 사이 연속 복제(계획 196 2부): 계획과 복제 맞추기(`ReplicaKeeper`), 복제 볼륨 보호, 시점을 잃는 계획 수정·삭제의
//! 확인, 섞인 버전.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Client, Env, FakeStorage, WAIT, mark_pool_ready, vm_request};
use orbivisor_api::{DrProtection, DrProtectionConfig, ReplicaKeeper, ReplicaKeeperConfig};
use orbivisor_types::dr::replica::{ReplicaDisk, ReplicaPoint, VmReplica, VmReplicaSpec};
use orbivisor_types::node::{DR_REPLICATION, NodeSpec, NodeStatus};
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{Volume, VolumePhase, VolumeSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const MIB: u64 = 1 << 20;

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

/// 공유 풀 `shared`와 로컬 풀 `local`, 닿지 않는 원격 `prod`
async fn setup() -> (Env, Client, Arc<FakeStorage>) {
    let mut env = Env::start().await;
    env.stop_runner().await;
    let storage = Arc::new(FakeStorage::default());
    env.start_runner_with(storage.clone()).await;
    let admin = env.admin().await;
    for (name, shared) in [("shared", true), ("local", false)] {
        let path = env.dir.path().join(name);
        let (status, body) = admin
            .post(
                "/storage-pools",
                json!({ "name": name, "spec": { "backend": { "kind": "dir", "path": path }, "shared": shared } }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        mark_pool_ready(&env.cluster, env.node, name).await;
    }
    let remote = Resource::new(
        "prod",
        RemoteSpec {
            url: "https://127.0.0.1:9".into(),
            ca_fingerprint: format!("sha256:{}", "0".repeat(64)),
            token: "opl_x".into(),
            ca_pem: String::new(),
            cluster_identity: None,
            next_ca_fingerprint: None,
        },
    );
    env.cluster.create(&remote).await.unwrap();
    (env, admin, storage)
}

fn keeper(env: &Env) -> ReplicaKeeper {
    ReplicaKeeper::spawn(
        env.state.clone(),
        ReplicaKeeperConfig {
            tick: Duration::from_millis(20),
            offline_grace: Duration::from_millis(200),
        },
    )
}

/// 공유 풀에 `web01`·`web02`를 1분마다 복제하는 계획의 스펙
fn plan() -> Value {
    json!({
        "source": "prod",
        "pool": "shared",
        "rpo_target_secs": 300,
        "replication": { "interval_secs": 60 },
        "groups": [{ "name": "web", "vms": [{ "vm": "web01" }, { "vm": "web02" }] }]
    })
}

async fn create(admin: &Client, name: &str, spec: Value) {
    let (status, body) = admin
        .post("/dr-plans", json!({ "name": name, "spec": spec }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn replicas(env: &Env) -> Vec<VmReplica> {
    let mut all = env.cluster.list::<VmReplicaSpec>().unwrap().1;
    all.sort_by(|a, b| a.spec.vm.cmp(&b.spec.vm));
    all
}

/// `ok`가 참이 될 때까지 기다려 그때의 복제를 돌려준다.
async fn wait(env: &Env, what: &str, ok: impl Fn(&[VmReplica]) -> bool) -> Vec<VmReplica> {
    let until = tokio::time::Instant::now() + WAIT;
    loop {
        let all = replicas(env);
        if ok(&all) {
            return all;
        }
        assert!(tokio::time::Instant::now() < until, "{what}: {all:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 맞추기가 몇 번 도는 동안
async fn a_few_ticks() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

async fn add_node(env: &Env, name: &str, pools: &[&str]) -> Uuid {
    let this = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    let mut node: Resource<NodeSpec, NodeStatus> = Resource::new(name, this.spec);
    node.status.online = true;
    node.status.features = this.status.features;
    env.cluster.create(&node).await.unwrap();
    for pool in pools {
        mark_pool_ready(&env.cluster, node.id, pool).await;
    }
    node.id
}

async fn set_online(env: &Env, node: Uuid, online: bool) {
    let mut status = env.cluster.get::<NodeSpec>(node).unwrap().unwrap().status;
    status.online = online;
    env.cluster
        .update_status::<NodeSpec>(node, &status)
        .await
        .unwrap();
}

/// 에이전트가 첫 시점까지 만든 것처럼 머리 볼륨과 시점을 넣는다.
async fn seed(env: &Env, storage: &FakeStorage, replica: &VmReplica) -> Volume {
    let spec = json!({
        "pool": replica.spec.pool, "size_bytes": 4 * MIB, "format": "qcow2", "replica_of": replica.id
    });
    let mut volume: Volume = Resource::new(
        format!("{}-disk0", replica.name),
        serde_json::from_value(spec).unwrap(),
    );
    volume.status.node = Some(replica.spec.node);
    volume.status.phase = VolumePhase::Ready;
    storage.place(volume.id, volume.spec.size_bytes);
    // 회차처럼 복제에 먼저 적는다. 적히지 않은 볼륨은 리더가 치운다.
    let mut spec = replica.spec.clone();
    spec.volumes = vec![ReplicaDisk {
        source: Some(Uuid::now_v7()),
        volume: volume.id,
    }];
    env.cluster
        .update_spec(replica.id, None, Default::default(), &spec)
        .await
        .unwrap();
    env.cluster.create(&volume).await.unwrap();
    env.cluster
        .update_status::<VolumeSpec>(volume.id, &volume.status)
        .await
        .unwrap();
    let mut status = replica.status.clone();
    status.source_ca = Some(format!("sha256:{}", "0".repeat(64)));
    status
        .settings
        .insert("a".into(), vm_request("web01")["spec"].clone());
    status.points = vec![ReplicaPoint {
        id: Uuid::now_v7(),
        at: 1_798_000_000,
        consistency: None,
        source_stopped: false,
        changed_bytes: 1,
        settings: "a".into(),
        suspicious: false,
        keep_until: None,
    }];
    env.cluster
        .update_status::<VmReplicaSpec>(replica.id, &status)
        .await
        .unwrap();
    volume
}

#[tokio::test]
async fn replicas_follow_the_plan() {
    let (env, admin, _) = setup().await;
    let keeper = keeper(&env);
    let mut spec = plan();
    spec["groups"][0]["vms"][1]["replicate"] = json!(false);
    create(&admin, "web-tier", spec.clone()).await;
    let made = wait(&env, "one replica", |r| r.len() == 1).await;
    assert_eq!(
        (made[0].spec.vm.as_str(), made[0].spec.pool.as_str()),
        ("web01", "shared")
    );
    assert_eq!(made[0].spec.node, env.node);
    assert!(made[0].name.starts_with("web01-"), "{}", made[0].name);

    // 더하면 생기고, 시점이 없는 것은 빼면 곧 없어진다. 풀을 바꾸면 새 풀에 다시 만든다.
    create(
        &admin,
        "db-tier",
        json!({
            "source": "prod", "pool": "shared", "rpo_target_secs": 300, "replication": {},
            "groups": [{ "name": "db", "vms": [{ "vm": "db01" }] }]
        }),
    )
    .await;
    spec["groups"][0]["vms"] = json!([{ "vm": "web02", "pool": "local" }, { "vm": "web03" }]);
    let (status, body) = admin
        .put("/dr-plans/web-tier", json!({ "spec": spec }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let names = |r: &[VmReplica]| -> Vec<(String, String)> {
        r.iter()
            .map(|r| (r.spec.vm.clone(), r.spec.pool.clone()))
            .collect()
    };
    let want = [("db01", "shared"), ("web02", "local"), ("web03", "shared")]
        .map(|(vm, pool)| (vm.to_string(), pool.to_string()));
    wait(&env, "the new plan", |r| names(r) == want).await;

    // 복제를 끄거나 계획을 지우면 모두 없어진다.
    spec.as_object_mut().unwrap().remove("replication");
    let (status, body) = admin
        .put("/dr-plans/web-tier", json!({ "spec": spec }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        admin.delete("/dr-plans/db-tier").await.0,
        StatusCode::NO_CONTENT
    );
    wait(&env, "no replicas", |r| r.is_empty()).await;
    keeper.shutdown().await;
}

#[tokio::test]
async fn a_shared_pool_replica_moves_off_a_dead_node() {
    let (env, admin, _) = setup().await;
    // 일을 나눈다: 복제 넷이면 노드마다 둘
    let node2 = add_node(&env, "node2", &["shared"]).await;
    let keeper = keeper(&env);
    let mut spec = plan();
    spec["groups"][0]["vms"] = json!(["a", "b", "c", "d"].map(|vm| json!({ "vm": vm })));
    create(&admin, "web-tier", spec).await;
    let all = wait(&env, "four replicas", |r| r.len() == 4).await;
    let on = |all: &[VmReplica], node| all.iter().filter(|r| r.spec.node == node).count();
    assert_eq!((on(&all, env.node), on(&all, node2)), (2, 2));

    // 잠깐 꺼진 것으로는 옮기지 않는다.
    set_online(&env, node2, false).await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    set_online(&env, node2, true).await;
    a_few_ticks().await;
    assert_eq!(on(&replicas(&env), node2), 2);

    set_online(&env, node2, false).await;
    let moved = wait(&env, "all on the live node", |r| on(r, env.node) == 4).await;
    assert!(moved.iter().all(|r| r.status.error.is_none()));
    keeper.shutdown().await;
}

#[tokio::test]
async fn a_local_pool_replica_stays_and_says_why() {
    let (env, admin, storage) = setup().await;
    let node2 = add_node(&env, "node2", &["local"]).await;
    let keeper = keeper(&env);
    let mut spec = plan();
    spec["pool"] = json!("local");
    // 되살릴 노드를 정했으면 거기에 둔다.
    spec["groups"][0]["vms"] = json!([{ "vm": "web01", "node": "node2" }]);
    create(&admin, "web-tier", spec).await;
    let made = wait(&env, "one replica", |r| r.len() == 1).await;
    assert_eq!(made[0].spec.node, node2);
    seed(&env, &storage, &made[0]).await;

    set_online(&env, node2, false).await;
    let error = |r: &[VmReplica]| r[0].status.error.clone().unwrap_or_default();
    let stuck = wait(&env, "a reason", |r| error(r).contains("node2")).await;
    assert_eq!(stuck[0].spec.node, node2);
    set_online(&env, node2, true).await;
    wait(&env, "no reason", |r| r[0].status.error.is_none()).await;

    // 노드를 클러스터에서 빼면 그 노드의 자료도 없으므로 다른 노드에서 처음부터 다시 한다.
    spec = plan();
    spec["pool"] = json!("local");
    spec["groups"][0]["vms"] = json!([{ "vm": "web01" }]);
    let (status, body) = admin
        .put("/dr-plans/web-tier", json!({ "spec": spec }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    env.cluster.delete::<NodeSpec>(node2, None).await.unwrap();
    let again = wait(&env, "a new replica", |r| {
        r.len() == 1 && r[0].spec.node == env.node
    })
    .await;
    assert_ne!(again[0].id, made[0].id);
    assert!(again[0].status.points.is_empty());
    keeper.shutdown().await;
}

/// 목록과 watch는 복제를 보이되 시점의 VM 설정(운영 쪽 cloud-init 등)은 싣지 않는다.
#[tokio::test]
async fn the_settings_of_points_stay_on_the_server() {
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
    let (env, admin, storage) = setup().await;
    let keeper = keeper(&env);
    let mut spec = plan();
    spec["groups"][0]["vms"] = json!([{ "vm": "web01" }]);
    create(&admin, "web-tier", spec).await;
    let made = wait(&env, "one replica", |r| r.len() == 1).await;
    let since = admin.get("/vms").await.1["revision"].as_u64().unwrap();
    let url = admin.base.replace("http://", "ws://");
    let url = format!("{url}/api/v1/watch?kinds=vm-replica&since={since}");
    let mut req = url.into_client_request().unwrap();
    let token = format!("Bearer {}", admin.token.as_ref().unwrap());
    let headers = req.headers_mut();
    headers.insert("authorization", token.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    seed(&env, &storage, &made[0]).await;
    let stored = replicas(&env).remove(0);
    assert!(!stored.status.settings.is_empty());
    let id = stored.status.points[0].id.to_string();
    let event = loop {
        let next = tokio::time::timeout(WAIT, futures_util::StreamExt::next(&mut ws)).await;
        match next.expect("no event").unwrap().unwrap() {
            Message::Text(text) if text.contains(&id) => break text.to_string(),
            _ => {}
        }
    };
    let list = admin.get("/dr-replicas").await.1.to_string();
    for shown in [event, list] {
        assert!(shown.contains(&id), "{shown}");
        assert!(!shown.contains("memory_mib"), "{shown}");
    }
    keeper.shutdown().await;
}

#[tokio::test]
async fn a_replica_volume_cannot_be_attached_or_deleted() {
    let (env, admin, storage) = setup().await;
    let keeper = keeper(&env);
    let mut spec = plan();
    spec["groups"][0]["vms"] = json!([{ "vm": "web01" }]);
    create(&admin, "web-tier", spec).await;
    let made = wait(&env, "one replica", |r| r.len() == 1).await;
    let volume = seed(&env, &storage, &made[0]).await;
    let name = &volume.name;

    let (status, body) = admin.post("/vms", vm_request("other")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut with_disk = vm_request("thief");
    with_disk["spec"]["disks"] = json!([{ "volume": name, "bus": "virtio-blk" }]);
    let at = |action: &str| format!("/volumes/{name}/{action}");
    let refused = [
        admin.post("/vms", with_disk).await,
        admin
            .post("/vms/other/disks", json!({ "volume": name }))
            .await,
        admin.delete(&format!("/volumes/{name}")).await,
        admin.post(&at("move"), json!({ "pool": "local" })).await,
        admin
            .post(&at("resize"), json!({ "size_bytes": 8 * MIB }))
            .await,
        admin.put(&at("role"), json!({ "image": true }), None).await,
        admin
            .put(&at("shared"), json!({ "shared": true }), None)
            .await,
        admin
            .post("/volume-snapshots", json!({ "name": "s1", "volume": name }))
            .await,
        admin.post(&at("restore-sessions"), json!({})).await,
        admin
            .post(
                "/volumes",
                json!({
                    "name": "copy",
                    "spec": { "pool": "shared", "size_bytes": 4 * MIB, "format": "qcow2" },
                    "source": { "volume": name }
                }),
            )
            .await,
    ];
    for (i, got) in refused.iter().enumerate() {
        assert_eq!(got.0, StatusCode::CONFLICT, "{i}: {}", got.1);
        assert_eq!(got.1["code"], "replica_volume", "{i}: {}", got.1);
        assert_eq!(
            got.1["details"],
            json!({ "plan": "web-tier", "vm": "web01" }),
            "{i}"
        );
    }
    // 사람이 만드는 볼륨에는 표시를 달 수 없다.
    let got = admin
        .post(
            "/volumes",
            json!({ "name": "fake", "spec": { "pool": "shared", "size_bytes": MIB, "format": "qcow2", "replica_of": made[0].id } }),
        )
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    assert!(storage.has_file(volume.id));
    keeper.shutdown().await;
}

#[tokio::test]
async fn removing_a_replicated_vm_needs_a_confirmation() {
    let (env, admin, storage) = setup().await;
    let keeper = keeper(&env);
    create(&admin, "web-tier", plan()).await;
    let made = wait(&env, "two replicas", |r| r.len() == 2).await;
    let volumes = [
        seed(&env, &storage, &made[0]).await,
        seed(&env, &storage, &made[1]).await,
    ];

    // 빼기, 풀 바꾸기, 복제 끄기, 계획 지우기 모두 시점을 잃는다.
    let mut without = plan();
    without["groups"][0]["vms"] = json!([{ "vm": "web02" }]);
    let mut elsewhere = plan();
    elsewhere["groups"][0]["vms"][0]["pool"] = json!("local");
    let mut off = plan();
    off.as_object_mut().unwrap().remove("replication");
    for (spec, vms) in [
        (&without, json!(["web01"])),
        (&elsewhere, json!(["web01"])),
        (&off, json!(["web01", "web02"])),
    ] {
        let got = admin
            .put("/dr-plans/web-tier", json!({ "spec": spec }), None)
            .await;
        assert_error(&got, StatusCode::CONFLICT, "dr_replicas_remain");
        let mut named = got.1["details"]["vms"].as_array().unwrap().clone();
        named.sort_by_key(|v| v.to_string());
        assert_eq!(json!(named), vms);
    }
    let got = admin.delete("/dr-plans/web-tier").await;
    assert_error(&got, StatusCode::CONFLICT, "dr_replicas_remain");
    // 잃는 것이 없는 수정은 묻지 않는다.
    let mut slower = plan();
    slower["replication"]["interval_secs"] = json!(600);
    let (status, body) = admin
        .put("/dr-plans/web-tier", json!({ "spec": slower }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    a_few_ticks().await;
    assert_eq!(replicas(&env).len(), 2);

    let (status, body) = admin
        .put(
            "/dr-plans/web-tier?delete_replicas=true",
            json!({ "spec": without }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let left = replicas(&env);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].spec.vm, "web02");
    gone(&env, &storage, &volumes[0]).await;
    assert!(storage.has_file(volumes[1].id));

    env.audit_written().await;
    let (_, audit) = admin.get("/audit?limit=20").await;
    let text = audit.to_string();
    assert!(
        text.contains("deleted the replica of web01 (1 recovery points)"),
        "{text}"
    );

    let (status, _) = admin
        .delete("/dr-plans/web-tier?delete_replicas=true")
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(replicas(&env).is_empty());
    gone(&env, &storage, &volumes[1]).await;
    keeper.shutdown().await;
}

/// 볼륨의 기록과 파일이 없어지기를 기다린다.
async fn gone(env: &Env, storage: &FakeStorage, volume: &Volume) {
    let until = tokio::time::Instant::now() + WAIT;
    while env.cluster.get::<VolumeSpec>(volume.id).unwrap().is_some() {
        assert!(tokio::time::Instant::now() < until, "{}", volume.name);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!storage.has_file(volume.id));
}

#[tokio::test]
async fn replication_needs_every_node() {
    let (env, admin, _) = setup().await;
    let mut plain = plan();
    plain.as_object_mut().unwrap().remove("replication");
    create(&admin, "web-tier", plain.clone()).await;
    env.without_feature(DR_REPLICATION).await;
    let mut marked = plain.clone();
    marked["groups"][0]["vms"][0]["replicate"] = json!(false);
    for spec in [plan(), marked] {
        let body = json!({ "name": "other", "spec": spec });
        let got = admin.post("/dr-plans", body).await;
        assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
        let got = admin
            .put("/dr-plans/web-tier", json!({ "spec": spec }), None)
            .await;
        assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    }
    // 복제를 쓰지 않는 계획은 그대로 고친다.
    let (status, body) = admin
        .put("/dr-plans/web-tier", json!({ "spec": plain }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["spec"].get("replication").is_none(), "{body}");
}

/// 읽기는 계획 읽기와 같고(`cluster.read`), 멈추기·이어 하기·바로 돌기는 루트 `cluster.admin`이다. 시점의 VM 설정은 어디에도 없다.
#[tokio::test]
async fn replicas_are_read_by_viewers_and_changed_by_admins() {
    let (env, admin, storage) = setup().await;
    let _keeper = keeper(&env);
    create(&admin, "web-tier", plan()).await;
    let made = wait(&env, "the replicas", |r| !r.is_empty()).await;
    seed(&env, &storage, &made[0]).await;
    let id = made[0].id;
    let mut status = env
        .cluster
        .get::<VmReplicaSpec>(id)
        .unwrap()
        .unwrap()
        .status;
    status.settings = [("a".to_string(), json!({ "cloud_init": "guest-secret" }))].into();
    status.last_try = Some(1);
    env.cluster
        .update_status::<VmReplicaSpec>(id, &status)
        .await
        .unwrap();

    let path = format!("/dr-replicas/{}", made[0].name);
    let viewer = env.user("viewer-1", "viewer").await;
    let (code, list) = viewer.get("/dr-replicas").await;
    assert_eq!(code, StatusCode::OK, "{list}");
    let (code, one) = viewer.get(&path).await;
    assert_eq!(code, StatusCode::OK, "{one}");
    assert!(list["items"].as_array().unwrap().contains(&one));
    assert_eq!(one["status"]["points"][0]["settings"], "", "{one}");
    assert!(!list.to_string().contains("guest-secret"));
    for action in ["pause", "resume", "sync"] {
        let (code, body) = viewer
            .post(&format!("{path}/actions/{action}"), json!({}))
            .await;
        assert_eq!(code, StatusCode::FORBIDDEN, "{action}: {body}");
    }

    let act = async |action: &str| {
        let got = admin
            .post(&format!("{path}/actions/{action}"), json!({}))
            .await;
        assert!(!got.1.to_string().contains("guest-secret"), "{action}");
        got
    };
    let (code, body) = act("sync").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["status"].get("last_try"), None, "{body}");
    let (code, body) = act("pause").await;
    assert_eq!(
        (code, &body["spec"]["paused"]),
        (StatusCode::OK, &json!(true))
    );
    assert_error(
        &act("sync").await,
        StatusCode::CONFLICT,
        "dr_replica_paused",
    );
    let (code, body) = act("resume").await;
    assert_eq!((code, body["spec"].get("paused")), (StatusCode::OK, None));
    let now = env.cluster.get::<VmReplicaSpec>(id).unwrap().unwrap();
    assert_eq!(
        now.status.settings, status.settings,
        "still there for a failover"
    );
}

/// 복제 시점도 복구 지점이다: 시점이 생기면 보호 상태에 곧 적히고, 보고와 시험이 그 시점을 고른다.
#[tokio::test]
async fn rpo_counts_replica_points() {
    let (env, admin, storage) = setup().await;
    let _keeper = keeper(&env);
    let _protection = DrProtection::spawn(
        env.state.clone(),
        DrProtectionConfig {
            tick: Duration::from_millis(20),
            interval: Duration::from_secs(60),
        },
    );
    create(&admin, "web-tier", plan()).await;
    let made = wait(&env, "the replicas", |r| r.len() == 2).await;
    seed(&env, &storage, &made[0]).await;
    let mut status = wait(&env, "the point", |r| !r[0].status.points.is_empty()).await[0]
        .status
        .clone();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    status.points[0].at = now - 30;
    env.cluster
        .update_status::<VmReplicaSpec>(made[0].id, &status)
        .await
        .unwrap();
    let until = tokio::time::Instant::now() + WAIT;
    let plan = loop {
        let (_, plan) = admin.get("/dr-plans/web-tier").await;
        if plan["status"]["protection"][0]["ok"] == true {
            break plan;
        }
        assert!(tokio::time::Instant::now() < until, "{plan}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let vms = plan["status"]["protection"].as_array().unwrap();
    assert_eq!(vms[0]["kind"], "replica");
    assert_eq!(vms[0]["backup_id"], json!(status.points[0].id));
    assert_eq!(vms[1]["issue"], "no-recovery-point");
    let (_, report) = admin.get("/dr-plans/web-tier/report").await;
    assert_eq!(report["protected"], 1, "{report}");
    assert_eq!(report["protection"][0]["kind"], "replica");
    let missing = admin
        .post("/dr-plans/web-tier/actions/test", json!({}))
        .await;
    assert_error(
        &missing,
        StatusCode::BAD_REQUEST,
        "dr_missing_recovery_points",
    );
    assert_eq!(missing.1["details"]["vms"], json!(["web02"]));
}
