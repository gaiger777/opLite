//! 노드의 잠금 준비 Task(계획 181): host_id 고르기, HA VM·끝나지 않은 Task·남의 번호 거절, 루트 관리자만.

mod common;

use std::sync::Arc;

use common::Env;
use orbivisor_types::node::{NodeSpec, PoolState, SAN_CONNECT, SanNodeState, SharedVgState};
use orbivisor_types::resource::Resource;
use orbivisor_types::san::{
    LunContent, SanAccess, SanFcPath, SanLun, SanLunSize, SanNodeScan, SanVgStep,
};
use orbivisor_types::task::{TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{VmSpec, VmStatus};
use reqwest::StatusCode;
use serde_json::json;
use uuid::Uuid;

/// 이 노드(기능을 알림)와 host_id 1을 쓰는 다른 노드
async fn nodes(env: &Env) -> Uuid {
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    if !me.status.features.iter().any(|f| f == SAN_CONNECT) {
        me.status.features.push(SAN_CONNECT.into());
    }
    let mut other = Resource::new("other", me.spec.clone());
    env.cluster.create(&other).await.unwrap();
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
    other.status = me.status.clone();
    other.status.san = Some(SanNodeState {
        locking: true,
        host_id: Some(1),
        ..Default::default()
    });
    env.cluster
        .update_status::<NodeSpec>(other.id, &other.status)
        .await
        .unwrap();
    other.id
}

/// 다른 노드의 끝난 준비 Task가 정한 번호
async fn finished_prepare(env: &Env, node: Uuid, host_id: u16) {
    let task: Resource<TaskSpec, TaskStatus> = Resource::new(
        "earlier",
        TaskSpec {
            op: TaskOp::SanPrepare { host_id },
            target: node,
            node,
        },
    );
    env.cluster.create(&task).await.unwrap();
    env.cluster
        .update_status::<TaskSpec>(
            task.id,
            &TaskStatus {
                state: TaskState::Failed,
                ..Default::default()
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_node_gets_the_smallest_free_host_id() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let other = nodes(&env).await;
    finished_prepare(&env, other, 2).await;
    let me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap().name;
    for (host_id, status, code) in [
        (0, StatusCode::BAD_REQUEST, "invalid_request"),
        (2001, StatusCode::BAD_REQUEST, "invalid_request"),
        (1, StatusCode::CONFLICT, "host_id_taken"),
        (2, StatusCode::CONFLICT, "host_id_taken"),
    ] {
        let req = json!({ "node": me, "host_id": host_id });
        let (s, body) = admin.post("/san/prepare", req).await;
        assert_eq!((s, &body["code"]), (status, &json!(code)), "{body}");
    }
    let (status, task) = admin.post("/san/prepare", json!({ "node": me })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(
        task["spec"]["op"],
        json!({ "kind": "san-prepare", "host_id": 3 })
    );
    assert_eq!(task["spec"]["node"], json!(env.node));
}

#[tokio::test]
async fn a_node_keeps_its_host_id() {
    let env = Env::start().await;
    let admin = env.admin().await;
    nodes(&env).await;
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.san = Some(SanNodeState {
        locking: false,
        host_id: Some(7),
        ..Default::default()
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
    let req = json!({ "node": me.name, "host_id": 9 });
    let (status, body) = admin.post("/san/prepare", req).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "host_id_set");
    let (status, task) = admin.post("/san/prepare", json!({ "node": me.name })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["op"]["host_id"], 7);
}

#[tokio::test]
async fn busy_nodes_are_refused() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let other = nodes(&env).await;
    let mut task: Resource<TaskSpec, TaskStatus> = Resource::new(
        "running",
        TaskSpec {
            op: TaskOp::NodeDrain,
            target: other,
            node: other,
        },
    );
    task.name = task.id.to_string();
    env.cluster.create(&task).await.unwrap();
    let (status, body) = admin.post("/san/prepare", json!({ "node": "other" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "san_busy");
}

/// 다른 노드가 준비되는 동안에는 시작하지 않는다(함께 멈추면 과반수를 잃는다).
#[tokio::test]
async fn nodes_are_prepared_one_at_a_time() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let other = nodes(&env).await;
    let task: Resource<TaskSpec, TaskStatus> = Resource::new(
        "running",
        TaskSpec {
            op: TaskOp::SanPrepare { host_id: 1 },
            target: other,
            node: other,
        },
    );
    env.cluster.create(&task).await.unwrap();
    let me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap().name;
    let (status, body) = admin.post("/san/prepare", json!({ "node": me })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "san_busy");
}

/// 이 노드가 멈추면 과반수를 잃는데 다른 노드에 HA VM이 있으면 거절한다.
#[tokio::test]
async fn a_node_the_quorum_needs_is_refused_while_ha_vms_run_elsewhere() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let other = nodes(&env).await;
    let me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap().name;
    let mut spec = common::vm_request("db")["spec"].clone();
    spec["ha"] = json!({});
    spec["node"] = json!(other);
    let vm: Resource<VmSpec, VmStatus> = Resource::new("db", serde_json::from_value(spec).unwrap());
    env.cluster.create(&vm).await.unwrap();
    let (status, body) = admin.post("/san/prepare", json!({ "node": me })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "quorum_margin");
    let (_, body) = admin.post("/san/prepare", json!({ "node": "other" })).await;
    assert_eq!(body["code"], "ha_vms_running", "{body}");
}

/// 붙은 주소를 적고 정해 둔 결과를 돌려주는 훑어보기
struct FakeSan(std::sync::Mutex<Vec<SanAccess>>);

#[async_trait::async_trait]
impl orbivisor_peer::SanSource for FakeSan {
    async fn scan(&self, access: SanAccess) -> Result<SanNodeScan, String> {
        self.0.lock().unwrap().push(access);
        Ok(SanNodeScan {
            initiator: Some("nqn.host".into()),
            error: None,
            luns: vec![SanLun {
                wwid: "uuid.1".into(),
                size_bytes: 10,
                product: None,
                paths: 2,
                fc: false,
                growable_bytes: 0,
                content: LunContent::Empty,
            }],
            fc: Vec::new(),
        })
    }

    async fn vg_step(&self, _step: SanVgStep) -> Result<Vec<SanLunSize>, String> {
        unreachable!()
    }

    async fn accept_paths(
        &self,
        _pool: Uuid,
        mut paths: Vec<SanFcPath>,
    ) -> Result<Vec<SanFcPath>, String> {
        paths.retain(|p| p.target != "used");
        Ok(paths)
    }
}

#[tokio::test]
async fn a_scan_shows_which_nodes_see_each_lun() {
    let fake = Arc::new(FakeSan(Default::default()));
    let san = fake.clone();
    let env = Env::start_with_state(|s| s.san = Some(san)).await;
    let admin = env.admin().await;
    nodes(&env).await;
    let nvme = json!({ "portals": ["10.0.0.5"], "nqn": "nqn.x:y" });
    let (status, body) = admin.post("/san/scan", json!({ "nvme": nvme })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["luns"],
        json!([{ "wwid": "uuid.1", "size_bytes": 10, "paths": 2,
                 "content": { "kind": "empty" }, "nodes": [env.node] }])
    );
    // 닿지 못한 노드도 까닭과 함께 보인다.
    let rows = body["nodes"].as_array().unwrap();
    let other = rows.iter().find(|n| n["name"] == "other").unwrap();
    assert!(other["error"].is_string(), "{body}");
    assert_eq!(other["locking"], true);
    let mine = rows.iter().find(|n| n["name"] != "other").unwrap();
    assert_eq!(
        (&mine["initiator"], &mine["locking"]),
        (&json!("nqn.host"), &json!(false))
    );
    // 검사를 지나지 못한 주소로는 붙지 않는다.
    for bad in [
        json!({ "nvme": { "portals": ["10.0.0.5,x=1"], "nqn": "nqn.x:y" } }),
        json!({ "nvme": nvme, "iscsi": { "portal": "10.0.0.5", "target": "iqn.2003-01.org.x:y" } }),
    ] {
        let (status, body) = admin.post("/san/scan", bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    // 풀이 쓰는 타깃은 다른 자격으로 훑지 않는다.
    let backend = json!({ "kind": "lvm-shared", "vg": "san", "nvme": nvme });
    let pool = json!({ "name": "p", "spec": { "backend": backend } });
    let (status, body) = admin.post("/storage-pools", pool).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin.post("/san/scan", json!({ "nvme": nvme })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "target_in_use");
    assert_eq!(fake.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_volume_group_needs_a_prepared_node_and_a_free_name() {
    let env = Env::start().await;
    let admin = env.admin().await;
    nodes(&env).await;
    let me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap().name;
    let req = |node: &str, vg: &str| json!({ "node": node, "wwid": "uuid.1", "vg": vg });
    let (status, body) = admin.post("/san/volume-groups", req("other", "a/b")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (_, body) = admin.post("/san/volume-groups", req(&me, "san")).await;
    assert_eq!(body["code"], "san_not_prepared", "{body}");
    let pool =
        json!({ "name": "p", "spec": { "backend": { "kind": "lvm-shared", "vg": "used" } } });
    let (status, body) = admin.post("/storage-pools", pool).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, body) = admin.post("/san/volume-groups", req("other", "used")).await;
    assert_eq!(body["code"], "vg_in_use", "{body}");
    let (status, task) = admin.post("/san/volume-groups", req("other", "san")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(
        task["spec"]["op"],
        json!({ "kind": "san-volume-group-create", "wwid": "uuid.1", "vg": "san" })
    );
    // 다른 노드가 없는 시험이라 Task는 끝나지 않는다: 같은 LUN으로 하나 더 만들지 않는다.
    let (_, body) = admin.post("/san/volume-groups", req("other", "san2")).await;
    assert_eq!(body["code"], "san_busy", "{body}");
}

/// 계획 189: 준비된 노드에서만, 한 번에 하나씩 늘린다.
#[tokio::test]
async fn a_pool_grows_where_it_is_ready_and_once_at_a_time() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let other = nodes(&env).await;
    let pool = json!({ "name": "p", "spec": { "backend": { "kind": "lvm-shared", "vg": "san" } } });
    let (status, pool) = admin.post("/storage-pools", pool).await;
    assert_eq!(status, StatusCode::CREATED, "{pool}");
    let dir = json!({ "name": "d", "spec": { "backend": { "kind": "dir", "path": "/srv/d" } } });
    let (status, body) = admin.post("/storage-pools", dir).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let grow = "/san/volume-groups/p/grow";
    let luns = "/san/volume-groups/p/luns";
    let (status, body) = admin.post("/san/volume-groups/d/grow", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin.post(luns, json!({ "wwid": "" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (_, body) = admin.post(grow, json!({})).await;
    assert_eq!(body["code"], "pool_not_ready", "{body}");
    let mut node = env.cluster.get::<NodeSpec>(other).unwrap().unwrap();
    let state = PoolState {
        pool_id: pool["id"].as_str().unwrap().parse().unwrap(),
        ready: true,
        shared_vg: Some(SharedVgState {
            uuid: "u1".into(),
            lock_type: "sanlock".into(),
            host_id: Some(1),
        }),
        ..Default::default()
    };
    node.status.pools.insert("p".into(), state);
    env.cluster
        .update_status::<NodeSpec>(other, &node.status)
        .await
        .unwrap();
    let (status, task) = admin.post(luns, json!({ "wwid": "naa.1" })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(
        task["spec"],
        json!({ "op": { "kind": "san-volume-group-extend", "wwid": "naa.1" },
                "target": pool["id"], "node": other })
    );
    // 그 노드는 돌지 않아 Task가 끝나지 않는다: 같은 풀도, 그 LUN에 새로 만들기도 막힌다.
    let (_, body) = admin.post(grow, json!({})).await;
    assert_eq!(body["code"], "san_busy", "{body}");
    let req = json!({ "node": "other", "wwid": "naa.1", "vg": "new" });
    let (_, body) = admin.post("/san/volume-groups", req).await;
    assert_eq!(body["code"], "san_busy", "{body}");
}

/// 끊긴 FC 경로는 고른 노드에서만 받아들이고, 닿지 못한 노드와 다 받아들이지 않은 노드는 까닭을 알린다.
#[tokio::test]
async fn lost_paths_are_accepted_on_the_nodes_that_lost_them() {
    let san = Arc::new(FakeSan(Default::default()));
    let env = Env::start_with_state(|s| s.san = Some(san)).await;
    let admin = env.admin().await;
    let other = nodes(&env).await;
    let nvme = json!({ "portals": ["10.0.0.5"], "nqn": "nqn.x:y" });
    for (name, backend) in [
        ("fc", json!({ "kind": "lvm-shared", "vg": "san" })),
        (
            "tcp",
            json!({ "kind": "lvm-shared", "vg": "tcp", "nvme": nvme }),
        ),
        ("dir", json!({ "kind": "dir", "path": "/srv/d" })),
    ] {
        let pool = json!({ "name": name, "spec": { "backend": backend } });
        let (status, body) = admin.post("/storage-pools", pool).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let accept = |pool: &str| format!("/san/volume-groups/{pool}/accept-paths");
    for pool in ["tcp", "dir"] {
        let (status, body) = admin.post(&accept(pool), json!({})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let (status, body) = admin.post(&accept("fc"), json!({})).await;
    assert_eq!((status, &body), (StatusCode::OK, &json!({ "nodes": [] })));
    let (_, pool) = admin.get("/storage-pools/fc").await;
    let state: PoolState = serde_json::from_value(json!({
        "pool_id": pool["id"], "ready": true,
        "fc": [{ "port": "a1", "target": "t1", "state": "live" },
               { "port": "a2", "target": "t2", "state": "down" },
               { "port": "a3", "target": "t3", "state": "down" },
               { "port": "a3", "target": "used", "state": "down" }]
    }))
    .unwrap();
    for id in [env.node, other] {
        let mut node = env.cluster.get::<NodeSpec>(id).unwrap().unwrap();
        node.status.pools.insert("fc".into(), state.clone());
        let status = &node.status;
        env.cluster
            .update_status::<NodeSpec>(id, status)
            .await
            .unwrap();
    }
    let me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap().name;
    // 고른 경로 가운데 끊긴 것만 노드에 넘긴다.
    let path = |port: &str, target: &str| json!({ "port": port, "target": target });
    let both = json!([path("a2", "t2"), path("a3", "t3")]);
    let req = json!({ "nodes": [me], "paths": [path("a2", "t2"), path("a1", "t1")] });
    let (_, body) = admin.post(&accept("fc"), req).await;
    let mine = json!({ "id": env.node, "name": me, "paths": [path("a2", "t2")] });
    assert_eq!(body, json!({ "nodes": [mine] }));
    let error = "1 of 3 lost paths are still in use by the pool";
    let mine = json!({ "id": env.node, "name": me, "paths": both, "error": error });
    let (_, body) = admin.post(&accept("fc"), json!({ "nodes": [me] })).await;
    assert_eq!(body, json!({ "nodes": [mine] }));
    let req = json!({ "paths": [path("a2", "t3")] });
    let (_, body) = admin.post(&accept("fc"), req).await;
    assert_eq!(body, json!({ "nodes": [] }));
    let (status, body) = admin.post(&accept("fc"), json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["nodes"].as_array().unwrap();
    assert!(rows.contains(&mine), "{body}");
    let failed = rows.iter().find(|n| n["name"] == "other").unwrap();
    assert!(
        failed["error"].is_string() && failed["paths"] == json!([]),
        "{body}"
    );
}
