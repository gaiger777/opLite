//! 계획 104-2: 보안 기준 점검 `GET /security-baseline` — 클러스터·노드 항목은 루트 `cluster.read`만, VM 항목은 볼 수 있는
//! VM만, 템플릿 빼기, 노드 사실(`NodeStatus.security`) 반영. 디스크 없는 VM이라 저장소를 쓰지 않는다.

mod common;

use std::collections::BTreeSet;

use common::{Client, Env, vm_request};
use orbivisor_types::node::{NodeSecurity, NodeSpec, SelinuxMode};
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};

async fn baseline(client: &Client) -> Value {
    let (status, body) = client.get("/security-baseline").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// (대상 종류, 대상 이름) 모음
fn targets(baseline: &Value) -> BTreeSet<(String, String)> {
    baseline["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["target"]["kind"].as_str().unwrap().to_string(),
                i["target"]["name"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn result(baseline: &Value, check: &str, name: &str) -> String {
    baseline["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["check"] == check && i["target"]["name"] == name)
        .unwrap_or_else(|| panic!("{check} {name}: {baseline}"))["result"]
        .as_str()
        .unwrap()
        .to_string()
}

fn pair(kind: &str, name: &str) -> (String, String) {
    (kind.to_string(), name.to_string())
}

#[tokio::test]
async fn the_baseline_shows_only_what_the_caller_can_see() {
    let env = Env::start().await;
    // 종류 폴더(계획 102 전)를 쓰는 섞인 판 — VM 폴더 하나에 권한을 준다.
    env.without_feature(orbivisor_types::node::SPACES_ONLY)
        .await;
    let admin = env.admin().await;
    let (status, folder) = admin
        .post("/folders", json!({ "name": "teamA", "kind": "vm" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{folder}");
    let folder = folder["id"].as_str().unwrap().to_string();
    for (name, in_folder) in [("a1", true), ("r1", false), ("tmpl", true)] {
        let mut req = vm_request(name);
        if in_folder {
            req["spec"]["folder"] = folder.clone().into();
        }
        let (status, body) = admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    // 템플릿(점검에서 뺀다)
    let tmpl = env.cluster.get_by_name::<VmSpec>("tmpl").unwrap().unwrap();
    let mut spec = tmpl.spec.clone();
    spec.template = true;
    env.cluster
        .update_spec(tmpl.id, None, tmpl.labels.clone(), &spec)
        .await
        .unwrap();

    // 관리자: 클러스터·노드 항목과 템플릿이 아닌 모든 VM. 노드 사실이 아직 없으면 그 항목은 모름이다.
    let all = baseline(&admin).await;
    assert_eq!(
        targets(&all),
        BTreeSet::from([
            pair("cluster", "cluster"),
            pair("node", "node1"),
            pair("vm", "a1"),
            pair("vm", "r1"),
        ]),
        "{all}"
    );
    assert_eq!(result(&all, "lockdown", "cluster"), "fail");
    assert_eq!(result(&all, "time-sync", "node1"), "unknown");
    assert_eq!(result(&all, "vm-tpm", "a1"), "warn");
    let score = all["score"].as_u64().unwrap();
    assert!(score < 100, "{all}");

    // 노드가 사실을 알리면 반영한다.
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.security = Some(NodeSecurity {
        selinux: Some(SelinuxMode::Enforcing),
        time_synced: Some(true),
        host_firewall: Some(false),
        ..Default::default()
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
    let all = baseline(&admin).await;
    assert_eq!(result(&all, "time-sync", "node1"), "pass");
    assert_eq!(result(&all, "selinux", "node1"), "pass");
    assert_eq!(result(&all, "host-firewall", "node1"), "warn");
    assert_eq!(result(&all, "host-secure-boot", "node1"), "unknown");

    // 전역 역할 없이 teamA에만 operator: 클러스터·노드 항목 없이 a1만
    let (status, alice) = admin
        .post(
            "/users",
            json!({ "name": "alice", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{alice}");
    let (status, grant) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": alice["id"] },
                "role": { "type": "builtin", "role": "operator" },
                "target": { "type": "folder", "id": folder },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    let alice = env.login("alice", "password-1").await;
    let mine = baseline(&alice).await;
    assert_eq!(targets(&mine), BTreeSet::from([pair("vm", "a1")]), "{mine}");
    // VM 항목 4개 가운데 통과 없음(무게 1씩): 0점
    assert_eq!(mine["score"], 0, "{mine}");

    // 아무것도 볼 수 없으면 빈 점검(100점)
    let nobody = env.user("nobody", "none").await;
    let empty = baseline(&nobody).await;
    assert_eq!(empty["items"], json!([]), "{empty}");
    assert_eq!(empty["score"], 100, "{empty}");
}
