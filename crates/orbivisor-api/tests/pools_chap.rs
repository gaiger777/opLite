//! 계획 91-1: 공유 LVM 풀의 iSCSI CHAP·상호 CHAP·추가 포털. 비밀은 쓰기만 — 만들기·조회·목록·PATCH 응답, watch, 설정 이력,
//! 선언형 내보내기·계획 어디에도 없다. PATCH는 CHAP 통째·`null`로 끄기·포털 목록(루트 `cluster.admin` — operator 403), 모든
//! 노드가 `iscsi-chap`을 알아야 한다(섞인 판 409 `cluster_upgrading`). FakeStorage만 쓴다(노드 로그인은 orbivisord 시험).

mod common;

use std::time::Duration;

use common::{Client, Env};
use futures_util::StreamExt;
use orbivisor_types::node::{ISCSI_CHAP, NodeSpec};
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const IQN: &str = "iqn.2003-01.org.linux-iscsi.san:opl";
const SECRET: &str = "Node-Chap-S3cret";
const MUTUAL: &str = "Target-Chap-S3cret";

fn assert_hidden(text: &str) {
    assert!(!text.contains("S3cret"), "secret leaked: {text}");
}

fn chap(user: &str, secret: &str, mutual: bool) -> Value {
    let mut c = json!({ "user": user, "secret": secret });
    if mutual {
        c["mutual"] = json!({ "user": "san", "secret": MUTUAL });
    }
    c
}

fn chap_pool(name: &str) -> Value {
    json!({ "name": name, "spec": { "backend": { "kind": "lvm-shared", "vg": "san", "iscsi": {
        "portal": "10.0.0.5:3260", "portals": ["10.0.1.5:3260"], "target": IQN,
        "chap": chap("node", SECRET, true) } } } })
}

fn stored(env: &Env, name: &str) -> StoragePoolSpec {
    env.cluster
        .get_by_name::<StoragePoolSpec>(name)
        .unwrap()
        .unwrap()
        .spec
}

/// 저장한 iSCSI 칸(JSON — Raft 바이트 꼴)
fn stored_iscsi(env: &Env, name: &str) -> Value {
    serde_json::to_value(stored(env, name).backend).unwrap()["iscsi"].clone()
}

async fn set_feature(env: &Env, on: bool) {
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.status.features.retain(|f| f != ISCSI_CHAP);
    if on {
        n.status.features.push(ISCSI_CHAP.into());
    }
    env.cluster
        .update_status::<NodeSpec>(env.node, &n.status)
        .await
        .unwrap();
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(client: &Client, path: &str) -> Socket {
    let url = format!("{}/api/v1{path}", client.base.replace("http://", "ws://"));
    let mut req = url.into_client_request().unwrap();
    let token = client.token.as_ref().unwrap();
    req.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    tokio_tungstenite::connect_async(req).await.unwrap().0
}

async fn next_text(ws: &mut Socket) -> String {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("no message")
            .unwrap()
            .unwrap();
        if let Message::Text(text) = msg {
            return text.to_string();
        }
    }
}

