//! 포트 미러링(계획 183)의 API: 만들기·바꾸기·지우기, 빠지는 NIC, 권한, 섞인 버전.

mod common;

use common::{Client, Env, vm_request};
use orbivisor_types::node::{NodeSpec, PORT_MIRROR};
use orbivisor_types::port_mirror::{MAX_PORT_MIRRORS, MirrorProblem, NodeMirror};
use reqwest::StatusCode;
use serde_json::{Value, json};

const PATH: &str = "/port-mirrors";

/// 브리지 네트워크 `lan`에 NIC 하나씩 둔 VM. (id, MAC)들을 돌려준다.
async fn setup(env: &Env, admin: &Client, vms: &[&str]) -> Vec<(String, String)> {
    env.with_feature(PORT_MIRROR).await;
    let net = json!({ "name": "lan", "spec": { "bridge": "vmbr0" } });
    let (s, b) = admin.post("/networks", net).await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    let mut out = Vec::new();
    for name in vms {
        let mut req = vm_request(name);
        req["spec"]["nics"] = json!([{ "network": "lan", "model": "virtio" }]);
        let (s, b) = admin.post("/vms", req).await;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        let (_, vm) = admin.get(&format!("/vms/{name}")).await;
        let text = |v: &Value| v.as_str().unwrap().to_owned();
        out.push((text(&vm["id"]), text(&vm["spec"]["nics"][0]["mac"])));
    }
    out
}

fn to_vm(vm: &(String, String)) -> Value {
    json!({ "kind": "vm", "vm": vm.0, "mac": vm.1 })
}

