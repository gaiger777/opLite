//! 공간(계획 83): 세 트리의 리소스를 함께 담는 폴더 `workspace`. 공간 하나에 VM·네트워크·풀을 넣고 grant 하나로 그
//! 그룹이 모두를 본다(공간 밖은 404), 부모 규칙·종류 바꾸기·할당량 차원, 기능 게이트(섞인 판 409), 감사 설명.

mod common;

use std::time::Instant;

use common::{Client, Env, WAIT, vm_request};
use orbivisor_types::audit::{AuditEntry, AuditQuery};
use reqwest::StatusCode;
use serde_json::{Value, json};

async fn folder(admin: &Client, name: &str, kind: &str, parent: Option<&str>) -> String {
    let (status, body) = admin
        .post(
            "/folders",
            json!({ "name": name, "kind": kind, "parent": parent }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

fn vm_in(name: &str, folder: Option<&str>) -> Value {
    let mut req = vm_request(name);
    if let Some(f) = folder {
        req["spec"]["folder"] = f.into();
    }
    req
}

async fn network(admin: &Client, name: &str, folder: Option<&str>) {
    let (status, body) = admin
        .post(
            "/networks",
            json!({ "name": name, "spec": { "bridge": "vmbr0", "folder": folder } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn pool(env: &Env, admin: &Client, name: &str, folder: Option<&str>) {
    let dir = env.dir.path().join(name);
    let (status, body) = admin
        .post(
            "/storage-pools",
            json!({ "name": name, "spec": { "backend": { "kind": "dir", "path": dir }, "folder": folder } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn user_in_group(admin: &Client, user: &str, group: &str) -> (String, String) {
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": user, "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let uid = body["id"].as_str().unwrap().to_string();
    let (status, body) = admin
        .post(
            "/groups",
            json!({ "name": group, "spec": { "members": [uid] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (uid, body["id"].as_str().unwrap().to_string())
}

async fn grant(admin: &Client, group: &str, role: &str, folder: &str) -> Value {
    let (status, body) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "group", "id": group },
                "role": { "type": "builtin", "role": role },
                "target": { "type": "folder", "id": folder },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

async fn move_items(client: &Client, dest: &str, items: Value) -> Value {
    let (status, body) = client
        .post(
            &format!("/folders/{dest}/members"),
            json!({ "items": items }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// `found`가 참이 될 때까지 이 노드의 감사 로그를 다시 읽는다.
async fn audit_until(env: &Env, found: impl Fn(&[AuditEntry]) -> bool) -> Vec<AuditEntry> {
    let start = Instant::now();
    loop {
        let entries = env
            .state
            .audit
            .read(AuditQuery {
                since: 0,
                until: u64::MAX,
                user: None,
                action: None,
                limit: 1000,
                folders: None,
                folder_paths: Vec::new(),
            })
            .await
            .unwrap();
        if found(&entries) {
            return entries;
        }
        assert!(start.elapsed() < WAIT, "audit entries: {entries:#?}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

fn has_detail(entries: &[AuditEntry], detail: &str) -> bool {
    entries.iter().any(|e| e.detail.as_deref() == Some(detail))
}

/// 설계 목표 2: 공간 하나 + 자원 추가(VM·네트워크·풀 한 번에) + grant 하나 → 그 그룹 사용자가 셋을 다 보고, 공간 밖은
/// 404다.
#[tokio::test]
async fn one_workspace_one_grant_covers_every_kind() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let team = folder(&admin, "team-a", "workspace", None).await;
    let (status, body) = admin.get("/folders?kind=workspace").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["items"][0]["spec"]["kind"], "workspace");
    for (name, f) in [("a-web", None), ("outside", None)] {
        let (status, body) = admin.post("/vms", vm_in(name, f)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    network(&admin, "a-lan", None).await;
    // 루트 네트워크는 구성원에게 공용(계획 102)이라 b-lan은 다른 공간에 둔다.
    let team_b = folder(&admin, "team-b", "workspace", None).await;
    network(&admin, "b-lan", Some(&team_b)).await;
    pool(&env, &admin, "a-pool", None).await;
    // 세 트리의 항목을 한 번에 공간으로
    let moved = move_items(
        &admin,
        &team,
        json!([
            { "kind": "vm", "key": "a-web" },
            { "kind": "network", "key": "a-lan" },
            { "kind": "storage-pool", "key": "a-pool" },
        ]),
    )
    .await;
    assert!(
        moved["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["ok"] == true),
        "{moved}"
    );
    // 만들 때 바로 넣기도 된다(만들기 API의 spec.folder).
    let (status, body) = admin.post("/vms", vm_in("a-db", Some(&team))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (_, group) = user_in_group(&admin, "alice", "team-a-ops").await;
    grant(&admin, &group, "operator", &team).await;
    let alice = env.login("alice", "password-1").await;
    let names = |list: &Value| -> Vec<String> {
        let mut v: Vec<String> = list["items"]
            .as_array()
            .unwrap_or_else(|| panic!("{list}"))
            .iter()
            .map(|i| i["name"].as_str().unwrap().to_string())
            .collect();
        v.sort();
        v
    };
    assert_eq!(names(&alice.get("/vms").await.1), ["a-db", "a-web"]);
    assert_eq!(names(&alice.get("/networks").await.1), ["a-lan"]);
    assert_eq!(names(&alice.get("/storage-pools").await.1), ["a-pool"]);
    assert_eq!(alice.get("/vms/outside").await.0, StatusCode::NOT_FOUND);
    assert_eq!(alice.get("/networks/b-lan").await.0, StatusCode::NOT_FOUND);
    // 유효 권한: 공간 안의 네트워크에서 network.assign, 풀에서 storage.allocate(operator)
    let (status, me) = alice.get("/permissions/mine").await;
    assert_eq!(status, StatusCode::OK, "{me}");
    audit_until(&env, |es| {
        has_detail(es, "folder create workspace /team-a")
            && es.iter().any(|e| {
                e.detail.as_deref().is_some_and(|d| {
                    d.starts_with(
                        "folder move vm a-web /, network a-lan /, storage-pool a-pool / -> /team-a",
                    )
                })
            })
    })
    .await;
}

/// 설계 §3: 공간의 부모는 공간·루트, 종류 폴더의 부모는 같은 종류·공간. 공간에 종류 폴더를 두면 그 종류만 든다.
#[tokio::test]
async fn workspace_parent_rules() {
    let env = Env::start().await;
    // 섞인 판: 계획 102 전 노드가 남아 종류 폴더가 그대로다.
    env.without_feature(orbivisor_types::node::SPACES_ONLY)
        .await;
    let admin = env.admin().await;
    let team = folder(&admin, "team-a", "workspace", None).await;
    let vms = folder(&admin, "vms", "vm", None).await;
    folder(&admin, "prod", "workspace", Some(&team)).await;
    let legacy = folder(&admin, "legacy", "vm", Some(&team)).await;
    folder(&admin, "lans", "network", Some(&team)).await;
    let (status, body) = admin
        .post(
            "/folders",
            json!({ "name": "x", "kind": "workspace", "parent": vms }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("a workspace folder cannot go in a vm folder"),
        "{body}"
    );
    let (status, body) = admin
        .post(
            "/folders",
            json!({ "name": "x", "kind": "network", "parent": legacy }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // 공간을 VM 폴더 아래로 옮기기도 400, VM 폴더를 공간 아래로는 된다.
    let (status, body) = admin
        .patch(&format!("/folders/{team}"), json!({ "parent": vms }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .patch(&format!("/folders/{vms}"), json!({ "parent": team }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 공간 아래 VM 폴더에 네트워크는 들지 못한다(항목 400).
    network(&admin, "lan", None).await;
    let moved = move_items(
        &admin,
        &legacy,
        json!([{ "kind": "network", "key": "lan" }]),
    )
    .await;
    assert_eq!(moved["items"][0]["ok"], false, "{moved}");
    assert_eq!(
        moved["items"][0]["error"]["code"], "invalid_request",
        "{moved}"
    );
    let (status, body) = admin
        .post(
            "/networks",
            json!({ "name": "lan2", "spec": { "bridge": "vmbr0", "folder": legacy } }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// 설계 §3: 종류 폴더 → 공간(부모가 루트·공간, 내용·grant 그대로), 공간 → 종류 폴더(담긴 것이 그 종류뿐일 때만).
/// 종류 폴더끼리는 바꾸지 않는다. 감사 `folder convert /teamA -> workspace`.
#[tokio::test]
async fn converting_folders() {
    let env = Env::start().await;
    // 섞인 판: 계획 102 전 노드가 남아 종류 폴더가 그대로다.
    env.without_feature(orbivisor_types::node::SPACES_ONLY)
        .await;
    let admin = env.admin().await;
    let a = folder(&admin, "teamA", "vm", None).await;
    let prod = folder(&admin, "prod", "vm", Some(&a)).await;
    let (status, body) = admin.post("/vms", vm_in("web", Some(&prod))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, group) = user_in_group(&admin, "alice", "team-a").await;
    grant(&admin, &group, "viewer", &a).await;
    // 부모가 VM 폴더인 prod는 먼저 바꿀 수 없다.
    let (status, body) = admin
        .patch(
            &format!("/folders/{prod}"),
            json!({ "kind": "workspace" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // 종류 폴더끼리는 안 된다.
    let (status, body) = admin
        .patch(&format!("/folders/{a}"), json!({ "kind": "network" }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .patch(
            &format!("/folders/{a}"),
            json!({ "kind": "workspace" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["kind"], "workspace");
    // grant·내용은 그대로: alice가 web을 보고, 이제 네트워크도 넣을 수 있다.
    let alice = env.login("alice", "password-1").await;
    assert_eq!(alice.get("/vms/web").await.0, StatusCode::OK);
    network(&admin, "lan", Some(&a)).await;
    assert_eq!(alice.get("/networks/lan").await.0, StatusCode::OK);
    // 네트워크가 든 공간은 VM 폴더로 되돌릴 수 없다(409).
    let (status, body) = admin
        .patch(&format!("/folders/{a}"), json!({ "kind": "vm" }), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "folder_not_empty");
    let moved = move_items(&admin, "root", json!([{ "kind": "network", "key": "lan" }])).await;
    assert_eq!(moved["items"][0]["ok"], true, "{moved}");
    let (status, body) = admin
        .patch(&format!("/folders/{a}"), json!({ "kind": "vm" }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    audit_until(&env, |es| {
        has_detail(es, "folder convert /teamA -> workspace")
            && has_detail(es, "folder convert /teamA -> vm")
    })
    .await;
    // 폴더 자체에만 닿는 위임자도 종류를 바꾸려면 그 폴더의 inventory.folder가 있어야 한다.
    let (status, body) = alice
        .patch(
            &format!("/folders/{a}"),
            json!({ "kind": "workspace" }),
            None,
        )
        .await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND,
        "{status} {body}"
    );
}

/// 리뷰 1 S-M1: 종류 폴더 → 공간은 공간 만들기와 같은 수준이라 부모(없으면 루트)의 `inventory.folder`도 있어야 한다.
/// 그 폴더만 다스리는 위임자는 403, 부모 공간을 다스리는 위임자는 된다.
#[tokio::test]
async fn converting_to_a_workspace_needs_the_parent() {
    let env = Env::start().await;
    // 섞인 판: 계획 102 전 노드가 남아 종류 폴더가 그대로다.
    env.without_feature(orbivisor_types::node::SPACES_ONLY)
        .await;
    let admin = env.admin().await;
    let a = folder(&admin, "teamA", "vm", None).await;
    let w = folder(&admin, "ws", "workspace", None).await;
    let b = folder(&admin, "teamB", "vm", Some(&w)).await;
    let (_, group) = user_in_group(&admin, "alice", "team-a").await;
    grant(&admin, &group, "admin", &a).await;
    let alice = env.login("alice", "password-1").await;
    let (status, body) = alice
        .patch(
            &format!("/folders/{a}"),
            json!({ "kind": "workspace" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // 이름 바꾸기는 그 폴더의 inventory.folder로 그대로 된다.
    let (status, body) = alice
        .patch(&format!("/folders/{a}"), json!({ "name": "teamA2" }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    grant(&admin, &group, "admin", &w).await;
    let (status, body) = alice
        .patch(
            &format!("/folders/{b}"),
            json!({ "kind": "workspace" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["kind"], "workspace");
}

/// 리뷰 2: 옮기면서 공간으로 바꾸면 옛 부모가 아니라 새 부모(여기서는 루트)의 `inventory.folder`를 본다. 루트에
/// `inventory.move`만 있는 위임자는 403, 루트 `inventory.folder`를 더 받으면 된다.
#[tokio::test]
async fn converting_while_moving_checks_the_new_parent() {
    let env = Env::start().await;
    // 섞인 판: 계획 102 전 노드가 남아 종류 폴더가 그대로다.
    env.without_feature(orbivisor_types::node::SPACES_ONLY)
        .await;
    let admin = env.admin().await;
    let w = folder(&admin, "ws", "workspace", None).await;
    let b = folder(&admin, "teamB", "vm", Some(&w)).await;
    let (_, group) = user_in_group(&admin, "alice", "team-a").await;
    grant(&admin, &group, "admin", &w).await;
    let root_grant = |privileges: Value| {
        let admin = &admin;
        let group = group.clone();
        async move {
            let (status, role) = admin
                .post(
                    "/access-roles",
                    json!({ "name": format!("r{}", privileges.as_array().unwrap().len()), "privileges": privileges }),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED, "{role}");
            let (status, body) = admin
                .post(
                    "/grants",
                    json!({
                        "principal": { "type": "group", "id": group },
                        "role": { "type": "custom", "id": role["id"] },
                        "target": { "type": "root" },
                    }),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
    };
    root_grant(json!(["inventory.move"])).await;
    let alice = env.login("alice", "password-1").await;
    let req = json!({ "kind": "workspace", "parent": null });
    let (status, body) = alice
        .patch(&format!("/folders/{b}"), req.clone(), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    root_grant(json!(["inventory.move", "inventory.folder"])).await;
    let (status, body) = alice.patch(&format!("/folders/{b}"), req, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["kind"], "workspace");
    assert!(body["spec"]["parent"].is_null(), "{body}");
}

/// 공간 할당량은 VM 차원과 네트워크 차원을 함께 받는다. 스토리지 폴더처럼 차원이 없는 것은 그대로 400.
#[tokio::test]
async fn workspace_quota_takes_vm_and_network_dimensions() {
    let env = Env::start().await;
    // 섞인 판: 계획 102 전 노드가 남아 종류 폴더가 그대로다.
    env.without_feature(orbivisor_types::node::SPACES_ONLY)
        .await;
    let admin = env.admin().await;
    let (status, body) = admin
        .post(
            "/folders",
            json!({ "name": "team-a", "kind": "workspace", "quota": { "vms": 1, "networks": 1 } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let team = body["id"].as_str().unwrap().to_string();
    let (status, body) = admin.post("/vms", vm_in("v1", Some(&team))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin.post("/vms", vm_in("v2", Some(&team))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "quota_exceeded", "{body}");
    network(&admin, "n1", Some(&team)).await;
    let (status, body) = admin
        .post(
            "/networks",
            json!({ "name": "n2", "spec": { "bridge": "vmbr0", "folder": team } }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "quota_exceeded", "{body}");
    let (status, usage) = admin.get(&format!("/folders/{team}/usage")).await;
    assert_eq!(status, StatusCode::OK, "{usage}");
    assert_eq!(usage["usage"]["vms"], 1, "{usage}");
    assert_eq!(usage["usage"]["networks"], 1, "{usage}");
    let (status, body) = admin
        .post(
            "/folders",
            json!({ "name": "st", "kind": "storage", "quota": { "vms": 1 } }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// 기능 게이트: 모든 노드가 `folder-workspaces`를 알기 전에는 공간 만들기·종류 바꾸기가 409 `cluster_upgrading`이고,
/// 종류 폴더는 그대로 된다.
#[tokio::test]
async fn workspace_writes_wait_for_every_node() {
    let env = Env::start().await;
    // 섞인 판: 계획 102 전 노드가 남아 종류 폴더가 그대로다.
    env.without_feature(orbivisor_types::node::SPACES_ONLY)
        .await;
    let admin = env.admin().await;
    let a = folder(&admin, "teamA", "vm", None).await;
    let mut node = env
        .cluster
        .get::<orbivisor_types::node::NodeSpec>(env.node)
        .unwrap()
        .unwrap();
    node.status
        .features
        .retain(|f| f != orbivisor_types::node::FOLDER_WORKSPACES);
    env.cluster
        .update_status::<orbivisor_types::node::NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
    let (status, body) = admin
        .post("/folders", json!({ "name": "w", "kind": "workspace" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    let (status, body) = admin
        .patch(
            &format!("/folders/{a}"),
            json!({ "kind": "workspace" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    folder(&admin, "teamB", "vm", None).await;
}

fn doc(kind: &str, name: &str, folder: Option<&str>, spec: Value) -> Value {
    let mut d = json!({ "apiVersion": "orbivisor.io/v1", "kind": kind, "metadata": { "name": name }, "spec": spec });
    if let Some(f) = folder {
        d["metadata"]["folder"] = json!(f);
    }
    d
}

/// 선언형: 공간(`workspace:/team-a`)과 그 아래 VM 폴더, 공간에 든 네트워크를 한 매니페스트로(거꾸로 적어도 차례는
/// 서버가 정한다). 다시 적용하면 바뀌는 것이 없고, 내보내기의 폴더 경로가 같은 곳을 가리킨다. grant 대상
/// `workspace:/team-a`.
#[tokio::test]
async fn manifests_declare_workspaces() {
    let env = Env::start().await;
    let admin = env.admin().await;
    user_in_group(&admin, "alice", "team-a-ops").await;
    let docs = json!([
        doc(
            "Grant",
            "team-a-ops",
            None,
            json!({ "group": "team-a-ops", "role": "operator", "target": "workspace:/team-a" })
        ),
        doc(
            "Network",
            "a-lan",
            Some("/team-a"),
            json!({ "bridge": "vmbr0" })
        ),
        doc("Folder", "legacy", Some("/team-a"), json!({ "kind": "vm" })),
        doc(
            "Folder",
            "team-a",
            None,
            json!({ "kind": "workspace", "quota": { "vms": 4, "networks": 2 } })
        ),
    ]);
    let body = json!({ "documents": docs, "apply_set": "team-a" });
    let (status, plan) = admin.post("/apply?dry_run=true", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["summary"]["create"], 4, "{plan}");
    assert_eq!(plan["summary"]["blocked"], 0, "{plan}");
    let (status, started) = admin.post("/apply", body.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let task = admin.wait_task(&started["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (_, folders) = admin.get("/folders").await;
    let team = folders["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["spec"]["name"] == "team-a")
        .unwrap()
        .clone();
    assert_eq!(team["spec"]["kind"], "workspace");
    let (_, lan) = admin.get("/networks/a-lan").await;
    assert_eq!(lan["spec"]["folder"], team["id"], "{lan}");
    let alice = env.login("alice", "password-1").await;
    assert_eq!(alice.get("/networks/a-lan").await.0, StatusCode::OK);
    let (status, plan) = admin.post("/apply?dry_run=true", body).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["summary"]["unchanged"], 4, "{plan}");
}

/// 리뷰 1 S-M5: 루트에서 공간과 종류 폴더는 같은 이름(대소문자 무시)을 함께 갖지 못한다(409 `name_taken`) — 만들기,
/// 바꾸기, 이름 바꾸기 모두. 종류 폴더끼리(VM·네트워크)는 트리가 달라 된다. 이미 있는 모호한 이름(저장소에 바로 넣은 것)은
/// 선언형 계획이 `ambiguous_folder`로 막는다.
#[tokio::test]
async fn top_level_workspaces_and_folders_do_not_share_names() {
    let env = Env::start().await;
    // 섞인 판: 계획 102 전 노드가 남아 종류 폴더가 그대로다.
    env.without_feature(orbivisor_types::node::SPACES_ONLY)
        .await;
    let admin = env.admin().await;
    folder(&admin, "team-a", "vm", None).await;
    folder(&admin, "team-a", "network", None).await;
    let taken = |status: StatusCode, body: &Value| {
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "name_taken", "{body}");
    };
    let (status, body) = admin
        .post("/folders", json!({ "name": "Team-A", "kind": "workspace" }))
        .await;
    taken(status, &body);
    let ws = folder(&admin, "team-b", "workspace", None).await;
    let (status, body) = admin
        .post("/folders", json!({ "name": "TEAM-B", "kind": "vm" }))
        .await;
    taken(status, &body);
    // 공간 아래에서는 상관없다(형제 이름 규칙만).
    folder(&admin, "team-a", "vm", Some(&ws)).await;
    // 바꾸기·이름 바꾸기도
    let c = folder(&admin, "c", "vm", None).await;
    let (status, body) = admin
        .patch(&format!("/folders/{c}"), json!({ "name": "team-b" }), None)
        .await;
    taken(status, &body);
    let (status, body) = admin
        .post("/folders", json!({ "name": "c", "kind": "network" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .patch(
            &format!("/folders/{c}"),
            json!({ "kind": "workspace" }),
            None,
        )
        .await;
    taken(status, &body);

    // 이미 있는 모호한 이름: 루트 VM 폴더 `old`와 공간 `old`
    folder(&admin, "old", "vm", None).await;
    let id = uuid::Uuid::now_v7();
    let mut f: orbivisor_types::folder::Folder = orbivisor_types::resource::Resource::new(
        id.to_string(),
        orbivisor_types::folder::FolderSpec {
            name: "old".into(),
            kind: orbivisor_types::folder::FolderKind::Workspace,
            parent: None,
            quota: None,
            trusted_hosts: false,
        },
    );
    f.id = id;
    env.cluster.create(&f).await.unwrap();
    let body = json!({
        "documents": [doc("Network", "n1", Some("/old"), json!({ "bridge": "vmbr0" }))],
        "apply_set": "amb",
    });
    let (status, plan) = admin.post("/apply?dry_run=true", body).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    // 네트워크 트리에는 `old` 폴더가 없어 공간이 답이다(모호하지 않다).
    assert_eq!(plan["summary"]["blocked"], 0, "{plan}");
    let body = json!({
        "documents": [doc("Vm", "v1", Some("/old"), vm_request("v1")["spec"].clone())],
        "apply_set": "amb",
    });
    let (status, plan) = admin.post("/apply?dry_run=true", body).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(
        plan["steps"][0]["problems"][0]["code"], "ambiguous_folder",
        "{plan}"
    );
}