/// 만든 CHAP 풀: 응답·조회·목록(admin·viewer·operator)·watch·이력·선언형 내보내기에 비밀이 없고, 사용자 이름·포털은 보인다.
/// Raft에는 비밀이 있다.
#[tokio::test]
async fn chap_secrets_are_write_only_everywhere() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let since = admin.get("/vms").await.1["revision"].as_u64().unwrap();
    let mut ws = connect(&admin, &format!("/watch?kinds=storage-pool&since={since}")).await;

    let (status, created) = admin.post("/storage-pools", chap_pool("san")).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_hidden(&created.to_string());
    let iscsi = &created["spec"]["backend"]["iscsi"];
    assert_eq!(
        iscsi,
        &json!({ "portal": "10.0.0.5:3260", "portals": ["10.0.1.5:3260"], "target": IQN,
                 "chap": { "user": "node", "mutual": { "user": "san" } } })
    );
    let PoolBackend::LvmShared { iscsi: Some(t), .. } = stored(&env, "san").backend else {
        panic!("lvm-shared with iscsi")
    };
    let c = t.chap.unwrap();
    assert_eq!(c.secret.expose(), SECRET);
    assert_eq!(c.mutual.unwrap().secret.expose(), MUTUAL);

    let viewer = env.user("viewer1", "viewer").await;
    let operator = env.user("op1", "operator").await;
    for client in [&admin, &viewer, &operator] {
        let (status, got) = client.get("/storage-pools/san").await;
        assert_eq!(status, StatusCode::OK, "{got}");
        assert_hidden(&got.to_string());
        assert_eq!(got["spec"]["backend"]["iscsi"], *iscsi);
        let (status, list) = client.get("/storage-pools").await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_hidden(&list.to_string());
    }

    let event = next_text(&mut ws).await;
    assert!(
        event.contains("storage-pool") && event.contains(IQN),
        "{event}"
    );
    assert_hidden(&event);

    let (status, history) = admin.get("/history/storage-pool/san").await;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert_hidden(&history.to_string());
    let rev = history["items"][0]["revision"].as_u64().unwrap();
    let (status, row) = admin.get(&format!("/history/storage-pool/san/{rev}")).await;
    assert_eq!(status, StatusCode::OK, "{row}");
    assert_hidden(&row.to_string());
    let chap = &row["record"]["spec"]["backend"]["iscsi"]["chap"];
    assert_eq!(chap["secret"]["$secret"], "set", "{row}");
    assert_eq!(chap["mutual"]["secret"]["$secret"], "set", "{row}");
    assert_eq!(chap["user"], "node");

    let (status, exported) = admin.get("/manifests?kinds=StoragePool").await;
    assert_eq!(status, StatusCode::OK, "{exported}");
    assert_hidden(&exported.to_string());
    let doc = &exported["documents"][0];
    assert_eq!(
        doc["spec"]["backend"]["iscsi"]["chap"]["secret"],
        json!({ "secretRef": "StoragePool/san/backend.iscsi.chap.secret" })
    );
    assert_eq!(
        doc["spec"]["backend"]["iscsi"]["chap"]["mutual"]["secret"],
        json!({ "secretRef": "StoragePool/san/backend.iscsi.chap.mutual.secret" })
    );

    // 지우기 이벤트에도 없다.
    assert_eq!(
        admin.delete("/storage-pools/san").await.0,
        StatusCode::NO_CONTENT
    );
    let event = next_text(&mut ws).await;
    assert!(event.contains(IQN), "{event}");
    assert_hidden(&event);
}