#[tokio::test]
async fn a_mirror_is_created_changed_and_deleted() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let vms = setup(&env, &admin, &["web", "db", "ids"]).await;
    let (_, lan) = admin.get("/networks/lan").await;

    let spec =
        json!({ "source": { "network": lan["id"] }, "destination": to_vm(&vms[2]), "vni": 5 });
    let (s, m) = admin
        .post(PATH, json!({ "name": "ids", "spec": spec }))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{m}");
    // 서버가 VNI를 고르고, 도착 NIC는 출발에서 빠진다.
    assert_eq!(m["spec"]["vni"], 0xff_ffff);
    assert_eq!(m["spec"]["limit_mbps"], 1000);
    assert_eq!(m["nics"], 2);
    assert_eq!(
        m["skipped"],
        json!([{ "vm": vms[2].0, "nic": 0, "reason": "destination" }])
    );

    // 그 VNI로 VXLAN 네트워크를 만들지 못한다.
    let net = json!({ "name": "vx", "spec": { "vxlan": { "vni": 0xff_ffff } } });
    let (s, b) = admin.post("/networks", net).await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::CONFLICT, &json!("vni_in_use")),
        "{b}"
    );

    // 노드의 보고가 보인다.
    let id = m["id"].as_str().unwrap().parse().unwrap();
    let node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    let mut status = node.status.clone();
    status.mirrors = vec![NodeMirror {
        id,
        nics: 0,
        error: Some(MirrorProblem::DestinationStopped),
    }];
    let write = env.cluster.update_status::<NodeSpec>(env.node, &status);
    write.await.unwrap();
    let (_, list) = admin.get(PATH).await;
    assert_eq!(
        list["items"][0]["nodes"],
        json!([{ "node": env.node, "nics": 0, "error": { "kind": "destination_stopped" } }])
    );

    // 바꿔도 VNI는 그대로다.
    let spec = json!({
        "source": { "vms": [vms[0].0] }, "source_mac": vms[0].1, "direction": "out",
        "destination": { "kind": "collector", "address": "192.0.2.9", "protocol": "gre", "id": 9 },
    });
    let put = json!({ "spec": spec });
    let (s, b) = admin.put("/port-mirrors/ids", put.clone(), Some(1)).await;
    assert_eq!(s, StatusCode::PRECONDITION_FAILED, "{b}");
    let (s, b) = admin.put("/port-mirrors/ids", put, None).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["spec"]["vni"], 0xff_ffff);
    assert_eq!((&b["nics"], &b["skipped"]), (&json!(1), &json!([])));

    let (s, _) = admin.delete("/port-mirrors/ids").await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(
        admin.get("/port-mirrors/ids").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn bad_requests_and_limits() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let vms = setup(&env, &admin, &["web", "ids"]).await;
    let post = async |name: &str, spec: Value| {
        admin
            .post(PATH, json!({ "name": name, "spec": spec }))
            .await
    };
    let web = json!({ "vms": [vms[0].0] });
    let nobody = "00000000-0000-0000-0000-000000000001";
    for (spec, says) in [
        (
            json!({ "source": { "vms": [nobody] }, "destination": to_vm(&vms[1]) }),
            "source: VM",
        ),
        (
            json!({ "source": { "network": nobody }, "destination": to_vm(&vms[1]) }),
            "source: network",
        ),
        (
            json!({ "source": { "folder": nobody }, "destination": to_vm(&vms[1]) }),
            "source: VM folder",
        ),
        (
            json!({ "source": web, "source_mac": vms[1].1, "destination": to_vm(&vms[1]) }),
            "no bridged NIC",
        ),
        (
            json!({ "source": web, "destination": { "kind": "vm", "vm": vms[1].0, "mac": vms[0].1 } }),
            "no bridged NIC",
        ),
        (
            json!({ "source": web, "destination": to_vm(&vms[1]), "until": 5 }),
            "future",
        ),
        (
            json!({ "source": web, "destination": { "kind": "collector", "address": "2001:db8::9", "id": 1 } }),
            "IPv4",
        ),
    ] {
        let (s, b) = post("m", spec).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
        assert!(b["message"].as_str().unwrap().contains(says), "{says}: {b}");
    }
    // 노드 자신에게는 보내지 못한다.
    let node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    let mut status = node.status.clone();
    status.underlay = Some("192.0.2.1".parse().unwrap());
    let write = env.cluster.update_status::<NodeSpec>(env.node, &status);
    write.await.unwrap();
    let collector = |ip: &str, protocol: &str| {
        json!({ "source": web, "destination":
            { "kind": "collector", "address": ip, "protocol": protocol, "id": 7 } })
    };
    let (s, b) = post("self", collector("192.0.2.1", "gre")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    assert!(b["message"].as_str().unwrap().contains("of node"), "{b}");
    // 한 수집기에서 번호는 하나뿐이다. ERSPAN II·III형은 번호를 나눠 쓰고 GRE는 따로다.
    let (s, b) = post("c1", collector("192.0.2.9", "erspan")).await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    let (s, b) = post("c2", collector("192.0.2.9", "erspan3")).await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::CONFLICT, &json!("mirror_session_in_use")),
        "{b}"
    );
    let (s, b) = post("c2", collector("192.0.2.9", "gre")).await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    let put = |spec: Value| admin.put("/port-mirrors/c1", json!({ "spec": spec }), None);
    let (s, b) = put(collector("192.0.2.9", "erspan3")).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let (s, b) = put(collector("192.0.2.9", "gre")).await;
    assert_eq!(b["code"], "mirror_session_in_use", "{s} {b}");
    for name in ["c1", "c2"] {
        admin.delete(&format!("{PATH}/{name}")).await;
    }
    let good = json!({ "source": web, "destination": to_vm(&vms[1]) });
    for n in 0..MAX_PORT_MIRRORS {
        let (s, b) = post(&format!("m{n}"), good.clone()).await;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        assert_eq!(b["spec"]["vni"], 0xff_ffff - n);
    }
    let (s, b) = post("more", good.clone()).await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::CONFLICT, &json!("port_mirror_limit")),
        "{b}"
    );
    env.without_feature(PORT_MIRROR).await;
    let (s, b) = post("old", good).await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::CONFLICT, &json!("cluster_upgrading")),
        "{b}"
    );
    // 옛 버전이 섞여도 지울 수는 있다.
    assert_eq!(
        admin.delete("/port-mirrors/m0").await.0,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn only_administrators_copy_traffic() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let vms = setup(&env, &admin, &["web", "ids"]).await;
    let body = json!({ "name": "m", "spec": {
        "source": { "vms": [vms[0].0] }, "direction": "in", "destination": to_vm(&vms[1]) } });
    let operator = env.user("op", "operator").await;
    assert_eq!(
        operator.post(PATH, body.clone()).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(admin.post(PATH, body.clone()).await.0, StatusCode::CREATED);
    let put = json!({ "spec": body["spec"] });
    assert_eq!(
        operator.put("/port-mirrors/m", put, None).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        operator.delete("/port-mirrors/m").await.0,
        StatusCode::FORBIDDEN
    );
    // 자기 VM이 미러링되는 것은 보인다. 도착은 알리지 않는다.
    let (s, b) = operator.get("/vms/web/port-mirrors").await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b, json!([{ "mirror": "m", "nic": 0, "direction": "in" }]));
    assert_eq!(operator.get("/vms/ids/port-mirrors").await.1, json!([]));
}
