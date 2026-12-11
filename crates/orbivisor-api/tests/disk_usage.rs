//! 디스크 사용 정확히: `GET /capacity`가 한 파일시스템의 로컬 풀 여럿을 디스크 하나로 한 번 세고(노드가 알린
//! `PoolState.device`), VM 디스크의 실제 사용(`Volume.status.allocated_bytes`)을 나눠 보인다. 볼륨의 실제 사용은 그 볼륨을
//! 잴 노드가 다시 재어(`volume_usage::refresh_once`, FakeStorage) 문턱을 넘거나 한 시간이 지났을 때만 쓴다.

mod common;

use common::{Env, FakeStorage};
use orbivisor_api::volume_usage::refresh_once;
use orbivisor_types::node::{FEATURES, NodeSpec, NodeStatus, PoolState};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{USAGE_REWRITE_MS, VolumePhase, VolumeSpec, VolumeStatus};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// 멤버가 아닌 온라인 노드(기능을 모두 앎)
async fn add_node(env: &Env, name: &str) -> Uuid {
    let mut r: Resource<NodeSpec, NodeStatus> = Resource::new(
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
    r.status = NodeStatus {
        online: true,
        cpus: 4,
        memory_mib: 8192,
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        ..NodeStatus::default()
    };
    env.cluster.create(&r).await.unwrap();
    r.id
}

async fn add_volume(
    env: &Env,
    name: &str,
    pool: &str,
    size: u64,
    node: Uuid,
    used: Option<u64>,
) -> Uuid {
    let mut v: Resource<VolumeSpec, VolumeStatus> = Resource::new(
        name,
        serde_json::from_value(json!({ "pool": pool, "size_bytes": size, "format": "qcow2" }))
            .unwrap(),
    );
    v.status.phase = VolumePhase::Ready;
    v.status.node = Some(node);
    v.status.allocated_bytes = used;
    env.cluster.create(&v).await.unwrap();
    v.id
}

fn node_of<'a>(body: &'a Value, name: &str) -> &'a Value {
    body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["node"] == name)
        .unwrap_or_else(|| panic!("no node {name} in {body}"))
}

