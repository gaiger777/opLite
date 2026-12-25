//! 계획 139-2: NIC 허용 주소(`allowed_addresses`). 포트 보안이 `ips` 밖의 대역도 받게 하므로 넣거나 넓히는 요청은 그 NIC
//! 네트워크의 `network.config`가 있어야 하고(403 — `vm.config`·`network.assign`만으로는 안 됨), 그대로 두거나 줄이는 편집은
//! 보지 않는다. 16개까지·겹침 없이·주소 있는 NIC에만(400 `invalid_nic`), 모든 노드가 `nic-allowed-addresses`를 알릴 때만
//! (409 `cluster_upgrading`).

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::node::{NIC_ALLOWED_ADDRESSES, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::sdn::{
    ChassisState, NodeSdn, SDN_NAME, SdnCentral, SdnPhase, SdnSpec, SdnStatus,
};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// SDN 네트워크 `t`(10.30.0.0/24)가 있는 클러스터와 루트에 권한을 받은 두 사용자: alice(VM·NIC 붙이기만), bob(그리고
/// `network.config`)
struct T {
    env: Env,
    admin: Client,
    alice: Client,
    bob: Client,
}

impl T {
    async fn start() -> Self {
        let mut env = Env::start().await;
        env.stop_runner().await;
        env.start_runner_with(Arc::new(FakeStorage::default()))
            .await;
        let mut sdn = Resource::new(SDN_NAME, SdnSpec::default());
        sdn.status = SdnStatus {
            phase: SdnPhase::Ready,
            centrals: vec![SdnCentral {
                node: env.node,
                address: "127.0.0.1".parse().unwrap(),
            }],
            init_node: Some(env.node),
            ..SdnStatus::default()
        };
        env.cluster.create(&sdn).await.unwrap();
        let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
        me.status.sdn = Some(NodeSdn {
            chassis: ChassisState::Ready,
            ..Default::default()
        });
        env.cluster
            .update_status::<NodeSpec>(env.node, &me.status)
            .await
            .unwrap();
        let admin = env.admin().await;
        let (status, net) = admin
            .post(
                "/networks",
                json!({ "name": "t", "spec": { "sdn": {}, "subnets": [{ "cidr": "10.30.0.0/24" }] } }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{net}");
        let base = json!([
            "system.read",
            "vm.create",
            "vm.config",
            "vm.clone",
            "network.assign",
            "storage.allocate"
        ]);
        let mut netops = base.clone();
        netops.as_array_mut().unwrap().push(json!("network.config"));
        let alice = user(&env, &admin, "alice", base).await;
        let bob = user(&env, &admin, "bob", netops).await;
        T {
            env,
            admin,
            alice,
            bob,
        }
    }
}

/// 루트에 `privileges` 역할을 받은 사용자 `name`
async fn user(env: &Env, admin: &Client, name: &str, privileges: Value) -> Client {
    let (status, role) = admin
        .post(
            "/access-roles",
            json!({ "name": format!("{name}-role"), "privileges": privileges }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let (status, u) = admin
        .post(
            "/users",
            json!({ "name": name, "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{u}");
    let (status, grant) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": u["id"] },
                "role": { "type": "custom", "id": role["id"] },
                "target": { "type": "root" },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    env.login(name, "password-1").await
}

/// `t`에 NIC 하나(허용 주소 `allowed`)인 VM 요청
fn request(name: &str, allowed: &[&str]) -> Value {
    let mut req = vm_request(name);
    req["spec"]["nics"] = json!([{ "network": "t", "model": "virtio" }]);
    if !allowed.is_empty() {
        req["spec"]["nics"][0]["allowed_addresses"] = json!(allowed);
    }
    req
}

/// VM `name`의 NIC `index` 허용 주소를 `allowed`로 바꿔 쓴다(나머지는 읽은 그대로).
async fn set_allowed(
    c: &Client,
    name: &str,
    index: usize,
    allowed: &[&str],
) -> (StatusCode, Value) {
    let (status, vm) = c.get(&format!("/vms/{name}")).await;
    assert_eq!(status, StatusCode::OK, "{vm}");
    let mut spec = vm["spec"].clone();
    spec["nics"][index]["allowed_addresses"] = json!(allowed);
    c.put(
        &format!("/vms/{name}"),
        json!({ "spec": spec, "labels": vm["labels"] }),
        None,
    )
    .await
}

fn forbidden(status: StatusCode, body: &Value) {
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("allowed addresses on network \"t\" need network.config"),
        "{body}"
    );
}

#[tokio::test]
async fn setting_allowed_addresses_needs_network_config() {
    let t = T::start().await;
    // 관리자: 만들고 주소를 받는다. 감사 설명에 남는다.
    let (status, vm) = t.admin.post("/vms", request("fw", &["0.0.0.0/0"])).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let nic = &vm["spec"]["nics"][0];
    assert_eq!(nic["allowed_addresses"], json!(["0.0.0.0/0"]), "{vm}");
    assert_eq!(nic["ips"].as_array().unwrap().len(), 1, "{vm}");
    t.env.audit_written().await;
    let (_, audit) = t.admin.get("/audit?limit=50").await;
    assert!(
        audit.to_string().contains("nic[0].allowed=0.0.0.0/0"),
        "{audit}"
    );

    // alice(VM·네트워크 붙이기만): 허용 주소가 있는 VM은 만들지 못한다. 없으면 된다.
    let (status, body) = t.alice.post("/vms", request("a1", &["10.0.0.0/8"])).await;
    forbidden(status, &body);
    let (status, body) = t.alice.post("/vms", request("app", &[])).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // 미리 확인도 그 칸을 가리킨다.
    let (status, answer) = t
        .alice
        .post("/vm-checks", request("a2", &["10.0.0.0/8"]))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(
        answer.to_string().contains("nics.0.allowed_addresses"),
        "{answer}"
    );

    // 있던 NIC에 넣기·NIC 더하기는 403
    let (status, body) = set_allowed(&t.alice, "app", 0, &["10.0.0.0/8"]).await;
    forbidden(status, &body);
    let (_, vm) = t.alice.get("/vms/app").await;
    let mut spec = vm["spec"].clone();
    spec["nics"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "network": "t", "model": "virtio", "allowed_addresses": ["10.0.0.0/8"] }));
    let (status, body) = t.alice.put("/vms/app", json!({ "spec": spec }), None).await;
    forbidden(status, &body);

    // 그대로 둔 편집(메모리)과 줄이기는 된다.
    let (status, body) = set_allowed(&t.admin, "fw", 0, &["10.0.0.0/8", "192.168.0.0/16"]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, vm) = t.alice.get("/vms/fw").await;
    let mut spec = vm["spec"].clone();
    spec["memory_mib"] = json!(512);
    let (status, body) = t.alice.put("/vms/fw", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["spec"]["nics"][0]["allowed_addresses"],
        json!(["10.0.0.0/8", "192.168.0.0/16"])
    );
    let (status, body) = set_allowed(&t.alice, "fw", 0, &["192.168.0.0/16"]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 다시 넓히기는 403
    let (status, body) = set_allowed(&t.alice, "fw", 0, &["10.0.0.0/8", "192.168.0.0/16"]).await;
    forbidden(status, &body);

    // bob(network.config)은 된다.
    let (status, body) = set_allowed(&t.bob, "app", 0, &["10.0.0.0/8"]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["spec"]["nics"][0]["allowed_addresses"],
        json!(["10.0.0.0/8"])
    );

    // 복제는 원본의 허용 주소를 가져오므로 본다.
    let (status, body) = t
        .alice
        .post("/vms/fw/clone", json!({ "name": "fw-2" }))
        .await;
    forbidden(status, &body);
    let (status, body) = t.bob.post("/vms/fw/clone", json!({ "name": "fw-2" })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
}

#[tokio::test]
async fn allowed_addresses_are_validated() {
    let t = T::start().await;
    let invalid = |status: StatusCode, body: &Value, text: &str| {
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], "invalid_nic", "{body}");
        assert!(body["message"].as_str().unwrap().contains(text), "{body}");
    };
    let (status, body) = t
        .admin
        .post("/vms", request("v", &["10.0.0.0/8", "10.1.0.0/16"]))
        .await;
    invalid(status, &body, "overlap");
    let many: Vec<String> = (0..17).map(|i| format!("10.{i}.0.0/16")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let (status, body) = t.admin.post("/vms", request("v", &many)).await;
    invalid(status, &body, "at most 16");
    // 주소가 없는 NIC(사용자 네트워크)
    let mut req = vm_request("v");
    req["spec"]["nics"][0]["allowed_addresses"] = json!(["0.0.0.0/0"]);
    let (status, body) = t.admin.post("/vms", req).await;
    invalid(status, &body, "allowed addresses need NIC addresses");
    // 호스트 비트가 켜진 대역은 풀지 않는다.
    let (status, body) = t.admin.post("/vms", request("v", &["10.0.0.5/8"])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("bits set after"),
        "{body}"
    );
    // IPv4 대응 IPv6는 IPv4로 쓰게 한다.
    let (status, body) = t
        .admin
        .post("/vms", request("v", &["::ffff:10.0.0.0/104"]))
        .await;
    invalid(status, &body, "IPv4-mapped");
    // 16개는 된다.
    let (status, body) = t.admin.post("/vms", request("v", &many[..16])).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn a_mixed_version_cluster_refuses_allowed_addresses() {
    let t = T::start().await;
    t.env.without_feature(NIC_ALLOWED_ADDRESSES).await;
    let (status, body) = t.admin.post("/vms", request("fw", &["0.0.0.0/0"])).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading", "{body}");
    // 허용 주소가 없는 VM은 그대로 된다.
    let (status, body) = t.admin.post("/vms", request("app", &[])).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// 허용 주소가 있는 VM도 템플릿이 된다(템플릿은 주소를 두지 않는다 — 허용 주소는 그대로). 배포는 원본의 허용 주소를
/// 가져오므로 `network.config`를 본다.
#[tokio::test]
async fn a_template_keeps_allowed_addresses() {
    let t = T::start().await;
    let (status, vm) = t.admin.post("/vms", request("fw", &["0.0.0.0/0"])).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let (status, body) = t.admin.post("/vms/fw/template", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let nic = &body["spec"]["nics"][0];
    assert!(nic.get("ips").is_none(), "{body}");
    assert_eq!(nic["allowed_addresses"], json!(["0.0.0.0/0"]), "{body}");
    let (status, body) = t
        .alice
        .post("/vms/fw/clone", json!({ "name": "fw-2" }))
        .await;
    forbidden(status, &body);
    let (status, task) = t.bob.post("/vms/fw/clone", json!({ "name": "fw-2" })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = t.admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    // 배포한 VM은 주소를 받고 허용 주소를 지닌다.
    let (_, vm) = t.admin.get("/vms/fw-2").await;
    let nic = &vm["spec"]["nics"][0];
    assert_eq!(nic["ips"].as_array().map(Vec::len), Some(1), "{vm}");
    assert_eq!(nic["allowed_addresses"], json!(["0.0.0.0/0"]), "{vm}");
}