/// 칸 검사(400 — 글에 비밀 없음)와 CHAP·포털 없는 풀의 옛 바이트
#[tokio::test]
async fn bad_chap_values_are_rejected_and_old_pools_keep_their_bytes() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let with = |iscsi_extra: Value| {
        let mut p = chap_pool("bad");
        for (k, v) in iscsi_extra.as_object().unwrap() {
            p["spec"]["backend"]["iscsi"][k] = v.clone();
        }
        p
    };
    for (body, why) in [
        (
            with(json!({ "chap": chap("node", "short-S3c", false) })),
            "chap secret",
        ),
        (
            with(json!({ "chap": chap("", SECRET, false) })),
            "chap user",
        ),
        (with(json!({ "chap": { "user": "node" } })), "chap secret"),
        (
            with(json!({ "chap": { "user": "node", "secret": SECRET,
                                   "mutual": { "user": "san", "secret": SECRET } } })),
            "mutual chap secret",
        ),
        (
            with(json!({ "portals": ["10.0.0.5:3260"] })),
            "listed twice",
        ),
        (
            with(json!({ "portals": (1..=8).map(|i| format!("10.0.{i}.9")).collect::<Vec<_>>() })),
            "too many",
        ),
        (
            with(json!({ "chap": { "user": "node", "secret": SECRET, "pw": "x" } })),
            "unknown field",
        ),
    ] {
        let (status, err) = admin.post("/storage-pools", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{why}: {err}");
        assert!(
            err["message"].as_str().unwrap().contains(why),
            "{why}: {err}"
        );
        assert!(
            !err.to_string().contains("short-S3c") && !err.to_string().contains(SECRET),
            "{err}"
        );
    }
    let (status, body) = admin
        .post(
            "/storage-pools",
            json!({ "name": "old", "spec": { "backend": { "kind": "lvm-shared", "vg": "san",
                "iscsi": { "portal": "10.0.0.5", "target": IQN } } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        serde_json::to_string(&stored(&env, "old").backend).unwrap(),
        format!(
            r#"{{"kind":"lvm-shared","vg":"san","iscsi":{{"portal":"10.0.0.5","target":"{IQN}"}}}}"#
        )
    );
}

/// PATCH: CHAP 통째·`null`로 끄기·포털 목록. operator는 403, iSCSI 없는 풀·다른 풀은 400, 응답·이력에 비밀 없음.
#[tokio::test]
async fn patch_replaces_or_clears_chap_and_portals() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let operator = env.user("op1", "operator").await;
    let (status, body) = admin
        .post(
            "/storage-pools",
            json!({ "name": "san", "spec": { "backend": { "kind": "lvm-shared", "vg": "san",
                "iscsi": { "portal": "10.0.0.5", "target": IQN } } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let set = json!({ "iscsi_chap": chap("node", SECRET, true) });
    let (status, err) = operator
        .patch("/storage-pools/san", set.clone(), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{err}");
    assert!(stored_iscsi(&env, "san").get("chap").is_none());

    let (status, got) = admin.patch("/storage-pools/san", set.clone(), None).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_hidden(&got.to_string());
    assert_eq!(
        got["spec"]["backend"]["iscsi"]["chap"],
        json!({ "user": "node", "mutual": { "user": "san" } })
    );
    assert_eq!(stored_iscsi(&env, "san")["chap"]["secret"], SECRET);
    // 같은 값이면 그대로(응답에도 비밀 없음)
    let (status, same) = admin.patch("/storage-pools/san", set, None).await;
    assert_eq!(status, StatusCode::OK, "{same}");
    assert_hidden(&same.to_string());
    assert_eq!(same["revision"], got["revision"]);

    // 통째 바꾸기: 상호 CHAP이 빠진다. 비밀이 빠진 보기를 그대로 보내면 400이다.
    let (status, got) = admin
        .patch(
            "/storage-pools/san",
            json!({ "iscsi_chap": chap("node2", "Other-Chap-S3cret", false) }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        stored_iscsi(&env, "san")["chap"],
        json!({ "user": "node2", "secret": "Other-Chap-S3cret" })
    );
    let (status, err) = admin
        .patch(
            "/storage-pools/san",
            json!({ "iscsi_chap": { "user": "node2" } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");

    // 포털 목록, 그다음 CHAP 끄기
    let (status, got) = admin
        .patch(
            "/storage-pools/san",
            json!({ "iscsi_portals": ["10.0.1.5"] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(stored_iscsi(&env, "san")["portals"], json!(["10.0.1.5"]));
    let (status, got) = admin
        .patch("/storage-pools/san", json!({ "iscsi_chap": null }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        stored_iscsi(&env, "san"),
        json!({ "portal": "10.0.0.5", "portals": ["10.0.1.5"], "target": IQN })
    );
    let (status, got) = admin
        .patch("/storage-pools/san", json!({ "iscsi_portals": [] }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        stored_iscsi(&env, "san"),
        json!({ "portal": "10.0.0.5", "target": IQN })
    );

    // 이력: 표시만(set → changed → cleared)
    let (status, history) = admin.get("/history/storage-pool/san").await;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert_hidden(&history.to_string());
    let mut marks = Vec::new();
    for item in history["items"].as_array().unwrap() {
        let rev = item["revision"].as_u64().unwrap();
        let (_, row) = admin.get(&format!("/history/storage-pool/san/{rev}")).await;
        assert_hidden(&row.to_string());
        if let Some(m) =
            row["record"]["spec"]["backend"]["iscsi"]["chap"]["secret"]["$secret"].as_str()
        {
            marks.push(m.to_string());
        }
    }
    for m in ["set", "changed"] {
        assert!(marks.contains(&m.to_string()), "{m} in {marks:?}");
    }

    // iSCSI가 없는 공유 LVM·다른 풀은 400
    for (name, backend) in [
        ("fc", json!({ "kind": "lvm-shared", "vg": "fc" })),
        ("d", json!({ "kind": "dir", "path": "/srv/d" })),
    ] {
        let (status, body) = admin
            .post(
                "/storage-pools",
                json!({ "name": name, "spec": { "backend": backend } }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (status, err) = admin
            .patch(
                &format!("/storage-pools/{name}"),
                json!({ "iscsi_chap": chap("node", SECRET, false) }),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
        assert!(err["message"].as_str().unwrap().contains("iscsi"), "{err}");
    }
}

/// 섞인 판: 모든 노드가 `iscsi-chap`을 알 때만 새 칸을 받는다(409). 새 칸이 없는 풀은 그대로 된다.
#[tokio::test]
async fn new_iscsi_fields_wait_for_every_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    set_feature(&env, false).await;
    let (status, err) = admin.post("/storage-pools", chap_pool("san")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "cluster_upgrading", "{err}");
    let mut portals_only = chap_pool("san");
    portals_only["spec"]["backend"]["iscsi"]
        .as_object_mut()
        .unwrap()
        .remove("chap");
    let (status, err) = admin.post("/storage-pools", portals_only).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    let (status, body) = admin
        .post(
            "/storage-pools",
            json!({ "name": "old", "spec": { "backend": { "kind": "lvm-shared", "vg": "san",
                "iscsi": { "portal": "10.0.0.5", "target": IQN } } } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for patch in [
        json!({ "iscsi_chap": chap("node", SECRET, false) }),
        json!({ "iscsi_chap": null }),
        json!({ "iscsi_portals": ["10.0.1.5"] }),
    ] {
        let (status, err) = admin.patch("/storage-pools/old", patch, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{err}");
        assert_eq!(err["code"], "cluster_upgrading", "{err}");
    }
    set_feature(&env, true).await;
    let (status, body) = admin.post("/storage-pools", chap_pool("san")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn dry_run(client: &Client, body: Value) -> Value {
    let (status, plan) = client.post("/apply?dry_run=true", body).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    plan
}

fn summary(plan: &Value) -> [u64; 5] {
    let s = &plan["summary"];
    ["create", "update", "delete", "unchanged", "blocked"].map(|k| s[k].as_u64().unwrap())
}

/// 선언형: 내보낸 풀은 비밀 참조로 다시 적용하면 그대로, 포털·사용자가 바뀌면 참조를 채우지 않는다(`secret_target_changed`),
/// 새 비밀은 계획에 보이지 않고 PATCH로 간다, VG는 바꿀 수 없다.
#[tokio::test]
async fn declarative_keeps_chap_secrets_by_reference() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/storage-pools", chap_pool("san")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, exported) = admin.get("/manifests?kinds=StoragePool").await;
    let docs = exported["documents"].clone();
    let plan = dry_run(&admin, json!({ "documents": docs })).await;
    assert_eq!(summary(&plan), [0, 0, 0, 1, 0], "{plan}");

    let mut moved = docs.clone();
    moved[0]["spec"]["backend"]["iscsi"]["chap"]["user"] = json!("node2");
    let plan = dry_run(&admin, json!({ "documents": moved })).await;
    assert_eq!(summary(&plan), [0, 0, 0, 0, 1], "{plan}");
    let codes = plan.to_string();
    assert!(codes.contains("secret_target_changed"), "{plan}");
    let mut moved = docs.clone();
    moved[0]["spec"]["backend"]["iscsi"]["portals"] = json!(["10.0.2.5:3260"]);
    let plan = dry_run(&admin, json!({ "documents": moved })).await;
    assert!(plan.to_string().contains("secret_target_changed"), "{plan}");

    let mut fixed = docs.clone();
    fixed[0]["spec"]["backend"]["vg"] = json!("other");
    let plan = dry_run(&admin, json!({ "documents": fixed })).await;
    assert_eq!(summary(&plan), [0, 0, 0, 0, 1], "{plan}");
    assert!(plan.to_string().contains("immutable"), "{plan}");

    let mut new_secret = docs.clone();
    new_secret[0]["spec"]["backend"]["iscsi"]["chap"]["secret"] = json!("Fresh-Chap-S3cret");
    let body = json!({ "documents": new_secret });
    let plan = dry_run(&admin, body.clone()).await;
    assert_eq!(summary(&plan), [0, 1, 0, 0, 0], "{plan}");
    assert_hidden(&plan.to_string());
    let (status, started) = admin.post("/apply", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let task = admin.wait_task(&started["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_hidden(&task.to_string());
    let iscsi = stored_iscsi(&env, "san");
    assert_eq!(iscsi["chap"]["secret"], "Fresh-Chap-S3cret");
    assert_eq!(iscsi["chap"]["mutual"]["secret"], MUTUAL);
}
