//! 여러 클러스터 한 화면 — 회원 쪽 끝점(계획 90-1): `GET /fleet/summary`·`GET /fleet/inventory`. 권한(viewer 됨·루트
//! `cluster.read` 없는 범위 토큰 403·폴더 grant만 받은 주체는 그 폴더 VM만), `ETag`·`If-None-Match` 304, 관계없는 쓰기에는
//! 판 그대로, gzip.
//!
//! 허브 쪽(계획 90-2): 수집기가 원격(진짜 `Env` 하나 + fleet 흉내 서버)을 모아 `GET /fleet`에 신선함과 함께 보임 — 꺼짐
//! `unreachable` → 되살림 `fresh`, 옛 원격 `limited`, 토큰 403 `unauthorized`, 304면 인벤토리를 받지 않음, 캐시 파일. 찾기
//! (`GET /fleet/search` — 질의 꼴·옮기는 중 한 줄·`incomplete`)와 클러스터 쪽(`GET /fleet/clusters/{cluster}`), 권한·섞인 판 409,
//! 원격 상한 64. 규모(흉내 64 × 64 × 5,000)는 `#[ignore]`.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::fleet_sim::{FleetSim, SimOptions};
use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_api::{RemotePoller, RemotePollerConfig};
use orbivisor_types::fleet::{FleetMoving, InventoryKind, InventoryRow, MoveDir};
use orbivisor_types::node::NodeSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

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

/// 인벤토리는 `Accept-Encoding: gzip`이면 gzip으로 답한다(같은 `ETag`).
#[tokio::test]
async fn inventories_are_gzipped_on_request() {
    let (env, admin) = start().await;
    vm(&admin, "web", None).await;
    let resp = admin
        .http
        .get(format!("{}/api/v1/fleet/inventory", env.base))
        .bearer_auth(admin.token.as_ref().unwrap())
        .header("accept-encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["content-encoding"], "gzip");
    let etag = resp.headers()["etag"].to_str().unwrap().to_string();
    let bytes = resp.bytes().await.unwrap();
    let mut json = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&bytes[..]), &mut json).unwrap();
    let inv: Value = serde_json::from_slice(&json).unwrap();
    assert_eq!(format!("\"{}\"", inv["etag"].as_str().unwrap()), etag);
    assert_eq!(names(&inv, "vm"), ["web"]);
}

// ---- 허브 쪽(계획 90-2) ----

/// 시험용 빠른 수집기 설정
fn fast(cache_file: Option<std::path::PathBuf>) -> RemotePollerConfig {
    RemotePollerConfig {
        tick: Duration::from_millis(50),
        interval: Duration::from_millis(300),
        summary_interval: Duration::from_millis(300),
        inventory_max_age: Duration::from_millis(300),
        backoff_max: Duration::from_millis(600),
        cache_file,
        cache_write_every: Duration::from_millis(100),
        ..RemotePollerConfig::default()
    }
}

