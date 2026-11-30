//! 장애 주입 시험(계획 79 설계 §2): 실제 orbivisord(셋 또는 하나)에 결함을 넣고 클러스터가 데이터를 잃지 않으며 분명하게
//! 실패하는지 본다. QEMU 없이 돈다 — 저장소는 옆에 둔 가짜 qemu-img(`create`만, `fault` 파일로 공간 없음·지연)를 쓴다.
//!
//! - 리더 SIGKILL 세 번 동안 쓰기를 계속해 확인된 쓰기가 모두 남는지, 새 리더가 뽑히는 시간
//! - 링크 끊기(제어 소켓 `POST /v1/test/drop-peer`)로 리더를 소수 쪽에 두면 그 쪽 쓰기는 503으로 거절되고, 다시 이으면 따라잡음
//! - 저장소 가득: 볼륨 만들기 Task가 원인 코드 `pool_out_of_space`로 실패하고 데몬은 살아 있음
//! - 느린 저장소: 볼륨 만들기가 밀린 동안의 API 지연(p50·p99)
//! - 멈춘 프로세스(SIGSTOP): 그 프로세스에게는 시계가 앞으로 건너뛴 것과 같다 — 가짜 하이퍼바이저의 HA VM과 전원 펜싱 장치를
//!   둔 채로 전원 끄기가 일어나지 않고, 펜싱 한도 안의 멈춤은 자기 펜싱도 없음
//! - Raft 파일(`cluster.redb`) 끝 잘림·끝 페이지 0으로 덮기: 다시 켜면 따라잡거나 분명한 오류로 거절(데이터를 조용히 잃지 않음)
//!
//! 잰 숫자는 환경 변수 `CHAOS_REPORT`가 가리키는 JSON 파일에 시험 이름별로 적는다(`docs/reliability.md`가 쓴다).
//! 시험끼리 시간을 재므로 한 번에 하나씩 돈다.
//! `cargo test -p orbivisord --features chaos-it --test chaos`
#![cfg(feature = "chaos-it")]

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::{Daemon, eventually};
use serde_json::{Value, json};

/// 리스 갱신 1초, 리스가 10초 넘게 갱신되지 않으면 펜싱
const CONFIG: &str = "[ha]\nfencing = \"process\"\nfence_after_secs = 10\n";

/// 시간을 재는 시험이 서로의 부하를 받지 않게 하나씩 돌린다.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 잘못된 펜싱·자기 펜싱의 로그
const FENCING_LOGS: [&str; 2] = ["powering off a node", "HA lease lost"];

/// 제어 소켓에 요청한다.
async fn control(d: &Daemon, path: &str, body: Option<Value>) -> Result<reqwest::Response, String> {
    let http = reqwest::Client::builder()
        .unix_socket(d.path("opld.sock"))
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let url = format!("http://opld{path}");
    let req = match body {
        Some(body) => http.post(url).json(&body),
        None => http.get(url),
    };
    req.send().await.map_err(|e| e.to_string())
}

/// 이 노드가 아는 Raft 리더·임기와 리스 나이(`GET /v1/test/raft`). 멈췄거나 죽은 노드는 `None`.
async fn raft(d: &Daemon) -> Option<Value> {
    if !d.is_running() {
        return None;
    }
    control(d, "/v1/test/raft", None)
        .await
        .ok()?
        .json()
        .await
        .ok()
}

/// 이 노드가 아는 리더 id
async fn leader_seen(d: &Daemon) -> Option<String> {
    raft(d).await?["leader"].as_str().map(str::to_string)
}

/// 노드들의 id(`nodes`의 순서)
async fn node_ids(nodes: &[Daemon]) -> Vec<String> {
    let mut ids = Vec::new();
    for d in nodes {
        ids.push(raft(d).await.unwrap()["node"].as_str().unwrap().to_string());
    }
    ids
}

/// `others`가 모두 같은 리더를 알고 그것이 `not`이 아닐 때 그 리더
async fn agreed_leader(nodes: &[Daemon], others: &[usize], not: Option<&str>) -> Option<String> {
    let mut seen = BTreeSet::new();
    for &i in others {
        seen.insert(leader_seen(&nodes[i]).await?);
    }
    let leader = seen.pop_first()?;
    (seen.is_empty() && Some(leader.as_str()) != not).then_some(leader)
}

