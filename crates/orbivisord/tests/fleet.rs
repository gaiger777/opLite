//! 데몬 규모 시험(계획 112 설계 `docs/superpowers/specs/2026-12-16-plan112-scale-design.md`): 한 기계에 orbivisord `FLEET_NODES`개
//! (기본 32, 가짜 하이퍼바이저 `[test] fake_hypervisor` — QEMU 없음)를 띄워 합류하고, VM `FLEET_VMS`대(기본 2000, 디스크·NIC 없음)를
//! 동시 `FLEET_CONCURRENCY`(기본 32)로 모든 노드의 API에 나눠 만들어 켠 뒤 읽기·멈춤 상태·지켜보기(`/watch` 구독 `FLEET_WATCHERS`개,
//! 기본 64)·끄기·지우기를 잰다. 숫자는 표준 출력(`fleet …` 줄)과 `FLEET_REPORT`(JSON)에 적는다.
//!
//! 판정은 회귀만 잡는다: 모든 노드 합류·online, 모든 VM 만들기·켜기·끄기·지우기 성공, 지켜보기에서 빠진 사건 없음, 읽기 실패 없음.
//!
//! `FLEET_NODES=64 FLEET_VMS=5000 FLEET_REPORT=/tmp/fleet.json cargo test --release -p orbivisord --features fleet-it --test fleet -- --nocapture`
#![cfg(feature = "fleet-it")]

mod common;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::Daemon;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// 노드 설정: 데몬 수십 개가 한 기계의 코어를 나눠 쓰므로 실행기 스레드를 둘씩(기본은 CPU 절반씩), 저장소 캐시를 16 MiB로 둔다.
const CONFIG: &str = "[runtime]\napi_threads = 2\nwork_threads = 2\nstore_cache_mib = 16\n[test]\nfake_hypervisor = true\n";

/// 투표 멤버 수(설정 `voters` 기본값)
const VOTERS: usize = 5;

/// 모든 VM이 켜지기·사라지기·사건이 닿기를 기다리는 한도
const PHASE_LIMIT: Duration = Duration::from_secs(600);

/// `check`가 참이 될 때까지 500 ms마다 본다(한도 [`PHASE_LIMIT`]). 기다린 시간을 돌려준다.
async fn wait_for<F, Fut>(what: &str, mut check: F) -> Duration
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let t = Instant::now();
    while !check().await {
        assert!(t.elapsed() < PHASE_LIMIT, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    t.elapsed()
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// 백분위(0~1, 밀리초)
fn percentile(ms: &[f64], p: f64) -> f64 {
    if ms.is_empty() {
        return 0.0;
    }
    let mut v = ms.to_vec();
    v.sort_by(f64::total_cmp);
    let i = ((p * v.len() as f64).ceil() as usize).clamp(1, v.len()) - 1;
    v[i]
}

/// 지연 표본의 요약(밀리초)
fn summary(ms: &[f64]) -> Value {
    json!({
        "n": ms.len(),
        "p50_ms": round(percentile(ms, 0.5)),
        "p99_ms": round(percentile(ms, 0.99)),
        "max_ms": round(ms.iter().copied().fold(0.0, f64::max)),
    })
}

fn round(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// 프로세스의 (RSS KiB, 누적 CPU 초). Linux는 `/proc`, 그 밖(macOS)은 `ps`.
fn proc_stats(pid: u32) -> (u64, f64) {
    if cfg!(target_os = "linux") {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
        let rss = status
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:"))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        // 명령 이름(괄호) 뒤의 칸: utime·stime은 14·15번째(괄호 뒤로 12·13번째)
        let rest: Vec<&str> = stat
            .rsplit_once(')')
            .map(|(_, r)| r.split_whitespace().collect())
            .unwrap_or_default();
        let tick = |i: usize| {
            rest.get(i)
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0)
        };
        (rss, (tick(11) + tick(12)) / 100.0)
    } else {
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=,time=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let mut it = text.split_whitespace();
        let rss = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        // [[hh:]mm:]ss.cc
        let cpu = it.next().map_or(0.0, |t| {
            t.split(':').fold(0.0, |acc, part| {
                acc * 60.0 + part.parse::<f64>().unwrap_or(0.0)
            })
        });
        (rss, cpu)
    }
}

/// 노드마다 누적 CPU 초
fn cpu_seconds(pids: &[u32]) -> Vec<f64> {
    pids.iter().map(|&p| proc_stats(p).1).collect()
}

/// 구간 동안의 CPU 사용(코어 하나 = 100 %): 리더와 모든 노드의 합
fn cpu_window(before: &[f64], pids: &[u32], since: Instant, leader: usize) -> Value {
    let after = cpu_seconds(pids);
    let secs = since.elapsed().as_secs_f64();
    let pct: Vec<f64> = before
        .iter()
        .zip(&after)
        .map(|(b, a)| (a - b) / secs * 100.0)
        .collect();
    json!({
        "leader_cpu_pct": round(pct[leader]),
        "all_cpu_pct": round(pct.iter().sum()),
    })
}

/// 데이터 디렉터리 안의 Raft 파일 크기(바이트)
fn raft_bytes(dir: &Path) -> u64 {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name() == Some(orbivisor_cluster::DB_FILE.as_ref()) {
                return std::fs::metadata(&path).map_or(0, |m| m.len());
            }
        }
    }
    0
}

