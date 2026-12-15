//! 계획 107-2 API: 네트워크 영역 CRUD·뷰, 영역 관리자(`ZoneTicker`), 영역 꼴 네트워크 만들기, 커널 네트워크 IPAM, 섞인 판
//! 409, 내장 DHCP 배치 조건. 저장소는 FakeStorage 없이도 되는 것만 쓴다(디스크 없는 VM — CI check에 qemu-img가 없다).

mod common;

use common::{Env, vm_request};
use orbivisor_api::ZoneTicker;
use orbivisor_types::network::{Network, NetworkSpec};
use orbivisor_types::network_zone::NetworkZoneSpec;
use orbivisor_types::node::{
    BridgeInfo, KERNEL_DHCP, KERNEL_IPAM, NETWORK_ZONES, NodeSpec, NodeStatus,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::sdn::{SDN_NAME, Sdn, SdnCentral, SdnPhase, SdnSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

async fn node_status(env: &Env, change: impl FnOnce(&mut NodeStatus)) {
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    change(&mut node.status);
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
}

async fn bridges(env: &Env, list: &[(&str, bool)]) {
    let list: Vec<BridgeInfo> = list
        .iter()
        .map(|(name, vlan_filtering)| BridgeInfo {
            name: name.to_string(),
            vlan_filtering: *vlan_filtering,
        })
        .collect();
    node_status(env, |s| s.bridges = list).await;
}

/// 저장소에 바로 만든 네트워크(옛 API 꼴·SDN 준비 없이)
async fn stored_network(env: &Env, name: &str, spec: Value) {
    let n: Network = Resource::new(name, serde_json::from_value::<NetworkSpec>(spec).unwrap());
    env.cluster.create(&n).await.unwrap();
}

/// 세워진 SDN(중앙 하나 — OVN은 부르지 않는다)
async fn ready_sdn(env: &Env) {
    let mut sdn: Sdn = Resource::new(SDN_NAME, SdnSpec::default());
    sdn.status.phase = SdnPhase::Ready;
    sdn.status.centrals = vec![SdnCentral {
        node: env.node,
        address: "10.1.0.5".parse().unwrap(),
    }];
    env.cluster.create(&sdn).await.unwrap();
}

fn zone_names(list: &Value) -> Vec<String> {
    let mut names: Vec<String> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    names
}

fn vm_on(name: &str, nics: Value) -> Value {
    let mut req = vm_request(name);
    req["spec"]["nics"] = nics;
    req
}

#[tokio::test]
async fn zones_crud_permissions_and_views() {
    let env = Env::start().await;
    let admin = env.admin().await;
    bridges(&env, &[("vmbr0", true)]).await;

    let (status, z) = admin
        .post(
            "/network-zones",
            json!({ "name": "lan", "spec": { "backing": { "kind": "bridge", "bridge": "vmbr0" },
                "description": "office", "tags": { "start": 100, "end": 199 } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{z}");
    assert_eq!(
        (
            &z["networks"],
            &z["nodes_ready"],
            &z["nodes_total"],
            &z["vlan_aware"],
            &z["usable"]
        ),
        (&json!(0), &json!(1), &json!(1), &json!(true), &json!(true))
    );
    // 같은 뒷받침은 영역 하나
    let (status, body) = admin
        .post(
            "/network-zones",
            json!({ "name": "lan2", "spec": { "backing": { "kind": "bridge", "bridge": "vmbr0" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "zone_backing_in_use");
    // 검증 400(브리지 영역의 MTU·관리 브리지 이름)
    for spec in [
        json!({ "backing": { "kind": "bridge", "bridge": "vmbr1" }, "mtu": 1400 }),
        json!({ "backing": { "kind": "bridge", "bridge": "oplv5" } }),
        json!({ "backing": { "kind": "overlay" }, "tags": { "start": 1, "end": 2 } }),
    ] {
        let (status, body) = admin
            .post("/network-zones", json!({ "name": "bad", "spec": spec }))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{spec}: {body}");
    }
    // 오버레이 영역은 SDN이 없으면 쓸 수 없다(까닭과 함께).
    let (status, o) = admin
        .post(
            "/network-zones",
            json!({ "name": "ovl", "spec": { "backing": { "kind": "overlay" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{o}");
    assert_eq!(
        (&o["usable"], &o["reason"]),
        (&json!(false), &json!("sdn_not_ready"))
    );

    // 읽기는 viewer도, 쓰기는 루트 admin만(403)
    let viewer = env.user("alice", "viewer").await;
    let (status, list) = viewer.get("/network-zones").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(zone_names(&list), ["lan", "ovl"]);
    let (status, one) = viewer.get("/network-zones/lan").await;
    assert_eq!(
        (status, &one["spec"]["description"]),
        (StatusCode::OK, &json!("office"))
    );
    let operator = env.user("bob", "operator").await;
    let (status, body) = operator
        .post(
            "/network-zones",
            json!({ "name": "vx", "spec": { "backing": { "kind": "vxlan" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _) = operator.delete("/network-zones/ovl").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 바꾸기: 설명·태그 범위는 되고, 뒷받침은 409 `zone_immutable`
    let (status, z) = admin
        .put(
            "/network-zones/lan",
            json!({ "spec": { "backing": { "kind": "bridge", "bridge": "vmbr0" }, "description": "new" } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{z}");
    assert_eq!(
        z["spec"],
        json!({ "backing": { "kind": "bridge", "bridge": "vmbr0" }, "description": "new" })
    );
    let (status, body) = admin
        .put(
            "/network-zones/lan",
            json!({ "spec": { "backing": { "kind": "bridge", "bridge": "vmbr1" } } }),
            None,
        )
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("zone_immutable"))
    );

    // 지우기: 영역의 네트워크가 있으면 409 `zone_in_use`, 없으면 지운다.
    stored_network(&env, "office", json!({ "bridge": "vmbr0", "vlan": 120 })).await;
    let (_, z) = admin.get("/network-zones/lan").await;
    assert_eq!(z["networks"], 1);
    let (status, body) = admin.delete("/network-zones/lan").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("zone_in_use"))
    );
    assert_eq!(body["details"]["networks"], 1);
    let (status, _) = admin.delete("/network-zones/ovl").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = admin.get("/network-zones/ovl").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_keeper_makes_zones_for_existing_networks() {
    let env = Env::start().await;
    stored_network(&env, "lan", json!({ "bridge": "vmbr0" })).await;
    stored_network(&env, "dmz", json!({ "bridge": "vmbr0", "vlan": 20 })).await;
    stored_network(&env, "iso", json!({ "vxlan": { "vni": 5 } })).await;
    stored_network(
        &env,
        "wan",
        json!({ "sdn": { "provider": { "physnet": "ext" } } }),
    )
    .await;
    // 이름이 겹치는 영역(다른 뒷받침)
    let taken: Resource<NetworkZoneSpec, _> = Resource::new(
        "vxlan",
        serde_json::from_value::<NetworkZoneSpec>(
            json!({ "backing": { "kind": "bridge", "bridge": "br9" } }),
        )
        .unwrap(),
    );
    env.cluster.create(&taken).await.unwrap();
    let ticker = ZoneTicker::new(env.state.clone());
    let mut made = ticker.tick_once().await;
    made.sort();
    assert_eq!(made, ["bridge-vmbr0", "physnet-ext", "vxlan-2"]);
    let (_, zones) = env.cluster.list::<NetworkZoneSpec>().unwrap();
    let vx = zones.iter().find(|z| z.name == "vxlan-2").unwrap();
    assert_eq!(
        serde_json::to_value(&vx.spec.backing).unwrap(),
        json!({ "kind": "vxlan" })
    );
    assert!(!vx.spec.description.is_empty());
    // 다시 돌려도 그대로
    assert!(ticker.tick_once().await.is_empty());
    // SDN이 세워지면 overlay 영역도
    ready_sdn(&env).await;
    assert_eq!(ticker.tick_once().await, ["overlay"]);
    assert!(ticker.tick_once().await.is_empty());
    // 옛 노드가 남았으면 만들지 않는다.
    stored_network(&env, "iso2", json!({ "bridge": "vmbr7" })).await;
    env.without_feature(NETWORK_ZONES).await;
    assert!(ticker.tick_once().await.is_empty());
}

#[tokio::test]
async fn networks_are_created_in_zones() {
    let env = Env::start().await;
    let admin = env.admin().await;
    bridges(&env, &[("vmbr0", true)]).await;
    for (name, backing) in [
        ("lan", json!({ "kind": "bridge", "bridge": "vmbr0" })),
        ("vx", json!({ "kind": "vxlan" })),
        ("ovl", json!({ "kind": "overlay" })),
        ("ext", json!({ "kind": "physnet", "physnet": "ext" })),
        ("gone", json!({ "kind": "bridge", "bridge": "vmbr9" })),
    ] {
        let spec = if name == "vx" {
            json!({ "backing": backing, "mtu": 1400, "tags": { "start": 1000, "end": 1001 } })
        } else {
            json!({ "backing": backing })
        };
        let (status, body) = admin
            .post("/network-zones", json!({ "name": name, "spec": spec }))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let create = |name: &str, extra: Value| {
        let mut body = json!({ "name": name });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body
    };
    // bridge: 태그 = VLAN, 없으면 태그 없음. 저장 스펙은 옛 꼴과 같다.
    let (status, n) = admin
        .post(
            "/networks",
            create("office", json!({ "zone": "lan", "tag": 20 })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{n}");
    assert_eq!(n["spec"], json!({ "bridge": "vmbr0", "vlan": 20 }));
    let (_, n) = admin
        .post("/networks", create("flat", json!({ "zone": "lan" })))
        .await;
    assert_eq!(n["spec"], json!({ "bridge": "vmbr0" }));
    // vxlan: 태그가 없으면 영역 범위의 가장 작은 빈 VNI, 영역 MTU
    let (status, n) = admin
        .post(
            "/networks",
            create(
                "t1",
                json!({ "zone": "vx", "spec": { "subnets": [{ "cidr": "10.9.0.0/24" }] } }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{n}");
    assert_eq!(
        n["spec"],
        json!({ "vxlan": { "vni": 1000 }, "mtu": 1400, "subnets": [{ "cidr": "10.9.0.0/24" }] })
    );
    let (_, n) = admin
        .post(
            "/networks",
            create("t2", json!({ "zone": "vx", "spec": { "mtu": 1300 } })),
        )
        .await;
    assert_eq!(n["spec"], json!({ "vxlan": { "vni": 1001 }, "mtu": 1300 }));
    // 범위가 다 차면 409, 직접 준 같은 VNI도 409
    let (status, body) = admin
        .post("/networks", create("t3", json!({ "zone": "vx" })))
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("vni_in_use"))
    );
    let (status, body) = admin
        .post(
            "/networks",
            create("t3", json!({ "zone": "vx", "tag": 1000 })),
        )
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("vni_in_use"))
    );
    let (status, n) = admin
        .post("/networks", create("t3", json!({ "zone": "vx", "tag": 5 })))
        .await;
    assert_eq!(
        (status, &n["spec"]["vxlan"]["vni"]),
        (StatusCode::CREATED, &json!(5))
    );
    // 영역과 뒷받침 칸을 함께, 없는 영역, 쓸 수 없는 영역, overlay 태그
    let (status, body) = admin
        .post(
            "/networks",
            create("x", json!({ "zone": "lan", "spec": { "bridge": "vmbr0" } })),
        )
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::BAD_REQUEST, &json!("zone_with_backing"))
    );
    let (status, body) = admin
        .post("/networks", create("x", json!({ "zone": "nope" })))
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::NOT_FOUND, &json!("zone_not_found"))
    );
    let (status, body) = admin
        .post("/networks", create("x", json!({ "zone": "gone" })))
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("zone_unusable"))
    );
    assert_eq!(body["details"]["reason"], "bridge_missing");
    let (status, body) = admin
        .post("/networks", create("x", json!({ "zone": "ovl" })))
        .await;
    assert_eq!(
        body["details"]["reason"], "sdn_not_ready",
        "{status} {body}"
    );
    let (status, body) = admin
        .post(
            "/networks",
            create("x", json!({ "tag": 5, "spec": { "vxlan": { "vni": 77 } } })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // SDN이 서면 overlay·physnet(그 physnet이 준비된 노드가 있을 때) — 옛 꼴과 같은 스펙
    ready_sdn(&env).await;
    let (status, body) = admin
        .post("/networks", create("x", json!({ "zone": "ovl", "tag": 3 })))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, n) = admin
        .post("/networks", create("tenant", json!({ "zone": "ovl" })))
        .await;
    assert_eq!(
        (status, &n["spec"]),
        (StatusCode::CREATED, &json!({ "sdn": {} })),
        "{n}"
    );
    let (status, body) = admin
        .post(
            "/networks",
            create("wan", json!({ "zone": "ext", "tag": 30 })),
        )
        .await;
    assert_eq!(
        body["details"]["reason"], "physnet_missing",
        "{status} {body}"
    );
    node_status(&env, |s| {
        s.sdn = Some(
            serde_json::from_value(json!({
                "chassis": "ready",
                "physnets": [{ "name": "ext", "bridge": "br-ext", "ready": true }]
            }))
            .unwrap(),
        )
    })
    .await;
    let (status, n) = admin
        .post(
            "/networks",
            create("wan", json!({ "zone": "ext", "tag": 30 })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{n}");
    assert_eq!(
        n["spec"],
        json!({ "sdn": { "provider": { "physnet": "ext", "vlan": 30 } } })
    );
    // 비관리자의 만들기는 펼친 뒤 지금 규칙대로 막힌다.
    let operator = env.user("bob", "operator").await;
    let (status, _) = operator
        .post(
            "/networks",
            create("op-lan", json!({ "zone": "lan", "tag": 40 })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn kernel_networks_get_ipam() {
    let env = Env::start().await;
    let admin = env.admin().await;
    // 커널 네트워크 서브넷: API로 만든다(vxlan — 폴더 `network.config`, bridge — 루트 admin).
    let (status, n) = admin
        .post(
            "/networks",
            json!({ "name": "iso", "spec": { "vxlan": { "vni": 10 }, "subnets": [{ "cidr": "10.10.0.0/29" }] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{n}");
    let (status, n) = admin
        .post(
            "/networks",
            json!({ "name": "lan", "spec": { "bridge": "vmbr0", "subnets": [{
                "cidr": "192.168.5.0/24", "dhcp": false, "gateway": "192.168.5.1",
                "pools": [{ "start": "192.168.5.100", "end": "192.168.5.199" }] }] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{n}");
    // IPv6 DHCP는 커널 네트워크에 없다(400 invalid_subnet).
    let (status, body) = admin
        .post(
            "/networks",
            json!({ "name": "v6", "spec": { "vxlan": { "vni": 11 }, "subnets": [{ "cidr": "fd00::/64", "dhcp": true }] } }),
        )
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::BAD_REQUEST, &json!("invalid_subnet"))
    );
    stored_network(&env, "plain", json!({ "vxlan": { "vni": 12 } })).await;

    // 자동 주소, 직접 준 주소, 같은 주소 409
    let (status, a) = admin
        .post(
            "/vms",
            vm_on("a", json!([{ "network": "iso", "model": "virtio" }])),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{a}");
    assert_eq!(a["spec"]["nics"][0]["ips"], json!(["10.10.0.2"]));
    let (status, b) = admin
        .post(
            "/vms",
            vm_on(
                "b",
                json!([{ "network": "iso", "model": "virtio", "ips": ["10.10.0.6"] }]),
            ),
        )
        .await;
    assert_eq!(
        (status, &b["spec"]["nics"][0]["ips"]),
        (StatusCode::CREATED, &json!(["10.10.0.6"]))
    );
    let (status, body) = admin
        .post(
            "/vms",
            vm_on(
                "c",
                json!([{ "network": "iso", "model": "virtio", "ips": ["10.10.0.6"] }]),
            ),
        )
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("ip_in_use"))
    );
    // /29의 .2~.6: .3·.4·.5를 쓰면 다 찬다.
    for name in ["c", "d", "e"] {
        let (status, body) = admin
            .post(
                "/vms",
                vm_on(name, json!([{ "network": "iso", "model": "virtio" }])),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = admin
        .post(
            "/vms",
            vm_on("f", json!([{ "network": "iso", "model": "virtio" }])),
        )
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("ip_exhausted"))
    );
    // 서브넷 없는 커널 네트워크의 주소·서브넷 있는 NIC의 cloud-init 주소
    let (status, body) = admin
        .post(
            "/vms",
            vm_on(
                "g",
                json!([{ "network": "plain", "model": "virtio", "ips": ["10.0.0.5"] }]),
            ),
        )
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::BAD_REQUEST, &json!("ips_without_subnet"))
    );
    let mut req = vm_on("g", json!([{ "network": "lan", "model": "virtio" }]));
    req["spec"]["cloud_init"] = json!({ "networks": [{ "ipv4": { "mode": "dhcp" } }] });
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::BAD_REQUEST, &json!("cloud_init_managed_nic"))
    );
    // 브리지 네트워크(물리 망): 비관리자는 풀 안 주소만
    let operator = env.user("bob", "operator").await;
    let (status, body) = operator
        .post(
            "/vms",
            vm_on(
                "h",
                json!([{ "network": "lan", "model": "virtio", "ips": ["192.168.5.1"] }]),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = operator
        .post(
            "/vms",
            vm_on(
                "h",
                json!([{ "network": "lan", "model": "virtio", "ips": ["192.168.5.20"] }]),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("bridge network"),
        "{body}"
    );
    let (status, h) = operator
        .post(
            "/vms",
            vm_on("h", json!([{ "network": "lan", "model": "virtio" }])),
        )
        .await;
    assert_eq!(
        (status, &h["spec"]["nics"][0]["ips"]),
        (StatusCode::CREATED, &json!(["192.168.5.100"]))
    );
    let (status, body) = admin
        .post(
            "/vms",
            vm_on(
                "i",
                json!([{ "network": "lan", "model": "virtio", "ips": ["192.168.5.20"] }]),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // 서브넷을 더하면 주소 없는 NIC가 받는다. 주소는 `/ips`로 본다.
    let (status, body) = admin
        .post(
            "/vms",
            vm_on("j", json!([{ "network": "plain", "model": "virtio" }])),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, n) = admin
        .patch(
            "/networks/plain",
            json!({ "subnets": [{ "cidr": "10.12.0.0/24", "dhcp": false }] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{n}");
    let (_, j) = admin.get("/vms/j").await;
    assert_eq!(j["spec"]["nics"][0]["ips"], json!(["10.12.0.2"]));
    let (status, ips) = admin.get("/networks/plain/ips").await;
    assert_eq!(status, StatusCode::OK, "{ips}");
    assert_eq!(ips["subnets"][0]["used"], 1);
    assert_eq!(ips["allocations"][0]["ips"], json!(["10.12.0.2"]));
    assert!(ips["live_error"].is_null(), "{ips}");
    // 브리지 네트워크의 서브넷 바꾸기는 루트 admin
    let (status, _) = operator
        .patch("/networks/lan", json!({ "subnets": [] }), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // 서브넷 없는 커널 네트워크의 주소 보기는 409
    stored_network(&env, "bare", json!({ "bridge": "vmbr3" })).await;
    let (status, body) = admin.get("/networks/bare/ips").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("network_immutable"))
    );
}

#[tokio::test]
async fn mixed_versions_refuse_zones_and_kernel_subnets() {
    let env = Env::start().await;
    let admin = env.admin().await;
    env.without_feature(NETWORK_ZONES).await;
    env.without_feature(KERNEL_IPAM).await;
    for (path, body) in [
        (
            "/network-zones",
            json!({ "name": "vx", "spec": { "backing": { "kind": "vxlan" } } }),
        ),
        ("/networks", json!({ "name": "n", "zone": "vx" })),
        (
            "/networks",
            json!({ "name": "n", "spec": { "vxlan": { "vni": 3 }, "subnets": [{ "cidr": "10.0.0.0/24" }] } }),
        ),
    ] {
        let (status, body) = admin.post(path, body).await;
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::CONFLICT, &json!("cluster_upgrading")),
            "{path}"
        );
    }
    stored_network(&env, "plain", json!({ "vxlan": { "vni": 4 } })).await;
    let (status, body) = admin
        .patch(
            "/networks/plain",
            json!({ "subnets": [{ "cidr": "10.0.0.0/24" }] }),
            None,
        )
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("cluster_upgrading"))
    );
    // 읽기는 된다(빈 목록).
    let (status, list) = admin.get("/network-zones").await;
    assert_eq!((status, &list["items"]), (StatusCode::OK, &json!([])));
}

#[tokio::test]
async fn kernel_dhcp_nics_need_a_kernel_dhcp_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    node_status(&env, |s| {
        s.bridges = vec![BridgeInfo {
            name: "oplv20".into(),
            vlan_filtering: false,
        }]
    })
    .await;
    stored_network(
        &env,
        "iso",
        json!({ "vxlan": { "vni": 20 }, "subnets": [{ "cidr": "10.20.0.0/24" }] }),
    )
    .await;
    stored_network(
        &env,
        "fixed",
        json!({ "vxlan": { "vni": 21 }, "subnets": [{ "cidr": "10.21.0.0/24", "dhcp": false }] }),
    )
    .await;
    node_status(&env, |s| {
        s.bridges.push(BridgeInfo {
            name: "oplv21".into(),
            vlan_filtering: false,
        })
    })
    .await;
    let running = |name: &str, network: &str| {
        let mut req = vm_on(name, json!([{ "network": network, "model": "virtio" }]));
        req["spec"]["power"] = json!("running");
        req
    };
    // 주소 있는 커널 NIC는 노드 방화벽(포트 보안)이 있어야 한다.
    let (status, body) = admin.post("/vms", running("a", "fixed")).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("no_node")),
        "{body}"
    );
    assert!(
        body["message"].as_str().unwrap().contains("firewall"),
        "{body}"
    );
    node_status(&env, |s| s.firewall = true).await;
    let (status, body) = admin.post("/vms", running("a", "fixed")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // DHCP 서브넷 NIC는 `kernel-dhcp`를 알리는 노드만
    let (status, body) = admin.post("/vms", running("b", "iso")).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("no_node")),
        "{body}"
    );
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("kernel_dhcp_unsupported"),
        "{body}"
    );
    node_status(&env, |s| s.features.push(KERNEL_DHCP.into())).await;
    let (status, body) = admin.post("/vms", running("b", "iso")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
