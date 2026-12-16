//! 클러스터 업그레이드 조율 시험(계획 118): orbivisord 셋을 가짜 하이퍼바이저(`[test] fake_hypervisor`)로 띄우고, 꾸러미 단계는
//! 표시 파일로 흉내 내고 다시 켜기는 프로세스를 끝내는 시험 고리(`[test] fake_upgrade`)로 업그레이드를 끝까지 돌린다.
//!
//! - 노드 차례: 리더 마지막. 첫 노드의 꾸러미 단계가 실패하면(표시 파일 `fail-upgrade`) 업그레이드가 그 자리에서 멈추고
//!   (`blocked`), 표시를 지우고 다시 시도하면 이어 간다.
//! - 리더 노드를 다시 켜면 새 리더가 Raft의 상태로 이어 가 끝낸다(리더 바뀜).
//! - 비우기는 입장 제어를 거친 라이브 마이그레이션(가짜)으로 VM을 옮기고, 끝에 모든 VM이 돌고 유지보수가 풀려 있다.
//!
//! `cargo test -p orbivisord --features rolling-it --test rolling -- --nocapture`(Linux)
// macOS(HVF)는 라이브 마이그레이션을 받지 않으므로(API가 거절) Linux에서만 돈다.
#![cfg(all(feature = "rolling-it", target_os = "linux"))]

mod common;

use std::time::{Duration, Instant};

use common::Daemon;
use serde_json::{Value, json};

const CONFIG: &str = "[runtime]\napi_threads = 2\nwork_threads = 2\n[test]\nfake_hypervisor = true\nfake_upgrade = true\n";

/// 단계마다 기다리는 한도
const LIMIT: Duration = Duration::from_secs(300);

struct Api {
    http: reqwest::Client,
    servers: Vec<String>,
    token: String,
}

impl Api {
    /// 살아 있는 노드 아무 데서나(앞에서부터) 답을 받는다. 다시 켜지는 노드는 건너뛴다.
    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> anyhow::Result<Value> {
        let mut last = None;
        for s in &self.servers {
            let mut r = self
                .http
                .request(method.clone(), format!("{s}/api/v1{path}"))
                .bearer_auth(&self.token);
            if let Some(b) = body {
                r = r.json(b);
            }
            match r.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let v: Value = resp.json().await.unwrap_or(Value::Null);
                    if status.is_success() {
                        return Ok(v);
                    }
                    // 과반수를 기다리는 동안의 503은 다른 노드로
                    if status.is_server_error() {
                        last = Some(anyhow::anyhow!("{status}: {v}"));
                        continue;
                    }
                    anyhow::bail!("{status}: {v}");
                }
                Err(e) => last = Some(e.into()),
            }
        }
        Err(last.unwrap_or_else(|| anyhow::anyhow!("no server")))
    }

    async fn get(&self, path: &str) -> anyhow::Result<Value> {
        self.send(reqwest::Method::GET, path, None).await
    }

    async fn post(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.send(reqwest::Method::POST, path, Some(&body)).await
    }
}