/// 제어 소켓의 `GET /v1/test/raft`
async fn raft_state(d: &Daemon) -> Value {
    reqwest::Client::builder()
        .unix_socket(d.path("opld.sock"))
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
        .get("http://opld/v1/test/raft")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

/// 노드마다 API 주소와 공유 토큰(노드 1에 로그인한 것 — 토큰은 클러스터 리소스라 모든 노드가 받는다)
#[derive(Clone)]
struct Api {
    http: reqwest::Client,
    servers: Vec<String>,
    token: String,
}

impl Api {
    fn url(&self, node: usize, path: &str) -> String {
        format!("{}/api/v1{path}", self.servers[node % self.servers.len()])
    }

    async fn get(&self, node: usize, path: &str) -> anyhow::Result<Value> {
        let resp = self
            .http
            .get(self.url(node, path))
            .bearer_auth(&self.token)
            .send()
            .await?;
        anyhow::ensure!(resp.status().is_success(), "GET {path}: {}", resp.status());
        Ok(resp.json().await?)
    }

    /// 한 번 보내고 (상태, 지연)
    async fn send(
        &self,
        method: reqwest::Method,
        node: usize,
        path: &str,
        body: Option<&Value>,
    ) -> (u16, Duration, String) {
        let t = Instant::now();
        let mut req = self
            .http
            .request(method, self.url(node, path))
            .bearer_auth(&self.token);
        if let Some(body) = body {
            req = req.json(body);
        }
        match req.send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let text = if status >= 300 {
                    resp.text().await.unwrap_or_default()
                } else {
                    String::new()
                };
                (status, t.elapsed(), text)
            }
            Err(e) => (0, t.elapsed(), e.to_string()),
        }
    }
}

/// 이름마다 동시 `concurrency`로 `op`를 부르고 (이름, 상태, 끝난 시각, 지연)을 모은다. 노드는 이름 순번으로 돌아가며 고른다.
async fn fan_out<F, Fut>(
    names: &[String],
    concurrency: usize,
    op: F,
) -> Vec<(String, u16, Instant, Duration, String)>
where
    F: Fn(usize, String) -> Fut + Clone + Send + 'static,
    Fut: std::future::Future<Output = (u16, Duration, String)> + Send,
{
    let gate = Arc::new(Semaphore::new(concurrency));
    let mut jobs = Vec::with_capacity(names.len());
    for (i, name) in names.iter().cloned().enumerate() {
        let gate = gate.clone();
        let op = op.clone();
        jobs.push(tokio::spawn(async move {
            let _permit = gate.acquire_owned().await.unwrap();
            let (status, took, err) = op(i, name.clone()).await;
            (name, status, Instant::now(), took, err)
        }));
    }
    let mut out = Vec::with_capacity(jobs.len());
    for job in jobs {
        out.push(job.await.unwrap());
    }
    out
}

