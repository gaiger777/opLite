//! 공개 백업 API(계획 113 §5·§6): 실행 중인 VM(가짜 하이퍼바이저의 fleecing NBD — qemu 없이)의 읽기 세션을 열어 정보·구역·
//! Range 읽기를 보고, commit으로 체크포인트를 남기고, 다음 세션이 그 체크포인트로 증분(바뀐 구역)이 되는지, 없어진 체크포인트는
//! 전체가 되는지, abort·리스 만료·틀린 티켓·다른 노드를 본다. 복원 세션은 가짜 저장 장치의 쓰기 대상에 쓰고 내용을 본다.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::backup_api::{TICKET_HEADER, checkpoint_name, parse_checkpoint};
use orbivisor_types::node::{BACKUP_API, DR_REPLICATION};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, VolumeSpec};
use orbivisor_types::task::TaskSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const MIB: usize = 1 << 20;

async fn create_pool(env: &Env, name: &str) {
    let path = env.dir.path().join(name);
    std::fs::create_dir_all(&path).unwrap();
    let pool = Resource::new(
        name,
        StoragePoolSpec {
            backend: PoolBackend::Dir { path },
            nodes: vec![],
            shared: false,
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
    assert_eq!(info["disks"][0]["volume"], "root");
    assert_eq!(info["disks"][0]["size"], 2 * MIB);
    assert_eq!(info["disks"][1]["size"], MIB);
    assert!(info["expires_in_s"].as_u64().unwrap() > 590);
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
    let (status, e) = admin
        .post("/vms/web/backup-sessions", json!({ "chain": "dr" }))
        .await;
    assert_eq!(
        (status, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("cluster_upgrading")),
        "{e}"
    );
    back_up(&env, &admin, json!({})).await;
}