/// `GET path`가 `done`을 만족할 때까지(30초) 기다려 그 답
async fn until_json(c: &Client, path: &str, mut done: impl FnMut(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let (status, body) = c.get(path).await;
        if status == StatusCode::OK && done(&body) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting on {path}: {status} {body}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `GET /fleet`의 원격 하나
fn card<'a>(o: &'a Value, remote: &str) -> &'a Value {
    o["clusters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["remote"] == remote)
        .unwrap_or_else(|| panic!("no {remote} in {o}"))
}

fn state_of(o: &Value, remote: &str) -> String {
    card(o, remote)["state"].as_str().unwrap().to_string()
}

/// 수집: 진짜 원격(`fleet-view`) fresh·숫자, 흉내 fresh, 옛 원격 limited, 토큰 거절 unauthorized. 흉내가 꺼지면 unreachable(마지막
/// 값과 오류), 되살면 fresh. 인벤토리는 판이 그대로면 304만, 바뀌면 다시 받는다(gzip). 원격 상태는 요약에서 셈해 적고, 캐시
/// 파일을 쓴다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_hub_collects_remotes_with_freshness() {
    let (local, admin) = start().await;
    vm(&admin, "here", None).await;
    // 진짜 원격(admin 토큰)과 VM 하나
    let remote = Env::start().await;
    let server = remote.serve_tls().await;
    let token = remote.admin().await.token.unwrap();
    let (status, body) = remote.admin().await.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .post(
            "/remotes",
            json!({ "name": "dr", "url": server.url, "ca_fingerprint": remote.ca_fingerprint(), "token": token }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sim = FleetSim::start(SimOptions::new("simc", 2, 10)).await;
    sim.register(&local.cluster, "sim").await;
    let old = FleetSim::start(SimOptions {
        fleet_view: false,
        ..SimOptions::new("oldc", 1, 3)
    })
    .await;
    old.register(&local.cluster, "old").await;
    let locked = FleetSim::start(SimOptions::new("lockedc", 1, 1)).await;
    locked.state.deny.store(true, Ordering::SeqCst);
    locked.register(&local.cluster, "locked").await;

    let dir = tempfile::TempDir::new().unwrap();
    let file = dir.path().join("fleet-cache.json");
    let poller = RemotePoller::spawn(local.state.clone(), fast(Some(file.clone())));
    let o = until_json(&admin, "/fleet", |o| {
        o["clusters"].as_array().is_some_and(|c| c.len() == 5)
            && state_of(o, "dr") == "fresh"
            && state_of(o, "sim") == "fresh"
            && state_of(o, "old") == "limited"
            && state_of(o, "locked") == "unauthorized"
    })
    .await;
    // 허브 자신이 먼저(늘 fresh)
    let me = &o["clusters"][0];
    assert_eq!(
        (me["name"].as_str(), me.get("remote")),
        (Some("test"), None),
        "{o}"
    );
    assert_eq!(me["state"], "fresh");
    assert_eq!(me["summary"]["vms"]["total"], 1);
    let dr = card(&o, "dr");
    assert_eq!(dr["summary"]["vms"]["total"], 1, "{dr}");
    assert!(dr["inventory_rows"].as_u64().unwrap() >= 2, "{dr}");
    assert!(dr["fetched_at"].as_i64().is_some());
    assert_eq!(card(&o, "sim")["name"], "simc");
    assert_eq!(card(&o, "sim")["inventory_rows"], 12);
    assert_eq!(card(&o, "old")["summary"]["vms"]["total"], 3);
    assert!(old.state.legacy_reads.load(Ordering::SeqCst) > 0);
    assert!(
        card(&o, "locked")["error"]
            .as_str()
            .unwrap()
            .contains("403"),
        "{o}"
    );
    // 원격 상태는 요약에서 셈한다(지금 `/remotes` 화면이 그대로).
    let dr_view = until_json(&admin, "/remotes/dr", |r| r["status"]["vms"]["total"] == 1).await;
    let st = &dr_view["status"];
    assert_eq!(st["reachable"], true, "{dr_view}");
    assert_eq!(st["vms"]["total"], 1, "{dr_view}");
    assert_eq!(st["nodes"], json!({ "total": 1, "online": 1 }));
    assert_eq!(st["cluster_name"], "test");
    until_json(&admin, "/remotes/old", |r| r["status"]["vms"]["total"] == 3).await;
    until_json(&admin, "/remotes/locked", |r| {
        r["status"]["reachable"] == false
    })
    .await;

    // 판이 그대로면 인벤토리는 304만(본문을 다시 받지 않음), 바뀌면 다시 받는다(gzip).
    let bodies = sim.state.inventories.load(Ordering::SeqCst);
    assert_eq!(bodies, 1);
    let deadline = Instant::now() + Duration::from_secs(30);
    while sim.state.not_modified.load(Ordering::SeqCst) < 2 {
        assert!(Instant::now() < deadline, "no 304");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(sim.state.inventories.load(Ordering::SeqCst), 1);
    sim.state.bump();
    until_json(&admin, "/fleet", |o| {
        card(o, "sim")["summary"]["revision"] == 1
    })
    .await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while sim.state.inventories.load(Ordering::SeqCst) < 2 {
        assert!(
            Instant::now() < deadline,
            "the changed inventory was not read"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(sim.state.gzipped.load(Ordering::SeqCst), 2);

    // 꺼짐 → unreachable(마지막 값 + 오류) → 되살림 fresh
    sim.state.up.store(false, Ordering::SeqCst);
    let o = until_json(&admin, "/fleet", |o| state_of(o, "sim") == "unreachable").await;
    assert_eq!(card(&o, "sim")["summary"]["cluster"]["name"], "simc");
    assert!(
        card(&o, "sim")["error"].as_str().unwrap().contains("503"),
        "{o}"
    );
    until_json(&admin, "/remotes/sim", |r| {
        r["status"]["reachable"] == false
    })
    .await;
    sim.state.up.store(true, Ordering::SeqCst);
    until_json(&admin, "/fleet", |o| state_of(o, "sim") == "fresh").await;

    // 리더는 캐시를 파일에 쓴다(0600).
    let deadline = Instant::now() + Duration::from_secs(30);
    while !file.exists() {
        assert!(Instant::now() < deadline, "no cache file");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let written: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["version"], 1);
    poller.shutdown().await;
    drop(server);
}

/// 옮기는 중인 VM 줄(같은 id, 방향)
fn moving_row(id: Uuid, dir: MoveDir, peer: &str) -> InventoryRow {
    InventoryRow {
        k: InventoryKind::Vm,
        id,
        name: "mover".into(),
        folder_path: None,
        labels: Default::default(),
        state: if dir == MoveDir::Out {
            "migrating"
        } else {
            "incoming"
        }
        .into(),
        node: None,
        ips: vec!["10.77.0.5".into()],
        macs: vec![],
        vcpus: Some(1),
        mem_mib: Some(512),
        pool_kind: None,
        network_kind: None,
        template: false,
        gpu: None,
        moving: Some(FleetMoving {
            dir,
            peer_cluster: peer.into(),
        }),
    }
}

/// 찾기: 허브 자신과 원격들의 줄을 이름·`ip:`·`mac:`·`label:`·`id:`로 찾고, 두 클러스터에 보이는 VM은 한 줄("a → b"), 신선하지
/// 않은 원격은 `incomplete`, `cluster`·`kind`·`limit` 거르기. 클러스터 쪽은 종류·쪽으로 거르고, 없는 이름 404·모르는 종류 400.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn search_finds_rows_across_the_fleet() {
    let (local, admin) = start().await;
    vm(&admin, "simc-vm-local", None).await;
    let mover = Uuid::now_v7();
    let a = FleetSim::start(SimOptions {
        extra: vec![moving_row(mover, MoveDir::Out, "bc")],
        ..SimOptions::new("ac", 2, 300)
    })
    .await;
    a.register(&local.cluster, "a").await;
    let b = FleetSim::start(SimOptions {
        extra: vec![moving_row(mover, MoveDir::In, "ac")],
        ..SimOptions::new("bc", 1, 5)
    })
    .await;
    b.register(&local.cluster, "b").await;
    let down = FleetSim::start(SimOptions::new("downc", 1, 1)).await;
    down.state.up.store(false, Ordering::SeqCst);
    down.register(&local.cluster, "down").await;
    let poller = RemotePoller::spawn(local.state.clone(), fast(None));
    until_json(&admin, "/fleet", |o| {
        state_of(o, "a") == "fresh"
            && state_of(o, "b") == "fresh"
            && state_of(o, "down") == "unreachable"
    })
    .await;

    let search = |q: &str| {
        let admin = admin.clone();
        let q = q.to_string();
        async move {
            let (status, body) = admin
                .send(
                    admin
                        .http
                        .get(format!("{}/api/v1/fleet/search", admin.base))
                        .query(&[("q", q.as_str())])
                        .bearer_auth(admin.token.as_ref().unwrap()),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body
        }
    };
    let row_names = |r: &Value| -> Vec<String> {
        r["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| {
                format!(
                    "{}/{}",
                    h["cluster"]["name"].as_str().unwrap(),
                    h["row"]["name"].as_str().unwrap()
                )
            })
            .collect()
    };
    // 이름: 같음 → 앞부분 → 가운데, 허브 자신 포함. 내려간 원격은 incomplete.
    let r = search("ac-vm-0000").await;
    assert_eq!(
        row_names(&r)[..2],
        ["ac/ac-vm-00000".to_string(), "ac/ac-vm-00001".into()]
    );
    assert_eq!(
        r["incomplete"],
        json!([{ "cluster": "down", "reason": "unreachable" }])
    );
    let r = search("vm-local").await;
    assert_eq!(row_names(&r), ["test/simc-vm-local"]);
    assert!(r["items"][0]["cluster"].get("remote").is_none());
    let r = search("ip:10.9.0.11 label:tier=web").await;
    assert_eq!(
        row_names(&r),
        ["00010", "00110", "00112", "00114", "00116", "00118"].map(|n| format!("ac/ac-vm-{n}"))
    );
    let r = search("mac:52-54-00-00-00-0a").await;
    assert_eq!(row_names(&r), ["ac/ac-vm-00010"]);
    let r = search(&format!("id:{}", &mover.to_string()[..13])).await;
    // 옮기는 중: 한 줄, 나가는 쪽 줄에 a → b
    assert_eq!(row_names(&r), ["ac/mover"]);
    assert_eq!(
        r["items"][0]["moving_between"],
        json!({ "from": "ac", "to": "bc" })
    );

    let get = |path: String| {
        let admin = admin.clone();
        async move { admin.get(&path).await }
    };
    let (status, r) = get("/fleet/search?q=vm&cluster=b&kind=vm&limit=2".into()).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(
        row_names(&r),
        ["bc/bc-vm-00000", "bc/bc-vm-00001"].map(String::from)
    );
    assert_eq!(r["truncated"], true);
    assert!(r.get("incomplete").is_none(), "{r}");
    let (status, r) = get("/fleet/search?q=here&cluster=test".into()).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    let (status, r) = get("/fleet/search?kind=router".into()).await;
    assert_eq!(
        (status, r["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_request")),
        "{r}"
    );
    let (status, _) = get("/fleet/search?q=ip:".into()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 클러스터 쪽
    let (status, page) = get("/fleet/clusters/a?kind=vm&offset=10&limit=5".into()).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(
        (page["total"].as_u64(), page["offset"].as_u64()),
        (Some(301), Some(10))
    );
    assert_eq!(page["rows"].as_array().unwrap().len(), 5);
    assert_eq!(page["rows"][0]["name"], "ac-vm-00010");
    assert_eq!(page["cluster"]["state"], "fresh");
    let (status, page) = get("/fleet/clusters/test?kind=vm".into()).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["rows"][0]["name"], "simc-vm-local");
    assert!(page["cluster"].get("remote").is_none());
    let (status, page) = get("/fleet/clusters/down".into()).await;
    assert_eq!(
        (status, page["cluster"]["state"].as_str()),
        (StatusCode::OK, Some("unreachable"))
    );
    assert_eq!(
        get("/fleet/clusters/nope".into()).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get("/fleet/clusters/a?kind=router".into()).await.0,
        StatusCode::BAD_REQUEST
    );
    poller.shutdown().await;
}

/// 권한: 전체 클러스터 화면의 끝점은 관리자만(다른 역할과 범위 토큰은 403). 원격이 없으면 허브 자신만. 노드 하나라도 `fleet-view`를
/// 모르면 허브 쪽 끝점은 409 `cluster_upgrading`(회원 쪽은 그대로). 원격은 64개까지(409 `remote_limit`).
#[tokio::test]
async fn hub_endpoints_need_an_admin_every_node_and_a_remote_limit() {
    let (env, admin) = start().await;
    let (status, o) = admin.get("/fleet").await;
    assert_eq!(status, StatusCode::OK, "{o}");
    assert_eq!(o["clusters"].as_array().unwrap().len(), 1);
    assert_eq!(admin.get("/fleet/search?q=x").await.0, StatusCode::OK);
    assert_eq!(admin.get("/fleet/clusters/test").await.0, StatusCode::OK);
    for role in ["operator", "viewer"] {
        let user = env.user(role, role).await;
        for path in ["/fleet", "/fleet/search?q=x", "/fleet/clusters/test"] {
            assert_eq!(
                user.get(path).await.0,
                StatusCode::FORBIDDEN,
                "{role} {path}"
            );
        }
    }
    let (_, team) = admin
        .post("/folders", json!({ "name": "team", "kind": "vm" }))
        .await;
    let (status, body) = admin
        .post(
            "/tokens",
            json!({ "name": "narrow", "scope": { "privileges": ["system.read"],
                    "targets": [{ "type": "folder", "id": team["id"] }] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let narrow = Client {
        base: env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(body["secret"].as_str().unwrap().into()),
    };
    for path in ["/fleet", "/fleet/search", "/fleet/clusters/test"] {
        assert_eq!(narrow.get(path).await.0, StatusCode::FORBIDDEN, "{path}");
    }

    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != "fleet-view");
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    for path in ["/fleet", "/fleet/search", "/fleet/clusters/test"] {
        let (status, body) = admin.get(path).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::CONFLICT, Some("cluster_upgrading")),
            "{path}"
        );
    }
    assert_eq!(admin.get("/fleet/summary").await.0, StatusCode::OK);

    let sim = FleetSim::start(SimOptions::new("s", 1, 1)).await;
    for i in 0..64 {
        sim.register(&env.cluster, &format!("r{i}")).await;
    }
    let (status, body) = admin
        .post(
            "/remotes",
            json!({ "name": "one-more", "url": sim.url, "ca_fingerprint": sim.fingerprint(),
                    "token": "opl_0192f0c15d2e70008000000000000000_x" }),
        )
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("remote_limit")),
        "{body}"
    );
}

/// 규모(설계 §5.5): 흉내 원격 64 × 노드 64 × VM 5,000을 모아 한 바퀴 시간·캐시 메모리(≤ 128 MiB)·찾기(< 50 ms)를 잰다. 릴리스로
/// 돌린다: `cargo test --release -p orbivisor-api --test fleet -- --ignored fleet_scale`.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "scale measurement (release build)"]
async fn fleet_scale_64_by_64_by_5000() {
    let (local, admin) = start().await;
    let mut sims = Vec::new();
    for i in 0..64 {
        let sim = FleetSim::start(SimOptions::new(&format!("c{i:02}"), 64, 5000)).await;
        sim.register(&local.cluster, &format!("c{i:02}")).await;
        sims.push(sim);
    }
    let started = Instant::now();
    let poller = RemotePoller::spawn(
        local.state.clone(),
        RemotePollerConfig {
            tick: Duration::from_millis(100),
            ..RemotePollerConfig::default()
        },
    );
    until_json(&admin, "/fleet", |o| {
        o["clusters"]
            .as_array()
            .unwrap()
            .iter()
            .skip(1)
            .all(|c| c["state"] == "fresh" && c["inventory_rows"] == 5064)
    })
    .await;
    let round = started.elapsed();
    let bytes = local.state.fleet.approx_bytes();
    let t = Instant::now();
    let (status, r) = admin.get("/fleet/search?q=vm-04999").await;
    let search = t.elapsed();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(r["items"].as_array().unwrap().len(), 64, "{r}");
    let t = Instant::now();
    let (_, r) = admin.get("/fleet/search?q=ip:10.9.19.").await;
    let search_ip = t.elapsed();
    assert_eq!(r["truncated"], true);
    println!(
        "PROBE fleet-scale remotes=64 nodes=64 vms=5000 round_ms={} cache_mib={} search_ms={} search_ip_ms={}",
        round.as_millis(),
        bytes >> 20,
        search.as_millis(),
        search_ip.as_millis()
    );
    assert!(bytes <= 128 << 20, "cache {bytes} bytes");
    assert!(search < Duration::from_millis(50), "search took {search:?}");
    assert!(
        search_ip < Duration::from_millis(50),
        "search took {search_ip:?}"
    );
    poller.shutdown().await;
}
