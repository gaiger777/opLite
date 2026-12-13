//! 인벤토리 조회(계획 83-2): `GET /folders/counts`·`GET /folders/{id}/contents`·`GET /inventory/search`·`GET /principals`.
//! 볼 수 없는 자원·폴더가 개수·내용·찾기에 새지 않는지(권한 누수)를 단단히 본다.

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

async fn vm(admin: &Client, name: &str, folder: Option<&str>, template: bool) {
    let mut req = vm_request(name);
    if let Some(f) = folder {
        req["spec"]["folder"] = f.into();
    }
    if template {
        req["spec"]["template"] = true.into();
    }
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn user(admin: &Client, name: &str) -> String {
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": name, "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

async fn grant(admin: &Client, principal: Value, role: &str, target: Value) {
    let (status, body) = admin
        .post(
            "/grants",
            json!({ "principal": principal, "role": { "type": "builtin", "role": role }, "target": target }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// 공간 team-a(VM 폴더 legacy) — a1·t1(템플릿)·lan-a·pool-a, legacy에 a2. VM 폴더 teamB에 b1, 루트에 r1·lan-root.
/// alice는 team-a의 viewer(그룹 없이), bob은 VM b1 객체 grant만, carol은 team-a의 admin(위임자).
struct World {
    env: Env,
    admin: Client,
    alice: Client,
    bob: Client,
    carol: Client,
    team: String,
    legacy: String,
    team_b: String,
}

async fn world() -> World {
    let env = Env::start().await;
    // 섞인 판: 계획 102 전 노드가 남아 종류 폴더가 그대로다.
    env.without_feature(orbivisor_types::node::SPACES_ONLY)
        .await;
    let admin = env.admin().await;
    let team = folder(&admin, "team-a", "workspace", None).await;
    let legacy = folder(&admin, "legacy", "vm", Some(&team)).await;
    let team_b = folder(&admin, "teamB", "vm", None).await;
    vm(&admin, "a1", Some(&team), false).await;
    vm(&admin, "t1", Some(&team), true).await;
    vm(&admin, "a2", Some(&legacy), false).await;
    vm(&admin, "b1", Some(&team_b), false).await;
    vm(&admin, "r1", None, false).await;
    for (name, f) in [("lan-a", Some(&team)), ("lan-root", None)] {
        let (status, body) = admin
            .post(
                "/networks",
                json!({ "name": name, "spec": { "bridge": "vmbr0", "folder": f } }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let dir = env.dir.path().join("pool-a");
    let (status, body) = admin
        .post(
            "/storage-pools",
            json!({ "name": "pool-a", "spec": { "backend": { "kind": "dir", "path": dir }, "folder": team } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let alice = user(&admin, "alice").await;
    let bob = user(&admin, "bob").await;
    let carol = user(&admin, "carol").await;
    let folder_target = json!({ "type": "folder", "id": team });
    grant(
        &admin,
        json!({ "type": "user", "id": alice }),
        "viewer",
        folder_target.clone(),
    )
    .await;
    grant(
        &admin,
        json!({ "type": "user", "id": carol }),
        "admin",
        folder_target,
    )
    .await;
    let (_, b1) = admin.get("/vms/b1").await;
    grant(
        &admin,
        json!({ "type": "user", "id": bob }),
        "viewer",
        json!({ "type": "object", "kind": "vm", "id": b1["id"] }),
    )
    .await;
    World {
        alice: env.login("alice", "password-1").await,
        bob: env.login("bob", "password-1").await,
        carol: env.login("carol", "password-1").await,
        env,
        admin,
        team,
        legacy,
        team_b,
    }
}

async fn ok(client: &Client, path: &str) -> Value {
    let (status, body) = client.get(path).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

fn names(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap_or_else(|| panic!("{list}"))
        .iter()
        .map(|i| {
            i["spec"]["name"]
                .as_str()
                .or(i["name"].as_str())
                .unwrap()
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn counts_include_only_what_the_caller_sees() {
    let w = world().await;
    let admin = ok(&w.admin, "/folders/counts").await;
    let items = &admin["items"];
    assert_eq!(
        items[&w.team],
        json!({
            "direct": { "vm": 1, "template": 1, "network": 1, "storage_pool": 1, "folder": 1 },
            "subtree": { "vm": 2, "template": 1, "network": 1, "storage_pool": 1, "folder": 1 },
        }),
        "{admin}"
    );
    assert_eq!(
        items[&w.legacy],
        json!({ "direct": { "vm": 1 }, "subtree": { "vm": 1 } })
    );
    assert_eq!(
        items["root-vm"],
        json!({
            "direct": { "vm": 1, "folder": 1 },
            "subtree": { "vm": 4, "template": 1, "folder": 2 },
        }),
        "{admin}"
    );
    assert_eq!(
        items["root-workspace"],
        json!({
            "direct": { "folder": 1 },
            "subtree": { "vm": 2, "template": 1, "network": 1, "storage_pool": 1, "folder": 2 },
        }),
        "{admin}"
    );
    assert_eq!(
        items["root-network"],
        json!({ "direct": { "network": 1 }, "subtree": { "network": 2 } })
    );
    assert!(admin["revision"].as_u64().unwrap() > 0);

    // alice(team-a viewer): teamB·r1이 어디에도 세지 않는다. 루트 네트워크 lan-root는 공용이라(계획 102) 공간 구성원에게
    // 보인다 — 네트워크 트리의 루트와 공용 자리에.
    let alice = ok(&w.alice, "/folders/counts").await;
    let items = alice["items"].as_object().unwrap();
    assert!(!items.contains_key(&w.team_b), "{alice}");
    assert_eq!(alice["items"][&w.team], admin["items"][&w.team]);
    assert_eq!(
        alice["items"]["root-vm"],
        json!({ "direct": {}, "subtree": { "vm": 2, "template": 1, "folder": 1 } }),
        "{alice}"
    );
    assert_eq!(
        alice["items"]["root-network"],
        json!({ "direct": { "network": 1 }, "subtree": { "network": 2 } }),
        "{alice}"
    );
    assert_eq!(
        alice["items"]["root-shared"],
        json!({ "direct": { "network": 1 }, "subtree": { "network": 1 } }),
        "{alice}"
    );
    // bob(b1 객체 grant만): 폴더는 하나도 없고, b1은 VM 트리의 루트(와 공용 자리)에 있는 것으로 센다.
    let bob = ok(&w.bob, "/folders/counts").await;
    let one = json!({ "direct": { "vm": 1 }, "subtree": { "vm": 1 } });
    assert_eq!(
        bob["items"],
        json!({ "root-vm": one, "root-shared": one }),
        "{bob}"
    );
}

/// 리뷰 1: 개수 캐시는 리비전이 바뀌면 버린다(만든 VM이 곧바로 센다).
#[tokio::test]
async fn counts_follow_new_resources_at_once() {
    let w = world().await;
    let before = ok(&w.alice, "/folders/counts").await;
    assert_eq!(before["items"][&w.team]["direct"]["vm"], 1, "{before}");
    vm(&w.admin, "a3", Some(&w.team), false).await;
    let after = ok(&w.alice, "/folders/counts").await;
    assert_eq!(after["items"][&w.team]["direct"]["vm"], 2, "{after}");
    assert!(after["revision"].as_u64() > before["revision"].as_u64());
}

#[tokio::test]
async fn contents_mix_kinds_page_by_name_and_hide_the_rest() {
    let w = world().await;
    let base = format!("/folders/{}/contents", w.team);
    let page = ok(&w.alice, &base).await;
    assert_eq!(names(&page["folders"]), ["legacy"]);
    assert_eq!(names(&page["items"]), ["a1", "lan-a", "pool-a", "t1"]);
    let t1 = &page["items"][3];
    assert_eq!(t1["kind"], "vm");
    assert_eq!(t1["summary"]["template"], true, "{t1}");
    assert_eq!(t1["summary"]["phase"], "stopped", "{t1}");
    assert_eq!(page["items"][1]["summary"]["type"], "bridge");
    assert_eq!(page["items"][2]["kind"], "storage-pool");
    assert!(page.get("next").is_none());
    // 종류·찾기·하위 포함
    assert_eq!(
        names(&ok(&w.alice, &format!("{base}?kinds=vm")).await["items"]),
        ["a1"]
    );
    assert_eq!(
        names(&ok(&w.alice, &format!("{base}?kinds=template,network")).await["items"]),
        ["lan-a", "t1"]
    );
    assert_eq!(
        names(&ok(&w.alice, &format!("{base}?kinds=vm&deep=true")).await["items"]),
        ["a1", "a2"]
    );
    let found = ok(&w.alice, &format!("{base}?q=LEG")).await;
    assert_eq!(names(&found["folders"]), ["legacy"]);
    assert!(found["items"].as_array().unwrap().is_empty());
    // 페이지: 둘씩
    let first = ok(&w.alice, &format!("{base}?limit=2")).await;
    assert_eq!(names(&first["items"]), ["a1", "lan-a"]);
    let next = first["next"].as_str().unwrap();
    let second = ok(&w.alice, &format!("{base}?limit=2&after={next}")).await;
    assert_eq!(names(&second["items"]), ["pool-a", "t1"]);
    assert!(second["folders"].as_array().unwrap().is_empty());
    assert!(second.get("next").is_none(), "{second}");
    // 트리의 루트: alice에게는 루트의 VM(r1)이 없고, 하위 포함은 볼 수 있는 VM 전부
    let root = ok(&w.alice, "/folders/root-vm/contents").await;
    assert!(root["items"].as_array().unwrap().is_empty(), "{root}");
    assert!(root["folders"].as_array().unwrap().is_empty(), "{root}");
    assert_eq!(
        names(&ok(&w.alice, "/folders/root-vm/contents?deep=true").await["items"]),
        ["a1", "a2", "t1"]
    );
    let spaces = ok(&w.alice, "/folders/root-workspace/contents").await;
    assert_eq!(names(&spaces["folders"]), ["team-a"]);
    assert_eq!(
        names(&ok(&w.admin, "/folders/root-vm/contents").await["items"]),
        ["r1"]
    );
    assert_eq!(
        names(&ok(&w.admin, "/folders/root-vm/contents").await["folders"]),
        ["teamB"]
    );
    // bob: b1은 볼 수 없는 teamB 대신 루트에 보인다. teamB의 내용은 404.
    assert_eq!(
        names(&ok(&w.bob, "/folders/root-vm/contents").await["items"]),
        ["b1"]
    );
    for (client, path) in [
        (&w.alice, format!("/folders/{}/contents", w.team_b)),
        (&w.bob, format!("/folders/{}/contents", w.team_b)),
        (&w.alice, "/folders/root-nope/contents".to_string()),
        (
            &w.alice,
            format!("/folders/{}/contents", uuid::Uuid::now_v7()),
        ),
    ] {
        assert_eq!(client.get(&path).await.0, StatusCode::NOT_FOUND, "{path}");
    }
    for bad in [
        "?kinds=volume",
        "?limit=0",
        "?limit=501",
        "?sort=size",
        "?after=x",
    ] {
        assert_eq!(
            w.alice.get(&format!("{base}{bad}")).await.0,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    // 새 자원은 다음 읽기에 보인다(변경 구독).
    vm(&w.admin, "a3", Some(&w.team), false).await;
    assert_eq!(
        names(&ok(&w.alice, &format!("{base}?kinds=vm")).await["items"]),
        ["a1", "a3"]
    );
}

#[tokio::test]
async fn search_finds_visible_resources_and_judges_moves() {
    let w = world().await;
    let all = ok(&w.alice, "/inventory/search?q=a").await;
    // 공용 lan-root도(계획 102)
    assert_eq!(
        names(&all["items"]),
        ["a1", "a2", "lan-a", "lan-root", "pool-a"]
    );
    assert_eq!(all["items"][1]["folder_path"], "/team-a/legacy");
    assert!(all["items"][0].get("movable").is_none());
    // bob은 b1만, 폴더 경로는 볼 수 없어 루트
    let b = ok(&w.bob, "/inventory/search?q=b").await;
    assert_eq!(names(&b["items"]), ["b1"]);
    assert_eq!(b["items"][0]["folder_path"], "/");
    assert_eq!(
        names(&ok(&w.alice, "/inventory/search?kinds=storage-pool").await["items"]),
        ["pool-a"]
    );
    // admin: team-a로 옮길 수 있나
    let to = ok(
        &w.admin,
        &format!("/inventory/search?q=1&movable_to={}", w.team),
    )
    .await;
    let movable: Vec<(String, Value)> = to["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["name"].as_str().unwrap().into(), i["movable"].clone()))
        .collect();
    assert_eq!(
        movable[0],
        (
            "a1".into(),
            json!({ "code": "already_here", "message": "already in /team-a" })
        )
    );
    assert_eq!(movable[1].1, json!(true), "{to}"); // b1
    assert_eq!(movable[2].1, json!(true), "{to}"); // r1
    // VM 폴더 legacy에 네트워크는 들지 못한다.
    let to = ok(
        &w.admin,
        &format!("/inventory/search?q=lan&movable_to={}", w.legacy),
    )
    .await;
    assert_eq!(to["items"][0]["movable"]["code"], "wrong_kind", "{to}");
    // alice(viewer)는 inventory.move가 없다.
    let to = ok(
        &w.alice,
        &format!("/inventory/search?q=a1&movable_to={}", w.legacy),
    )
    .await;
    assert_eq!(to["items"][0]["movable"]["code"], "forbidden", "{to}");
    // 볼 수 없는 대상은 404, 루트는 된다.
    assert_eq!(
        w.alice
            .get(&format!("/inventory/search?movable_to={}", w.team_b))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    // 루트만(리뷰 1): admin에게는 r1·lan-root(계획 101: 폴더에 넣지 않은 노드도), bob에게는 볼 수 없는 폴더에 든 b1도 루트다.
    assert_eq!(
        names(&ok(&w.admin, "/inventory/search?folder=root").await["items"]),
        ["lan-root", "node1", "r1"]
    );
    assert_eq!(
        names(&ok(&w.bob, "/inventory/search?folder=root").await["items"]),
        ["b1"]
    );
    assert_eq!(
        w.admin
            .get(&format!("/inventory/search?folder={}", w.team))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let root = ok(&w.admin, "/inventory/search?q=r1&movable_to=root").await;
    assert_eq!(root["items"][0]["movable"]["code"], "already_here");
    assert_eq!(
        w.alice.get("/inventory/search?limit=201").await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn delegates_find_principals_by_name() {
    let w = world().await;
    let (status, body) = w
        .admin
        .post(
            "/groups",
            json!({ "name": "team-a-ops", "spec": { "members": [] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // permission.modify가 어디에도 없으면 403
    assert_eq!(
        w.alice.get("/principals?q=al").await.0,
        StatusCode::FORBIDDEN
    );
    // 2자 미만 400, limit 넘으면 400
    for bad in [
        "/principals",
        "/principals?q=a",
        "/principals?q=%20a%20",
        "/principals?q=al&limit=21",
    ] {
        assert_eq!(w.carol.get(bad).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }
    let found = ok(&w.carol, "/principals?q=al").await;
    assert_eq!(
        found["items"],
        json!([{ "type": "user", "id": found["items"][0]["id"], "name": "alice" }])
    );
    // 그룹이 먼저, 앞부분이 맞는 것이 먼저
    let found = ok(&w.carol, "/principals?q=te").await;
    assert_eq!(found["items"][0]["type"], "group", "{found}");
    assert_eq!(found["items"][0]["name"], "team-a-ops");
    assert_eq!(found["items"][0]["members"], 0);
    // 역할·비밀번호 같은 칸은 없다.
    let found = ok(&w.carol, "/principals?q=car").await;
    let carol = found["items"][0].as_object().unwrap();
    assert!(
        carol
            .keys()
            .all(|k| ["type", "id", "name"].contains(&k.as_str())),
        "{found}"
    );
    // 감사에 남는다.
    let start = Instant::now();
    loop {
        let entries: Vec<AuditEntry> = w
            .env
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
        if entries
            .iter()
            .any(|e| e.detail.as_deref() == Some("principal search \"al\": 1 found"))
        {
            break;
        }
        assert!(start.elapsed() < WAIT, "{entries:#?}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}
