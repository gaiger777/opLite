//! HA 검사 API: 관리자만 만들고 바꾸고 지우며, 모두 읽는다. 노드 덮기·풀·이름·개수를 확인한다.

mod common;

use common::Env;
use orbivisor_types::ha_check::{HaCheckRole, HaCheckSpec, HaCheckTarget, MAX_HA_CHECKS};
use orbivisor_types::node::{HA_CHECKS, NodeSpec};
use orbivisor_types::resource::Resource;
use reqwest::StatusCode;
use serde_json::{Value, json};

fn check(name: &str, spec: Value) -> Value {
    json!({ "name": name, "spec": spec })
}

/// 이 노드의 `ha-checks` 기능 표시를 지운다(옛 노드 흉내).
async fn drop_ha_checks(env: &Env) {
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != HA_CHECKS);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
}

#[tokio::test]
async fn admins_manage_ha_checks_and_others_read() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let operator = env.user("operator", "operator").await;
    let viewer = env.user("viewer", "viewer").await;

    let spec = json!({ "role": "vm", "target": { "kind": "link", "iface": "bond0" } });
    let (status, body) = admin.post("/ha-checks", check("vmnet", spec)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // 기본값은 쓰지 않는다.
    assert_eq!(
        body["spec"],
        json!({ "role": "vm", "target": { "kind": "link", "iface": "bond0" } })
    );

    // 운영자는 읽기만 한다.
    let other = json!({ "role": "management", "target": { "kind": "link", "iface": "eth0" } });
    assert_eq!(
        operator
            .post("/ha-checks", check("other", other.clone()))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        operator
            .put("/ha-checks/vmnet", json!({ "spec": other }), None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        operator.delete("/ha-checks/vmnet").await.0,
        StatusCode::FORBIDDEN
    );
    let (status, list) = viewer.get("/ha-checks").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["items"][0]["name"], "vmnet");
    let (status, list) = operator.get("/ha-checks").await;
    assert_eq!(status, StatusCode::OK, "{list}");

    // 통째로 바꾼다. 노드 덮기가 저장되고 그대로 읽힌다.
    let spec = json!({
        "role": "vm",
        "target": { "kind": "ping", "addresses": ["10.0.0.1", "10.0.0.2"], "need": 2 },
        "on_fail": "warn",
        "grace_secs": 30,
        "nodes": { "node1": { "kind": "ping", "addresses": ["10.1.0.1"], "via": "bond1", "need": 1 } },
        "enabled": false
    });
    let (status, body) = admin
        .put("/ha-checks/vmnet", json!({ "spec": spec.clone() }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"], spec);
    let (status, body) = viewer.get("/ha-checks/vmnet").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"], spec);
    let stored = env
        .cluster
        .get_by_name::<HaCheckSpec>("vmnet")
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.spec.target_for("node1"),
        Some(&HaCheckTarget::Ping {
            addresses: vec!["10.1.0.1".parse().unwrap()],
            via: Some("bond1".into()),
            need: 1,
        })
    );

    assert_eq!(
        admin.delete("/ha-checks/vmnet").await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        viewer.get("/ha-checks/vmnet").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn invalid_checks_are_rejected() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let pool = |name: &str, backend: Value, shared: bool| json!({ "name": name, "spec": { "backend": backend, "shared": shared } });
    let dir = env.dir.path().to_str().unwrap();
    for body in [
        pool("nas", json!({ "kind": "dir", "path": dir }), true),
        pool("local", json!({ "kind": "dir", "path": dir }), false),
        pool(
            "thin",
            json!({ "kind": "lvm-thin", "vg": "vg0", "thinpool": "tp" }),
            false,
        ),
    ] {
        let (status, body) = admin.post("/storage-pools", body).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let shared_pool_message =
        "pool checks need a shared pool (nfs, cephfs, lvm-shared, rbd or shared dir)";
    for (name, spec, message) in [
        (
            "c",
            json!({ "role": "vm", "target": { "kind": "link", "iface": "eth0" }, "grace_secs": 9 }),
            "grace_secs 9 is out of range: use 10-600",
        ),
        (
            "c",
            json!({ "role": "vm", "target": { "kind": "link", "iface": "eth0" }, "on_fail": "fence",
                    "nodes": { "ghost": { "kind": "link", "iface": "eth1" } } }),
            "node \"ghost\" not found",
        ),
        (
            "c",
            json!({ "role": "storage", "target": { "kind": "pool", "name": "missing" } }),
            "storage pool \"missing\" not found",
        ),
        (
            "c",
            json!({ "role": "storage", "target": { "kind": "pool", "name": "thin" } }),
            shared_pool_message,
        ),
        (
            "c",
            json!({ "role": "storage", "target": { "kind": "pool", "name": "local" } }),
            shared_pool_message,
        ),
        (
            "c",
            json!({ "role": "storage", "target": { "kind": "pool", "name": "nas" },
                    "nodes": { "node1": { "kind": "pool", "name": "local" } } }),
            shared_pool_message,
        ),
        (
            "cluster-link-1",
            json!({ "role": "management", "target": { "kind": "link", "iface": "eth0" } }),
            "names starting with \"cluster-link-\" are reserved for the automatic cluster link checks",
        ),
    ] {
        let (status, body) = admin.post("/ha-checks", check(name, spec.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{spec}: {body}");
        assert_eq!(body["message"], message, "{spec}");
    }
    // 모르는 필드
    let (status, body) = admin
        .post(
            "/ha-checks",
            check(
                "c",
                json!({ "role": "vm", "target": { "kind": "link", "iface": "eth0", "x": 1 } }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 공유 풀은 받는다.
    let (status, body) = admin
        .post(
            "/ha-checks",
            check(
                "stor",
                json!({ "role": "storage", "target": { "kind": "pool", "name": "nas" } }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // 바꾸기도 같은 검사를 한다.
    let (status, body) = admin
        .put(
            "/ha-checks/stor",
            json!({ "spec": { "role": "storage", "target": { "kind": "pool", "name": "thin" } } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["message"], shared_pool_message);
}

/// 검사 수 상한(리스 갱신 크기)
#[tokio::test]
async fn at_most_64_checks() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for i in 1..MAX_HA_CHECKS {
        let c = Resource::new(
            format!("c{i}"),
            HaCheckSpec {
                role: HaCheckRole::Management,
                target: Some(HaCheckTarget::Link {
                    iface: "eth0".into(),
                }),
                when: None,
                on_fail: None,
                grace_secs: 10,
                nodes: Default::default(),
                enabled: true,
                observe: false,
            },
        );
        env.cluster.create(&c).await.unwrap();
    }
    let spec = json!({ "role": "management", "target": { "kind": "link", "iface": "eth0" } });
    let (status, body) = admin.post("/ha-checks", check("last", spec.clone())).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin.post("/ha-checks", check("extra", spec.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        "a cluster can have at most 64 HA checks; delete one first"
    );
    // 있는 검사는 바꿀 수 있다.
    let (status, body) = admin
        .put("/ha-checks/last", json!({ "spec": spec }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// 옛 노드가 있으면 새 종류를 쓰지 않는다.
#[tokio::test]
async fn checks_wait_for_all_nodes() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let spec = json!({ "role": "vm", "target": { "kind": "link", "iface": "eth0" } });
    let (status, _) = admin.post("/ha-checks", check("a", spec.clone())).await;
    assert_eq!(status, StatusCode::CREATED);

    drop_ha_checks(&env).await;
    let (status, body) = admin.post("/ha-checks", check("b", spec.clone())).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    let (status, body) = admin
        .put("/ha-checks/a", json!({ "spec": spec }), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    // 지우기는 된다.
    assert_eq!(admin.delete("/ha-checks/a").await.0, StatusCode::NO_CONTENT);
}

/// 이 노드의 `rule-builder` 기능 표시를 지운다(계획 82 전 노드 흉내).
async fn drop_rule_builder(env: &Env) {
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status
        .features
        .retain(|f| f != orbivisor_types::node::RULE_BUILDER);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
}

/// 다중 조건 검사(계획 82 §8): 만들고 읽고, 형식·펜싱 안전 규칙은 400(경로·가지와 함께), 옛 노드가 있으면 409.
#[tokio::test]
async fn when_checks_are_validated_with_the_fencing_safety_rules() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let viewer = env.user("viewer", "viewer").await;
    let dir = env.dir.path().to_str().unwrap();
    let (status, body) = admin
        .post(
            "/storage-pools",
            json!({ "name": "nas", "spec": { "backend": { "kind": "dir", "path": dir }, "shared": true } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let when = json!({ "kind": "any", "of": [{ "kind": "power_off" },
        { "kind": "all", "of": [{ "kind": "link", "iface": "bond0" }, { "kind": "pool", "name": "nas" }] }] });
    let spec = json!({ "role": "node", "when": when, "on_fail": "fence", "grace_secs": 30, "observe": true });
    let (status, body) = admin.post("/ha-checks", check("rack", spec.clone())).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["spec"], spec);
    let (status, body) = viewer.get("/ha-checks/rack").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"], spec);

    let hw = json!({ "kind": "all", "of": [{ "kind": "hardware", "component": "psu_redundancy" },
        { "kind": "hardware", "component": "fan" }] });
    for (body, message) in [
        (
            json!({ "role": "node", "when": hw, "on_fail": "fence", "grace_secs": 60 }),
            "the branch 'hardware(psu_redundancy) and hardware(fan)' has no direct evidence (a failed link, ping, pool or cluster link, or power off): hardware warnings or 'not' alone never trigger fence, use on_fail migrate or warn",
        ),
        (
            json!({ "role": "storage", "when": { "kind": "all", "of": [{ "kind": "link", "iface": "bond0" },
                { "kind": "not", "of": [{ "kind": "link", "iface": "eth9" }] }] }, "on_fail": "restart_elsewhere", "grace_secs": 29 }),
            "grace_secs 29 is too short for this check: use at least 30",
        ),
        (
            json!({ "role": "node", "when": { "kind": "not", "of": [{ "kind": "link", "iface": "bond0" }] } }),
            "at least one condition must be a positive 'if ...' condition: this tree is true when nothing fails",
        ),
        (
            json!({ "role": "vm", "target": { "kind": "link", "iface": "bond0" }, "when": when }),
            "give either target or when, not both",
        ),
        (
            json!({ "role": "vm", "target": { "kind": "link", "iface": "bond0" }, "observe": true }),
            "observe only applies to checks with a when condition",
        ),
        (
            json!({ "role": "vm", "when": { "kind": "all", "of": [{ "kind": "link", "iface": "a" }, { "kind": "pool", "name": "nas" }] } }),
            "when.of[1]: a pool target needs role storage or node, not vm",
        ),
        (
            json!({ "role": "node", "when": { "kind": "all", "of": [{ "kind": "link", "iface": "a" }, { "kind": "pool", "name": "missing" }] } }),
            "storage pool \"missing\" not found",
        ),
    ] {
        let (status, got) = admin.post("/ha-checks", check("bad", body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {got}");
        assert_eq!(got["message"], message, "{body}");
    }
    // 하드웨어만으로는 옮기기·경고까지만
    let (status, body) = admin
        .post(
            "/ha-checks",
            check(
                "hw",
                json!({ "role": "node", "when": hw, "on_fail": "migrate" }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // 옛 노드가 있으면 다중 조건·관찰·역할 node는 409, 단일 대상은 그대로 받는다.
    drop_rule_builder(&env).await;
    for spec in [
        json!({ "role": "vm", "when": { "kind": "all", "of": [{ "kind": "link", "iface": "a" }, { "kind": "link", "iface": "b" }] } }),
        json!({ "role": "node", "target": { "kind": "link", "iface": "a" } }),
    ] {
        let (status, body) = admin.post("/ha-checks", check("new", spec.clone())).await;
        assert_eq!(status, StatusCode::CONFLICT, "{spec}: {body}");
        assert_eq!(body["code"], "cluster_upgrading");
    }
    let (status, body) = admin
        .post(
            "/ha-checks",
            check(
                "plain",
                json!({ "role": "vm", "target": { "kind": "link", "iface": "a" } }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// 지금 평가: 노드마다 참·거짓·모름과 잎 값, 리더가 할 일. 노드가 아직 재지 않은 잎은 같은 대상을 재는 다른 검사·노드가
/// 알린 인터페이스로 본다. 관찰 기록 요약은 지난 7일의 `ha-check-observe` Task를 센다.
#[tokio::test]
async fn previews_a_when_check_and_counts_observations() {
    use orbivisor_types::ha_check::{CheckReport, CheckState};
    use orbivisor_types::node::{InterfaceKind, NodeHa, NodeInterface};
    use orbivisor_types::task::{TaskOp, TaskSpec, TaskState, TaskStatus};
    let env = Env::start().await;
    let admin = env.admin().await;
    let viewer = env.user("viewer", "viewer").await;
    // 이 노드: HA 가능, bond0은 carrier 없음, 저장한 단일 검사 `stor`(pool nas)가 실패로 보고됨
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.online = true;
    status.ha = Some(NodeHa {
        fencing: orbivisor_types::node::Fencing::Watchdog,
        recover_after_secs: 60,
        fence_after_secs: Some(10),
    });
    status.interfaces = vec![NodeInterface {
        name: "bond0".into(),
        kind: InterfaceKind::Bond,
        state: "down".into(),
        carrier: Some(false),
        speed_mbps: None,
        mac: None,
        master: None,
        addresses: vec![],
        bond: None,
        mtu: None,
        parent: None,
        vlan_id: None,
        lldp: None,
        admin_up: None,
    }];
    status.checks = vec![CheckReport::new(
        "stor",
        CheckState::Failing,
        Some("nas is not responding".into()),
        Some(1),
    )];
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let dir = env.dir.path().to_str().unwrap();
    let (code, body) = admin
        .post(
            "/storage-pools",
            json!({ "name": "nas", "spec": { "backend": { "kind": "dir", "path": dir }, "shared": true } }),
        )
        .await;
    assert_eq!(code, StatusCode::CREATED, "{body}");
    let (code, body) = admin
        .post(
            "/ha-checks",
            check(
                "stor",
                json!({ "role": "storage", "target": { "kind": "pool", "name": "nas" } }),
            ),
        )
        .await;
    assert_eq!(code, StatusCode::CREATED, "{body}");

    let when = json!({ "kind": "any", "of": [{ "kind": "power_off" },
        { "kind": "all", "of": [{ "kind": "link", "iface": "bond0" }, { "kind": "pool", "name": "nas" }] }] });
    let body =
        json!({ "spec": { "role": "node", "when": when, "on_fail": "fence", "grace_secs": 30 } });
    let (code, got) = viewer.post("/ha-checks/-preview", body).await;
    assert_eq!(code, StatusCode::OK, "{got}");
    assert_eq!(
        got["expression"],
        "power_off or (link(bond0) and pool(nas))"
    );
    let node = &got["nodes"][0];
    assert_eq!(node["truth"], "true", "{got}");
    assert_eq!(node["branches"], json!(["link(bond0) and pool(nas)"]));
    assert_eq!(
        node["leaves"],
        json!([
            { "truth": "false", "text": "power_off: no (the lease is alive)" },
            { "truth": "true", "text": "link(bond0): failing" },
            { "truth": "true", "text": "pool(nas): failing" },
        ])
    );
    // 보고한 노드가 하나라 과반이다(공유 장비로 보고 경고만).
    assert_eq!(node["outcome"], "shared");
    assert!(got["notes"].as_array().unwrap().len() == 2, "{got}");
    // 형식·안전 규칙 위반은 400
    let (code, got) = viewer
        .post(
            "/ha-checks/-preview",
            json!({ "spec": { "role": "node", "when": { "kind": "hardware", "component": "fan" }, "on_fail": "fence", "grace_secs": 60 } }),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{got}");
    assert!(
        got["message"]
            .as_str()
            .unwrap()
            .starts_with("the branch 'hardware(fan)' has no direct evidence")
    );
    let (code, _) = viewer
        .post(
            "/ha-checks/-preview",
            json!({ "spec": { "role": "vm", "target": { "kind": "link", "iface": "a" } } }),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    // 관찰 기록 요약
    let (code, got) = viewer.get("/ha-checks/-observed").await;
    assert_eq!(code, StatusCode::OK, "{got}");
    assert_eq!(got, json!({ "checks": [] }));
    for i in 0..2 {
        let mut t: orbivisor_types::task::Task = Resource::new(
            "",
            TaskSpec {
                op: TaskOp::HaCheckObserve {
                    check: "rack".into(),
                    would: orbivisor_types::ha_check::HaCheckAction::Fence,
                    branches: vec![],
                    leaves: vec![],
                    detail: format!("would power off the node {i}"),
                },
                target: env.node,
                node: env.node,
            },
        );
        t.name = t.id.to_string();
        t.status = TaskStatus::record(TaskState::Succeeded, None);
        env.cluster.create(&t).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let (code, got) = viewer.get("/ha-checks/-observed").await;
    assert_eq!(code, StatusCode::OK, "{got}");
    let c = &got["checks"][0];
    assert_eq!(c["check"], "rack");
    assert_eq!(c["count"], 2);
    assert_eq!(c["last_would"], "fence");
    assert_eq!(c["last_detail"], "would power off the node 1");
}
