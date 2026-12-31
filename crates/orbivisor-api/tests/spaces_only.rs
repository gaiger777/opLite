//! 공간 하나로(계획 102-2): 모든 노드가 `spaces-only`를 알면 리더의 정리 작업이 종류 폴더를 공간으로 바꾼다 — 같은
//! 이름·같은 grant는 합치고(할당량·하위 폴더·리소스를 옮김), 다른 grant는 종류를 붙여 따로 둔다. 바꾼 뒤 API는 종류 폴더
//! 만들기를 공간으로 받고(`Deprecation`), 공간을 종류 폴더로 되돌리지 않으며, `?kind=` 거르기에 공간이 든다.

mod common;

use std::time::{Duration, Instant};

use common::{Client, Env, WAIT, vm_request};
use orbivisor_api::{ClusterJanitor, ClusterJanitorConfig};
use orbivisor_types::audit::AuditQuery;
use orbivisor_types::folder::{FolderKind, FolderQuota, FolderSpec};
use orbivisor_types::resource::Resource;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 종류 폴더를 저장소에 바로 만든다(API는 이제 공간으로 만든다 — 업그레이드 전에 생긴 폴더 흉내).
async fn kind_folder(
    env: &Env,
    name: &str,
    kind: FolderKind,
    parent: Option<Uuid>,
    quota: Option<FolderQuota>,
) -> Uuid {
    let id = Uuid::now_v7();
    let mut folder = Resource::new(
        id.to_string(),
        FolderSpec {
            name: name.into(),
            kind,
            parent,
            quota,
            trusted_hosts: false,
        },
    );
    folder.id = id;
    env.cluster.create(&folder).await.unwrap();
    id
}

async fn grant(admin: &Client, group: &str, role: &str, folder: Uuid) {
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
}