/// 실험실 svc01·svc02와 같은 모양: 루트 파일시스템(38 GiB) 하나에 dir 풀 셋(백업 풀 하나)과 둘. 풀마다의 칸은 옛 뜻
/// 그대로(파일시스템의 값 — 더하면 3배·2배)이고, 디스크는 노드마다 하나, 합은 디스크마다 한 번이다. 장치를 알리지 않은
/// 노드(옛 노드)는 풀 하나가 디스크 하나다.
#[tokio::test]
async fn pools_on_one_filesystem_are_counted_once() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let svc01 = add_node(&env, "svc01").await;
    let svc02 = add_node(&env, "svc02").await;
    let old = add_node(&env, "old").await;
    for (name, path, backups, nodes) in [
        ("local", "/var/lib/orbivisor/pool", false, json!([])),
        (
            "bk",
            "/var/lib/orbivisor/backup",
            true,
            json!([svc01, svc02]),
        ),
        ("lk78", "/var/lib/orbivisor/lk78", false, json!([svc01])),
    ] {
        let (status, body) = admin
            .post(
                "/storage-pools",
                json!({ "name": name, "spec": { "backend": { "kind": "dir", "path": path },
                        "backups": backups, "nodes": nodes } }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let fs = |device: Option<&str>, data: u64| PoolState {
        ready: true,
        total_bytes: 38 * GIB,
        available_bytes: 32 * GIB,
        device: device.map(str::to_string),
        data_bytes: Some(data),
        ..Default::default()
    };
    for (pool, data) in [("local", 2 * GIB), ("bk", GIB), ("lk78", 0)] {
        common::set_pool_state(&env.cluster, svc01, pool, fs(Some("dev:64768"), data)).await;
    }
    for pool in ["local", "bk"] {
        common::set_pool_state(&env.cluster, svc02, pool, fs(Some("dev:64768"), 0)).await;
    }
    common::set_pool_state(&env.cluster, old, "local", fs(None, 0)).await;
    add_volume(&env, "root", "local", 2 * GIB, svc01, Some(GIB + 200 * MIB)).await;
    add_volume(&env, "img", "local", 90 * MIB, svc01, Some(90 * MIB)).await;
    add_volume(&env, "new", "local", GIB, svc01, None).await;

    let (status, body) = admin.get("/capacity").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let n1 = node_of(&body, "svc01");
    // 풀마다의 칸: 옛 뜻(파일시스템 값) + 장치·풀 자료·VM 디스크 실제 사용·백업 풀
    let local = n1["storage"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pool"] == "local")
        .unwrap();
    assert_eq!(local["total_bytes"], 38 * GIB, "{local}");
    assert_eq!(local["device"], "dev:64768", "{local}");
    assert_eq!(local["data_bytes"], 2 * GIB, "{local}");
    assert_eq!(local["volumes_used_bytes"], GIB + 290 * MIB, "{local}");
    assert!(local.get("backups").is_none(), "{local}");
    assert_eq!(
        n1["disks"],
        json!([{ "device": "dev:64768", "pools": ["bk", "lk78", "local"],
                 "total_bytes": 38 * GIB, "used_bytes": 6 * GIB,
                 "provisioned_bytes": 3 * GIB + 90 * MIB, "volumes": 3,
                 "volumes_used_bytes": GIB + 290 * MIB, "backups_shared": true }]),
        "{n1}"
    );
    let n2 = node_of(&body, "svc02");
    assert_eq!(n2["disks"][0]["pools"], json!(["bk", "local"]), "{n2}");
    assert_eq!(n2["disks"][0]["backups_shared"], true, "{n2}");
    // 옛 노드: 장치를 모르면 풀 하나가 디스크 하나
    assert_eq!(node_of(&body, "old")["disks"][0]["device"], "pool:local");
    // 이 노드(node1)는 풀 상태를 알리지 않아 디스크가 없다
    assert!(node_of(&body, "node1").get("disks").is_none(), "{body}");

    let t = &body["totals"]["storage"];
    // 옛 합: 풀 여섯(3 + 2 + 1)의 파일시스템 값
    assert_eq!(t["total_bytes"], 6 * 38 * GIB, "{t}");
    // 디스크마다 한 번: svc01·svc02·old의 디스크 셋
    assert_eq!(t["disk_total_bytes"], 3 * 38 * GIB, "{t}");
    assert_eq!(t["disk_used_bytes"], 3 * 6 * GIB, "{t}");
    assert_eq!(t["disks"], 3, "{t}");
    assert_eq!(t["volumes_used_bytes"], GIB + 290 * MIB, "{t}");
}

/// 다시 재기: 이 노드가 잴 볼륨(로컬 풀은 볼륨이 있는 노드)만 `volume_info`로 재어 쓰고, 64 MiB·1 %를 넘지 않으면
/// 쓰지 않으며, 한 시간이 지나면 같은 값도 잰 시각과 함께 다시 쓴다. 다른 노드의 볼륨·준비되지 않은 볼륨은 재지 않는다.
#[tokio::test]
async fn volume_usage_is_refreshed_by_its_owner_with_a_threshold() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let other = add_node(&env, "svc02").await;
    let (status, body) = admin
        .post(
            "/storage-pools",
            json!({ "name": "local", "spec": { "backend": { "kind": "dir", "path": "/srv/pool" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    common::mark_pool_ready(&env.cluster, env.node, "local").await;
    let mine = add_volume(&env, "mine", "local", 2 * GIB, env.node, Some(200 * 1024)).await;
    let theirs = add_volume(&env, "theirs", "local", GIB, other, Some(1)).await;
    let pending = add_volume(&env, "pending", "local", GIB, env.node, None).await;
    {
        let mut v = env.cluster.get::<VolumeSpec>(pending).unwrap().unwrap();
        v.status.phase = VolumePhase::Pending;
        env.cluster
            .update_status::<VolumeSpec>(pending, &v.status)
            .await
            .unwrap();
    }
    let fake = FakeStorage::default();
    for id in [mine, theirs, pending] {
        fake.set_size(id, GIB);
    }
    fake.set_allocated(mine, 1200 * MIB);
    fake.set_allocated(theirs, 900 * MIB);

    let t0 = 1_800_000_000_000u64;
    let done = refresh_once(&env.cluster, &fake, env.node, || t0)
        .await
        .unwrap();
    assert_eq!((done.measured, done.written, done.failed), (1, 1, 0));
    let (_, v) = admin.get("/volumes/mine").await;
    assert_eq!(v["status"]["allocated_bytes"], 1200 * MIB, "{v}");
    assert_eq!(v["status"]["allocated_at"], t0, "{v}");
    let (_, v) = admin.get("/volumes/theirs").await;
    assert_eq!(
        v["status"]["allocated_bytes"], 1,
        "other node's volume: {v}"
    );
    assert!(v["status"].get("allocated_at").is_none(), "{v}");

    // 문턱(64 MiB) 안의 변화는 쓰지 않는다 — 리비전도 그대로
    let revision = env
        .cluster
        .get::<VolumeSpec>(mine)
        .unwrap()
        .unwrap()
        .revision;
    fake.set_allocated(mine, 1250 * MIB);
    let done = refresh_once(&env.cluster, &fake, env.node, || t0 + 300_000)
        .await
        .unwrap();
    assert_eq!((done.measured, done.written), (1, 0));
    assert_eq!(
        env.cluster
            .get::<VolumeSpec>(mine)
            .unwrap()
            .unwrap()
            .revision,
        revision
    );
    // 한 시간이 지나면 같은 크기여도 다시 쓴다(잰 시각을 새로)
    let later = t0 + USAGE_REWRITE_MS;
    let done = refresh_once(&env.cluster, &fake, env.node, || later)
        .await
        .unwrap();
    assert_eq!(done.written, 1);
    let (_, v) = admin.get("/volumes/mine").await;
    assert_eq!(v["status"]["allocated_bytes"], 1250 * MIB, "{v}");
    assert_eq!(v["status"]["allocated_at"], later, "{v}");
    // 문턱을 넘으면 곧바로
    fake.set_allocated(mine, 1400 * MIB);
    let done = refresh_once(&env.cluster, &fake, env.node, || later + 1)
        .await
        .unwrap();
    assert_eq!(done.written, 1);
    // 잴 수 없는 볼륨(파일이 없음)은 실패로 세고 앞 값을 둔다
    fake.set_allocated(mine, 1400 * MIB);
    let gone = add_volume(&env, "gone", "local", GIB, env.node, Some(5)).await;
    let done = refresh_once(&env.cluster, &fake, env.node, || later + 2)
        .await
        .unwrap();
    assert_eq!(done.failed, 1);
    let (_, v) = admin.get("/volumes/gone").await;
    assert_eq!(v["status"]["allocated_bytes"], 5, "{v}");
    let _ = gone;
}
