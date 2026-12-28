//! 계획 185 EVPN 영역의 API: 기능 게이트(409 `cluster_upgrading`), VNI 범위, VTEP 검사, 비밀번호 가림과 이어 쓰기.

mod common;

use common::Env;
use orbivisor_types::network_zone::NetworkZoneSpec;
use orbivisor_types::node::{EVPN_ZONE, NodeSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

fn zone(password: Option<&str>, tags: Value) -> Value {
    let mut n = json!({ "address": "10.0.0.3", "asn": 65000 });
    if let Some(p) = password {
        n["password"] = json!(p);
    }
    json!({ "backing": { "kind": "evpn" }, "tags": tags,
            "evpn": { "asn": 65010, "neighbors": [n], "vteps": ["10.0.0.3"] } })
}

fn tags(start: u32, end: u32) -> Value {
    json!({ "start": start, "end": end })
}

fn stored(env: &Env) -> Option<String> {
    let z = env.cluster.get_by_name::<NetworkZoneSpec>("fabric");
    let n = z
        .unwrap()
        .unwrap()
        .spec
        .evpn?
        .neighbors
        .into_iter()
        .next()?;
    n.password.map(|p| p.expose().to_string())
}

#[tokio::test]
async fn evpn_needs_every_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.features.retain(|f| f != EVPN_ZONE);
    (env.cluster
        .update_status::<NodeSpec>(env.node, &node.status))
    .await
    .unwrap();
    let body = json!({ "name": "fabric", "spec": zone(None, tags(100, 199)) });
    let (status, body) = admin.post("/network-zones", body).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("cluster_upgrading"))
    );
}

#[tokio::test]
async fn networks_stay_inside_the_vni_range() {
    let env = Env::start().await;
    let admin = env.admin().await;
    // 영역 없이 뒷받침 칸으로 물리망과 잇지 못한다.
    let direct =
        |vni: u32| json!({ "name": "direct", "spec": { "vxlan": { "vni": vni, "evpn": true } } });
    let (status, body) = admin.post("/networks", direct(100)).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::NOT_FOUND, &json!("zone_not_found"))
    );

    let mut no_tags = json!({ "name": "fabric", "spec": zone(None, Value::Null) });
    no_tags["spec"].as_object_mut().unwrap().remove("tags");
    let (status, body) = admin.post("/network-zones", no_tags).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let body = json!({ "name": "fabric", "spec": zone(None, tags(100, 101)) });
    let (status, body) = admin.post("/network-zones", body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, net) = admin
        .post("/networks", json!({ "name": "n1", "zone": "fabric" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{net}");
    assert_eq!(net["spec"]["vxlan"], json!({ "vni": 100, "evpn": true }));
    for req in [
        json!({ "name": "n2", "zone": "fabric", "tag": 500 }),
        direct(500),
    ] {
        let (status, body) = admin.post("/networks", req).await;
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::BAD_REQUEST, &json!("vni_not_allowed")),
            "{body}"
        );
    }
    let (_, shown) = admin.get("/network-zones/fabric").await;
    assert_eq!(shown["networks"], 1);
    // 있는 네트워크를 범위 밖에 두지 못한다.
    let (status, body) = admin
        .put(
            "/network-zones/fabric",
            json!({ "spec": zone(None, tags(101, 199)) }),
            None,
        )
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("zone_in_use")),
        "{body}"
    );
}

#[tokio::test]
async fn a_vtep_is_never_a_node_of_the_cluster() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.underlay = Some("10.0.0.3".parse().unwrap());
    (env.cluster
        .update_status::<NodeSpec>(env.node, &node.status))
    .await
    .unwrap();
    let body = json!({ "name": "fabric", "spec": zone(None, tags(100, 199)) });
    let (status, body) = admin.post("/network-zones", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("VTEP 10.0.0.3"),
        "{body}"
    );
}

#[tokio::test]
async fn the_password_stays_hidden_and_with_its_neighbor() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let body = json!({ "name": "fabric", "spec": zone(Some("s3cret"), tags(100, 199)) });
    let (status, made) = admin.post("/network-zones", body).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let (_, one) = admin.get("/network-zones/fabric").await;
    let (_, list) = admin.get("/network-zones").await;
    for shown in [&made, &one, &list] {
        assert!(!shown.to_string().contains("s3cret"), "{shown}");
    }
    assert_eq!(one["spec"]["evpn"]["neighbors"][0]["password"], "********");

    // 가린 채 되보내면 저장한 것을 둔다. 주소나 AS가 바뀌면 다시 받아야 한다.
    let mut spec = one["spec"].clone();
    spec["evpn"]["vteps"] = json!(["10.0.0.3", "10.0.0.4"]);
    let (status, body) = admin
        .put(
            "/network-zones/fabric",
            json!({ "spec": spec.clone() }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stored(&env).as_deref(), Some("s3cret"));
    spec["evpn"]["neighbors"][0]["address"] = json!("10.0.0.9");
    let (status, body) = admin
        .put("/network-zones/fabric", json!({ "spec": spec }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(stored(&env).as_deref(), Some("s3cret"));
}
