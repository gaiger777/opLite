//! 공개 백업 API(계획 113 §5·§6): 실행 중인 VM(가짜 하이퍼바이저의 fleecing NBD — qemu 없이)의 읽기 세션을 열어 정보·구역·
//! Range 읽기를 보고, commit으로 체크포인트를 남기고, 다음 세션이 그 체크포인트로 증분(바뀐 구역)이 되는지, 없어진 체크포인트는
//! 전체가 되는지, abort·리스 만료·틀린 티켓·다른 노드를 본다. 복원 세션은 가짜 저장 장치의 쓰기 대상에 쓰고 내용을 본다.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_driver::{tpm_state_path, uefi_vars_path};
use orbivisor_types::backup_api::{TICKET_HEADER, checkpoint_name, parse_checkpoint};
use orbivisor_types::node::{BACKUP_API, DR_REPLICATION};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, VolumeSpec};
use orbivisor_types::task::TaskSpec;
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const MIB: usize = 1 << 20;

async fn create_pool(env: &Env, name: &str) {
    let path = env.dir.path().join(name);
    std::fs::create_dir_all(&path).unwrap();
    create_pool_on(env, name, PoolBackend::Dir { path }).await;
}

async fn create_pool_on(env: &Env, name: &str, backend: PoolBackend) {
    let pool = Resource::new(
        name,
        StoragePoolSpec {
            shared: matches!(backend, PoolBackend::Rbd { .. }),
            backend,
            nodes: vec![],
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    env.pool_ready(name).await;
}

fn succeeded(task: &Value) {
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

async fn volume(admin: &Client, name: &str, size: usize) -> Uuid {
    let (status, task) = admin
        .post(
            "/volumes",
            json!({"name": name, "spec": {"pool": "local", "size_bytes": size as u64, "format": "qcow2"}}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    task["spec"]["target"].as_str().unwrap().parse().unwrap()
}

/// 가짜 저장 장치로 Task를 돌리고, 실행 중인 VM `web`(디스크 둘)을 둔다.
async fn setup() -> (Env, Client, Arc<FakeStorage>, Uuid) {
    let mut env = Env::start().await;
    env.stop_runner().await;
    let storage = Arc::new(FakeStorage::default());
    env.start_runner_with(storage.clone()).await;
    let admin = env.admin().await;
    create_pool(&env, "local").await;
    volume(&admin, "root", 2 * MIB).await;
    volume(&admin, "data", MIB).await;
    let mut req = vm_request("web");
    req["spec"]["disks"] = json!([
        { "volume": "root", "bus": "virtio-blk" },
        { "volume": "data", "bus": "virtio-blk" }
    ]);
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let vm: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
    succeeded(&admin.act("web", "start").await);
    (env, admin, storage, vm)
}

fn image(seed: u8, len: usize) -> Vec<u8> {
    let mut v = vec![0u8; len];
    // 앞 64 KiB만 데이터 — 나머지는 0
    for (i, b) in v.iter_mut().take(64 << 10).enumerate() {
        *b = seed.wrapping_add(i as u8) | 1;
    }
    v
}

/// 데이터 평면 요청(티켓 헤더)
fn data(env: &Env, method: reqwest::Method, path: &str, ticket: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .request(method, format!("{}/api/v1/backup-data/{path}", env.base))
        .header(TICKET_HEADER, ticket)
}

async fn json_of(r: reqwest::RequestBuilder) -> (StatusCode, Value) {
    let resp = r.send().await.unwrap();
    let status = resp.status();
    let text = resp.text().await.unwrap();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

/// 세션이 `state`가 될 때까지(제어 평면)
async fn wait_state(admin: &Client, id: &str, state: &str) -> Value {
    let mut last = Value::Null;
    for _ in 0..200 {
        let (status, s) = admin.get(&format!("/backup-sessions/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{s}");
        if s["state"] == state {
            return s;
        }
        last = s;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("session {id} never became {state}: {last}");
}

async fn open(admin: &Client, body: Value) -> (String, String) {
    let (status, opened) = admin.post("/vms/web/backup-sessions", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{opened}");
    assert!(opened["data_url"].as_str().unwrap().ends_with(&format!(
        "/api/v1/backup-data/{}",
        opened["id"].as_str().unwrap()
    )));
    (
        opened["id"].as_str().unwrap().to_string(),
        opened["ticket"].as_str().unwrap().to_string(),
    )
}

#[tokio::test]
async fn full_then_incremental_backup_session() {
    let (env, admin, _, vm) = setup().await;
    let disks = vec![image(7, 2 * MIB), image(9, MIB)];
    env.hv.set_fleece_images(vm, disks.clone());

    // 전체
    let (id, ticket) = open(&admin, json!({})).await;
    wait_state(&admin, &id, "ready").await;
    let (status, info) = json_of(data(&env, reqwest::Method::GET, &id, &ticket)).await;
    assert_eq!(status, StatusCode::OK, "{info}");
    assert_eq!(info["mode"], "read");
    assert_eq!(info["incremental"], false);
    assert_eq!(info["checkpoint"], id.as_str());
    assert_eq!(info["consistency"], "crash");
    assert_eq!(info["disks"][0]["volume"], "root");
    assert_eq!(info["disks"][0]["size"], 2 * MIB);
    assert_eq!(info["disks"][1]["size"], MIB);
    assert!(info["expires_in_s"].as_u64().unwrap() > 590);
    // 자료 경로는 로그인 없이 열리므로(표로만 인증) 틀린 표에는 모두 없는 세션으로 답한다.
    let (get, post) = (reqwest::Method::GET, reqwest::Method::POST);
    for (method, path) in [
        (get.clone(), ""),
        (post.clone(), "/keepalive"),
        (get.clone(), "/disks/0/extents?kind=allocated"),
        (get.clone(), "/disks/0/hashes"),
        (get.clone(), "/disks/0"),
        (get, "/firmware/uefi-vars"),
        (post, "/finish"),
    ] {
        let r =
            data(&env, method, &format!("{id}{path}"), "wrong").json(&json!({ "commit": false }));
        let (status, e) = json_of(r).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {e}");
        assert_eq!(e["code"], "session_not_found", "{path}");
    }
    // 바뀐 구역은 증분에만
    let (status, e) = json_of(data(
        &env,
        reqwest::Method::GET,
        &format!("{id}/disks/0/extents?kind=changed"),
        &ticket,
    ))
    .await;
    assert_eq!(
        (status, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("not_incremental")),
        "{e}"
    );
    // Range 읽기 = 이미지 그대로
    let resp = data(
        &env,
        reqwest::Method::GET,
        &format!("{id}/disks/0"),
        &ticket,
    )
    .header("range", "bytes=1000-70999")
    .send()
    .await
    .unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        resp.headers()["content-range"],
        format!("bytes 1000-70999/{}", 2 * MIB)
    );
    assert_eq!(resp.bytes().await.unwrap().as_ref(), &disks[0][1000..71000]);
    // Range 없으면 416, 디스크 밖이면 416, 너무 크면 400
    let resp = data(
        &env,
        reqwest::Method::GET,
        &format!("{id}/disks/1"),
        &ticket,
    )
    .send()
    .await
    .unwrap();
    assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    let resp = data(
        &env,
        reqwest::Method::GET,
        &format!("{id}/disks/1"),
        &ticket,
    )
    .header("range", format!("bytes={}-", MIB))
    .send()
    .await
    .unwrap();
    assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    // 틀린 티켓·없는 디스크
    let (status, _) = json_of(data(&env, reqwest::Method::GET, &id, "nope")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = json_of(data(
        &env,
        reqwest::Method::GET,
        &format!("{id}/disks/5/extents?kind=allocated"),
        &ticket,
    ))
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // 읽기 세션에 쓰기는 409
    let resp = data(
        &env,
        reqwest::Method::PUT,
        &format!("{id}/disks/0"),
        &ticket,
    )
    .header("content-range", "bytes 0-3/*")
    .body(vec![1, 2, 3, 4])
    .send()
    .await
    .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    // commit → 체크포인트
    let (status, _) = json_of(
        data(
            &env,
            reqwest::Method::POST,
            &format!("{id}/finish"),
            &ticket,
        )
        .json(&json!({"commit": true})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let done = wait_state(&admin, &id, "committed").await;
    assert_eq!(done["checkpoint"], id.as_str());
    let ext = checkpoint_name(None, id.parse().unwrap());
    let calls = env.hv.fleece_calls();
    assert_eq!(calls.last().unwrap().2, Some(true), "{calls:?}");
    assert_eq!(calls.last().unwrap().1.bitmap, ext);
    assert_eq!(calls.last().unwrap().1.parent, None);
    // 끝난 세션의 데이터 평면은 409
    let (status, e) = json_of(data(&env, reqwest::Method::GET, &id, &ticket)).await;
    assert_eq!(
        (status, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("session_closed")),
        "{e}"
    );

    // 증분: 앞 체크포인트에서
    env.hv
        .set_fleece_dirty(vm, vec![vec![(0, 65536), (1 << 20, 65536)], vec![]]);
    let (id2, ticket2) = open(&admin, json!({ "since": id })).await;
    wait_state(&admin, &id2, "ready").await;
    let (_, info) = json_of(data(&env, reqwest::Method::GET, &id2, &ticket2)).await;
    assert_eq!(info["incremental"], true, "{info}");
    assert_eq!(info["since"], id.as_str());
    let (status, page) = json_of(data(
        &env,
        reqwest::Method::GET,
        &format!("{id2}/disks/0/extents?kind=changed"),
        &ticket2,
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(
        page["extents"],
        json!([{ "offset": 0, "length": 65536 }, { "offset": 1 << 20, "length": 65536 }])
    );
    assert!(page.get("next").is_none());
    // 한 쪽 길이를 줄이면 next
    let (_, page) = json_of(data(
        &env,
        reqwest::Method::GET,
        &format!("{id2}/disks/0/extents?kind=changed&offset=0&length=1048576"),
        &ticket2,
    ))
    .await;
    assert_eq!(page["extents"], json!([{ "offset": 0, "length": 65536 }]));
    assert_eq!(page["next"], 1 << 20);
    let (status, _) = json_of(
        data(
            &env,
            reqwest::Method::POST,
            &format!("{id2}/finish"),
            &ticket2,
        )
        .json(&json!({"commit": true})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    wait_state(&admin, &id2, "committed").await;
    let last = env.hv.fleece_calls().last().unwrap().1.clone();
    assert_eq!(last.parent, Some(ext));

    // 옛 체크포인트(id)는 commit이 지웠다 → 전체 + 까닭
    let (id3, ticket3) = open(&admin, json!({ "since": id })).await;
    wait_state(&admin, &id3, "ready").await;
    let (_, info) = json_of(data(&env, reqwest::Method::GET, &id3, &ticket3)).await;
    assert_eq!(info["incremental"], false, "{info}");
    assert!(
        info["full_reason"].as_str().unwrap().contains("is gone"),
        "{info}"
    );
    // 제어 평면 abort → 체크포인트 없이
    let (status, _) = admin.delete(&format!("/backup-sessions/{id3}")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let s = wait_state(&admin, &id3, "aborted").await;
    assert!(s.get("checkpoint").is_none(), "{s}");
    assert_eq!(env.hv.fleece_calls().last().unwrap().2, Some(false));
    // 목록: 새것부터, 세 개
    let (_, list) = admin.get("/backup-sessions").await;
    let ids: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [id3.as_str(), id2.as_str(), id.as_str()]);
}

#[tokio::test]
async fn leases_expire_and_others_cannot_see_sessions() {
    let (env, admin, _, _) = setup().await;
    let (status, e) = admin
        .post("/vms/web/backup-sessions", json!({ "lease_s": 5 }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{e}");
    let (id, ticket) = open(&admin, json!({ "lease_s": 60 })).await;
    wait_state(&admin, &id, "ready").await;
    // keepalive
    let (status, _) = json_of(data(
        &env,
        reqwest::Method::POST,
        &format!("{id}/keepalive"),
        &ticket,
    ))
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    // 다른 사용자는 남의 세션을 보지 못한다(404)
    let other = env.user("op", "operator").await;
    let (status, _) = other.get(&format!("/backup-sessions/{id}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, list) = other.get("/backup-sessions").await;
    assert_eq!(list, json!([]));
    // 리스 만료: 마지막 사용을 과거로(등록부의 세션을 직접)
    let s = env.state.backup_api.get(id.parse().unwrap()).unwrap();
    s.backdate(Duration::from_secs(61));
    let done = wait_state(&admin, &id, "failed").await;
    assert!(
        done["error"].as_str().unwrap().contains("lease expired"),
        "{done}"
    );
    assert!(env.state.backup_api.is_empty());
}

#[tokio::test]
async fn data_requests_on_another_node_are_redirected() {
    let (env, admin, _, _) = setup().await;
    let (id, ticket) = open(&admin, json!({})).await;
    wait_state(&admin, &id, "ready").await;
    // 세션 Task를 다른 노드의 것으로 바꿔 쓴다(등록부에서 빼면 이 노드는 세션 노드가 아니다)
    let other = Uuid::now_v7();
    let mut t = env
        .cluster
        .get::<TaskSpec>(id.parse().unwrap())
        .unwrap()
        .unwrap();
    let s = env.state.backup_api.get(t.id).unwrap();
    env.state.backup_api.remove(t.id);
    t.spec.node = other;
    env.cluster
        .update_spec(t.id, Some(t.revision), t.labels.clone(), &t.spec)
        .await
        .unwrap();
    let (status, e) = json_of(data(&env, reqwest::Method::GET, &id, &ticket)).await;
    assert_eq!(status, StatusCode::MISDIRECTED_REQUEST, "{e}");
    assert_eq!(e["code"], "wrong_node");
    // 되돌리고 닫는다
    env.state.backup_api.insert(s);
    let (status, _) = admin.delete(&format!("/backup-sessions/{id}")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn restore_session_writes_a_stopped_volume() {
    let (env, admin, storage, _) = setup().await;
    // 켜진 VM의 볼륨에는 열 수 없다
    let (status, e) = admin
        .post("/volumes/root/restore-sessions", json!({}))
        .await;
    assert_eq!(
        (status, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("volume_in_use")),
        "{e}"
    );
    let vol = volume(&admin, "spare", MIB).await;
    storage.seed(vol, vec![0xaa; MIB]);
    storage.enable_sources();
    let (status, opened) = admin
        .post("/volumes/spare/restore-sessions", json!({}))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{opened}");
    let id = opened["id"].as_str().unwrap().to_string();
    let ticket = opened["ticket"].as_str().unwrap().to_string();
    wait_state(&admin, &id, "ready").await;
    let (_, info) = json_of(data(&env, reqwest::Method::GET, &id, &ticket)).await;
    assert_eq!(info["mode"], "write");
    for path in ["disks/0/hashes", "firmware/tpm"] {
        let (status, e) = get(&env, &format!("{id}/{path}"), &ticket).await;
        assert_eq!(
            (status, e["code"].as_str()),
            (StatusCode::CONFLICT, Some("write_only_session")),
            "{e}"
        );
    }
    assert_eq!(info["disks"][0]["volume_id"], vol.to_string());
    // 쓰기·0 쓰기
    let resp = data(
        &env,
        reqwest::Method::PUT,
        &format!("{id}/disks/0"),
        &ticket,
    )
    .header("content-range", "bytes 4096-4099/*")
    .body(vec![1, 2, 3, 4])
    .send()
    .await
    .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::NO_CONTENT,
        "{:?}",
        resp.text().await
    );
    let (status, _) = json_of(
        data(
            &env,
            reqwest::Method::POST,
            &format!("{id}/disks/0/zero"),
            &ticket,
        )
        .json(&json!({ "offset": 0, "length": 4096 })),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    // 길이가 맞지 않는 본문은 400, 읽기는 409
    let resp = data(
        &env,
        reqwest::Method::PUT,
        &format!("{id}/disks/0"),
        &ticket,
    )
    .header("content-range", "bytes 0-9/*")
    .body(vec![1, 2, 3])
    .send()
    .await
    .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let resp = data(
        &env,
        reqwest::Method::GET,
        &format!("{id}/disks/0"),
        &ticket,
    )
    .header("range", "bytes=0-9")
    .send()
    .await
    .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let (status, _) = json_of(
        data(
            &env,
            reqwest::Method::POST,
            &format!("{id}/finish"),
            &ticket,
        )
        .json(&json!({"commit": true})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    wait_state(&admin, &id, "committed").await;
    let got = storage.contents(vol).unwrap();
    assert!(got[..4096].iter().all(|b| *b == 0));
    assert_eq!(&got[4096..4100], &[1, 2, 3, 4]);
    assert!(got[4100..].iter().all(|b| *b == 0xaa));
    let v = env.cluster.get::<VolumeSpec>(vol).unwrap().unwrap();
    assert_eq!(v.name, "spare");
}

#[tokio::test]
async fn sessions_need_the_feature_on_every_node() {
    let (env, admin, _, _) = setup().await;
    env.without_feature(BACKUP_API).await;
    let (status, e) = admin.post("/vms/web/backup-sessions", json!({})).await;
    assert_eq!(
        (status, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("cluster_upgrading")),
        "{e}"
    );
}

/// 디스크 0에 남은 바깥 체크포인트의 이름
async fn checkpoints(env: &Env, vm: Uuid) -> Vec<String> {
    use orbivisor_driver::Hypervisor;
    let disks = env.hv.backup_bitmaps(vm).await.unwrap();
    disks[0]
        .bitmaps
        .iter()
        .map(|b| b.name.clone())
        .filter(|n| parse_checkpoint(n).is_some())
        .collect()
}

/// 세션을 열어 곧바로 commit한다. 답은 (세션 id, 증분이었는지).
async fn back_up(env: &Env, admin: &Client, body: Value) -> (String, bool) {
    let (id, ticket) = open(admin, body).await;
    wait_state(admin, &id, "ready").await;
    let (_, info) = json_of(data(env, reqwest::Method::GET, &id, &ticket)).await;
    let (status, _) = json_of(
        data(env, reqwest::Method::POST, &format!("{id}/finish"), &ticket)
            .json(&json!({"commit": true})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    wait_state(admin, &id, "committed").await;
    (id, info["incremental"].as_bool().unwrap())
}

/// 계획 196: 체크포인트는 사슬마다 하나라 백업 제품과 복제가 서로의 증분을 끊지 않는다.
#[tokio::test]
async fn chains_do_not_touch_each_other() {
    let (env, admin, _, vm) = setup().await;
    let (a, _) = back_up(&env, &admin, json!({})).await;
    let (b, _) = back_up(&env, &admin, json!({ "chain": "dr" })).await;
    let (a2, inc) = back_up(&env, &admin, json!({ "since": a })).await;
    assert!(inc);
    let (b2, inc) = back_up(&env, &admin, json!({ "since": b, "chain": "dr" })).await;
    assert!(inc);
    // 남의 사슬의 체크포인트로는 증분하지 않는다.
    let (_, inc) = back_up(&env, &admin, json!({ "since": b2, "chain": "other" })).await;
    assert!(!inc);
    let left = checkpoints(&env, vm).await;
    assert!(left.contains(&checkpoint_name(None, a2.parse().unwrap())));
    assert!(left.contains(&checkpoint_name(Some("dr"), b2.parse().unwrap())));
    assert_eq!(left.len(), 3, "{left:?}");
    let (_, s) = admin.get(&format!("/backup-sessions/{b2}")).await;
    assert_eq!(s["chain"], "dr");
}

/// 전체 백업을 거듭해도 사슬에는 마지막 체크포인트 하나만 남는다(앞에서는 비트맵이 쌓였다).
#[tokio::test]
async fn repeated_full_sessions_leave_one_checkpoint() {
    let (env, admin, _, vm) = setup().await;
    let mut last = String::new();
    for _ in 0..3 {
        last = back_up(&env, &admin, json!({})).await.0;
    }
    assert_eq!(
        checkpoints(&env, vm).await,
        [checkpoint_name(None, last.parse().unwrap())]
    );
}

#[tokio::test]
async fn a_fifth_chain_is_refused() {
    let (env, admin, _, vm) = setup().await;
    for chain in ["a", "b", "c", "d"] {
        back_up(&env, &admin, json!({ "chain": chain })).await;
    }
    let (id, _) = open(&admin, json!({ "chain": "e" })).await;
    let s = wait_state(&admin, &id, "failed").await;
    let error = s["error"].as_str().unwrap();
    assert!(
        error.contains("already has 4 backup chains (a, b, c, d)"),
        "{error}"
    );
    // 있는 사슬은 계속된다.
    back_up(&env, &admin, json!({ "chain": "d" })).await;
    assert_eq!(checkpoints(&env, vm).await.len(), 4);
}

#[tokio::test]
async fn a_named_chain_needs_every_node() {
    let (env, admin, _, _) = setup().await;
    let (status, e) = admin
        .post("/vms/web/backup-sessions", json!({ "chain": "A b" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{e}");
    env.without_feature(DR_REPLICATION).await;
    for body in [json!({ "chain": "dr" }), json!({ "firmware": true })] {
        let (status, e) = admin.post("/vms/web/backup-sessions", body).await;
        assert_eq!(
            (status, e["code"].as_str()),
            (StatusCode::CONFLICT, Some("cluster_upgrading")),
            "{e}"
        );
    }
    back_up(&env, &admin, json!({})).await;
}

// ---------------------------------------------------------------------------------------------------------------
// RBD 스냅샷에서 읽는 세션(계획 196)
// ---------------------------------------------------------------------------------------------------------------

const KIB: usize = 1 << 10;
const DAY: Duration = Duration::from_secs(24 * 3600);

/// 디스크 둘(2 MiB, 1 MiB)이 Ceph 풀에 있는 실행 중인 VM `web`. 남은 태그는 `sweep`마다 치운다. 답의 끝은 두 볼륨의 id다.
async fn setup_rbd(sweep: Duration) -> (Env, Client, Arc<FakeStorage>, Uuid, [Uuid; 2]) {
    let mut env = Env::start().await;
    env.stop_runner().await;
    let storage = Arc::new(FakeStorage::default());
    storage.enable_sources();
    env.start_runner_config(storage.clone(), |c| c.tag_sweep = sweep)
        .await;
    let admin = env.admin().await;
    let backend = PoolBackend::Rbd {
        pool: "vms".into(),
        namespace: None,
        user: None,
        conf: None,
    };
    create_pool_on(&env, "ceph", backend).await;
    env.pool_ready("ceph").await;
    create_pool(&env, "local").await;
    let mut ids = [Uuid::nil(); 2];
    for (i, (name, size)) in [("root", 2 * MIB), ("data", MIB)].into_iter().enumerate() {
        ids[i] = raw_volume(&admin, &storage, name, size, i as u8 + 1).await;
    }
    let mut req = vm_request("web");
    req["spec"]["disks"] = json!([
        { "volume": "root", "bus": "virtio-blk" },
        { "volume": "data", "bus": "virtio-blk" }
    ]);
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let vm: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
    power_on(&env, &admin).await;
    let cluster = env.cluster.clone();
    let taking = storage.clone();
    env.hv.on_snapshot(move |vm, tag| {
        let vm = cluster
            .get::<orbivisor_types::vm::VmSpec>(vm)
            .unwrap()
            .unwrap();
        for d in &vm.spec.disks {
            let v = cluster.get_by_name::<VolumeSpec>(&d.volume).unwrap();
            taking.take_tag(v.unwrap().id, tag);
        }
    });
    (env, admin, storage, vm, ids)
}

/// VM `web`를 켠다. macOS의 reconciler는 RBD 디스크의 VM을 켜지 않으므로 켜는 동안만 풀을 Dir로 둔다.
async fn power_on(env: &Env, admin: &Client) {
    let pool = |backend: PoolBackend| async {
        let p = env.cluster.get_by_name::<StoragePoolSpec>("ceph").unwrap();
        let p = p.unwrap();
        let spec = StoragePoolSpec {
            backend,
            ..p.spec.clone()
        };
        env.cluster
            .update_spec(p.id, Some(p.revision), p.labels.clone(), &spec)
            .await
            .unwrap();
        p.spec.backend
    };
    let path = env.dir.path().join("local");
    let rbd = pool(PoolBackend::Dir { path }).await;
    succeeded(&admin.act("web", "start").await);
    pool(rbd).await;
}

async fn raw_volume(
    admin: &Client,
    storage: &FakeStorage,
    name: &str,
    size: usize,
    seed: u8,
) -> Uuid {
    let (status, task) = admin
        .post(
            "/volumes",
            json!({"name": name, "spec": {"pool": "ceph", "size_bytes": size as u64, "format": "raw"}}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    let id = task["spec"]["target"].as_str().unwrap().parse().unwrap();
    storage.seed(id, image(seed, size));
    id
}

/// 준비된 세션의 디스크 `disk`에서 바뀐 구역들
async fn changed(env: &Env, id: &str, ticket: &str, disk: usize) -> Value {
    let path = format!("{id}/disks/{disk}/extents?kind=changed");
    let (status, page) = json_of(data(env, reqwest::Method::GET, &path, ticket)).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    page["extents"].clone()
}

async fn info_of(env: &Env, id: &str, ticket: &str) -> Value {
    json_of(data(env, reqwest::Method::GET, id, ticket)).await.1
}

async fn finish(env: &Env, admin: &Client, id: &str, ticket: &str, commit: bool) {
    let path = format!("{id}/finish");
    let r = data(env, reqwest::Method::POST, &path, ticket).json(&json!({ "commit": commit }));
    assert_eq!(json_of(r).await.0, StatusCode::ACCEPTED);
    wait_state(admin, id, if commit { "committed" } else { "aborted" }).await;
}

fn extent(offset: usize, length: usize) -> Value {
    json!({ "offset": offset, "length": length })
}

fn checkpoint(id: &str) -> String {
    checkpoint_name(None, id.parse().unwrap())
}

/// 체크포인트는 VM을 껐다 켜도, 꺼져 있어도 남는다. 바뀐 구역만 나오고 옛 체크포인트는 지운다.
#[tokio::test]
async fn an_rbd_checkpoint_survives_a_restart() {
    let (env, admin, storage, _, [root, second]) = setup_rbd(DAY).await;
    let (a, ticket) = open(&admin, json!({})).await;
    wait_state(&admin, &a, "ready").await;
    // 연 뒤의 쓰기는 이 세션에 보이지 않는다.
    storage.poke(root, 0, &[7; 16]);
    let r = data(&env, reqwest::Method::GET, &format!("{a}/disks/0"), &ticket)
        .header("range", format!("bytes=0-{}", 2 * MIB - 1))
        .send()
        .await
        .unwrap();
    assert_eq!(r.bytes().await.unwrap(), image(1, 2 * MIB));
    finish(&env, &admin, &a, &ticket, true).await;
    assert!(env.hv.fleece_calls().is_empty(), "no fleecing for RBD");

    succeeded(&admin.act("web", "stop").await);
    storage.poke(second, 512 * KIB, &[9; 5000]);
    // 꺼진 채로
    let (b, ticket) = open(&admin, json!({ "since": a })).await;
    wait_state(&admin, &b, "ready").await;
    let info = info_of(&env, &b, &ticket).await;
    assert_eq!(info["incremental"], true, "{info}");
    assert_eq!(info["checkpoint"], b, "{info}");
    assert_eq!(
        changed(&env, &b, &ticket, 0).await,
        json!([extent(0, 4096)])
    );
    assert_eq!(
        changed(&env, &b, &ticket, 1).await,
        json!([extent(512 * KIB, 8192)])
    );
    finish(&env, &admin, &b, &ticket, true).await;
    for v in [root, second] {
        assert_eq!(storage.tags(v), [checkpoint(&b)]);
    }
    // 다시 켠 뒤
    power_on(&env, &admin).await;
    let (c, ticket) = open(&admin, json!({ "since": b })).await;
    wait_state(&admin, &c, "ready").await;
    assert_eq!(info_of(&env, &c, &ticket).await["incremental"], true);
    assert_eq!(changed(&env, &c, &ticket, 0).await, json!([]));
    // 닫으면 이 세션의 스냅샷만 지우고 기준은 남긴다.
    finish(&env, &admin, &c, &ticket, false).await;
    assert_eq!(storage.tags(root), [checkpoint(&b)]);
}

/// 지난 스냅샷으로 되돌려도 증분이고, 되돌아간 구역까지 담는다.
#[tokio::test]
async fn a_revert_is_part_of_the_next_increment() {
    let (env, admin, storage, _, [root, _]) = setup_rbd(DAY).await;
    let (status, task) = admin
        .post("/vms/web/snapshots", json!({ "name": "before" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    storage.poke(root, MIB, &[5; 4096]);
    let (a, _) = back_up(&env, &admin, json!({})).await;
    let (status, task) = admin
        .post("/vms/web/snapshots/before/revert", json!({}))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    let (b, ticket) = open(&admin, json!({ "since": a })).await;
    wait_state(&admin, &b, "ready").await;
    assert_eq!(
        changed(&env, &b, &ticket, 0).await,
        json!([extent(MIB, 4096)])
    );
}

/// 나중에 더한 디스크에는 기준이 없으므로 전체 백업이 되고 까닭을 말한다. 늘린 디스크는 증분이다.
#[tokio::test]
async fn an_added_disk_makes_it_full_and_a_grown_one_does_not() {
    let (env, admin, storage, _, [_, second]) = setup_rbd(DAY).await;
    let (a, _) = back_up(&env, &admin, json!({})).await;
    let mut grown = storage.contents(second).unwrap();
    grown.resize(2 * MIB, 0);
    grown[MIB + 8 * KIB] = 1;
    storage.seed(second, grown);
    let (b, ticket) = open(&admin, json!({ "since": a })).await;
    wait_state(&admin, &b, "ready").await;
    let info = info_of(&env, &b, &ticket).await;
    assert_eq!(info["disks"][1]["size"], 2 * MIB, "{info}");
    assert_eq!(
        changed(&env, &b, &ticket, 1).await,
        json!([extent(MIB + 8 * KIB, 4096)])
    );
    finish(&env, &admin, &b, &ticket, true).await;

    succeeded(&admin.act("web", "stop").await);
    raw_volume(&admin, &storage, "third", MIB, 3).await;
    let (_, vm) = admin.get("/vms/web").await;
    let mut spec = vm["spec"].clone();
    spec["disks"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "volume": "third", "bus": "virtio-blk" }));
    let (status, e) = admin
        .put(
            "/vms/web",
            json!({ "labels": {}, "spec": spec }),
            vm["revision"].as_u64(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{e}");
    let (c, ticket) = open(&admin, json!({ "since": b })).await;
    wait_state(&admin, &c, "ready").await;
    let info = info_of(&env, &c, &ticket).await;
    assert_eq!(info["incremental"], false);
    assert_eq!(
        info["full_reason"],
        format!("a disk was added after checkpoint {b}; this backup is full")
    );
}

/// 되돌린 때를 적지 않는 옛 노드가 있으면 비트맵으로 연다.
#[tokio::test]
async fn an_old_node_keeps_the_bitmap_way() {
    let (env, admin, storage, _, [root, _]) = setup_rbd(DAY).await;
    env.without_feature(DR_REPLICATION).await;
    back_up(&env, &admin, json!({})).await;
    assert_eq!(env.hv.fleece_calls().len(), 2);
    assert!(storage.tags(root).is_empty());
}

/// 세션이 열려 있어도 VM의 다른 일은 돈다. 되돌리기는 그 디스크를 읽는 세션을 닫는다. 같은 사슬은 하나만 열린다.
#[tokio::test]
async fn an_open_rbd_session_does_not_hold_the_vm() {
    let (env, admin, storage, _, [root, _]) = setup_rbd(DAY).await;
    let (a, ticket) = open(&admin, json!({})).await;
    wait_state(&admin, &a, "ready").await;
    let (status, task) = admin
        .post("/vms/web/snapshots", json!({ "name": "s" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);

    let (b, _) = open(&admin, json!({})).await;
    let s = wait_state(&admin, &b, "failed").await;
    let want = format!("backup session {a} of the same chain is still open");
    assert!(s["error"].as_str().unwrap().contains(&want), "{s}");
    let (other, _) = open(&admin, json!({ "chain": "dr" })).await;
    wait_state(&admin, &other, "ready").await;

    let (status, task) = admin.post("/vms/web/snapshots/s/revert", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    for id in [&a, &other] {
        let s = wait_state(&admin, id, "aborted").await;
        let error = s["error"].as_str().unwrap();
        assert!(
            error.contains("the VM is being reverted to a snapshot"),
            "{error}"
        );
    }
    let (status, e) = json_of(data(
        &env,
        reqwest::Method::GET,
        &format!("{a}/disks/0/extents?kind=allocated"),
        &ticket,
    ))
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{e}");
    let left = storage.tags(root);
    assert!(
        left.iter().all(|t| parse_checkpoint(t).is_none()),
        "{left:?}"
    );
}

/// 찍지 못한 세션은 태그를 남기지 않고, 끝맺지 못한 세션의 스냅샷과 7일이 지난 체크포인트는 지운다. 열린 세션과 그 기준은 남긴다.
#[tokio::test]
async fn unused_rbd_checkpoints_are_removed() {
    let (env, admin, storage, _, [root, _]) = setup_rbd(Duration::from_millis(100)).await;
    env.hv
        .fail_next_snapshot(orbivisor_driver::DriverError::Timeout("QMP transaction"));
    let (failed, _) = open(&admin, json!({})).await;
    wait_state(&admin, &failed, "failed").await;
    // QEMU가 뒤늦게 찍었다.
    storage.take_tag(root, &checkpoint(&failed));
    storage.age_tag(&checkpoint(&failed), DAY);

    let gone = |tag: String| {
        let storage = storage.clone();
        async move {
            for _ in 0..100 {
                if !storage.tags(root).contains(&tag) {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            false
        }
    };
    assert!(gone(checkpoint(&failed)).await, "left by a failed session");

    let (a, ticket) = open(&admin, json!({})).await;
    storage.age_tag(&checkpoint(&a), 6 * DAY);
    wait_state(&admin, &a, "ready").await;
    finish(&env, &admin, &a, &ticket, true).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(storage.tags(root), [checkpoint(&a)], "six days old");

    let (b, ticket) = open(&admin, json!({ "since": a })).await;
    storage.age_tag(&checkpoint(&b), Duration::ZERO);
    wait_state(&admin, &b, "ready").await;
    storage.age_tag(&checkpoint(&a), 8 * DAY);
    storage.age_tag(&checkpoint(&b), DAY);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(storage.tags(root).len(), 2, "both are in use");
    finish(&env, &admin, &b, &ticket, false).await;
    assert!(gone(checkpoint(&a)).await, "eight days old");
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

async fn get(env: &Env, path: &str, ticket: &str) -> (StatusCode, Value) {
    json_of(data(env, reqwest::Method::GET, path, ticket)).await
}

#[tokio::test]
async fn hashes_match_the_disk() {
    let (env, admin, _, vm) = setup().await;
    // 1.5 MiB: 조각 둘(둘째는 512 KiB), 3.5 MiB: 앞만 데이터이고 뒤가 빈 디스크
    let disks = vec![image(7, MIB + MIB / 2), image(9, 3 * MIB + MIB / 2)];
    env.hv.set_fleece_images(vm, disks.clone());
    let (id, ticket) = open(&admin, json!({})).await;
    wait_state(&admin, &id, "ready").await;
    for (i, disk) in disks.iter().enumerate() {
        let (status, page) = get(&env, &format!("{id}/disks/{i}/hashes"), &ticket).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let want: Vec<String> = disk.chunks(MIB).map(sha256).collect();
        assert_eq!(
            page,
            json!({ "offset": 0, "chunk": MIB, "sha256": want }),
            "disk {i}"
        );
    }
    // 길이는 조각의 배수로 올리고 남으면 next, 디스크 밖은 빈 쪽
    let path = format!("{id}/disks/1/hashes?offset={MIB}&length={}", MIB + 1);
    let (_, page) = get(&env, &path, &ticket).await;
    assert_eq!(
        page,
        json!({
            "offset": MIB, "chunk": MIB, "next": 3 * MIB,
            "sha256": [sha256(&vec![0; MIB]), sha256(&vec![0; MIB])],
        })
    );
    let path = format!("{id}/disks/1/hashes?offset={}", 4 * MIB);
    let (_, page) = get(&env, &path, &ticket).await;
    assert_eq!(page["sha256"], json!([]), "{page}");
    // 배수가 아닌 시작
    let (status, e) = get(&env, &format!("{id}/disks/0/hashes?offset=512"), &ticket).await;
    assert_eq!(
        (status, e["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("unaligned")),
        "{e}"
    );
    let (status, _) = get(&env, &format!("{id}/disks/0/hashes"), "nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_hash_request_is_bounded() {
    let (env, admin, _, vm) = setup().await;
    env.hv
        .set_fleece_images(vm, vec![image(7, 300 * MIB), image(9, MIB)]);
    let (id, ticket) = open(&admin, json!({})).await;
    wait_state(&admin, &id, "ready").await;
    let path = format!("{id}/disks/0/hashes?length={}", 300 * MIB);
    let (_, page) = get(&env, &path, &ticket).await;
    assert_eq!(page["sha256"].as_array().unwrap().len(), 256);
    assert_eq!(page["next"], 256 * MIB);
    let path = format!("{id}/disks/0/hashes?offset={}", 256 * MIB);
    let (_, page) = get(&env, &path, &ticket).await;
    assert_eq!(page["sha256"].as_array().unwrap().len(), 44);
    assert!(page.get("next").is_none(), "{page}");
}

/// VM `web`의 드라이버 자리에 UEFI 변수와 TPM 상태를 둔다. VM이 TPM을 쓰게 고친다.
async fn put_firmware(env: &Env, vm: Uuid, encrypted: bool) {
    let mut res = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    res.spec.tpm = true;
    res.spec.encryption = encrypted.then(|| {
        serde_json::from_value(json!({ "provider": "main", "kek_id": "kek-1", "wrapped": "AA==" }))
            .unwrap()
    });
    env.cluster
        .update_spec(vm, None, res.labels.clone(), &res.spec)
        .await
        .unwrap();
    let state = env.dir.path().join("state");
    for (path, bytes) in [
        (uefi_vars_path(&state, vm), b"vars".as_slice()),
        (tpm_state_path(&state, vm), b"guest-secret"),
    ] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
}

#[tokio::test]
async fn firmware_goes_only_to_the_ticket() {
    let (env, admin, _, vm) = setup().await;
    put_firmware(&env, vm, false).await;
    env.hv
        .set_fleece_images(vm, vec![image(7, 2 * MIB), image(9, MIB)]);
    // 달라고 하지 않은 세션에는 없다
    let (id, ticket) = open(&admin, json!({})).await;
    wait_state(&admin, &id, "ready").await;
    assert!(info_of(&env, &id, &ticket).await.get("firmware").is_none());
    let (status, e) = get(&env, &format!("{id}/firmware/tpm"), &ticket).await;
    assert_eq!(
        (status, e["code"].as_str()),
        (StatusCode::NOT_FOUND, Some("no_firmware")),
        "{e}"
    );
    finish(&env, &admin, &id, &ticket, false).await;

    let (id, ticket) = open(&admin, json!({ "firmware": true })).await;
    wait_state(&admin, &id, "ready").await;
    let info = info_of(&env, &id, &ticket).await;
    assert_eq!(
        info["firmware"],
        json!(["uefi-vars", "tpm", "vm-spec"]),
        "{info}"
    );
    let (status, _) = get(&env, &format!("{id}/firmware/tpm"), "nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for (kind, bytes) in [("uefi-vars", "vars"), ("tpm", "guest-secret")] {
        let path = format!("{id}/firmware/{kind}");
        let resp = data(&env, reqwest::Method::GET, &path, &ticket)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()["cache-control"], "no-store");
        assert_eq!(resp.text().await.unwrap(), bytes);
    }
    let (status, _) = get(&env, &format!("{id}/firmware/other"), &ticket).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // 읽은 것은 감사에 남고, 내용은 남지 않는다
    env.audit_written().await;
    let log = std::fs::read_to_string(env.dir.path().join("audit/audit.log")).unwrap();
    assert!(log.contains("backup-session open web firmware"), "{log}");
    let read = log
        .lines()
        .find(|l| l.contains("backup-session firmware tpm web"));
    let read: Value = serde_json::from_str(read.expect("the read")).unwrap();
    // 표로 읽었어도 세션을 연 사용자의 이름으로 남는다(인증 없는 항목은 IP마다 수를 막아 빠질 수 있다).
    assert_eq!(read["user"], "admin", "{read}");
    assert!(!log.contains("guest-secret"));
    // 닫으면 받을 수 없다
    finish(&env, &admin, &id, &ticket, true).await;
    let (status, _) = get(&env, &format!("{id}/firmware/tpm"), &ticket).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn an_encrypted_tpm_is_refused() {
    let (env, admin, _, vm) = setup().await;
    put_firmware(&env, vm, true).await;
    env.hv
        .set_fleece_images(vm, vec![image(7, 2 * MIB), image(9, MIB)]);
    let (id, ticket) = open(&admin, json!({ "firmware": true })).await;
    wait_state(&admin, &id, "ready").await;
    let info = info_of(&env, &id, &ticket).await;
    assert_eq!(info["firmware"], json!(["uefi-vars", "vm-spec"]), "{info}");
    // 설정에도 이 클러스터의 키로 감싼 것은 없다.
    let (status, spec) = get(&env, &format!("{id}/firmware/vm-spec"), &ticket).await;
    assert_eq!(status, StatusCode::OK, "{spec}");
    assert_eq!(spec["encryption"]["kek_id"], "kek-1");
    assert!(!spec.to_string().contains("AA=="), "{spec}");
    let (status, e) = get(&env, &format!("{id}/firmware/tpm"), &ticket).await;
    assert_eq!(
        (status, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("tpm_encrypted")),
        "{e}"
    );
}
