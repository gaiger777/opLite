//! 계획 139-1: virtio NIC 멀티큐 `NicSpec.queues`. 모든 노드가 `nic-multiqueue`를 알 때만 받고(409 `cluster_upgrading`), 범위·
//! 모델·vCPU 수·`user` 네트워크는 400 `invalid_nic`, 1은 없음으로 저장하며, 켜진 VM의 큐 바꾸기는 409 `vm_running`이다.

mod common;

use common::{Env, vm_request};
use orbivisor_types::node::{BridgeInfo, NIC_MULTIQUEUE, NodeSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

fn code(status: StatusCode, body: &Value, want: StatusCode, code: &str) {
    assert_eq!(status, want, "{body}");
    assert_eq!(body["code"], code, "{body}");
}

/// vCPU `cores`개, `lan` 네트워크에 NIC 하나(`nic`의 칸을 얹음)
fn request(name: &str, cores: u32, nic: Value) -> Value {
    let mut req = vm_request(name);
    req["spec"]["cpu"]["cores"] = cores.into();
    let mut n = json!({ "network": "lan", "model": "virtio" });
    n.as_object_mut()
        .unwrap()
        .extend(nic.as_object().unwrap().clone());
    req["spec"]["nics"] = json!([n]);
    req
}

#[tokio::test]
async fn nic_queues_are_checked_and_gated() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.bridges = vec![BridgeInfo {
        name: "br0".into(),
        vlan_filtering: false,
    }];
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let (status, body) = admin
        .post(
            "/networks",
            json!({ "name": "lan", "spec": { "bridge": "br0" } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // 섞인 판: 옛 노드는 이 칸을 풀지 못한다.
    env.without_feature(NIC_MULTIQUEUE).await;
    let (status, body) = admin
        .post("/vms", request("a", 4, json!({ "queues": 4 })))
        .await;
    code(status, &body, StatusCode::CONFLICT, "cluster_upgrading");
    // 1은 큐 하나(없음)로 저장하므로 섞인 판에서도 된다.
    let (status, body) = admin
        .post("/vms", request("one", 1, json!({ "queues": 1 })))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["spec"]["nics"][0].get("queues").is_none(), "{body}");
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.features.push(NIC_MULTIQUEUE.into());
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();

    for (nic, cores) in [
        (json!({ "queues": 0 }), 4),
        (json!({ "queues": 17 }), 32),
        (json!({ "queues": 2, "model": "e1000e" }), 4),
        // vCPU보다 많은 큐
        (json!({ "queues": 4 }), 2),
        // tap이 없는 user 네트워크
        (json!({ "queues": 2, "network": "user" }), 4),
    ] {
        let (status, body) = admin.post("/vms", request("bad", cores, nic)).await;
        code(status, &body, StatusCode::BAD_REQUEST, "invalid_nic");
    }
    // 핫플러그 상한(`max_vcpus`)까지는 된다.
    let mut req = request("max", 2, json!({ "queues": 4 }));
    req["spec"]["cpu"]["max_vcpus"] = 4.into();
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = admin
        .post("/vms", request("a", 4, json!({ "queues": 4 })))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["spec"]["nics"][0]["queues"], 4, "{body}");

    // 켜진 VM의 큐 바꾸기는 409 `vm_running`, 다른 바꾸기는 그대로 된다.
    let started = admin.act("a", "start").await;
    assert_eq!(started["status"]["state"], "succeeded", "{started}");
    let (_, vm) = admin.get("/vms/a").await;
    let mut spec = vm["spec"].clone();
    spec["nics"][0]["queues"] = 2.into();
    let (status, body) = admin
        .put("/vms/a", json!({ "spec": spec.clone() }), None)
        .await;
    code(status, &body, StatusCode::CONFLICT, "vm_running");
    let stopped = admin.act("a", "stop").await;
    assert_eq!(stopped["status"]["state"], "succeeded", "{stopped}");
    spec["power"] = "stopped".into();
    let (status, body) = admin.put("/vms/a", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["nics"][0]["queues"], 2, "{body}");
}