/// `others`가 `not`이 아닌 같은 리더를 알 때까지 기다린 시간과 그 리더
async fn wait_new_leader(
    nodes: &[Daemon],
    others: &[usize],
    not: Option<&str>,
    from: Instant,
) -> (Duration, String) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(leader) = agreed_leader(nodes, others, not).await {
            return (from.elapsed(), leader);
        }
        if Instant::now() >= deadline {
            let mut views = Vec::new();
            for &i in others {
                views.push(raft(&nodes[i]).await);
            }
            panic!("no new leader; the others see {views:?}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 지금 리더의 자리(`ids`에서)
async fn leader_index(nodes: &[Daemon], ids: &[String]) -> usize {
    let all: Vec<usize> = (0..nodes.len()).collect();
    let deadline = Instant::now() + common::WAIT;
    loop {
        if let Some(leader) = agreed_leader(nodes, &all, None).await {
            return ids.iter().position(|id| *id == leader).unwrap();
        }
        assert!(
            Instant::now() < deadline,
            "the nodes do not agree on a leader"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// 노드 하나짜리 클러스터
async fn single(config: &str) -> Daemon {
    let mut d = Daemon::new("node1", config);
    d.start().await;
    d.init("chaos").await;
    d.login().await;
    d
}

/// 노드 셋 클러스터. 모든 노드에 로그인하고, 리더가 세 노드의 리스를 받을 때까지 기다린다.
async fn three(config: &str) -> Vec<Daemon> {
    let mut nodes = vec![
        Daemon::new("node1", config),
        Daemon::new("node2", config),
        Daemon::new("node3", config),
    ];
    for d in &mut nodes {
        d.start().await;
    }
    nodes[0].init("chaos").await;
    nodes[0].login().await;
    let url = nodes[0].join_url.clone().unwrap();
    nodes[1].join(&url).await.unwrap();
    let url = nodes[0].ctl(&["cluster", "join-token"]).await.unwrap();
    nodes[2].join(url.trim()).await.unwrap();
    let (password, fp) = (
        nodes[0].admin_password.clone().unwrap(),
        nodes[0].ca_fingerprint.clone().unwrap(),
    );
    for d in &nodes[1..] {
        d.login_with(&password, &fp).await;
    }
    // 합류한 노드는 learner로 시작하고 리더가 투표 멤버로 올린다 — 그 전에 리더를 끊으면 투표 멤버 둘로는 과반수가 없다.
    eventually("three voters", || async {
        let status = nodes[0].ctl_json(&["cluster", "status"]).await;
        status["members"]
            .as_array()
            .is_some_and(|m| m.iter().filter(|m| m["voter"] == true).count() == 3)
    })
    .await;
    // 모든 노드가 끝난 멤버십(투표 멤버 셋, 공동 구성 아님)을 적용할 때까지 기다린다. 리더가 셋째 노드를 투표 멤버로 올리는
    // 중(공동 구성)에 결함을 넣으면 옛 구성의 과반수가 없어 남은 둘이 리더를 뽑지 못한다 — Raft로는 맞는 동작이지만 시험이
    // 보려는 것이 아니다(리뷰 2에서 분할 시험이 60초 넘게 리더를 못 뽑은 원인: 승격을 복제하기 60ms 뒤에 링크를 끊었다).
    eventually(
        "every node applied the final three-voter membership",
        || async {
            let mut settled = true;
            for d in &nodes {
                settled &= raft(d).await.is_some_and(|r| {
                    r["joint_membership"] == false
                        && r["voters"].as_array().is_some_and(|v| v.len() == 3)
                });
            }
            settled
        },
    )
    .await;
    eventually("the leader holds three leases", || async {
        let mut ok = false;
        for d in &nodes {
            if let Some(r) = raft(d).await
                && r["leader"] == r["node"]
            {
                ok = r["lease_age_ms"].as_object().is_some_and(|l| l.len() == 3);
            }
        }
        ok
    })
    .await;
    nodes
}

/// 로그인한 토큰으로 한 노드의 API를 부른다.
#[derive(Clone)]
struct Api {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Api {
    fn of(d: &Daemon) -> Self {
        let config: Value =
            serde_json::from_str(&std::fs::read_to_string(d.path("oplctl.json")).unwrap()).unwrap();
        Self {
            http: reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .timeout(Duration::from_secs(60))
                .build()
                .unwrap(),
            base: format!("{}/api/v1", d.server()),
            token: config["token"].as_str().unwrap().to_string(),
        }
    }

    /// (상태 코드, 본문). 연결하지 못하면 오류.
    async fn call(&self, post: Option<&Value>, path: &str) -> Result<(u16, Value), String> {
        let url = format!("{}{path}", self.base);
        let req = match post {
            Some(body) => self.http.post(url).json(body),
            None => self.http.get(url),
        };
        let resp = req
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let body = resp.json().await.unwrap_or(Value::Null);
        Ok((status, body))
    }

    async fn get(&self, path: &str) -> Result<(u16, Value), String> {
        self.call(None, path).await
    }

    async fn post(&self, path: &str, body: &Value) -> Result<(u16, Value), String> {
        self.call(Some(body), path).await
    }

    /// 그룹 `name`을 만든다(값싼 Raft 쓰기 하나).
    async fn create_group(&self, name: &str) -> Result<(u16, Value), String> {
        let body = json!({
            "name": name,
            "spec": { "members": [], "external": [], "description": "" }
        });
        self.post("/groups", &body).await
    }

    /// 이 노드가 아는 그룹 이름들
    async fn groups(&self) -> BTreeSet<String> {
        match self.get("/groups").await {
            Ok((200, body)) => body["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|g| g["name"].as_str().unwrap().to_string())
                .collect(),
            _ => BTreeSet::new(),
        }
    }
}

/// `stop`이 설 때까지 노드들의 API에 차례로 그룹을 만든다. (확인된 이름, 실패 수)
async fn write_groups(apis: Vec<Api>, prefix: &str, stop: Arc<AtomicBool>) -> (Vec<String>, usize) {
    let (mut acked, mut failed) = (Vec::new(), 0);
    let mut i = 0usize;
    while !stop.load(Ordering::SeqCst) {
        let name = format!("{prefix}-{i}");
        let api = &apis[i % apis.len()];
        match tokio::time::timeout(Duration::from_secs(5), api.create_group(&name)).await {
            Ok(Ok((201, _))) => acked.push(name),
            _ => failed += 1,
        }
        i += 1;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (acked, failed)
}

/// 모든 노드의 API가 `names`를 모두 볼 때까지 기다린 시간
async fn wait_all_have(apis: &[Api], names: &[String], from: Instant) -> Duration {
    for api in apis {
        eventually("every acknowledged write on every node", || async {
            let have = api.groups().await;
            names.iter().all(|n| have.contains(n))
        })
        .await;
    }
    from.elapsed()
}

/// 노드마다 `within` 동안 `names`를 모두 보기를 기다린 뒤, 그래도 빠진 이름 수(노드 순서대로)
async fn missing_after(apis: &[Api], names: &[String], within: Duration) -> Vec<usize> {
    let deadline = Instant::now() + within;
    let mut missing = Vec::new();
    for api in apis {
        loop {
            let have = api.groups().await;
            let n = names.iter().filter(|n| !have.contains(*n)).count();
            if n == 0 || Instant::now() >= deadline {
                missing.push(n);
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    missing
}

/// 백분위(0~1)
fn percentile(samples: &[Duration], p: f64) -> u64 {
    let mut ms: Vec<u64> = samples.iter().map(|d| d.as_millis() as u64).collect();
    ms.sort_unstable();
    let i = ((p * ms.len() as f64).ceil() as usize).clamp(1, ms.len()) - 1;
    ms[i]
}

/// 시험 `name`의 숫자를 `CHAOS_REPORT`의 JSON 파일에 적고 출력한다.
fn report(name: &str, value: Value) {
    eprintln!("chaos {name}: {value}");
    let Some(path) = std::env::var_os("CHAOS_REPORT") else {
        return;
    };
    let mut all: serde_json::Map<String, Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    all.insert(name.into(), value);
    std::fs::write(&path, serde_json::to_string_pretty(&all).unwrap()).unwrap();
}

/// 어느 노드 로그에든 펜싱 로그가 있으면 그것
fn fencing_in_logs(nodes: &[Daemon]) -> Option<String> {
    nodes.iter().find_map(|d| {
        let log = d.log();
        FENCING_LOGS
            .iter()
            .find(|m| log.contains(*m))
            .map(|m| format!("{}: {m}", d.name))
    })
}

// --- (a) 리더 kill ---

/// 쓰기를 계속하는 동안 리더를 세 번 SIGKILL하고 다시 켠다. 확인(201)된 쓰기는 모두 세 노드에 남고, 남은 두 노드는 새 리더를 뽑는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn killing_the_leader_loses_no_acknowledged_write() {
    let _serial = SERIAL.lock().await;
    let mut nodes = three(CONFIG).await;
    let ids = node_ids(&nodes).await;
    let apis: Vec<Api> = nodes.iter().map(Api::of).collect();
    let stop = Arc::new(AtomicBool::new(false));
    let writer = tokio::spawn(write_groups(apis.clone(), "kill", stop.clone()));

    let mut elections = Vec::new();
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let leader = leader_index(&nodes, &ids).await;
        let others: Vec<usize> = (0..3).filter(|i| *i != leader).collect();
        let killed = Instant::now();
        nodes[leader].kill();
        let (took, _) = wait_new_leader(&nodes, &others, Some(&ids[leader]), killed).await;
        elections.push(took.as_millis() as u64);
        nodes[leader].start().await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    stop.store(true, Ordering::SeqCst);
    let (acked, failed) = writer.await.unwrap();
    assert!(acked.len() > 20, "too few writes: {}", acked.len());
    let from = Instant::now();
    let lost = missing_after(&apis, &acked, common::WAIT).await;
    let caught_up = from.elapsed();
    assert_eq!(lost, [0, 0, 0], "acknowledged writes missing per node");
    report(
        "leader_kill",
        json!({
            "kills": elections.len(),
            "election_ms": elections,
            "election_ms_max": elections.iter().max(),
            "writes_acknowledged": acked.len(),
            "writes_failed": failed,
            "acknowledged_lost_per_node": lost,
            "all_nodes_caught_up_ms": caught_up.as_millis() as u64,
        }),
    );
}

// --- (b) 링크 끊기·분할 ---

/// 리더를 다른 두 노드와 끊으면 두 노드가 새 리더를 뽑고, 옛 리더(소수 쪽)의 API로 한 쓰기는 503으로 거절된다. 다시
/// 이으면 옛 리더가 새 리더를 따르고 그 사이의 쓰기를 따라잡는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_partitioned_minority_refuses_writes_and_catches_up() {
    let _serial = SERIAL.lock().await;
    let nodes = three(CONFIG).await;
    let ids = node_ids(&nodes).await;
    let apis: Vec<Api> = nodes.iter().map(Api::of).collect();
    let l = leader_index(&nodes, &ids).await;
    let others: Vec<usize> = (0..3).filter(|i| *i != l).collect();

    for &o in &others {
        let resp = control(
            &nodes[l],
            "/v1/test/drop-peer",
            Some(json!({ "node": ids[o] })),
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::NO_CONTENT);
    }
    let cut = Instant::now();
    let (election, new_leader) = wait_new_leader(&nodes, &others, Some(&ids[l]), cut).await;

    // 소수 쪽 쓰기는 분명한 오류로 거절된다.
    let asked = Instant::now();
    let (status, body) = apis[l].create_group("minority").await.unwrap();
    let refused = asked.elapsed();
    assert_eq!(status, 503, "{body}");
    let code = body["code"].as_str().unwrap().to_string();
    let message = body["message"].clone();
    assert!(
        code == "cluster_no_quorum" || code == "not_leader",
        "{body}"
    );
    // 다수 쪽 쓰기는 된다.
    let (status, body) = apis[others[0]].create_group("majority").await.unwrap();
    assert_eq!(status, 201, "{body}");

    let resp = control(&nodes[l], "/v1/test/restore-peer", Some(json!({})))
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::NO_CONTENT);
    let healed = Instant::now();
    eventually("the old leader follows the new one", || async {
        leader_seen(&nodes[l]).await.as_deref() == Some(new_leader.as_str())
    })
    .await;
    let caught_up = wait_all_have(&apis, &["majority".into()], healed).await;
    eventually("the old leader takes writes again", || async {
        matches!(apis[l].create_group("after-heal").await, Ok((201 | 409, _)))
    })
    .await;
    // 소수 쪽 쓰기는 옛 리더의 로그에만 있었고 커밋되지 않았다 — 새 리더의 로그가 덮으므로 어느 노드에도 나중에 적용되지
    // 않는다(따라잡은 뒤 잠시 기다려 세 노드 모두에서 본다).
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut applied_later = false;
    for api in &apis {
        applied_later |= api.groups().await.contains("minority");
    }
    assert!(
        !applied_later,
        "the refused minority write was applied later"
    );
    report(
        "partition",
        json!({
            "majority_election_ms": election.as_millis() as u64,
            "minority_write_refused_ms": refused.as_millis() as u64,
            "minority_write_status": status_text(503, &code),
            "minority_write_message": message,
            "minority_write_applied_later": applied_later,
            "catch_up_after_heal_ms": caught_up.as_millis() as u64,
        }),
    );
}

fn status_text(status: u16, code: &str) -> String {
    format!("{status} {code}")
}

// --- (c)(d) 저장소 결함 ---

/// 가짜 qemu-img(`create`만 한다). 옆의 `fault` 파일이 `enospc`면 공간 없음으로 실패하고, `slow N`이면 N초 늦게 만든다.
const FAKE_QEMU_IMG: &str = r#"#!/bin/sh
dir=$(dirname "$0")
fault=$(cat "$dir/fault" 2>/dev/null)
case "$1" in
  --version) echo "qemu-img version 9.2.0"; exit 0 ;;
  create) ;;
  *) echo "fake qemu-img: $1 is not supported" >&2; exit 1 ;;
esac
case "$fault" in
  enospc) echo "qemu-img: $5: Could not create '$5': No space left on device" >&2; exit 1 ;;
  slow*) sleep "${fault#slow }" ;;
esac
: > "$5"
"#;

/// 가짜 qemu-img를 둔 디렉터리와 그 설정 줄
fn fake_qemu_img() -> (tempfile::TempDir, String) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix("oplq")
        .tempdir_in("/tmp")
        .unwrap();
    let tool = dir.path().join("qemu-img");
    std::fs::write(&tool, FAKE_QEMU_IMG).unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let line = format!("qemu_img = \"{}\"\n", tool.display());
    (dir, line)
}

fn set_fault(dir: &Path, fault: &str) {
    std::fs::write(dir.join("fault"), fault).unwrap();
}

/// 디렉터리 풀 `p`를 만들고 준비될 때까지 기다린다.
async fn pool(d: &Daemon) -> PathBuf {
    let path = d.path("pool");
    std::fs::create_dir_all(&path).unwrap();
    d.ctl(&["pool", "create", "p", "--path", path.to_str().unwrap()])
        .await
        .unwrap();
    d.wait_pool_ready("p").await;
    path
}

/// 볼륨 만들기를 요청한다(Task id).
async fn request_volume(api: &Api, name: &str) -> String {
    let body = json!({
        "name": name,
        "spec": { "pool": "p", "size_bytes": 1 << 20, "format": "raw" }
    });
    let (status, task) = api.post("/volumes", &body).await.unwrap();
    assert!(status == 201 || status == 202, "{status} {task}");
    task["id"].as_str().unwrap().to_string()
}

/// Task가 끝날 때까지 기다린 Task
async fn finished_task(api: &Api, id: &str) -> Value {
    let deadline = Instant::now() + common::WAIT;
    loop {
        let task = api.get(&format!("/tasks/{id}")).await.unwrap().1;
        if matches!(
            task["status"]["state"].as_str(),
            Some("succeeded" | "failed")
        ) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "task {id} did not finish: {task}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// 풀이 가득 차면(qemu-img가 ENOSPC) 볼륨 만들기 Task가 원인 코드 `pool_out_of_space`(풀·노드)로 실패하고, 데몬은
/// 살아 있으며 공간이 생기면 다시 만든다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_pool_fails_the_task_with_a_cause_and_the_daemon_lives() {
    let _serial = SERIAL.lock().await;
    let (tool, line) = fake_qemu_img();
    let d = single(&format!("{line}{CONFIG}")).await;
    let api = Api::of(&d);
    pool(&d).await;
    let ok = request_volume(&api, "before").await;
    assert_eq!(
        finished_task(&api, &ok).await["status"]["state"],
        "succeeded"
    );

    set_fault(tool.path(), "enospc");
    let asked = Instant::now();
    let id = request_volume(&api, "full").await;
    let task = finished_task(&api, &id).await;
    let failed_in = asked.elapsed();
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let error = task["status"]["error"].as_str().unwrap_or_default();
    assert!(error.contains("No space left on device"), "{task}");
    let failure = &task["status"]["failure"];
    assert_eq!(failure["code"], "pool_out_of_space", "{task}");
    assert_eq!(failure["params"]["pool"], "p", "{task}");
    assert_eq!(failure["params"]["node"], "node1", "{task}");

    // 데몬은 살아 있고 공간이 생기면 다시 만든다.
    assert!(d.is_running());
    assert_eq!(api.get("/auth/whoami").await.unwrap().0, 200);
    set_fault(tool.path(), "");
    let again = request_volume(&api, "after").await;
    assert_eq!(
        finished_task(&api, &again).await["status"]["state"],
        "succeeded"
    );
    report(
        "storage_full",
        json!({
            "task_failure_code": failure["code"],
            "task_failed_ms": failed_in.as_millis() as u64,
            "daemon_alive": true,
        }),
    );
}

/// API 읽기 `n`번의 지연
async fn read_latencies(api: &Api, n: usize) -> Vec<Duration> {
    let mut samples = Vec::with_capacity(n);
    for _ in 0..n {
        let t = Instant::now();
        let (status, _) = api.get("/volumes").await.unwrap();
        assert_eq!(status, 200);
        samples.push(t.elapsed());
    }
    samples
}

/// 저장소가 느려(볼륨 만들기 하나에 3초) 볼륨 만들기 Task가 밀린 동안에도 API 읽기는 늦어지지 않는다(p99 2초 미만 — 넉넉히).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_pool_does_not_stall_the_api() {
    let _serial = SERIAL.lock().await;
    let (tool, line) = fake_qemu_img();
    let d = single(&format!("{line}{CONFIG}")).await;
    let api = Api::of(&d);
    pool(&d).await;
    let quiet = read_latencies(&api, 200).await;

    set_fault(tool.path(), "slow 3");
    let mut tasks = Vec::new();
    let mut writes = Vec::new();
    for i in 0..16 {
        let t = Instant::now();
        tasks.push(request_volume(&api, &format!("slow-{i}")).await);
        writes.push(t.elapsed());
    }
    // 만들기가 모두 끝날 만큼(하나에 3초, 함께 돈다) 읽기를 계속한다.
    let started = Instant::now();
    let mut busy = Vec::new();
    while started.elapsed() < Duration::from_secs(4) {
        busy.extend(read_latencies(&api, 10).await);
    }
    let busy_for = started.elapsed();
    for id in &tasks {
        assert_eq!(
            finished_task(&api, id).await["status"]["state"],
            "succeeded"
        );
    }
    let all_done = started.elapsed();
    let p99 = percentile(&busy, 0.99);
    assert!(p99 < 2000, "read p99 {p99} ms while the pool is slow");
    report(
        "slow_storage",
        json!({
            "volume_create_delay_s": 3,
            "volume_tasks": tasks.len(),
            "read_p50_ms_quiet": percentile(&quiet, 0.5),
            "read_p99_ms_quiet": percentile(&quiet, 0.99),
            "read_p50_ms_slow": percentile(&busy, 0.5),
            "read_p99_ms_slow": p99,
            "read_samples": busy.len(),
            "read_window_ms": busy_for.as_millis() as u64,
            "create_request_p99_ms": percentile(&writes, 0.99),
            "all_tasks_done_ms": all_done.as_millis() as u64,
        }),
    );
}

// --- (e) 멈춘 프로세스(시계 건너뜀) ---

/// 멈춤 시험: 시험 빌드의 가짜 하이퍼바이저(QEMU 없이 VM이 "켜짐")로 노드마다 HA VM을 켜 두어 펜싱 경로(리더의 전원 끄기,
/// 노드의 자기 펜싱 — 리스가 끝나면 HA VM 강제 끄기)가 살아 있게 한다.
const PAUSE_CONFIG: &str =
    "[ha]\nfencing = \"process\"\nfence_after_secs = 10\n[test]\nfake_hypervisor = true\n";

/// 이 노드가 리더면 노드 `node`의 리스 나이(밀리초)
async fn lease_age(d: &Daemon, node: &str) -> Option<u64> {
    let r = raft(d).await?;
    (r["leader"] == r["node"]).then(|| r["lease_age_ms"][node].as_u64())?
}

/// 지금 리더가 보는 노드 `node`의 리스 나이(리더가 바뀌었어도 — 풀린 따르미가 선출을 일으킬 수 있다)
async fn lease_age_at_leader(nodes: &[Daemon], node: &str) -> Option<u64> {
    for d in nodes {
        if let Some(age) = lease_age(d, node).await {
            return Some(age);
        }
    }
    None
}

/// HA VM `vm`이 노드 `node`(id)에서 돈다고 적혀 있는지
async fn ha_vm_runs_on(api: &Api, vm: &str, node: &str) -> bool {
    match api.get(&format!("/vms/{vm}")).await {
        Ok((200, v)) => {
            v["spec"]["node"] == node
                && v["status"]["phase"] == "running"
                && v["status"]["node"] == node
        }
        _ => false,
    }
}

/// 노드 끄기 Task 수(전원 펜싱)
async fn power_off_tasks(api: &Api) -> usize {
    let (_, tasks) = api.get("/tasks").await.unwrap();
    tasks["items"]
        .as_array()
        .map(|t| {
            t.iter()
                .filter(|t| t["spec"]["op"]["kind"] == "node-power-off")
                .count()
        })
        .unwrap_or_default()
}

/// 리스·HA 펜싱은 단조 시계(`tokio::time::Instant`)만 보므로 벽시계를 옮기는 결함은 닿지 않는다. 대신 프로세스를 SIGSTOP으로
/// 멈췄다 풀어 그 프로세스에게 시계가 앞으로 건너뛴 것처럼 만든다. 노드마다 HA VM(가짜 하이퍼바이저)이 돌고 노드마다 전원 펜싱
/// 장치(`NodeFence` 명령 — 돌면 표시 파일을 만든다)가 있어 펜싱 경로가 살아 있다.
/// - 따르미를 펜싱 한도(10초)보다 짧게(4초) 멈추면: 리스가 돌아오고, 아무도 펜싱하지 않는다(전원 끄기·자기 펜싱 로그 없음, 표시
///   파일 없음, HA VM은 그 노드에서 그대로). 따르미의 여유 = 한도 − (갱신 간격 1초 + 멈춤 + 풀린 뒤 리스가 돌아오기까지)를
///   보고에 적는다(풀린 따르미가 선출을 일으키면 몇 초 걸린다 — 리뷰 2 I4).
/// - 리더를 한도보다 길게(12초) 멈추면: 다른 두 노드가 새 리더를 뽑고 풀린 옛 리더는 그것을 따른다. 새 리더는 옛 리더의 전원을
///   끄지 않는다(새 임기는 갱신 기록 없이 시작하고 갱신 기록이 없는 노드는 끄지 않는다). 옛 리더는 리스가 한도보다 오래 끊겼으므로
///   자기 HA VM을 강제로 끄는 것이 설계대로다(그 사이 다른 노드가 켰을 수 있다) — 그 일을 보고에 적고, 끈 VM이 같은 노드에서 다시
///   켜지는지(두 노드에서 돌지 않는지) 본다.
/// - 양성 대조: 따르미 하나를 한도보다 길게 멈추면 리더가 그 노드의 펜싱 장치로 전원을 끄고(표시 파일, 노드 끄기 Task) 그 HA VM을
///   다른 노드에서 켠다 — 위의 "전원 끄기 없음" 단언이 설정이 죽어서 통과한 것이 아님을 보인다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pausing_a_node_does_not_fence_anyone() {
    let _serial = SERIAL.lock().await;
    let nodes = three(PAUSE_CONFIG).await;
    let ids = node_ids(&nodes).await;
    let apis: Vec<Api> = nodes.iter().map(Api::of).collect();

    // 노드마다 HA VM 하나와 전원 펜싱 장치
    let marks = tempfile::tempdir().unwrap();
    for (d, id) in nodes.iter().zip(&ids) {
        let vm = format!("ha-{}", d.name);
        nodes[0]
            .ctl(&[
                "vm", "create", &vm, "--memory", "128", "--node", &d.name, "--ha", "--start",
            ])
            .await
            .unwrap();
        let mark = marks.path().join(&d.name);
        let fence = json!({ "methods": [{
            "kind": "command",
            "off": format!("touch {}", mark.display()),
            "status": format!("if [ -f {0} ]; then echo off; else echo on; fi", mark.display()),
        }] });
        let file = marks.path().join(format!("{}.json", d.name));
        std::fs::write(&file, fence.to_string()).unwrap();
        nodes[0]
            .ctl(&[
                "node",
                "fence",
                "set",
                &d.name,
                "-f",
                file.to_str().unwrap(),
            ])
            .await
            .unwrap();
        eventually(&format!("{vm} running on {}", d.name), || async {
            ha_vm_runs_on(&apis[0], &vm, id).await
        })
        .await;
    }
    let powered_off = || {
        std::fs::read_dir(marks.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| !e.file_name().to_string_lossy().ends_with(".json"))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };

    // 따르미 4초
    const FOLLOWER_PAUSE: Duration = Duration::from_secs(4);
    let l = leader_index(&nodes, &ids).await;
    let f = (l + 1) % 3;
    let term = raft(&nodes[l]).await.unwrap()["term"].clone();
    nodes[f].pause(true);
    tokio::time::sleep(FOLLOWER_PAUSE).await;
    let paused_age = lease_age(&nodes[l], &ids[f]).await.unwrap_or_default();
    nodes[f].pause(false);
    let resumed = Instant::now();
    eventually("the paused follower's lease is fresh again", || async {
        lease_age_at_leader(&nodes, &ids[f])
            .await
            .is_some_and(|a| a < 3000)
    })
    .await;
    let lease_back = resumed.elapsed();
    // 펜싱 한도 10초에서 갱신 간격 1초·멈춤·돌아오기까지를 뺀 여유
    let follower_margin_ms =
        10_000i64 - 1_000 - FOLLOWER_PAUSE.as_millis() as i64 - lease_back.as_millis() as i64;
    let now = leader_index(&nodes, &ids).await;
    let leader_kept = now == l;
    let term_after = raft(&nodes[now]).await.unwrap()["term"].clone();
    eventually("the paused follower takes writes", || async {
        matches!(
            apis[f].create_group("after-follower-pause").await,
            Ok((201, _))
        )
    })
    .await;
    // 펜싱 한도 안의 멈춤: 아무도 펜싱하지 않았고 HA VM은 제자리에서 돈다.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(fencing_in_logs(&nodes), None, "follower pause");
    assert_eq!(powered_off(), Vec::<String>::new(), "follower pause");
    for (d, id) in nodes.iter().zip(&ids) {
        assert!(
            ha_vm_runs_on(&apis[l], &format!("ha-{}", d.name), id).await,
            "follower pause: ha-{} moved or stopped",
            d.name
        );
    }

    // 리더 12초
    let l = leader_index(&nodes, &ids).await;
    let others: Vec<usize> = (0..3).filter(|i| *i != l).collect();
    let paused = Instant::now();
    nodes[l].pause(true);
    let (election, new_leader) = wait_new_leader(&nodes, &others, Some(&ids[l]), paused).await;
    let (status, body) = apis[others[0]]
        .create_group("during-leader-pause")
        .await
        .unwrap();
    assert_eq!(status, 201, "{body}");
    tokio::time::sleep(Duration::from_secs(12).saturating_sub(paused.elapsed())).await;
    nodes[l].pause(false);
    let resumed = Instant::now();
    eventually("the old leader follows the new one", || async {
        leader_seen(&nodes[l]).await.as_deref() == Some(new_leader.as_str())
    })
    .await;
    let stepped_down = resumed.elapsed();
    let caught_up = wait_all_have(&apis, &["during-leader-pause".into()], resumed).await;
    let n = ids.iter().position(|id| *id == new_leader).unwrap();
    eventually("all three leases are fresh", || async {
        let mut fresh = true;
        for id in &ids {
            fresh &= lease_age(&nodes[n], id).await.is_some_and(|a| a < 3000);
        }
        fresh
    })
    .await;
    // 리스가 모두 새로워진 뒤 한도(10초)보다 길게 지켜본다. 아무 노드의 전원도 끄지 않고(표시 파일·노드 끄기 Task·로그
    // 없음), 멈추지 않은 노드는 자기 펜싱을 하지 않는다. 리뷰 2에서 이 자리의 "잘못된 전원 펜싱"으로 보였던 것은 시험의 차례
    // 잘못이었다 — 아래 양성 대조(따르미를 한도보다 길게 멈춤)가 이 단언보다 먼저 돌아 그 따르미가 끄였다.
    tokio::time::sleep(Duration::from_secs(15)).await;
    let wrong = powered_off();
    assert!(
        wrong.is_empty(),
        "wrong power fencing after the leader pause: {wrong:?}"
    );
    assert_eq!(power_off_tasks(&apis[n]).await, 0);
    assert!(
        !nodes[n].log().contains("powering off a node"),
        "the new leader tried to power off a node"
    );
    for &o in &others {
        assert!(
            !nodes[o].log().contains("HA lease lost"),
            "{} fenced itself during the leader pause",
            nodes[o].name
        );
    }
    let self_fenced = nodes[l].log().contains("HA lease lost");
    // HA VM은 모두 제 노드에서 돈다(옛 리더가 자기 VM을 껐으면 같은 노드에서 다시 켠다 — 옮기지 않는다).
    for (d, id) in nodes.iter().zip(&ids) {
        let vm = format!("ha-{}", d.name);
        eventually(
            &format!("leader pause: {vm} running on {}", d.name),
            || async { ha_vm_runs_on(&apis[n], &vm, id).await },
        )
        .await;
    }

    // 양성 대조(위 단언들 뒤에): 따르미 하나를 한도보다 길게 멈추면 전원을 끈다.
    let victim = (0..3).find(|&i| i != n);
    let mut powered_off_after = None;
    if let Some(victim) = victim {
        let mark = marks.path().join(&nodes[victim].name);
        let paused = Instant::now();
        let before = power_off_tasks(&apis[n]).await;
        nodes[victim].pause(true);
        let deadline = Instant::now() + Duration::from_secs(60);
        while !mark.exists() {
            assert!(
                Instant::now() < deadline,
                "{} was not powered off while paused",
                nodes[victim].name
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        powered_off_after = Some(paused.elapsed().as_millis() as u64);
        let vm = format!("ha-{}", nodes[victim].name);
        eventually(&format!("{vm} restarted on another node"), || async {
            match apis[n].get(&format!("/vms/{vm}")).await {
                Ok((200, v)) => {
                    v["status"]["phase"] == "running" && v["status"]["node"] != ids[victim].as_str()
                }
                _ => false,
            }
        })
        .await;
        assert!(power_off_tasks(&apis[n]).await > before);
        nodes[victim].pause(false);
    }
    report(
        "pause",
        json!({
            "ha_vms": 3,
            "power_fence_devices": 3,
            "follower_pause_s": FOLLOWER_PAUSE.as_secs(),
            "follower_fence_margin_ms": follower_margin_ms,
            "follower_lease_age_ms_at_resume": paused_age,
            "follower_lease_fresh_after_ms": lease_back.as_millis() as u64,
            "follower_pause_kept_leader": leader_kept,
            "follower_pause_term": [term, term_after],
            "follower_pause_fencing": false,
            "leader_pause_s": 12,
            "leader_pause_election_ms": election.as_millis() as u64,
            "old_leader_follows_after_ms": stepped_down.as_millis() as u64,
            "old_leader_caught_up_ms": caught_up.as_millis() as u64,
            "old_leader_self_fenced_its_ha_vm": self_fenced,
            "leader_pause_power_off": false,
            "long_follower_pause_powered_off_after_ms": powered_off_after,
        }),
    );
}

// --- (f) Raft 파일 끝 잘림 ---

/// 데이터 디렉터리 안의 Raft 파일
fn raft_file(dir: &Path) -> PathBuf {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name() == Some(orbivisor_cluster::DB_FILE.as_ref()) {
                return path;
            }
        }
    }
    panic!("no {} in {}", orbivisor_cluster::DB_FILE, dir.display());
}

/// Raft 파일을 망가뜨리는 법
#[derive(Clone, Copy, Debug)]
enum Damage {
    /// 끝을 잘라 파일 길이를 바꾼다(redb는 영역 배치로 길이를 본다).
    Truncate,
    /// 길이는 그대로 두고 끝 페이지들을 0으로 덮는다(찢어진 쓰기 — 체크섬·복구 경로).
    ZeroTail,
}

/// 따르미를 SIGKILL하고 그 Raft 파일을 `damage`대로 망가뜨려 다시 켠다. 그 사이 다른 두 노드가 쓰기를 받는다. 다시 켠 노드는
/// 따라잡아 확인된 쓰기를 모두 보이거나, 분명한 오류로 켜지기를 거절해야 한다(조용히 옛 상태로 돌지 않는다). 어느 쪽이든 다른
/// 두 노드는 모든 쓰기를 가진다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_truncated_raft_file_catches_up_or_refuses_to_start() {
    damaged_raft_file(Damage::Truncate, "raft_truncate").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_raft_file_with_a_zeroed_tail_catches_up_or_refuses_to_start() {
    damaged_raft_file(Damage::ZeroTail, "raft_zero_tail").await;
}

async fn damaged_raft_file(damage: Damage, name: &str) {
    let _serial = SERIAL.lock().await;
    let mut nodes = three(CONFIG).await;
    let ids = node_ids(&nodes).await;
    let apis: Vec<Api> = nodes.iter().map(Api::of).collect();
    let l = leader_index(&nodes, &ids).await;
    let f = (l + 1) % 3;
    let mut acked = Vec::new();
    for i in 0..30 {
        let name = format!("before-{i}");
        assert_eq!(apis[l].create_group(&name).await.unwrap().0, 201);
        acked.push(name);
    }
    wait_all_have(&apis, &acked, Instant::now()).await;

    nodes[f].kill();
    let file = raft_file(&nodes[f].data_dir());
    let size = std::fs::metadata(&file).unwrap().len();
    let cut = (size / 4).min(64 << 10);
    match damage {
        Damage::Truncate => std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(size - cut)
            .unwrap(),
        Damage::ZeroTail => {
            use std::io::{Seek, SeekFrom, Write};
            let mut f = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
            f.seek(SeekFrom::Start(size - cut)).unwrap();
            f.write_all(&vec![0u8; cut as usize]).unwrap();
            f.sync_all().unwrap();
        }
    }
    for i in 0..10 {
        let name = format!("while-down-{i}");
        assert_eq!(apis[l].create_group(&name).await.unwrap().0, 201);
        acked.push(name);
    }

    let restarted = Instant::now();
    let outcome = match nodes[f].start_or_exit().await {
        None => {
            let took = wait_all_have(&apis, &acked, restarted).await;
            json!({ "outcome": "caught_up", "caught_up_ms": took.as_millis() as u64 })
        }
        Some(status) => {
            let log = nodes[f].log();
            assert!(!status.success(), "{log}");
            // 시작 거절 줄: 프로세스가 끝나며 찍는 마지막 `Error: …`(종료 중 다른 오류 줄과 섞이지 않게). 클러스터 저장소
            // (redb)를 말해야 한다 — 망가진 모양에 따라 "DB corrupted …" 또는 "store: database: I/O error …"다.
            let reason = log
                .lines()
                .rev()
                .find(|l| l.starts_with("Error: "))
                .unwrap_or_default()
                .to_string();
            let lower = reason.to_lowercase();
            assert!(
                lower.contains("store")
                    || lower.contains("database")
                    || lower.contains("corrupt")
                    || reason.contains(orbivisor_cluster::DB_FILE),
                "the refusal does not name the cluster store:\n{log}"
            );
            let alive: Vec<Api> = (0..3)
                .filter(|i| *i != f)
                .map(|i| apis[i].clone())
                .collect();
            wait_all_have(&alive, &acked, Instant::now()).await;
            json!({ "outcome": "refused", "reason": reason })
        }
    };
    let mut value = json!({
        "damage": format!("{damage:?}"),
        "file_bytes": size,
        "damaged_bytes": cut,
        "writes_acknowledged": acked.len(),
    });
    value
        .as_object_mut()
        .unwrap()
        .extend(outcome.as_object().unwrap().clone());
    report(name, value);
}