/// 요청 결과의 요약: 초당 처리·지연·실패(처음 몇 개의 글)
fn report_requests(
    what: &str,
    results: &[(String, u16, Instant, Duration, String)],
    ok: impl Fn(u16) -> bool,
    wall: Duration,
) -> Value {
    let lat: Vec<f64> = results.iter().map(|r| ms(r.3)).collect();
    let failures: Vec<String> = results
        .iter()
        .filter(|r| !ok(r.1))
        .map(|r| {
            format!(
                "{} {} {}",
                r.0,
                r.1,
                r.4.chars().take(600).collect::<String>()
            )
        })
        .collect();
    let rate = results.len() as f64 / wall.as_secs_f64();
    let s = summary(&lat);
    println!(
        "fleet {what}: {} in {:.1}s = {:.1}/s, latency p50 {} ms p99 {} ms max {} ms, failures {}",
        results.len(),
        wall.as_secs_f64(),
        rate,
        s["p50_ms"],
        s["p99_ms"],
        s["max_ms"],
        failures.len()
    );
    for f in failures.iter().take(5) {
        println!("fleet {what} failure: {f}");
    }
    json!({
        "count": results.len(),
        "wall_s": round(wall.as_secs_f64()),
        "per_s": round(rate),
        "latency": s,
        "failures": failures.len(),
        "failure_samples": failures.iter().take(5).collect::<Vec<_>>(),
    })
}

/// 모든 VM 목록(이름 → (phase, node)). 목록은 노드 `node`에서 읽는다.
async fn vm_states(api: &Api, node: usize) -> anyhow::Result<HashMap<String, (String, String)>> {
    let list = api.get(node, "/vms").await?;
    Ok(list["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|vm| {
                    (
                        vm["name"].as_str().unwrap_or_default().to_string(),
                        (
                            vm["status"]["phase"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                            vm["status"]["node"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                        ),
                    )
                })
                .collect()
        })
        .unwrap_or_default())
}

/// 노드 하나에서 `/watch?kinds=vm` 구독을 열고, VM마다 `spec.power = stopped`인 사건을 처음 받은 시각을 모은다.
async fn open_watch(
    api: &Api,
    node: usize,
    since: u64,
    seen: Arc<Mutex<HashMap<String, Instant>>>,
    errors: Arc<Mutex<Vec<String>>>,
) -> tokio::task::JoinHandle<()> {
    let url = format!(
        "{}/api/v1/watch?kinds=vm&since={since}",
        api.servers[node % api.servers.len()].replacen("https", "wss", 1)
    );
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {}", api.token).parse().unwrap(),
    );
    let tls = native_tls::TlsConnector::builder()
        .danger_accept_invalid_certs(true)
        .build()
        .unwrap();
    let (mut ws, _) = tokio_tungstenite::connect_async_tls_with_config(
        req,
        None,
        false,
        Some(tokio_tungstenite::Connector::NativeTls(tls)),
    )
    .await
    .unwrap();
    tokio::spawn(async move {
        while let Some(msg) = ws.next().await {
            let text = match msg {
                Ok(Message::Text(text)) => text,
                Ok(Message::Close(_)) | Err(_) => break,
                Ok(_) => continue,
            };
            let at = Instant::now();
            let Ok(event) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            if event["type"] == "error" {
                errors.lock().unwrap().push(text.to_string());
                break;
            }
            let object = &event["resource"];
            if object["spec"]["power"] == "stopped"
                && let Some(name) = object["name"].as_str()
            {
                seen.lock().unwrap().entry(name.to_string()).or_insert(at);
            }
        }
    })
}

/// 끝날 때(실패해 패닉할 때도) 노드 로그를 `FLEET_LOGS`에 남긴다 — 임시 디렉터리는 데몬과 함께 지워진다. 데몬보다 뒤에
/// 만들어 먼저 버려진다.
struct SaveLogs(Vec<(String, PathBuf)>);

