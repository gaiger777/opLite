//! 공유 폴더 API(계획 194 2부) 가운데 풀이 NFS인 것과 권한·할당량·VM에 붙이기. Orbivisor가 만든 CephFS는 `ceph_tasks.rs`가 본다.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::{Client, Env, FakeStorage, mark_pool_ready, vm_request};
use futures_util::StreamExt;
use orbivisor_types::share::ShareSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

struct Shares {
    env: Env,
    storage: Arc<FakeStorage>,
    admin: Client,
}

/// NFS 풀 `nas`가 준비된 노드
async fn start() -> Shares {
    let mut env = Env::start().await;
    let storage = Arc::new(FakeStorage::default());
    env.stop_runner().await;
    env.start_runner_with(storage.clone()).await;
    let admin = env.admin().await;
    let backend = json!({ "kind": "nfs", "server": "nas.lan", "export": "/srv/files" });
    let (status, pool) = admin
        .post(
            "/storage-pools",
            json!({ "name": "nas", "spec": { "backend": backend } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{pool}");
    mark_pool_ready(&env.cluster, env.node, "nas").await;
    Shares {
        env,
        storage,
        admin,
    }
}

fn share(name: &str) -> Value {
    json!({ "name": name, "spec": { "pool": "nas" } })
}

fn vm_with(name: &str, share: &str) -> Value {
    let mut vm = vm_request(name);
    vm["spec"]["shares"] = json!([{ "share": share, "tag": "data" }]);
    vm
}

impl Shares {
    async fn make(&self, body: Value) -> Value {
        let (status, task) = self.admin.post("/shares", body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        self.admin.wait_task(&task).await
    }

    async fn folder(&self, name: &str, kind: &str, quota: Value) -> Value {
        let body = json!({ "name": name, "kind": kind, "parent": null, "quota": quota });
        let (status, folder) = self.admin.post("/folders", body).await;
        assert_eq!(status, StatusCode::CREATED, "{folder}");
        folder["id"].clone()
    }

    async fn grant(&self, user: &str, role: Value, target: Value) {
        let (_, users) = self.admin.get("/users").await;
        let users = users["items"].as_array().unwrap();
        let user = users.iter().find(|u| u["name"] == user).unwrap();
        let body = json!({
            "principal": { "type": "user", "id": user["id"] }, "role": role, "target": target,
        });
        let (status, grant) = self.admin.post("/grants", body).await;
        assert_eq!(status, StatusCode::CREATED, "{grant}");
    }
}

fn code(body: &Value) -> &str {
    body["code"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn an_nfs_share_is_a_folder_without_limits() {
    let s = start().await;
    let task = s.make(share("docs")).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (_, docs) = s.admin.get("/shares/docs").await;
    assert_eq!(docs["status"], json!({ "ready": true }), "{docs}");
    let id = docs["id"].as_str().unwrap().parse().unwrap();
    assert!(s.storage.shares.lock().unwrap().contains(&id));

    // NFS 서버의 제한과 스냅샷은 우리가 다룰 수 없다.
    let mut limited = share("b");
    limited["spec"]["quota_bytes"] = json!(1u64 << 30);
    let (status, body) = s.admin.post("/shares", limited).await;
    assert_eq!((status.as_u16(), code(&body)), (400, "invalid_share"));
    let (status, body) = s
        .admin
        .post("/shares/docs/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!((status.as_u16(), code(&body)), (400, "invalid_share"));

    // 공유 폴더가 있는 풀은 뺄 수 없다.
    let (status, body) = s.admin.delete("/storage-pools/nas").await;
    assert_eq!((status.as_u16(), code(&body)), (409, "pool_in_use"));

    let (status, task) = s.admin.delete("/shares/docs").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = s.admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert!(s.storage.shares.lock().unwrap().is_empty());
    assert_eq!(s.admin.get("/shares/docs").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_failed_share_says_why_and_can_be_tried_again() {
    let s = start().await;
    s.storage.failing_shares.store(true, Ordering::Relaxed);
    let task = s.make(share("docs")).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let (_, docs) = s.admin.get("/shares/docs").await;
    assert_eq!(docs["status"]["ready"], false);
    assert!(
        docs["status"]["error"]
            .as_str()
            .unwrap()
            .contains("no write"),
        "{docs}"
    );
    let (status, body) = s.admin.post("/vms", vm_with("web", "docs")).await;
    assert_eq!((status.as_u16(), code(&body)), (409, "share_not_ready"));

    s.storage.failing_shares.store(false, Ordering::Relaxed);
    let (status, task) = s.admin.patch("/shares/docs", json!({}), None).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    s.admin.wait_task(&task).await;
    let (_, docs) = s.admin.get("/shares/docs").await;
    assert_eq!(docs["status"], json!({ "ready": true }), "{docs}");
}

#[tokio::test]
async fn a_share_in_use_stays() {
    let s = start().await;
    s.make(share("docs")).await;
    let (status, body) = s.admin.post("/vms", vm_with("web", "nope")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, vm) = s.admin.post("/vms", vm_with("web", "docs")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let (status, body) = s.admin.delete("/shares/docs").await;
    assert_eq!((status.as_u16(), code(&body)), (409, "share_in_use"));
    assert!(body.to_string().contains("web"), "{body}");
    // 거절된 지우기는 흔적을 남기지 않는다.
    let (_, docs) = s.admin.get("/shares/docs").await;
    assert_eq!(docs["status"], json!({ "ready": true }), "{docs}");

    // 지우는 중이라고 적힌 폴더는 붙일 수 없다.
    s.make(share("old")).await;
    let old = s.env.cluster.get_by_name::<ShareSpec>("old");
    let old = old.unwrap().unwrap();
    let mut status = old.status.clone();
    status.deleting = true;
    s.env
        .cluster
        .update_status::<ShareSpec>(old.id, &status)
        .await
        .unwrap();
    let (status, body) = s.admin.post("/vms", vm_with("db", "old")).await;
    assert_eq!((status.as_u16(), code(&body)), (409, "share_gone"));
}

/// 붙이려면 VM을 만들 권한과 그 공유 폴더의 `share.use`가 함께 있어야 한다. 볼 수 없는 공유 폴더는 없는 것과 같게 답한다.
#[tokio::test]
async fn attaching_needs_share_use() {
    let s = start().await;
    let folder = s.folder("files", "storage", Value::Null).await;
    let mut body = share("docs");
    body["spec"]["folder"] = folder.clone();
    s.make(body).await;
    let vms = s.folder("team", "vm", Value::Null).await;
    let kim = s.env.user("kim", "viewer").await;
    let mut request = vm_with("web", "docs");
    request["spec"]["folder"] = vms.clone();
    let built_in = |role: &str| json!({ "type": "builtin", "role": role });
    let at = |id: &Value| json!({ "type": "folder", "id": id });
    s.grant("kim", built_in("operator"), at(&vms)).await;

    let (status, body) = kim.post("/vms", request.clone()).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "forbidden"),
        "{body}"
    );
    assert!(body.to_string().contains("share.use"), "{body}");
    let (status, _) = kim.delete("/shares/docs").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, role) = s
        .admin
        .post(
            "/access-roles",
            json!({ "name": "sharer", "privileges": ["share.use"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let sharer = json!({ "type": "custom", "id": role["id"] });
    s.grant("kim", sharer, at(&folder)).await;
    let (status, vm) = kim.post("/vms", request).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
}

/// 디스크 할당량이 있는 폴더에서는 제한 없는 공유 폴더로 할당량을 넘을 수 없다.
#[tokio::test]
async fn a_folder_with_a_disk_quota_needs_limited_shares() {
    let s = start().await;
    let folder = s
        .folder("small", "storage", json!({ "disk_bytes": 1u64 << 30 }))
        .await;
    let mut body = share("docs");
    body["spec"]["folder"] = folder.clone();
    let (status, answer) = s.admin.post("/shares", body).await;
    assert_eq!(
        (status.as_u16(), code(&answer)),
        (409, "share_limit_required"),
        "{answer}"
    );
    s.make(share("docs")).await;
    let (_, moved) = s
        .admin
        .post(
            &format!("/folders/{}/members", folder.as_str().unwrap()),
            json!({ "items": [{ "kind": "shared-folder", "key": "docs" }] }),
        )
        .await;
    assert_eq!(moved["items"][0]["ok"], false, "{moved}");
    assert!(
        moved.to_string().contains("share_limit_required"),
        "{moved}"
    );

    // 제한 없는 공유 폴더가 든 폴더에 나중에 할당량을 걸거나, 할당량이 있는 폴더 아래로 옮길 수도 없다.
    let team = s.folder("team", "storage", Value::Null).await;
    let mut body = share("raw");
    body["spec"]["folder"] = team.clone();
    s.make(body).await;
    let team = format!("/folders/{}", team.as_str().unwrap());
    for change in [
        json!({ "quota": { "disk_bytes": 1u64 << 30 } }),
        json!({ "parent": folder }),
    ] {
        let (status, body) = s.admin.patch(&team, change.clone(), None).await;
        assert_eq!(
            (status.as_u16(), code(&body)),
            (409, "share_limit_required"),
            "{change}: {body}"
        );
    }
}

/// 파일 시스템 안의 경로는 watch에도 나오지 않는다.
#[tokio::test]
async fn watch_hides_the_path() {
    let s = start().await;
    let (_, list) = s.admin.get("/shares").await;
    let since = list["revision"].as_u64().unwrap();
    s.make(share("docs")).await;
    let docs = s.env.cluster.get_by_name::<ShareSpec>("docs");
    let docs = docs.unwrap().unwrap();
    let mut status = docs.status.clone();
    status.path = Some("/volumes/orbivisor/secret-place".into());
    status.used_bytes = Some(42);
    s.env
        .cluster
        .update_status::<ShareSpec>(docs.id, &status)
        .await
        .unwrap();
    let base = s.admin.base.replace("http://", "ws://");
    let url = format!("{base}/api/v1/watch?kinds=shared-folder&since={since}");
    let mut req = url.into_client_request().unwrap();
    let token = format!("Bearer {}", s.admin.token.as_ref().unwrap());
    req.headers_mut()
        .insert("authorization", token.parse().unwrap());
    let mut ws = tokio_tungstenite::connect_async(req).await.unwrap().0;
    loop {
        let next = tokio::time::timeout(common::WAIT, ws.next()).await;
        let Message::Text(text) = next.expect("no event").unwrap().unwrap() else {
            continue;
        };
        assert!(!text.contains("secret-place"), "{text}");
        if text.contains("\"used_bytes\":42") {
            return;
        }
    }
}

#[tokio::test]
async fn an_old_node_keeps_shared_folders_off() {
    let s = start().await;
    s.env
        .without_feature(orbivisor_types::node::SHARED_FOLDERS)
        .await;
    let (status, body) = s.admin.post("/shares", share("docs")).await;
    assert_eq!((status.as_u16(), code(&body)), (409, "cluster_upgrading"));
}

/// 복제본도 그 폴더를 읽고 쓰므로 `share.use`가 있어야 한다. 폴더가 이 클러스터에 있으므로 다른 클러스터로는 옮기지 못한다.
#[tokio::test]
async fn copies_need_share_use_and_the_vm_stays_in_its_cluster() {
    let s = start().await;
    let folder = s.folder("files", "storage", Value::Null).await;
    let mut body = share("docs");
    body["spec"]["folder"] = folder.clone();
    s.make(body).await;
    let vms = s.folder("team", "vm", Value::Null).await;
    let mut request = vm_with("web", "docs");
    request["spec"]["folder"] = vms.clone();
    let (status, vm) = s.admin.post("/vms", request).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let kim = s.env.user("kim", "viewer").await;
    let at = |id: &Value| json!({ "type": "folder", "id": id });
    let operator = json!({ "type": "builtin", "role": "operator" });
    s.grant("kim", operator.clone(), at(&vms)).await;
    let clone = json!({ "name": "web-2", "folder": vms });
    let (status, body) = kim.post("/vms/web/clone", clone.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.to_string().contains("share.use"), "{body}");
    s.grant("kim", operator, at(&folder)).await;
    let (status, body) = kim.post("/vms/web/clone", clone).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");

    for path in ["fleet-migrate", "fleet-move"] {
        let (status, body) = s
            .admin
            .post(
                &format!("/vms/web/{path}"),
                json!({ "remote": "seoul", "pools": {}, "networks": {} }),
            )
            .await;
        assert_eq!(
            (status.as_u16(), code(&body)),
            (409, "share_attached"),
            "{path}: {body}"
        );
    }
}

/// 선언형(`SharedFolder`): 만들고, 다시 적용하면 그대로이고, 풀은 바꾸지 못하며, 내보내면 같은 문서가 나온다.
#[tokio::test]
async fn shared_folders_are_declared() {
    let s = start().await;
    let doc = |pool: &str| {
        json!({ "documents": [{
            "apiVersion": "orbivisor.io/v1", "kind": "SharedFolder",
            "metadata": { "name": "docs" }, "spec": { "pool": pool },
        }]})
    };
    let (status, started) = s.admin.post("/apply", doc("nas")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let task = s.admin.wait_task(&started["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (_, docs) = s.admin.get("/shares/docs").await;
    assert_eq!(docs["status"]["ready"], true, "{docs}");
    let plan =
        async |body: Value| s.admin.post("/apply?dry_run=true", body).await.1["summary"].clone();
    let same = plan(doc("nas")).await;
    assert_eq!(
        (&same["unchanged"], &same["blocked"]),
        (&json!(1), &json!(0)),
        "{same}"
    );
    let other = plan(doc("other")).await;
    assert_eq!(other["blocked"], 1, "{other}");
    let (status, list) = s.admin.get("/manifests?kinds=SharedFolder").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(list.to_string().contains("\"pool\":\"nas\""), "{list}");

    // 폴더는 다른 종류처럼 이름으로 오간다. 0.1.61까지 내보낸 `spec.folder`의 id도 받는다.
    let folder = s.folder("team", "storage", Value::Null).await;
    let mut inside = doc("nas");
    inside["documents"][0]["metadata"] = json!({ "name": "plans", "folder": "/team" });
    let (status, started) = s.admin.post("/apply", inside.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let task = s.admin.wait_task(&started["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (_, plans) = s.admin.get("/shares/plans").await;
    assert_eq!(plans["spec"]["folder"], folder, "{plans}");
    let (_, list) = s.admin.get("/manifests?kinds=SharedFolder").await;
    let text = list.to_string();
    assert!(text.contains("\"folder\":\"/team\""), "{text}");
    assert!(!text.contains(folder.as_str().unwrap()), "{text}");
    let mut old = doc("nas");
    old["documents"][0]["metadata"] = json!({ "name": "plans" });
    old["documents"][0]["spec"]["folder"] = folder;
    for body in [inside, old] {
        let same = plan(body).await;
        assert_eq!(same["unchanged"], 1, "{same}");
    }

    // 지운 공유 폴더를 이력에서 되살리면 파일과 스냅샷 없이 돌아온다고 알린다.
    let id = docs["id"].as_str().unwrap();
    let (_, rows) = s.admin.get("/history/shared-folder/docs").await;
    let revision = rows["items"][0]["revision"].clone();
    let (status, task) = s.admin.delete("/shares/docs").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = s.admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let path = format!("/history/shared-folder/{id}/restore");
    let body = json!({ "revision": revision, "dry_run": true });
    let (status, plan) = s.admin.post(&path, body).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert!(plan.to_string().contains("files_not_restored"), "{plan}");
}

/// 울타리 토큰(Kubernetes)은 자기 레이블이 있는 공유 폴더만 붙인다.
#[tokio::test]
async fn a_fenced_token_attaches_only_folders_inside_its_fence() {
    let s = start().await;
    let fence = json!({ "k8s.orbivisor.io/cluster": "x" });
    s.make(share("docs")).await;
    let mut inside = share("mine");
    inside["labels"] = fence.clone();
    s.make(inside).await;
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 86_400;
    let scope = json!({
        "privileges": ["system.read", "vm.create", "vm.config", "share.use"],
        "targets": [{ "type": "root" }], "fence": fence,
    });
    let token = json!({ "name": "fenced", "expires_at": expires, "scope": scope });
    let (status, token) = s.admin.post("/tokens", token).await;
    assert_eq!(status, StatusCode::CREATED, "{token}");
    let fenced = Client {
        base: s.env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(token["secret"].as_str().unwrap().into()),
    };
    let (status, body) = fenced.post("/vms", vm_with("web", "docs")).await;
    assert_eq!(
        (status.as_u16(), code(&body)),
        (403, "fence_violation"),
        "{body}"
    );
    let (status, body) = fenced.post("/vms", vm_with("web", "mine")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