/// 업그레이드가 `want` 상태가 될 때까지 기다린다. 기다리는 동안 스스로 끝난(다시 켜기) 데몬을 다시 띄운다.
async fn wait_state(api: &Api, nodes: &mut [Daemon], name: &str, want: &[&str]) -> Value {
    let t = Instant::now();
    let mut last = String::new();
    loop {
        for d in nodes.iter_mut() {
            if d.respawn_if_exited() {
                println!(
                    "rolling: {} exited for its restart; started it again",
                    d.name
                );
            }
        }
        if let Ok(u) = api.get(&format!("/cluster-upgrades/{name}")).await {
            let line = u["status"]["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| {
                    format!(
                        "{}={}/{}",
                        n["name"].as_str().unwrap(),
                        n["state"].as_str().unwrap(),
                        n["step"].as_str().unwrap()
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
            let line = format!("{} {line}", u["status"]["state"].as_str().unwrap());
            if line != last {
                println!("rolling: {line}");
                last = line;
            }
            if want.contains(&u["status"]["state"].as_str().unwrap()) {
                return u;
            }
        }
        if t.elapsed() >= LIMIT {
            let u = api.get(&format!("/cluster-upgrades/{name}")).await;
            let n = api.get("/nodes").await;
            panic!("timed out waiting for {want:?}: {last}\nupgrade: {u:?}\nnodes: {n:?}");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// 리더의 이름
async fn leader(api: &Api) -> String {
    let view = api.get("/cluster").await.unwrap();
    view["members"]
        .as_array()
        .and_then(|m| m.iter().find(|m| m["id"] == view["leader"]))
        .and_then(|m| m["name"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// 노드 `name`의 프로세스 시작 시각
async fn started_at(api: &Api, name: &str) -> Value {
    let list = api.get("/nodes").await.unwrap();
    list["items"]
        .as_array()
        .and_then(|i| i.iter().find(|n| n["name"] == name))
        .map(|n| n["status"]["started_at"].clone())
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn rolling_upgrade_with_a_failing_step_and_a_leader_change() {
    let mut nodes: Vec<Daemon> = (1..=3)
        .map(|i| Daemon::new(&format!("n{i}"), CONFIG))
        .collect();
    futures_util::future::join_all(nodes.iter_mut().map(|d| d.start())).await;
    nodes[0].init("rolling").await;
    nodes[0].login().await;
    for i in 1..nodes.len() {
        let url = nodes[0].ctl(&["cluster", "join-token"]).await.unwrap();
        nodes[i].join(url.trim()).await.unwrap();
    }
    let config: Value =
        serde_json::from_str(&std::fs::read_to_string(nodes[0].path("oplctl.json")).unwrap())
            .unwrap();
    let api = Api {
        http: reqwest::Client::builder()
            .tls_danger_accept_invalid_certs(true)
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap(),
        servers: nodes.iter().map(Daemon::server).collect(),
        token: config["token"].as_str().unwrap().to_string(),
    };
    let t = Instant::now();
    loop {
        let list = api.get("/nodes").await.unwrap();
        let items = list["items"].as_array().unwrap();
        let cluster = api.get("/cluster").await.unwrap();
        let voters = cluster["members"]
            .as_array()
            .map_or(0, |m| m.iter().filter(|m| m["voter"] == true).count());
        if items.len() == 3
            && voters == 3
            && items.iter().all(|n| {
                n["status"]["online"] == true
                    && n["status"]["features"]
                        .as_array()
                        .is_some_and(|f| f.iter().any(|f| f == "cluster-upgrade"))
            })
        {
            break;
        }
        assert!(t.elapsed() < LIMIT, "nodes did not come online: {list}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    // VM 여섯(디스크 없음)
    for i in 0..6 {
        api.post(
            "/vms",
            json!({"name": format!("vm{i}"), "spec": {"cpu": {"cores": 1}, "memory_mib": 64, "power": "running"}}),
        )
        .await
        .unwrap();
    }
    let t = Instant::now();
    loop {
        let vms = api.get("/vms").await.unwrap();
        if vms["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["status"]["phase"] == "running")
        {
            break;
        }
        assert!(t.elapsed() < LIMIT, "VMs did not start: {vms}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let first_leader = leader(&api).await;
    println!("rolling: leader {first_leader}");
    let leader_started = started_at(&api, &first_leader).await;
    assert!(!leader_started.is_null(), "leader started_at");

    // 계획: 리더가 마지막
    let plan = api.get("/cluster-upgrades/check").await.unwrap();
    assert_eq!(plan["can_start"], true, "{plan}");
    let order: Vec<String> = plan["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(order.last().unwrap(), &first_leader, "{plan}");

    // 첫 노드의 꾸러미 단계를 실패시킨다.
    let first = nodes.iter().position(|d| d.name == order[0]).unwrap();
    let marker = nodes[first].data_dir().join("fail-upgrade");
    std::fs::write(&marker, "apt is broken").unwrap();

    let up = api
        .post(
            "/cluster-upgrades",
            json!({"packages": "apt", "restart": "daemon"}),
        )
        .await
        .unwrap();
    let name = up["name"].as_str().unwrap().to_string();
    let blocked = wait_state(
        &api,
        &mut nodes,
        &name,
        &["blocked", "succeeded", "aborted"],
    )
    .await;
    assert_eq!(blocked["status"]["state"], "blocked", "{blocked}");
    let n0 = &blocked["status"]["nodes"][0];
    assert_eq!(n0["state"], "failed", "{blocked}");
    assert!(
        n0["error"].as_str().unwrap().contains("test hook"),
        "{blocked}"
    );
    // 고치고 다시 시도
    std::fs::remove_file(&marker).unwrap();
    api.post(
        &format!("/cluster-upgrades/{name}/actions/retry"),
        json!({}),
    )
    .await
    .unwrap();
    // 리더가 다시 시도를 받아 이어 갈 때까지(그 전에는 아직 blocked다)
    wait_state(
        &api,
        &mut nodes,
        &name,
        &["running", "succeeded", "aborted"],
    )
    .await;
    let done = wait_state(
        &api,
        &mut nodes,
        &name,
        &["succeeded", "aborted", "blocked"],
    )
    .await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    for n in done["status"]["nodes"].as_array().unwrap() {
        assert_eq!(n["state"], "done", "{done}");
        assert!(n["version_after"].is_string(), "{done}");
    }
    assert!(
        done["status"]["summary"]
            .as_str()
            .unwrap()
            .contains("3 node(s) upgraded"),
        "{done}"
    );
    // 처음 리더 프로세스가 업그레이드 가운데 끝나고 다시 켜졌는데도 업그레이드가 Raft의 상태로 이어져 끝났다.
    // (다시 켜진 처음 리더가 다시 리더로 뽑힐 수 있어 리더 이름은 단언하지 않는다.)
    println!("rolling: leader after {}", leader(&api).await);
    assert_ne!(
        started_at(&api, &first_leader).await,
        leader_started,
        "the first leader restarted during the upgrade"
    );
    // 모든 VM이 돌고, 유지보수는 풀렸다. 옮긴 VM이 있다.
    let moved: usize = done["status"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["moved"].as_array().map_or(0, Vec::len))
        .sum();
    assert!(moved > 0, "{done}");
    let t = Instant::now();
    loop {
        for d in nodes.iter_mut() {
            d.respawn_if_exited();
        }
        let vms = api.get("/vms").await.unwrap();
        let nodes_list = api.get("/nodes").await.unwrap();
        let running = vms["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["status"]["phase"] == "running");
        let free = nodes_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["spec"]["maintenance"] != true);
        if running && free {
            break;
        }
        assert!(
            t.elapsed() < LIMIT,
            "VMs or maintenance not settled: {vms} {nodes_list}"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    // 이동은 입장 제어를 거쳤다(데몬 기록의 "migration admitted").
    assert!(
        nodes.iter().any(|d| d.log().contains("migration admitted")),
        "no admitted migration in the logs"
    );
    for d in nodes.iter_mut() {
        d.stop();
    }
}