impl Drop for SaveLogs {
    fn drop(&mut self) {
        let Some(dir) = std::env::var_os("FLEET_LOGS").map(PathBuf::from) else {
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        for (name, log) in &self.0 {
            let _ = std::fs::copy(log, dir.join(format!("{name}.log")));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn fleet() {
    let n_nodes = env_usize("FLEET_NODES", 32).max(3);
    let n_vms = env_usize("FLEET_VMS", 2000);
    let n_watchers = env_usize("FLEET_WATCHERS", 64);
    let concurrency = env_usize("FLEET_CONCURRENCY", 32).max(1);
    let mut report = json!({
        "nodes": n_nodes,
        "vms": n_vms,
        "watchers": n_watchers,
        "concurrency": concurrency,
        "host": format!("{} {} cpus", std::env::consts::ARCH, std::thread::available_parallelism().map_or(0, |n| n.get())),
    });
    println!(
        "fleet start: {n_nodes} nodes, {n_vms} VMs, {n_watchers} watchers, concurrency {concurrency}"
    );

    // 1. 띄우기와 합류
    let mut nodes: Vec<Daemon> = (1..=n_nodes)
        .map(|i| Daemon::new(&format!("n{i:02}"), CONFIG))
        .collect();
    let _logs = SaveLogs(
        nodes
            .iter()
            .map(|d| (d.name.clone(), d.path("opld.log")))
            .collect(),
    );
    let t = Instant::now();
    futures_util::future::join_all(nodes.iter_mut().map(|d| d.start())).await;
    let spawn_s = t.elapsed().as_secs_f64();
    nodes[0].init("fleet").await;
    nodes[0].login().await;
    // 오버커밋 한도(기본 vCPU ×4 — 이 기계의 스레드 10이면 노드마다 vCPU 40)로는 VM 수천 대가 들어가지 않는다(넘으면 409
    // `no_node`). 가짜 하이퍼바이저라 한도를 가장 높게(×16) 둔다.
    nodes[0]
        .ctl(&["settings", "set", "overcommit.cpu=16"])
        .await
        .unwrap();
    let mut joins = Vec::new();
    let t_join = Instant::now();
    for i in 1..n_nodes {
        let url = nodes[0].ctl(&["cluster", "join-token"]).await.unwrap();
        let t = Instant::now();
        nodes[i]
            .join(url.trim())
            .await
            .unwrap_or_else(|e| panic!("join n{:02}: {e:#}", i + 1));
        joins.push(ms(t.elapsed()));
    }
    let join_wall = t_join.elapsed();
    let config: Value =
        serde_json::from_str(&std::fs::read_to_string(nodes[0].path("oplctl.json")).unwrap())
            .unwrap();
    let api = Api {
        http: reqwest::Client::builder()
            .tls_danger_accept_invalid_certs(true)
            .timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(concurrency)
            .build()
            .unwrap(),
        servers: nodes.iter().map(Daemon::server).collect(),
        token: config["token"].as_str().unwrap().to_string(),
    };
    let t = Instant::now();
    wait_for("every node online", || async {
        api.get(0, "/nodes").await.is_ok_and(|list| {
            list["items"].as_array().is_some_and(|items| {
                items.len() == n_nodes && items.iter().all(|n| n["status"]["online"] == true)
            })
        })
    })
    .await;
    let online_s = t.elapsed().as_secs_f64();
    // 역할이 자리 잡기까지: 리더의 `VoterKeeper`가 1초마다 하나씩 대기 learner를 둘만 남기고 관찰 노드로 내린다.
    let t = Instant::now();
    let learners_left = n_nodes.saturating_sub(VOTERS).min(2);
    let nodes0 = &nodes[0];
    wait_for("roles settled", || async {
        let status = nodes0.ctl_json(&["cluster", "status"]).await;
        status["members"].as_array().is_some_and(|m| {
            m.iter().filter(|m| m["role"] == "learner").count() == learners_left
                && m.iter().filter(|m| m["role"] == "voter").count() == VOTERS.min(n_nodes)
        })
    })
    .await;
    let settle_s = t.elapsed().as_secs_f64();
    // 역할: 노드마다 Raft 상태(리더·투표 멤버)를 묻고, 클러스터 상태의 역할 열을 센다.
    let mut ids = Vec::new();
    for d in &nodes {
        ids.push(
            raft_state(d).await["node"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
    }
    let status = nodes[0].ctl_json(&["cluster", "status"]).await;
    let mut roles: BTreeMap<String, usize> = BTreeMap::new();
    for m in status["members"].as_array().into_iter().flatten() {
        *roles
            .entry(m["role"].as_str().unwrap_or("?").to_string())
            .or_default() += 1;
    }
    let leader_id = raft_state(&nodes[0]).await["leader"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let leader = ids.iter().position(|id| *id == leader_id).unwrap_or(0);
    let voters: HashSet<String> = raft_state(&nodes[leader]).await["voters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let voter = (0..n_nodes)
        .find(|&i| i != leader && voters.contains(&ids[i]))
        .unwrap_or(leader);
    let observer = (0..n_nodes)
        .rev()
        .find(|&i| roles.contains_key("observer") && !voters.contains(&ids[i]))
        .unwrap_or(voter);
    println!(
        "fleet join: spawn {spawn_s:.1}s, {} joins in {:.1}s (p50 {} ms p99 {} ms max {} ms), all online after {online_s:.1}s, roles settled after {settle_s:.1}s: {roles:?}, leader n{:02}",
        joins.len(),
        join_wall.as_secs_f64(),
        round(percentile(&joins, 0.5)),
        round(percentile(&joins, 0.99)),
        round(joins.iter().copied().fold(0.0, f64::max)),
        leader + 1
    );
    report["join"] = json!({
        "spawn_s": round(spawn_s),
        "wall_s": round(join_wall.as_secs_f64()),
        "latency": summary(&joins),
        "online_s": round(online_s),
        "roles_settled_s": round(settle_s),
        "roles": roles,
    });

    // 2. 만들기(켜진 채로 — 스케줄러가 노드를 고른다)
    let names: Vec<String> = (0..n_vms).map(|i| format!("f{i:05}")).collect();
    let pids: Vec<u32> = nodes.iter().map(|d| d.pid().unwrap()).collect();
    let cpu_before = cpu_seconds(&pids);
    let t = Instant::now();
    // 켜짐 감시는 만들기와 함께 돈다(만들기가 끝난 뒤에야 보면 일찍 만든 VM의 지연이 부풀려진다).
    let poller = {
        let api = api.clone();
        tokio::spawn(async move {
            let mut running_at: HashMap<String, Instant> = HashMap::new();
            let mut placement: HashMap<String, usize> = HashMap::new();
            let mut list_failures = 0;
            while running_at.len() < n_vms {
                match vm_states(&api, leader).await {
                    Ok(states) => {
                        let now = Instant::now();
                        for (name, (phase, node)) in states {
                            if phase == "running" && !running_at.contains_key(&name) {
                                running_at.insert(name, now);
                                *placement.entry(node).or_default() += 1;
                            }
                        }
                    }
                    Err(_) => list_failures += 1,
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            (running_at, placement, list_failures)
        })
    };
    let created = {
        let api = api.clone();
        fan_out(&names, concurrency, move |i, name| {
            let api = api.clone();
            async move {
                let body = json!({
                    "name": name,
                    "spec": {"cpu": {"cores": 1}, "memory_mib": 64, "power": "running"},
                });
                api.send(reqwest::Method::POST, i, "/vms", Some(&body))
                    .await
            }
        })
        .await
    };
    let create_wall = t.elapsed();
    report["create"] = report_requests("create", &created, |s| s == 201, create_wall);
    let created_at: HashMap<String, Instant> = created
        .iter()
        .filter(|r| r.1 == 201)
        .map(|r| (r.0.clone(), r.2))
        .collect();
    assert_eq!(created_at.len(), n_vms, "every VM create must succeed");

    // 3. 켜지기: 만들기와 함께 도는 감시가 리더의 목록을 500 ms마다 읽어 VM마다 처음 running으로 본 시각과 노드를 적었다.
    let (running_at, placement, list_failures) = tokio::time::timeout(PHASE_LIMIT, poller)
        .await
        .unwrap_or_else(|_| panic!("not every VM was running after {PHASE_LIMIT:?}"))
        .unwrap();
    let all_running_s = t.elapsed().as_secs_f64();
    let busy = cpu_window(&cpu_before, &pids, t, leader);
    println!("fleet cpu create→all running: {busy}");
    let delays: Vec<f64> = running_at
        .iter()
        .map(|(name, at)| ms(at.saturating_duration_since(created_at[name])))
        .collect();
    // 역할별 배치: 클러스터 상태의 멤버(id = 노드 id)로 VM이 놓인 노드의 역할과 이름을 찾는다.
    let status = nodes[0].ctl_json(&["cluster", "status"]).await;
    let members: HashMap<String, (String, String)> = status["members"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            (
                m["id"].as_str().unwrap_or_default().to_string(),
                (
                    m["name"].as_str().unwrap_or("?").to_string(),
                    m["role"].as_str().unwrap_or("?").to_string(),
                ),
            )
        })
        .collect();
    let mut by_role: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for (_, role) in members.values() {
        by_role.entry(role.clone()).or_default().0 += 1;
    }
    let mut spread: Vec<(String, usize)> = placement
        .iter()
        .map(|(id, count)| {
            let (name, role) = members.get(id).cloned().unwrap_or(("?".into(), "?".into()));
            by_role.entry(role.clone()).or_default().1 += count;
            (format!("{name}({role})"), *count)
        })
        .collect();
    spread.sort();
    println!("fleet placement: by role (nodes, VMs) {by_role:?}; {spread:?}");
    let per_node: Vec<usize> = placement.values().copied().collect();
    let (pmin, pmax) = (
        per_node.iter().copied().min().unwrap_or(0),
        per_node.iter().copied().max().unwrap_or(0),
    );
    let s = summary(&delays);
    println!(
        "fleet running: all {n_vms} running {all_running_s:.1}s after the first create; create→running p50 {} ms p99 {} ms max {} ms (list read every 500 ms); VMs per node {pmin}..{pmax} on {} nodes; list failures {list_failures}",
        s["p50_ms"],
        s["p99_ms"],
        s["max_ms"],
        per_node.len()
    );
    report["running"] = json!({
        "cpu": busy,
        "all_running_s": round(all_running_s),
        "create_to_running": s,
        "per_node_min": pmin,
        "per_node_max": pmax,
        "nodes_used": per_node.len(),
        "list_failures": list_failures,
    });

    // 4. 읽기: 리더·투표 멤버·관찰 노드에서 전체 목록과 VM 하나
    let mut reads = serde_json::Map::new();
    let mut read_failures = 0;
    for (role, node) in [("leader", leader), ("voter", voter), ("observer", observer)] {
        let (mut list, mut one) = (Vec::new(), Vec::new());
        for i in 0..50 {
            let (s, took, _) = api.send(reqwest::Method::GET, node, "/vms", None).await;
            if s == 200 {
                list.push(ms(took));
            } else {
                read_failures += 1;
            }
            let path = format!("/vms/{}", names[(i * 37) % n_vms.max(1)]);
            let (s, took, _) = api.send(reqwest::Method::GET, node, &path, None).await;
            if s == 200 {
                one.push(ms(took));
            } else {
                read_failures += 1;
            }
        }
        let (l, o) = (summary(&list), summary(&one));
        println!(
            "fleet read {role} n{:02}: GET /vms p50 {} ms p99 {} ms; GET /vms/{{name}} p50 {} ms p99 {} ms",
            node + 1,
            l["p50_ms"],
            l["p99_ms"],
            o["p50_ms"],
            o["p99_ms"]
        );
        reads.insert(role.into(), json!({"node": node + 1, "list": l, "get": o}));
    }
    report["read"] = Value::Object(reads);
    report["read_failures"] = json!(read_failures);

    // 5. 멈춤 상태 60초: CPU·RSS·Raft
    let before: Vec<(u64, f64)> = pids.iter().map(|&p| proc_stats(p)).collect();
    let idle = Duration::from_secs(env_usize("FLEET_IDLE_SECS", 60) as u64);
    tokio::time::sleep(idle).await;
    let after: Vec<(u64, f64)> = pids.iter().map(|&p| proc_stats(p)).collect();
    let cpu: Vec<f64> = before
        .iter()
        .zip(&after)
        .map(|(b, a)| (a.1 - b.1) / idle.as_secs_f64() * 100.0)
        .collect();
    let rss_mib: Vec<f64> = after.iter().map(|a| a.0 as f64 / 1024.0).collect();
    let others: Vec<f64> = (0..n_nodes)
        .filter(|&i| i != leader)
        .map(|i| cpu[i])
        .collect();
    let raft = raft_state(&nodes[leader]).await;
    let raft_mib = raft_bytes(&nodes[leader].data_dir()) as f64 / 1048576.0;
    let observer_raft_mib = raft_bytes(&nodes[observer].data_dir()) as f64 / 1048576.0;
    let total_cpu: f64 = cpu.iter().sum();
    let total_rss: f64 = rss_mib.iter().sum();
    println!(
        "fleet idle {}s: leader CPU {:.1}% RSS {:.0} MiB; other nodes CPU p50 {:.1}% max {:.1}%, RSS p50 {:.0} MiB max {:.0} MiB; all nodes CPU {:.0}% RSS {:.0} MiB; leader cluster.redb {raft_mib:.1} MiB (observer {observer_raft_mib:.1} MiB), raft last {} purged {}",
        idle.as_secs(),
        cpu[leader],
        rss_mib[leader],
        percentile(&others, 0.5),
        others.iter().copied().fold(0.0, f64::max),
        percentile(&rss_mib, 0.5),
        rss_mib.iter().copied().fold(0.0, f64::max),
        total_cpu,
        total_rss,
        raft["last_log_index"],
        raft["purged_index"],
    );
    report["idle"] = json!({
        "secs": idle.as_secs(),
        "leader_cpu_pct": round(cpu[leader]),
        "leader_rss_mib": round(rss_mib[leader]),
        "other_cpu_p50_pct": round(percentile(&others, 0.5)),
        "other_cpu_max_pct": round(others.iter().copied().fold(0.0, f64::max)),
        "rss_p50_mib": round(percentile(&rss_mib, 0.5)),
        "rss_max_mib": round(rss_mib.iter().copied().fold(0.0, f64::max)),
        "all_cpu_pct": round(total_cpu),
        "all_rss_mib": round(total_rss),
        "leader_raft_file_mib": round(raft_mib),
        "observer_raft_file_mib": round(observer_raft_mib),
        "raft_last_index": raft["last_log_index"],
        "raft_purged_index": raft["purged_index"],
    });

    // 6. 지켜보며 끄기: 구독 `n_watchers`개를 노드마다 고르게 열고 모든 VM을 끈다.
    let since = api.get(0, "/vms").await.unwrap()["revision"]
        .as_u64()
        .unwrap();
    let errors = Arc::new(Mutex::new(Vec::new()));
    let mut watchers = Vec::new();
    for w in 0..n_watchers {
        let seen = Arc::new(Mutex::new(HashMap::new()));
        let task = open_watch(&api, w, since, seen.clone(), errors.clone()).await;
        watchers.push((seen, task));
    }
    let cpu_before = cpu_seconds(&pids);
    let t = Instant::now();
    let stopped = {
        let api = api.clone();
        fan_out(&names, concurrency, move |i, name| {
            let api = api.clone();
            async move {
                api.send(
                    reqwest::Method::POST,
                    i,
                    &format!("/vms/{name}/actions/stop?mode=force"),
                    None,
                )
                .await
            }
        })
        .await
    };
    let stop_wall = t.elapsed();
    report["stop"] = report_requests("stop", &stopped, |s| s == 202, stop_wall);
    // 요청을 보낸 시각(끝난 시각 − 지연). 사건은 202 응답보다 먼저 닿기도 해서(쓰기가 적용된 뒤 응답이 돌아오는 사이) 보낸 시각부터 잰다.
    let accepted: HashMap<String, Instant> = stopped
        .iter()
        .filter(|r| r.1 == 202)
        .map(|r| (r.0.clone(), r.2 - r.3))
        .collect();
    assert_eq!(accepted.len(), n_vms, "every VM stop must be accepted");
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline
        && watchers
            .iter()
            .any(|(seen, _)| seen.lock().unwrap().len() < n_vms)
        && errors.lock().unwrap().is_empty()
    {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let mut fanout = Vec::new();
    let mut missed = 0;
    for (seen, task) in &watchers {
        let seen = seen.lock().unwrap();
        missed += n_vms - seen.len().min(n_vms);
        for (name, at) in seen.iter() {
            if let Some(ok) = accepted.get(name) {
                fanout.push(ms(at.saturating_duration_since(*ok)));
            }
        }
        task.abort();
    }
    let watch_errors = errors.lock().unwrap().clone();
    let s = summary(&fanout);
    println!(
        "fleet watch: {n_watchers} watchers × {n_vms} stops: request→event p50 {} ms p99 {} ms max {} ms; missed {missed}; errors {:?}",
        s["p50_ms"],
        s["p99_ms"],
        s["max_ms"],
        watch_errors.iter().take(3).collect::<Vec<_>>()
    );
    report["watch"] = json!({
        "request_to_event": s,
        "missed": missed,
        "errors": watch_errors.len(),
        "error_samples": watch_errors.iter().take(3).collect::<Vec<_>>(),
    });
    // 모두 꺼지기
    let t_off = Instant::now();
    wait_for("every VM stopped", || async {
        vm_states(&api, leader)
            .await
            .is_ok_and(|s| s.values().all(|(phase, _)| phase == "stopped"))
    })
    .await;
    report["stop"]["all_stopped_s"] = json!(round((t_off.elapsed() + stop_wall).as_secs_f64()));
    report["stop"]["cpu"] = cpu_window(&cpu_before, &pids, t, leader);
    println!("fleet cpu stop→all stopped: {}", report["stop"]["cpu"]);

    // 7. 지우기
    let cpu_before = cpu_seconds(&pids);
    let t = Instant::now();
    let deleted = {
        let api = api.clone();
        fan_out(&names, concurrency, move |i, name| {
            let api = api.clone();
            async move {
                api.send(reqwest::Method::DELETE, i, &format!("/vms/{name}"), None)
                    .await
            }
        })
        .await
    };
    let delete_wall = t.elapsed();
    report["delete"] =
        report_requests("delete", &deleted, |s| (200..300).contains(&s), delete_wall);
    wait_for("every VM gone", || async {
        vm_states(&api, leader).await.is_ok_and(|s| s.is_empty())
    })
    .await;
    report["delete"]["all_gone_s"] = json!(round(t.elapsed().as_secs_f64()));
    report["delete"]["cpu"] = cpu_window(&cpu_before, &pids, t, leader);
    println!("fleet cpu delete→all gone: {}", report["delete"]["cpu"]);

    if let Some(path) = std::env::var_os("FLEET_REPORT").map(PathBuf::from) {
        std::fs::write(&path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
        println!("fleet report: {}", path.display());
    }
    let failures = |k: &str| report[k]["failures"].as_u64().unwrap_or(0);
    assert_eq!(failures("stop"), 0);
    assert_eq!(failures("delete"), 0);
    assert_eq!(read_failures, 0, "reads must not fail");
    assert!(watch_errors.is_empty(), "watch errors: {watch_errors:?}");
    assert_eq!(missed, 0, "every watcher must see every stop");
}