async fn group(admin: &Client, name: &str) -> String {
    let (status, body) = admin
        .post(
            "/groups",
            json!({ "name": name, "spec": { "members": [] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

async fn network(admin: &Client, name: &str, folder: Uuid) {
    let (status, body) = admin
        .post(
            "/networks",
            json!({ "name": name, "spec": { "bridge": "vmbr0", "folder": folder } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// 폴더 목록을 `(경로, 종류)`로(이름순)
async fn tree(admin: &Client) -> Vec<(String, String)> {
    let (status, body) = admin.get("/folders").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().unwrap().clone();
    let path = |id: &Value| {
        let mut parts = Vec::new();
        let mut at = id.clone();
        while let Some(f) = items.iter().find(|f| f["id"] == at) {
            parts.push(f["spec"]["name"].as_str().unwrap().to_string());
            at = f["spec"]["parent"].clone();
        }
        parts.reverse();
        format!("/{}", parts.join("/"))
    };
    let mut out: Vec<(String, String)> = items
        .iter()
        .map(|f| {
            (
                path(&f["id"]),
                f["spec"]["kind"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    out.sort();
    out
}

fn folder_id(list: &Value, name: &str, parent: Option<&str>) -> String {
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["spec"]["name"] == name && f["spec"]["parent"].as_str() == parent)
        .unwrap_or_else(|| panic!("{name}: {list}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn kind_folders_become_workspaces_without_widening_access() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let ops = group(&admin, "ops").await;
    let viewers = group(&admin, "viewers").await;
    // teamA: VM·네트워크 폴더에 같은 grant → 합친다. 하위 폴더 prod가 둘 다에 있다.
    let vm_a = kind_folder(
        &env,
        "teamA",
        FolderKind::Vm,
        None,
        Some(FolderQuota {
            vcpus: Some(8),
            ..Default::default()
        }),
    )
    .await;
    let net_a = kind_folder(
        &env,
        "TeamA",
        FolderKind::Network,
        None,
        Some(FolderQuota {
            routers: Some(2),
            ..Default::default()
        }),
    )
    .await;
    kind_folder(&env, "prod", FolderKind::Vm, Some(vm_a), None).await;
    kind_folder(&env, "prod", FolderKind::Network, Some(net_a), None).await;
    grant(&admin, &ops, "operator", vm_a).await;
    grant(&admin, &ops, "operator", net_a).await;
    // teamB: grant가 다르다 → 따로 둔다.
    let vm_b = kind_folder(&env, "teamB", FolderKind::Vm, None, None).await;
    let net_b = kind_folder(&env, "teamB", FolderKind::Network, None, None).await;
    grant(&admin, &viewers, "viewer", vm_b).await;
    grant(&admin, &ops, "operator", net_b).await;
    // 이미 있는 공간 아래의 종류 폴더는 하위 공간이 된다.
    let (status, ws) = admin
        .post("/folders", json!({ "name": "lab", "kind": "workspace" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{ws}");
    let lab: Uuid = ws["id"].as_str().unwrap().parse().unwrap();
    kind_folder(&env, "pools", FolderKind::Storage, Some(lab), None).await;
    let mut vm = vm_request("a-web");
    vm["spec"]["folder"] = json!(vm_a);
    let (status, body) = admin.post("/vms", vm).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    network(&admin, "a-lan", net_a).await;
    network(&admin, "b-lan", net_b).await;

    let janitor = ClusterJanitor::spawn(
        env.state.clone(),
        ClusterJanitorConfig {
            tick: Duration::from_millis(50),
            ..ClusterJanitorConfig::default()
        },
    );
    let start = Instant::now();
    while tree(&admin).await.iter().any(|(_, k)| k != "workspace") {
        assert!(start.elapsed() < WAIT, "{:?}", tree(&admin).await);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let ws = |p: &str| (p.to_string(), "workspace".to_string());
    assert_eq!(
        tree(&admin).await,
        [
            ws("/lab"),
            ws("/lab/pools"),
            ws("/teamA"),
            ws("/teamA/prod"),
            ws("/teamA/prod (네트워크)"),
            ws("/teamB"),
            ws("/teamB (네트워크)"),
        ]
    );
    let (_, list) = admin.get("/folders").await;
    let team_a = folder_id(&list, "teamA", None);
    assert_eq!(team_a, vm_a.to_string(), "the VM folder is kept");
    let (_, a) = admin.get(&format!("/folders/{team_a}")).await;
    assert_eq!(
        a["spec"]["quota"],
        json!({ "vcpus": 8, "routers": 2 }),
        "{a}"
    );
    let (_, web) = admin.get("/vms/a-web").await;
    assert_eq!(web["spec"]["folder"], json!(team_a));
    let (_, lan) = admin.get("/networks/a-lan").await;
    assert_eq!(lan["spec"]["folder"], json!(team_a));
    let (_, lan) = admin.get("/networks/b-lan").await;
    assert_eq!(
        lan["spec"]["folder"],
        json!(folder_id(&list, "teamB (네트워크)", None))
    );
    // 같은 grant는 하나만 남고, 따로 둔 공간의 grant는 그대로다.
    let (_, grants) = admin.get("/grants").await;
    let on = |folder: &str| -> Vec<String> {
        grants["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|g| g["spec"]["target"]["id"] == folder)
            .map(|g| g["spec"]["role"]["role"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(on(&team_a), ["operator"]);
    assert_eq!(on(&vm_b.to_string()), ["viewer"]);
    assert_eq!(on(&net_b.to_string()), ["operator"]);
    // 감사 기록: 걸음마다 한 줄과 요약
    let start = Instant::now();
    loop {
        let entries = env
            .state
            .audit
            .read(AuditQuery {
                since: 0,
                until: u64::MAX,
                user: None,
                action: Some("folder.convert".into()),
                limit: 1000,
                folders: None,
                folder_paths: Vec::new(),
            })
            .await
            .unwrap();
        let details: Vec<&str> = entries.iter().filter_map(|e| e.detail.as_deref()).collect();
        if details
            .iter()
            .any(|d| d.starts_with("kind folders to workspaces:"))
        {
            assert!(
                details.contains(&"folder merge /TeamA (network) into workspace /teamA"),
                "{details:#?}"
            );
            break;
        }
        assert!(start.elapsed() < WAIT, "{details:#?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    janitor.shutdown().await;

    // 바꾼 뒤: 종류 폴더 만들기는 공간으로(Deprecation), 되돌리기는 400, 종류 거르기에 공간이 든다.
    let (status, headers, body) = admin
        .send_headers(
            reqwest::Method::POST,
            "/folders",
            json!({ "name": "teamC", "kind": "vm" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["spec"]["kind"], "workspace");
    assert_eq!(headers["deprecation"], "true");
    let (status, body) = admin
        .patch(
            &format!("/folders/{team_a}"),
            json!({ "kind": "network" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (_, vms) = admin.get("/folders?kind=vm").await;
    assert_eq!(vms["items"].as_array().unwrap().len(), 8, "{vms}");
}

/// 선언형(Terraform): 바꾼 뒤에도 옛 열쇠 — 폴더 `vm:/tf`, grant `… vm:/tf` — 로 적용하고 읽는다. 문서는 공간으로 적용되고,
/// 옛 열쇠로 읽으면 물은 꼴(`kind: vm`, `target: vm:/tf`)로 돌려준다 — 상태가 바뀐 것으로 보지 않게.
#[tokio::test]
async fn old_folder_keys_in_manifests_find_the_workspace() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": "alice", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let doc = |kind: &str, name: &str, spec: Value| json!({ "apiVersion": "orbivisor.io/v1", "kind": kind, "metadata": { "name": name }, "spec": spec });
    let docs = json!({ "documents": [
        doc("Folder", "tf", json!({ "kind": "vm" })),
        doc("Grant", "alice-tf", json!({ "user": "alice", "role": "operator", "target": "vm:/tf" })),
    ] });
    let (status, started) = admin.post("/apply", docs.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    admin.wait_task(&started["task"]).await;
    let (_, folders) = admin.get("/folders").await;
    assert_eq!(
        folders["items"][0]["spec"]["kind"], "workspace",
        "{folders}"
    );
    let (status, f) = admin.get("/manifests/Folder/vm:%2Ftf").await;
    assert_eq!(status, StatusCode::OK, "{f}");
    assert_eq!(f["spec"]["kind"], "vm", "{f}");
    let (status, g) = admin
        .get("/manifests/Grant/user:alice%20operator%20vm:%2Ftf")
        .await;
    assert_eq!(status, StatusCode::OK, "{g}");
    assert_eq!(g["spec"]["target"], "vm:/tf", "{g}");
    // 다시 세우면 바뀔 것이 없다.
    let (status, plan) = admin.post("/apply?dry_run=true", docs).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["summary"]["unchanged"], 2, "{plan}");
}
