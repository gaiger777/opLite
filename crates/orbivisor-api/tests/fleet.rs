//! 여러 클러스터 한 화면 — 회원 쪽 끝점(계획 90-1): `GET /fleet/summary`·`GET /fleet/inventory`. 권한(viewer 됨·루트
//! `cluster.read` 없는 범위 토큰 403·폴더 grant만 받은 주체는 그 폴더 VM만), `ETag`·`If-None-Match` 304, 관계없는 쓰기에는
//! 판 그대로.

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage, vm_request};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// FakeStorage 실행기(CI `check` 잡에는 qemu-img가 없다)
async fn start() -> (Env, Client) {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    let admin = env.admin().await;
    (env, admin)
}

async fn vm(admin: &Client, name: &str, folder: Option<&str>) {
    let mut req = vm_request(name);
    if let Some(f) = folder {
        req["spec"]["folder"] = f.into();
    }
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn names(inv: &Value, kind: &str) -> Vec<String> {
    inv["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["k"] == kind)
        .map(|r| r["name"].as_str().unwrap().to_string())
        .collect()
}

/// 요약: 클러스터 정보·규약 판·노드 칸·VM 수·용량, 인벤토리의 판과 같은 `inventory_etag`. 인벤토리 줄은 노드·VM, 폴더 경로.
#[tokio::test]
async fn summary_and_inventory_describe_the_cluster() {
    let (env, admin) = start().await;
    let (status, folder) = admin
        .post("/folders", json!({ "name": "prod", "kind": "vm" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{folder}");
    vm(&admin, "web", folder["id"].as_str()).await;
    vm(&admin, "db", None).await;

    let (status, summary) = admin.get("/fleet/summary").await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["cluster"]["name"], "test");
    assert_eq!(summary["cluster"]["fleet_protocol"], 1);
    assert!(summary["cluster"]["id"].is_string());
    assert!(
        summary["cluster"]["features"]
            .as_array()
            .unwrap()
            .contains(&json!("fleet-view")),
        "{summary}"
    );
    assert_eq!(summary["vms"]["total"], 2);
    assert_eq!(summary["nodes"].as_array().unwrap().len(), 1, "{summary}");
    let tile = &summary["nodes"][0];
    assert_eq!(tile["id"], env.node.to_string());
    assert_eq!(tile["role"], "voter");
    assert_eq!(summary["ha"]["state"], "off");
    assert_eq!(summary["capacity"]["vcpus_alloc"], 2, "{summary}");
    assert!(summary["generated_at"].as_i64().unwrap() > 0);

    let resp = admin
        .http
        .get(format!("{}/api/v1/fleet/inventory", env.base))
        .bearer_auth(admin.token.as_ref().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let header = resp.headers()["etag"].to_str().unwrap().to_string();
    let inv: Value = resp.json().await.unwrap();
    assert_eq!(header, format!("\"{}\"", inv["etag"].as_str().unwrap()));
    assert_eq!(inv["etag"], summary["inventory_etag"]);
    assert_eq!(inv.get("truncated"), None, "{inv}");
    assert_eq!(names(&inv, "vm"), ["db", "web"]);
    assert_eq!(names(&inv, "node").len(), 1);
    let web = inv["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "web")
        .unwrap();
    assert_eq!(web["folder_path"], "/prod", "{web}");
    assert_eq!(web["macs"].as_array().unwrap().len(), 1, "{web}");
    assert_eq!(web["state"], "stopped", "{web}");
}

/// `If-None-Match`: 바뀌지 않았으면 304(본문 없음, 같은 `ETag`), 관계없는 쓰기(사용자 만들기)에도 그대로, VM이 생기면 200.
#[tokio::test]
async fn inventory_answers_304_until_rows_change() {
    let (env, admin) = start().await;
    vm(&admin, "a", None).await;
    let (_, inv) = admin.get("/fleet/inventory").await;
    let etag = inv["etag"].as_str().unwrap().to_string();
    let conditional = |tag: String| {
        let admin = admin.clone();
        let base = env.base.clone();
        async move {
            admin
                .http
                .get(format!("{base}/api/v1/fleet/inventory"))
                .bearer_auth(admin.token.as_ref().unwrap())
                .header("if-none-match", tag)
                .send()
                .await
                .unwrap()
        }
    };
    let resp = conditional(format!("\"{etag}\"")).await;
    assert_eq!(resp.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(resp.headers()["etag"], format!("\"{etag}\"").as_str());
    assert!(resp.bytes().await.unwrap().is_empty());

    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": "someone", "password": "password-1", "role": "viewer" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        conditional(format!("\"{etag}\"")).await.status(),
        StatusCode::NOT_MODIFIED
    );
    let (_, summary) = admin.get("/fleet/summary").await;
    assert_eq!(summary["inventory_etag"], etag.as_str());

    vm(&admin, "b", None).await;
    let resp = conditional(format!("\"{etag}\"")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let inv: Value = resp.json().await.unwrap();
    assert_ne!(inv["etag"], etag.as_str());
    assert_eq!(names(&inv, "vm"), ["a", "b"]);
}

/// 권한: viewer는 읽고, 루트 `cluster.read`가 없는 범위 토큰은 403. 루트 `cluster.read`(맞춤 역할, propagate 없이)와 폴더 하나의 viewer만
/// 받은 주체(원격 관리자가 허브에 주는 폴더 범위 토큰)는 그 폴더의 VM만 본다 — 요약의 VM 수는 클러스터 전체.
#[tokio::test]
async fn inventory_follows_the_principal() {
    let (env, admin) = start().await;
    let (_, team) = admin
        .post("/folders", json!({ "name": "team", "kind": "vm" }))
        .await;
    let team = team["id"].as_str().unwrap().to_string();
    vm(&admin, "mine", Some(&team)).await;
    vm(&admin, "other", None).await;

    let viewer = env.user("v", "viewer").await;
    let (status, inv) = viewer.get("/fleet/inventory").await;
    assert_eq!(status, StatusCode::OK, "{inv}");
    assert_eq!(names(&inv, "vm"), ["mine", "other"]);
    assert_eq!(viewer.get("/fleet/summary").await.0, StatusCode::OK);

    // 루트 `cluster.read`가 없는 범위 토큰
    let (status, body) = admin
        .post(
            "/tokens",
            json!({ "name": "narrow", "scope": { "privileges": ["system.read"],
                    "targets": [{ "type": "folder", "id": team }] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let narrow = Client {
        base: env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(body["secret"].as_str().unwrap().into()),
    };
    assert_eq!(narrow.get("/fleet/summary").await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        narrow.get("/fleet/inventory").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        env.anonymous().get("/fleet/inventory").await.0,
        StatusCode::UNAUTHORIZED
    );

    // 루트 `cluster.read` + 폴더 team의 viewer
    let (status, role) = admin
        .post(
            "/access-roles",
            json!({ "name": "fleet-reader", "privileges": ["cluster.read"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "hub", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    // 루트 grant는 propagate 없이(루트 자체의 `cluster.read`만 — 있으면 함께 오는 `system.read`가 모든 객체로 내려가지 않게)
    for (role, target, propagate) in [
        (
            json!({ "type": "custom", "id": role["id"] }),
            json!({ "type": "root" }),
            false,
        ),
        (
            json!({ "type": "builtin", "role": "viewer" }),
            json!({ "type": "folder", "id": team }),
            true,
        ),
    ] {
        let (status, body) = admin
            .post(
                "/grants",
                json!({ "principal": { "type": "user", "id": user["id"] }, "role": role, "target": target,
                        "propagate": propagate }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let hub = env.login("hub", "password-1").await;
    let (status, inv) = hub.get("/fleet/inventory").await;
    assert_eq!(status, StatusCode::OK, "{inv}");
    assert_eq!(names(&inv, "vm"), ["mine"]);
    assert_eq!(names(&inv, "node").len(), 1);
    let (status, summary) = hub.get("/fleet/summary").await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["inventory_etag"], inv["etag"]);
    assert_ne!(
        summary["inventory_etag"],
        admin.get("/fleet/summary").await.1["inventory_etag"]
    );
    assert_eq!(summary["vms"]["total"], 2);
}
