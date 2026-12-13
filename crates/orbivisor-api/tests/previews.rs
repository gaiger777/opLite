//! 미리 보기·권한 근거·폴더 감사(계획 83-3): `POST /folders/{id}/members?dry_run=true`(할당량 전·후, 잃는 주체),
//! `POST /grants?dry_run=true`, `/permissions/effective`의 `scope`·`sources`, `GET /audit?folder=&deep=`.

mod common;

use std::time::Instant;

use common::{Client, Env, WAIT, vm_request};
use reqwest::StatusCode;
use serde_json::{Value, json};

async fn folder(
    admin: &Client,
    name: &str,
    kind: &str,
    parent: Option<&str>,
    quota: Value,
) -> String {
    let (status, body) = admin
        .post(
            "/folders",
            json!({ "name": name, "kind": kind, "parent": parent, "quota": quota }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

async fn vm(admin: &Client, name: &str, folder: Option<&str>) {
    let mut req = vm_request(name);
    if let Some(f) = folder {
        req["spec"]["folder"] = f.into();
    }
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn user(admin: &Client, name: &str, role: &str) -> String {
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": name, "password": "password-1", "role": role }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

async fn grant(
    admin: &Client,
    principal: Value,
    role: Value,
    folder: &str,
    propagate: bool,
) -> String {
    let (status, body) = admin
        .post(
            "/grants",
            json!({ "principal": principal, "role": role, "target": { "type": "folder", "id": folder },
                    "propagate": propagate }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

fn builtin(role: &str) -> Value {
    json!({ "type": "builtin", "role": role })
}

/// 옮기기 미리 보기: 쓰지 않고(리비전 그대로), 할당량 전·후와 옮기면 잃는 주체를 보인다. 볼 수 없는 grant는 수만.
#[tokio::test]
async fn move_dry_run_previews_quota_and_lost_access() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let team = folder(&admin, "team-a", "workspace", None, json!({ "vms": 1 })).await;
    let old = folder(&admin, "old", "vm", None, Value::Null).await;
    vm(&admin, "a1", Some(&team)).await;
    vm(&admin, "x", Some(&old)).await;
    let (status, body) = admin
        .post(
            "/groups",
            json!({ "name": "legacy-ops", "spec": { "members": [] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let group = body["id"].as_str().unwrap().to_string();
    grant(
        &admin,
        json!({ "type": "group", "id": group }),
        builtin("viewer"),
        &old,
        true,
    )
    .await;

    let before = env.cluster.revision();
    let path = format!("/folders/{team}/members?dry_run=true");
    let (status, preview) = admin
        .post(
            &path,
            json!({ "items": [{ "kind": "vm", "key": "x" }, { "kind": "vm", "key": "a1" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(env.cluster.revision(), before, "a dry run writes nothing");
    assert_eq!(admin.get("/vms/x").await.1["spec"]["folder"], old.as_str());
    // 항목 검사는 하나씩(x는 할당량에 막히고 a1은 이미 거기), 할당량 전·후는 막힌 것도 넣은 합
    assert_eq!(
        preview["items"][0]["error"]["code"], "quota_exceeded",
        "{preview}"
    );
    assert_eq!(preview["items"][1]["ok"], true, "{preview}");
    let quota = &preview["quota"];
    assert_eq!(quota["folder"], team.as_str());
    assert_eq!(quota["before"]["vms"], 1, "{quota}");
    assert_eq!(quota["after"]["vms"], 2, "{quota}");
    assert_eq!(quota["limits"][0]["path"], "/team-a");
    assert_eq!(quota["limits"][0]["quota"], json!({ "vms": 1 }));
    assert_eq!(quota["limits"][0]["after"]["vms"], 2);
    assert_eq!(
        preview["access"],
        json!([{ "kind": "vm", "key": "x", "loses": [{ "type": "group", "id": group, "name": "legacy-ops",
                 "lost_privileges": ["system.read", "alert.read", "cluster.read"] }], "hidden": 0 }]),
        "{preview}"
    );
    // 실제 옮기기는 할당량 때문에 x가 실패한다(미리 보기와 같은 셈).
    let (_, moved) = admin
        .post(
            &format!("/folders/{team}/members"),
            json!({ "items": [{ "kind": "vm", "key": "x" }] }),
        )
        .await;
    assert_eq!(
        moved["items"][0]["error"]["code"], "quota_exceeded",
        "{moved}"
    );
    assert!(moved.get("quota").is_none() && moved.get("access").is_none());

    // 옮기기만 할 수 있는 위임자는 legacy-ops grant를 볼 수 없어 수만 받는다.
    let (status, body) = admin
        .post(
            "/access-roles",
            json!({ "name": "mover", "privileges": ["inventory.move"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mover = json!({ "type": "custom", "id": body["id"] });
    let dave = user(&admin, "dave", "none").await;
    for f in [&team, &old] {
        grant(
            &admin,
            json!({ "type": "user", "id": dave }),
            mover.clone(),
            f,
            true,
        )
        .await;
    }
    let dave = env.login("dave", "password-1").await;
    let (status, preview) = dave
        .post(&path, json!({ "items": [{ "kind": "vm", "key": "x" }] }))
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        preview["access"],
        json!([{ "kind": "vm", "key": "x", "loses": [], "hidden": 1 }]),
        "{preview}"
    );
    // 루트로 옮기기 미리 보기에는 할당량이 없다.
    let (status, preview) = admin
        .post(
            "/folders/root/members?dry_run=true",
            json!({ "items": [{ "kind": "vm", "key": "a1" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert!(preview.get("quota").is_none(), "{preview}");
    // a1을 루트로 옮기면 team-a에 grant를 받은 dave가 닿지 않는다.
    assert_eq!(preview["access"][0]["key"], "a1", "{preview}");
    assert_eq!(
        preview["access"][0]["loses"][0]["name"], "dave",
        "{preview}"
    );
}

/// 리뷰 1 S-M4: 잃는 것은 주체 id가 아니라 권한으로 견준다. 대상 쪽에 그룹 grant(operator)가 있는 사용자는 잃지
/// 않고, 대상 쪽에 더 좁은 grant(viewer)만 있는 사용자는 빠지는 권한과 함께 나온다.
#[tokio::test]
async fn move_preview_compares_effective_privileges() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let src = folder(&admin, "src", "vm", None, Value::Null).await;
    let dst = folder(&admin, "dst", "vm", None, Value::Null).await;
    vm(&admin, "m", Some(&src)).await;
    let erin = user(&admin, "erin", "none").await;
    let frank = user(&admin, "frank", "none").await;
    let (status, body) = admin
        .post(
            "/groups",
            json!({ "name": "ops", "spec": { "members": [erin] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let ops = body["id"].as_str().unwrap().to_string();
    for (who, role, at) in [
        (json!({ "type": "user", "id": erin }), "operator", &src),
        (json!({ "type": "group", "id": ops }), "operator", &dst),
        (json!({ "type": "user", "id": frank }), "operator", &src),
        (json!({ "type": "user", "id": frank }), "viewer", &dst),
    ] {
        grant(&admin, who, builtin(role), at, true).await;
    }
    let (status, preview) = admin
        .post(
            &format!("/folders/{dst}/members?dry_run=true"),
            json!({ "items": [{ "kind": "vm", "key": "m" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let loses = preview["access"][0]["loses"].as_array().unwrap();
    assert_eq!(loses.len(), 1, "{preview}");
    assert_eq!(loses[0]["name"], "frank");
    let lost: Vec<&str> = loses[0]["lost_privileges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert!(lost.contains(&"vm.power"), "{lost:?}");
    assert!(!lost.contains(&"system.read"), "{lost:?}");
}

/// 리뷰 2: 잃는 권한은 부르는 사람이 볼 수 있는 grant가 주는 것만 알린다. gina는 sub의 viewer(carl이 볼 수 있다)와
/// src의 operator(볼 수 없다)를 받았다 — viewer 권한은 나오고 operator에서만 오는 `vm.power`는 숨는다.
#[tokio::test]
async fn move_preview_hides_privileges_of_unseen_grants() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let src = folder(&admin, "src", "vm", None, Value::Null).await;
    let sub = folder(&admin, "sub", "vm", Some(&src), Value::Null).await;
    let dst = folder(&admin, "dst", "vm", None, Value::Null).await;
    vm(&admin, "m", Some(&sub)).await;
    let gina = user(&admin, "gina", "none").await;
    let carl = user(&admin, "carl", "none").await;
    for (who, role, at) in [
        (json!({ "type": "user", "id": gina }), "viewer", &sub),
        (json!({ "type": "user", "id": gina }), "operator", &src),
        (json!({ "type": "user", "id": carl }), "admin", &sub),
        (json!({ "type": "user", "id": carl }), "admin", &dst),
    ] {
        grant(&admin, who, builtin(role), at, true).await;
    }
    let path = format!("/folders/{dst}/members?dry_run=true");
    let lost_by = |preview: &Value| -> Vec<String> {
        preview["access"][0]["loses"][0]["lost_privileges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap().to_string())
            .collect()
    };
    let items = json!({ "items": [{ "kind": "vm", "key": "m" }] });
    let (status, preview) = admin.post(&path, items.clone()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert!(lost_by(&preview).contains(&"vm.power".into()), "{preview}");
    let carl = env.login("carl", "password-1").await;
    let (status, preview) = carl.post(&path, items).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        preview["access"][0]["loses"][0]["name"], "gina",
        "{preview}"
    );
    assert_eq!(preview["access"][0]["hidden"], 0, "{preview}");
    let lost = lost_by(&preview);
    assert!(lost.contains(&"system.read".into()), "{lost:?}");
    assert!(!lost.contains(&"vm.power".into()), "{lost:?}");
}

/// grant 미리 보기: 위임 검사만 하고 쓰지 않는다(통과 200, 거절은 같은 403·404).
#[tokio::test]
async fn grant_dry_run_checks_delegation_without_writing() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let team = folder(&admin, "team-a", "workspace", None, Value::Null).await;
    let other = folder(&admin, "team-b", "workspace", None, Value::Null).await;
    let carol = user(&admin, "carol", "none").await;
    let alice = user(&admin, "alice", "none").await;
    grant(
        &admin,
        json!({ "type": "user", "id": carol }),
        builtin("operator"),
        &team,
        true,
    )
    .await;
    let (status, body) = admin
        .post(
            "/access-roles",
            json!({ "name": "lead", "privileges": ["vm.power", "permission.modify"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    grant(
        &admin,
        json!({ "type": "user", "id": carol }),
        json!({ "type": "custom", "id": body["id"] }),
        &team,
        true,
    )
    .await;
    let carol = env.login("carol", "password-1").await;
    let count = || async {
        admin.get("/grants").await.1["items"]
            .as_array()
            .unwrap()
            .len()
    };
    let before = count().await;
    let req = |role: &str, target: &str| {
        json!({ "principal": { "type": "user", "id": alice }, "role": builtin(role),
                "target": { "type": "folder", "id": target } })
    };
    let (status, body) = carol
        .post("/grants?dry_run=true", req("viewer", &team))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["revision"], 0, "{body}");
    assert_eq!(count().await, before);
    // 내가 가진 것보다 넓은 역할은 같은 403과 까닭
    let (status, body) = carol
        .post("/grants?dry_run=true", req("admin", &team))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("cannot grant privileges you do not hold"),
        "{body}"
    );
    let (status, _) = carol
        .post("/grants?dry_run=true", req("viewer", &other))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(count().await, before);
}

fn sources(view: &Value, privilege: &str) -> Value {
    view["sources"][privilege].clone()
}

/// 사용자로 확인: `scope=self|contents`의 차이(propagate 거짓 grant는 폴더 자체에만), 권한마다 근거.
#[tokio::test]
async fn effective_shows_scope_and_sources() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let team = folder(&admin, "team-a", "workspace", None, Value::Null).await;
    let alice = user(&admin, "alice", "none").await;
    let only_here = grant(
        &admin,
        json!({ "type": "user", "id": alice }),
        builtin("viewer"),
        &team,
        false,
    )
    .await;
    let ask =
        |scope: &str| format!("/permissions/effective?user=alice&object=folder/{team}{scope}");
    let (status, me) = admin.get(&ask("")).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert!(
        me["privileges"]
            .as_array()
            .unwrap()
            .contains(&json!("system.read")),
        "{me}"
    );
    assert_eq!(
        sources(&me, "system.read"),
        json!([{ "type": "grant", "id": only_here }])
    );
    // 폴더 안 자원에는 닿지 않는다.
    let (_, inside) = admin.get(&ask("&scope=contents")).await;
    assert_eq!(inside["privileges"], json!([]), "{inside}");
    assert_eq!(inside["sources"], json!({}));
    assert_eq!(inside["grants"], json!([]));
    let down = grant(
        &admin,
        json!({ "type": "user", "id": alice }),
        builtin("operator"),
        &team,
        true,
    )
    .await;
    let (_, inside) = admin.get(&ask("&scope=contents")).await;
    assert!(
        inside["privileges"]
            .as_array()
            .unwrap()
            .contains(&json!("vm.power")),
        "{inside}"
    );
    assert_eq!(
        sources(&inside, "vm.power"),
        json!([{ "type": "grant", "id": down }])
    );
    let (_, me) = admin.get(&ask("&scope=self")).await;
    let both = sources(&me, "system.read");
    assert_eq!(both.as_array().unwrap().len(), 2, "{me}");
    // 전역 역할도 근거다.
    user(&admin, "bob", "viewer").await;
    let (_, bob) = admin
        .get(&format!(
            "/permissions/effective?user=bob&object=folder/{team}&scope=contents"
        ))
        .await;
    assert_eq!(
        sources(&bob, "system.read"),
        json!([{ "type": "global_role", "role": "viewer" }]),
        "{bob}"
    );
    // 자기 것은 누구나, 남의 것은 permission.modify(alice는 operator라 없다)
    let alice = env.login("alice", "password-1").await;
    let (status, mine) = alice
        .get(&format!(
            "/permissions/effective?object=folder/{team}&scope=contents"
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{mine}");
    assert!(mine["sources"]["vm.power"].is_array(), "{mine}");
    assert_eq!(
        alice
            .get(&format!(
                "/permissions/effective?user=bob&object=folder/{team}&scope=contents"
            ))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}

/// 폴더 기록: 그 폴더(와 하위)에 관한 감사 줄만, 경로 문자열이 아니라 감사 줄에 남긴 폴더 id로 맞춘다(리뷰 1 S-M3 —
/// 이름을 바꿔도 옛 줄이 남고, 나중에 같은 이름을 가진 다른 폴더의 줄은 섞이지 않는다). 옮기기에는 원본 폴더도. admin만.
#[tokio::test]
async fn audit_filters_by_folder() {
    let env = Env::start().await;
    // 섞인 판: 계획 102 전 노드가 남아 종류 폴더가 그대로다.
    env.without_feature(orbivisor_types::node::SPACES_ONLY)
        .await;
    let admin = env.admin().await;
    let team = folder(&admin, "team-a", "vm", None, Value::Null).await;
    folder(&admin, "team-ab", "vm", None, Value::Null).await;
    let prod = folder(&admin, "prod", "vm", Some(&team), Value::Null).await;
    let (status, body) = admin
        .patch(
            &format!("/folders/{team}"),
            json!({ "kind": "workspace" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    vm(&admin, "web", None).await;
    let (status, _) = admin
        .post(
            &format!("/folders/{prod}/members"),
            json!({ "items": [{ "kind": "vm", "key": "web" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let alice = user(&admin, "alice", "none").await;
    grant(
        &admin,
        json!({ "type": "user", "id": alice }),
        builtin("viewer"),
        &team,
        true,
    )
    .await;
    let details = |body: &Value| -> Vec<String> {
        body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["detail"].as_str().map(str::to_string))
            .collect()
    };
    let start = Instant::now();
    // 이름을 바꾸고 같은 옛 이름으로 다른 폴더를 만든다.
    let (status, body) = admin
        .patch(
            &format!("/folders/{team}"),
            json!({ "name": "team-x" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    folder(&admin, "team-a", "vm", None, Value::Null).await;
    let deep = loop {
        let (status, body) = admin.get(&format!("/audit?folder={team}&deep=true")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let d = details(&body);
        if d.iter().any(|x| x.starts_with("grant add user:alice"))
            && d.iter().any(|x| x == "folder rename \"team-x\" /team-x")
        {
            break d;
        }
        assert!(start.elapsed() < WAIT, "{d:?}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    for want in [
        "folder create /team-a",
        "folder create /team-a/prod",
        "folder convert /team-a -> workspace",
        "folder move vm web / -> /team-a/prod",
        "grant add user:alice viewer on /team-a",
    ] {
        assert!(deep.iter().any(|d| d == want), "{want}: {deep:?}");
    }
    assert!(!deep.iter().any(|d| d.contains("team-ab")), "{deep:?}");
    // 새 `team-a`를 만든 줄은 이 폴더의 것이 아니다.
    assert_eq!(
        deep.iter()
            .filter(|d| *d == "folder create /team-a")
            .count(),
        1,
        "{deep:?}"
    );
    let (_, body) = admin.get(&format!("/audit?folder={team}")).await;
    let flat = details(&body);
    assert!(
        flat.iter().any(|d| d == "folder create /team-a"),
        "{flat:?}"
    );
    // 하위 폴더 만들기는 이 폴더의 내용이 바뀐 것이라 보이지만, 하위 폴더로 옮기기는 `deep`에서만이다.
    assert!(
        flat.iter().any(|d| d == "folder create /team-a/prod"),
        "{flat:?}"
    );
    assert!(!flat.iter().any(|d| d.contains("folder move")), "{flat:?}");
    assert_eq!(
        admin
            .get(&format!("/audit?folder={}", uuid::Uuid::now_v7()))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let alice = env.login("alice", "password-1").await;
    assert_eq!(
        alice.get(&format!("/audit?folder={team}")).await.0,
        StatusCode::FORBIDDEN
    );
}
