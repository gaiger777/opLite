//! 계획 101 호스트 폴더와 공간 전용 노드 그룹: 노드를 호스트 폴더에 넣고 그 폴더 grant로 유지보수만 맡긴다(남의 노드는 404,
//! 노드 설정은 루트), VM을 노드 그룹에 놓으려면 그 그룹의 `node_group.assign`, 예약 `for: folder`는 그룹 폴더 밖 VM을 막고
//! 다른 공간의 전용 그룹과 겹치면 409, 그룹 N+1은 그룹 멤버만으로 센다. 노드·그룹은 저장소에 직접 넣는다(실행기 없음).

mod common;

use common::{Client, Env, vm_request};
use orbivisor_api::GpuStatusTicker;
use orbivisor_types::node::{FEATURES, Fencing, Node, NodeHa, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::Arch;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 실행기 없는 노드(모든 기능, HA 가능, 메모리 4 GiB)를 저장소에만 만든다.
async fn add_node(env: &Env, name: &str) -> Uuid {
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
        online: true,
        cpus: 4,
        memory_mib: 4096,
        hypervisor: "mock".into(),
        arch: Some(Arch::Aarch64),
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        version: Some(orbivisor_types::version::BUILD.into()),
        ha: Some(NodeHa {
            fencing: Fencing::Process,
            recover_after_secs: 7,
            fence_after_secs: None,
        }),
        ..Default::default()
    };
    env.cluster.create(&node).await.unwrap();
    node.id
}

async fn folder(admin: &Client, name: &str, kind: &str) -> String {
    let (status, body) = admin
        .post("/folders", json!({ "name": name, "kind": kind }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

async fn move_item(admin: &Client, dest: &str, kind: &str, key: &str) {
    let (status, body) = admin
        .post(
            &format!("/folders/{dest}/members"),
            json!({ "items": [{ "kind": kind, "key": key }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["items"][0].get("error").is_none(), "{body}");
}

/// 사용자 하나와 그 사용자에게 `folder`에서 준 역할(내장 이름이거나 사용자 정의 권한 목록)
async fn user_with(env: &Env, admin: &Client, name: &str, role: Value, folder: &str) -> Client {
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": name, "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let uid = body["id"].as_str().unwrap().to_string();
    let role = match role {
        Value::String(builtin) => json!({ "type": "builtin", "role": builtin }),
        privileges => {
            let (status, body) = admin
                .post(
                    "/access-roles",
                    json!({ "name": format!("{name}-role"), "privileges": privileges }),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            json!({ "type": "custom", "id": body["id"] })
        }
    };
    let (status, body) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": uid },
                "role": role,
                "target": { "type": "folder", "id": folder },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    env.login(name, "password-1").await
}

fn names(list: &Value) -> Vec<String> {
    let mut out: Vec<String> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap().to_string())
        .collect();
    out.sort();
    out
}

/// 호스트 폴더 grant(`node.maintain`)로 그 폴더의 노드만 보고 유지보수에 넣고 뺀다. 남의 노드는 404, 노드 설정·전원은 403,
/// `PUT /nodes`는 폴더를 바꾸지 못하고(400) 칸이 없으면 그대로 둔다.
#[tokio::test]
async fn a_host_folder_grant_delegates_maintenance_only() {
    let env = Env::start().await;
    // 섞인 판: 계획 102 전 노드가 남아 종류 폴더가 그대로다.
    env.without_feature(orbivisor_types::node::SPACES_ONLY)
        .await;
    let admin = env.admin().await;
    add_node(&env, "n2").await;
    let rack = folder(&admin, "rack-a", "host").await;
    move_item(&admin, &rack, "node", "n2").await;
    let ops = user_with(&env, &admin, "ops", json!(["node.maintain"]), &rack).await;

    let (status, body) = ops.get("/nodes").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names(&body), ["n2"]);
    assert_eq!(ops.get("/nodes/node1").await.0, StatusCode::NOT_FOUND);
    let (status, body) = ops.get("/nodes/n2").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["folder"], rack.as_str());

    let (status, body) = ops
        .post("/nodes/n2/maintenance", json!({ "enabled": true }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["maintenance"], true);
    assert_eq!(body["spec"]["folder"], rack.as_str());
    let (status, body) = ops
        .post("/nodes/n2/maintenance", json!({ "enabled": false }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["maintenance"], false);
    assert_eq!(
        ops.post("/nodes/node1/maintenance", json!({ "enabled": true }))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    // 노드 설정·전원·그룹 쓰기는 위임하지 않았다.
    let (_, node) = admin.get("/nodes/n2").await;
    assert_eq!(
        ops.put("/nodes/n2", json!({ "spec": node["spec"] }), None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        ops.post("/nodes/n2/standby", json!({})).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        ops.post(
            "/node-groups",
            json!({ "name": "g", "spec": { "nodes": ["n2"] } })
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // 관리자의 `PUT`: 폴더 칸이 없으면 그대로, 다른 폴더면 400
    let mut spec = node["spec"].clone();
    spec.as_object_mut().unwrap().remove("folder");
    let (status, body) = admin.put("/nodes/n2", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["folder"], rack.as_str());
    let other = folder(&admin, "rack-b", "host").await;
    spec["folder"] = other.as_str().into();
    let (status, body) = admin.put("/nodes/n2", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 노드는 VM 폴더에 들지 못한다.
    let vms = folder(&admin, "apps", "vm").await;
    let (status, body) = admin
        .post(
            &format!("/folders/{vms}/members"),
            json!({ "items": [{ "kind": "node", "key": "n2" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"][0]["error"]["code"], "invalid_request",
        "{body}"
    );
}

/// VM을 노드 그룹에 놓으려면 그 그룹의 `node_group.assign`(operator에 있음, 폴더 상속)이 있어야 하고, 공간 전용 그룹
/// (`reserve.for = folder`, hard)은 그 공간 밖 VM을 막는다. 다른 공간의 전용 그룹과 멤버가 겹치면 409다.
#[tokio::test]
async fn workspace_node_groups_need_assign_and_keep_other_vms_out() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let team_a = folder(&admin, "team-a", "workspace").await;
    let team_b = folder(&admin, "team-b", "workspace").await;

    // 폴더 없이 공간 전용은 400
    let dedicated = json!({ "for": "folder", "mode": "hard" });
    let (status, body) = admin
        .post(
            "/node-groups",
            json!({ "name": "a-hosts", "spec": { "nodes": ["node1"], "reserve": dedicated } }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .post(
            "/node-groups",
            json!({ "name": "a-hosts", "spec": { "nodes": ["node1"], "folder": team_a, "reserve": dedicated } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    GpuStatusTicker::new(env.state.clone()).tick_once().await;

    // 다른 공간의 전용 그룹이 node1을 담으면 409
    let (status, body) = admin
        .post(
            "/node-groups",
            json!({ "name": "b-hosts", "spec": { "nodes": ["node1"], "folder": team_b, "reserve": dedicated } }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "node_group_overlap", "{body}");
    assert_eq!(body["details"]["group"], "a-hosts", "{body}");

    // team-b 운영자는 a-hosts를 볼 수도 쓸 수도 없다.
    let bob = user_with(&env, &admin, "bob", json!("operator"), &team_b).await;
    assert_eq!(
        bob.get("/node-groups/a-hosts").await.0,
        StatusCode::NOT_FOUND
    );
    let mut req = vm_request("b-web");
    req["spec"]["folder"] = team_b.as_str().into();
    req["spec"]["placement"] = json!({ "node_group": "a-hosts" });
    let (status, body) = bob.post("/vms", req).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // team-a 운영자는 된다.
    let alice = user_with(&env, &admin, "alice", json!("operator"), &team_a).await;
    let (status, body) = alice.get("/node-groups").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names(&body), ["a-hosts"]);
    let mut req = vm_request("a-web");
    req["spec"]["folder"] = team_a.as_str().into();
    req["spec"]["placement"] = json!({ "node_group": "a-hosts" });
    let (status, body) = alice.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // 전용 노드: team-b VM은 node1에서 켜지지 않고, team-a VM은 켜진다.
    let running_on = |name: &str, folder: &str| {
        let mut req = vm_request(name);
        req["spec"]["folder"] = folder.into();
        req["spec"]["power"] = json!("running");
        req["spec"]["node"] = json!(env.node);
        req
    };
    let (status, body) = admin.post("/vms", running_on("b-run", &team_b)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("a-hosts"),
        "{body}"
    );
    let (status, body) = admin.post("/vms", running_on("a-run", &team_a)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// 그룹 N+1(`ha_reserve`): hard로 그룹에 놓이는 HA VM은 그룹 멤버만으로 남는 자리를 센다(409 `ha_capacity`,
/// `details.group`). 그룹 밖 VM은 그 셈에 걸리지 않는다.
#[tokio::test]
async fn group_ha_reserve_counts_only_group_members() {
    let env = Env::start().await;
    let admin = env.admin().await;
    add_node(&env, "g1").await;
    let (status, body) = admin
        .post(
            "/node-groups",
            json!({ "name": "solo", "spec": { "nodes": ["g1"], "ha_reserve": { "nodes": 1 } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    GpuStatusTicker::new(env.state.clone()).tick_once().await;

    let mut req = vm_request("ha-vm");
    req["spec"]["power"] = json!("running");
    req["spec"]["ha"] = json!({ "state": "started" });
    req["spec"]["placement"] = json!({ "node_group": "solo", "mode": "hard" });
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ha_capacity", "{body}");
    assert_eq!(body["details"]["group"], "solo", "{body}");

    let mut req = vm_request("free-vm");
    req["spec"]["power"] = json!("running");
    req["spec"]["ha"] = json!({ "state": "started" });
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// 인벤토리 개수는 노드·노드 그룹을 제 칸에 세고, 표를 뜬 뒤 옮긴 노드도 따라간다(변경 구독). 노드의 유효 권한도 물을 수 있다.
#[tokio::test]
async fn inventory_counts_and_permissions_cover_nodes() {
    let env = Env::start().await;
    let admin = env.admin().await;
    add_node(&env, "n2").await;
    let rack = folder(&admin, "rack-a", "host").await;
    // 표를 먼저 뜬다: 뒤의 옮기기는 구독으로만 들어온다.
    let (status, body) = admin.get("/folders/counts").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    move_item(&admin, &rack, "node", "n2").await;
    let (status, body) = admin
        .post(
            "/node-groups",
            json!({ "name": "g", "spec": { "nodes": ["n2"], "folder": rack } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = admin.get("/folders/counts").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"][&rack]["direct"],
        json!({ "node": 1, "node_group": 1 }),
        "{body}"
    );

    for object in ["node/n2", "node-group/g"] {
        let (status, body) = admin
            .get(&format!("/permissions/effective?object={object}"))
            .await;
        assert_eq!(status, StatusCode::OK, "{object}: {body}");
    }
}
