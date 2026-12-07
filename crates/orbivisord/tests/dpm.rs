//! DPM 여러 데몬 실제 시험(계획 93-8): 한 호스트의 opld 다섯(투표 멤버 셋·learner 둘)과 QEMU VM으로 대기·깨우기를 끝까지 본다.
//!
//! - learner 둘 가운데 A는 WoL로, B는 BMC(가짜 Redfish)로 깨운다. 대기에 들어가는 opld는 호스트를 끄는 대신 끝나고
//!   (`[test] host_poweroff = "exit"`), 가짜 WoL 수신기(UDP — `[test] wol_target`)는 매직 패킷의 MAC으로, 가짜 BMC는 `Reset On`으로
//!   그 opld를 다시 띄운다. 노드마다 가짜 `ip`가 MAC·주소(10.93.8.0/24)가 다른 `eth0`을 알린다(WoL 보낼 노드 고르기).
//! - 차례: 깨우기 시험(A WoL·B BMC) → `wake_verified` → auto → A 대기(VM 옮김·opld 끝남·`standby`) → 남은 노드에 들지 않는 큰 VM →
//!   자리 모자람 → A 깨움 → 큰 VM이 A에 놓임 → 미리 보기의 투표 멤버·로컬 디스크 VM 거절 → A 다시 대기 → 켜진 B kill -9 → 노드 장애로
//!   A 깨움 → A 비우는 중(`evacuating`) 리더 kill -9 → 새 리더가 이음(또는 되돌림) → 모드 off → 모두 깨어남.
//! - 시간을 줄이는 시험 고리: `[test] dpm_tick_secs = 1`(관리자 틱), `dpm_minute_secs = 1`(설정의 "분" = 1초 — 끄기 사이·깨운 뒤 다시
//!   끄기까지·자리 모자람 기억), `dpm_load_pct`(모든 노드의 CPU 기록 — 한 호스트라 실제 CPU로는 낮음 창을 믿을 수 없다), `power_w`(고정
//!   전력 — `/energy`의 W·대기 초).
//! - 큰 VM: 오버커밋 메모리 ×0.5(A만 ×1.0)로 두고 노드 메모리의 절반 + 512 MiB짜리 VM을 켠다(게스트 메모리는 만지지 않아 실제로 차지
//!   않는다).
//!
//! 걸린 때는 `PROBE dpm-it …` 줄로 찍는다. `cargo test -p orbivisord --features dpm-it --test dpm -- --nocapture`
//! QEMU(`qemu-it`와 같다)와 qemu-img가 필요하다. 이 Mac에서도 돈다(TCG).
#![cfg(feature = "dpm-it")]

#[path = "../../orbivisor-api/tests/common/fake_bmc.rs"]
#[allow(dead_code)]
mod fake_bmc;

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::Daemon;
use fake_bmc::Bmc;
use orbivisorctl::Client;
use serde_json::{Value, json};

/// 단계 하나의 한도
const STEP: Duration = Duration::from_secs(180);

/// 노드 수·투표 멤버 수
const NODES: usize = 5;

/// `[hypervisor]`: 한 호스트의 노드들은 스코프 이름이 겹치므로 스코프를 끈다. 이 Mac은 TCG(`migration.rs`와 같은 까닭).
fn hypervisor() -> &'static str {
    if cfg!(target_os = "macos") {
        "systemd_scope = false\naccel = \"tcg\""
    } else {
        "systemd_scope = false"
    }
}

fn mac(i: usize) -> String {
    format!("52:54:00:93:08:{:02x}", i + 1)
}

/// `ip -j -d addr show`만 가짜로 답하고(이 노드의 `eth0`) 나머지는 진짜 `ip`로 넘기는 스크립트
fn fake_ip(dir: &Path, i: usize) -> PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let json = json!([{
        "ifindex": 2, "ifname": "eth0", "flags": ["BROADCAST", "MULTICAST", "UP", "LOWER_UP"], "mtu": 1500,
        "operstate": "UP", "link_type": "ether", "address": mac(i),
        "addr_info": [{ "family": "inet", "local": format!("10.93.8.{}", i + 1), "prefixlen": 24 }]
    }]);
    let script = format!(
        "#!/bin/sh\nif [ \"$*\" = \"-j -d addr show\" ]; then\n  echo '{json}'\n  exit 0\nfi\n\
         for p in /usr/sbin/ip /sbin/ip /usr/bin/ip; do [ -x \"$p\" ] && exec \"$p\" \"$@\"; done\nexit 127\n"
    );
    let path = bin.join("ip");
    std::fs::write(&path, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

fn client_of(config: &Path) -> Client {
    let config: Value = serde_json::from_slice(&std::fs::read(config).unwrap()).unwrap();
    Client::new(
        config["server"].as_str().unwrap(),
        config["token"].as_str().map(str::to_string),
        config["ca_pem"].as_str().map(str::to_string),
    )
    .unwrap()
}

/// 한 노드: 데몬은 가짜 WoL·BMC도 다시 띄우므로 잠금 안에 둔다(기다림을 걸치지 않는다).
struct Node {
    name: String,
    id: String,
    daemon: Arc<Mutex<Daemon>>,
    client: Client,
    /// `oplctl` 로그인 파일
    ctl_config: PathBuf,
}

impl Node {
    async fn ctl(&self, args: &[&str]) -> anyhow::Result<String> {
        let mut argv = vec!["oplctl", "--config", self.ctl_config.to_str().unwrap()];
        argv.extend_from_slice(args);
        let mut out = Vec::new();
        orbivisorctl::run(argv, &mut out).await?;
        Ok(String::from_utf8(out).unwrap())
    }

    fn running(&self) -> bool {
        let mut d = self.daemon.lock().unwrap();
        d.is_running() && !d.exited()
    }

    fn kill(&self) {
        self.daemon.lock().unwrap().kill();
    }

    fn respawn(&self) -> bool {
        self.daemon.lock().unwrap().respawn_if_exited()
    }
}

struct Rig {
    nodes: Vec<Node>,
    started: Instant,
}

impl Rig {
    fn node(&self, name: &str) -> &Node {
        self.nodes.iter().find(|n| n.name == name).unwrap()
    }

    fn name_of(&self, id: &str) -> String {
        self.nodes
            .iter()
            .find(|n| n.id == id)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| id.to_string())
    }

    /// 돌고 있는 노드(`skip` 빼고)의 API
    fn api(&self, skip: &[&str]) -> &Client {
        &self
            .nodes
            .iter()
            .find(|n| !skip.contains(&n.name.as_str()) && n.running())
            .expect("no running node")
            .client
    }

    fn probe(&self, what: &str, since: Instant) {
        eprintln!(
            "PROBE dpm-it {what}: {:.1}s (test {:.0}s)",
            since.elapsed().as_secs_f64(),
            self.started.elapsed().as_secs_f64()
        );
    }

    /// 조건이 맞을 때까지(요청 오류는 아직 아님으로 본다)
    async fn until<F, Fut>(&self, what: &str, limit: Duration, mut check: F)
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<bool>>,
    {
        let deadline = Instant::now() + limit;
        let mut last = String::new();
        loop {
            match check().await {
                Ok(true) => return,
                Ok(false) => {}
                Err(e) => last = e.to_string(),
            }
            if Instant::now() > deadline {
                let dpm = self.api(&[]).get("/dpm").await.ok();
                panic!("timed out waiting for {what} (last error: {last})\nGET /dpm: {dpm:#?}");
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    async fn phase(&self, skip: &[&str], node: &str) -> anyhow::Result<String> {
        let p = self
            .api(skip)
            .get(&format!("/nodes/{node}/power-settings"))
            .await?;
        Ok(p["status"]["phase"].as_str().unwrap_or("").to_string())
    }

    async fn power(&self, skip: &[&str], node: &str) -> anyhow::Result<Value> {
        self.api(skip)
            .get(&format!("/nodes/{node}/power-settings"))
            .await
    }

    async fn online(&self, skip: &[&str], node: &str) -> anyhow::Result<bool> {
        let n = self.api(skip).get(&format!("/nodes/{node}")).await?;
        Ok(n["status"]["online"] == true)
    }

    /// 노드가 `phase`이고 온라인이 `online`일 때까지
    async fn wait_phase(&self, skip: &[&str], node: &str, phase: &str, online: bool) {
        self.until(&format!("{node} {phase}"), STEP, || async {
            Ok(self.phase(skip, node).await? == phase && self.online(skip, node).await? == online)
        })
        .await;
    }

    /// VM이 노드 `node`(이름)에서 돎
    async fn vm_on(&self, skip: &[&str], vm: &str) -> anyhow::Result<Option<String>> {
        let v = self.api(skip).get(&format!("/vms/{vm}")).await?;
        if v["status"]["phase"] != "running" {
            return Ok(None);
        }
        Ok(v["status"]["node"].as_str().map(|id| self.name_of(id)))
    }

    async fn leader(&self, skip: &[&str]) -> anyhow::Result<Option<String>> {
        let c = self.api(skip).get("/cluster").await?;
        Ok(c["leader"].as_str().map(|id| self.name_of(id)))
    }

    /// 리더 게시판의 최근 행동(종류, 노드 이름, 까닭)
    async fn actions(&self, skip: &[&str]) -> Vec<(String, String, String)> {
        let Ok(dpm) = self.api(skip).get("/dpm").await else {
            return Vec::new();
        };
        dpm["board"]["actions"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|a| {
                        let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
                        (s("action"), s("name"), s("detail"))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// 가짜 WoL 수신기: 매직 패킷(0xFF × 6 + MAC × 16)의 MAC인 노드의 opld가 끝났으면 다시 띄운다.
fn spawn_wol(
    socket: tokio::net::UdpSocket,
    daemons: Vec<(String, Arc<Mutex<Daemon>>)>,
    log: Arc<Mutex<Vec<String>>>,
) {
    tokio::spawn(async move {
        let mut buf = [0u8; 256];
        loop {
            let Ok((n, _)) = socket.recv_from(&mut buf).await else {
                return;
            };
            if n != 102 || buf[..6] != [0xff; 6] {
                continue;
            }
            let got: Vec<String> = buf[6..12].iter().map(|b| format!("{b:02x}")).collect();
            let got = got.join(":");
            for (mac, daemon) in &daemons {
                if *mac == got && daemon.lock().unwrap().respawn_if_exited() {
                    log.lock().unwrap().push(got.clone());
                }
            }
        }
    });
}

#[tokio::test]
async fn dpm_puts_a_learner_to_standby_and_wakes_it_for_need() {
    let started = Instant::now();
    let wol_socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let wol_target = wol_socket.local_addr().unwrap();
    let (bmc, bmc_url) = Bmc::start(1).await;

    // 다섯 노드: 노드 1이 만들고 투표 멤버를 셋으로 둔 뒤 나머지가 합류한다.
    let mut daemons: Vec<Daemon> = (0..NODES)
        .map(|i| {
            let config = format!(
                "[reconciler]\nacpi_timeout_secs = 5\n[migration]\nports = \"{a}-{b}\"\n\
                 [test]\nhost_poweroff = \"exit\"\nwol_target = \"{wol_target}\"\npower_w = 150\n\
                 dpm_tick_secs = 1\ndpm_minute_secs = 1\ndpm_load_pct = 5\n",
                a = 32100 + i * 10,
                b = 32109 + i * 10,
            );
            let mut d = Daemon::with_hypervisor(&format!("dpm{}", i + 1), &config, hypervisor());
            let bin = fake_ip(d.dir.path(), i);
            let path = std::env::var("PATH").unwrap_or_default();
            d.env
                .push(("PATH".into(), format!("{}:{path}", bin.display())));
            d
        })
        .collect();
    for d in &mut daemons {
        d.start().await;
    }
    daemons[0].init("dpm").await;
    daemons[0].login().await;
    daemons[0]
        .ctl(&["settings", "set", "voters=3"])
        .await
        .unwrap();
    let (password, fp) = (
        daemons[0].admin_password.clone().unwrap(),
        daemons[0].ca_fingerprint.clone().unwrap(),
    );
    for i in 1..NODES {
        let url = daemons[0].ctl(&["cluster", "join-token"]).await.unwrap();
        daemons[i].join(url.trim()).await.unwrap();
        daemons[i].login_with(&password, &fp).await;
    }
    let c0 = client_of(&daemons[0].path("oplctl.json"));
    let mut nodes = Vec::new();
    for d in daemons {
        let ctl_config = d.path("oplctl.json");
        let node = c0.get(&format!("/nodes/{}", d.name)).await.unwrap();
        nodes.push(Node {
            name: d.name.clone(),
            id: node["id"].as_str().unwrap().to_string(),
            client: client_of(&ctl_config),
            ctl_config,
            daemon: Arc::new(Mutex::new(d)),
        });
    }
    let rig = Rig { nodes, started };
    rig.until(
        "five nodes online, three voters, two learners",
        STEP,
        || async {
            let c = rig.api(&[]).get("/cluster").await?;
            let members = c["members"].as_array().cloned().unwrap_or_default();
            let nodes = rig.api(&[]).get("/nodes").await?;
            Ok(members.len() == NODES
                && members.iter().filter(|m| m["voter"] == true).count() == 3
                && members.iter().filter(|m| m["role"] == "learner").count() == 2
                && nodes["items"].as_array().unwrap().iter().all(|n| {
                    n["status"]["online"] == true
                        && !n["status"]["interfaces"]
                            .as_array()
                            .is_none_or(Vec::is_empty)
                }))
        },
    )
    .await;
    let cluster = rig.api(&[]).get("/cluster").await.unwrap();
    let mut learners: Vec<String> = cluster["members"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "learner")
        .map(|m| m["name"].as_str().unwrap().to_string())
        .collect();
    learners.sort();
    let voters: Vec<String> = rig
        .nodes
        .iter()
        .map(|n| n.name.clone())
        .filter(|n| !learners.contains(n))
        .collect();
    let (a, b) = (learners[0].clone(), learners[1].clone());
    let (a, b) = (a.as_str(), b.as_str());
    rig.probe(
        &format!("cluster up (voters {voters:?}, learners {a} {b})"),
        started,
    );

    // 가짜 WoL: MAC → 노드, 가짜 BMC: `Reset On` → B, B의 opld가 끝나면 BMC 전원은 Off
    let woken: Arc<Mutex<Vec<String>>> = Arc::default();
    spawn_wol(
        wol_socket,
        rig.nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (mac(i), n.daemon.clone()))
            .collect(),
        woken.clone(),
    );
    let b_daemon = rig.node(b).daemon.clone();
    *bmc.on_hook.lock().unwrap() = Some(Arc::new(move || {
        b_daemon.lock().unwrap().respawn_if_exited();
    }));
    {
        let (bmc, b_daemon) = (bmc.clone(), rig.node(b).daemon.clone());
        tokio::spawn(async move {
            loop {
                if b_daemon.lock().unwrap().exited() {
                    bmc.off.store(true, Ordering::SeqCst);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
    }
    let fence = std::env::temp_dir().join(format!("opl-dpm-fence-{}.json", std::process::id()));
    std::fs::write(
        &fence,
        json!({ "methods": [{ "kind": "redfish", "url": bmc_url, "user": "admin", "password": "pw" }] })
            .to_string(),
    )
    .unwrap();
    let n0 = &rig.nodes[0];
    n0.ctl(&["node", "fence", "set", b, "-f", fence.to_str().unwrap()])
        .await
        .unwrap();
    let a_index = rig.nodes.iter().position(|n| n.name == a).unwrap();
    let api = rig.api(&[]);
    api.put(
        &format!("/nodes/{a}/power-settings"),
        &json!({ "wake": [{ "kind": "wol", "mac": mac(a_index) }] }),
    )
    .await
    .unwrap();
    api.put(
        &format!("/nodes/{b}/power-settings"),
        &json!({ "wake": [{ "kind": "bmc" }] }),
    )
    .await
    .unwrap();

    // 1. 깨우기 시험: 대기에 넣고 3초 뒤 깨운다(모드 off — 손으로 넣은 대기는 DPM이 깨우지 않는다).
    for (node, method) in [(a, "wol"), (b, "bmc")] {
        let t = Instant::now();
        api.post(
            &format!("/nodes/{node}/power-test?wake_after_secs=3&ignore_limits=true"),
            &json!({}),
        )
        .await
        .unwrap();
        rig.wait_phase(&[node], node, "standby", false).await;
        assert!(
            !rig.node(node).running(),
            "{node} opld still runs in standby"
        );
        rig.probe(&format!("power-test {node} ({method}) standby"), t);
        rig.until(&format!("{node} woken and verified"), STEP, || async {
            let p = rig.power(&[node], node).await?;
            Ok(p["status"]["phase"] == "active"
                && p["status"]["wake_verified"]["method"] == method
                && rig.online(&[node], node).await?)
        })
        .await;
        rig.probe(&format!("power-test {node} ({method}) woken"), t);
    }
    assert_eq!(*woken.lock().unwrap(), [mac(a_index)]);
    assert!(
        bmc.reset_types().contains(&"On".to_string()),
        "{:?}",
        bmc.reset_types()
    );

    // 2. VM: A에 둘(대기에서 옮겨짐), 투표 멤버에 둘. B의 노드 로컬 풀에 디스크가 있는 꺼진 VM 하나(B는 후보 아님).
    for (vm, node) in [
        ("vm1", a),
        ("vm2", a),
        ("vm3", voters[0].as_str()),
        ("vm4", voters[1].as_str()),
    ] {
        let out = n0
            .ctl(&[
                "vm", "create", vm, "--memory", "128", "--node", node, "--start",
            ])
            .await
            .unwrap();
        assert!(out.contains("start done"), "{out}");
    }
    let local = tempfile::Builder::new()
        .prefix("opldpm")
        .tempdir_in("/tmp")
        .unwrap();
    let b_id = rig.node(b).id.clone();
    n0.ctl(&[
        "pool",
        "create",
        "local-b",
        "--path",
        local.path().to_str().unwrap(),
        "--node",
        &b_id,
    ])
    .await
    .unwrap();
    rig.until("pool local-b ready", STEP, || async {
        let n = rig.api(&[]).get(&format!("/nodes/{b}")).await?;
        Ok(n["status"]["pools"]["local-b"]["ready"] == true)
    })
    .await;
    n0.ctl(&[
        "volume", "create", "ld-root", "--pool", "local-b", "--size", "16M",
    ])
    .await
    .unwrap();
    n0.ctl(&[
        "vm", "create", "ld", "--memory", "128", "--disk", "ld-root", "--node", b,
    ])
    .await
    .unwrap();

    // 오버커밋: 메모리 ×0.5, A만 ×1.0 — 큰 VM은 A에만 든다.
    let a_id = rig.node(a).id.clone();
    api.patch(
        "/settings",
        &json!({ "overcommit": { "cpu_pct": 1600, "memory_pct": 50, "nodes": { a_id.clone(): { "memory_pct": 100 } } } }),
    )
    .await
    .unwrap();

    // 3. auto: 한가하면(고정 CPU 5 %) 끌 수 있는 learner A를 비우고 끈다.
    let t = Instant::now();
    api.patch(
        "/settings",
        &json!({ "energy": { "dpm": {
            "mode": "auto", "require_history": false, "min_on_hosts": 2, "off_window_mins": 20, "on_window_mins": 2,
            "off_cooldown_mins": 5, "min_on_mins": 10, "max_cycles_per_day": 10
        } } }),
    )
    .await
    .unwrap();
    rig.wait_phase(&[a], a, "standby", false).await;
    assert!(!rig.node(a).running());
    for vm in ["vm1", "vm2"] {
        let on = rig.vm_on(&[a], vm).await.unwrap();
        assert!(on.as_deref().is_some_and(|n| n != a), "{vm} on {on:?}");
    }
    let acts = rig.actions(&[a]).await;
    assert!(
        acts.iter().any(|(k, n, _)| k == "standby" && n == a),
        "{acts:?}"
    );
    rig.probe(&format!("auto standby of {a} (2 VMs moved)"), t);

    // 4. 큰 VM: 남은 노드(×0.5)에 들지 않아 거절 → 자리 모자람 → A를 깨움 → 다시 켜면 A에 놓인다.
    let node = rig.api(&[a]).get(&format!("/nodes/{a}")).await.unwrap();
    let big = node["status"]["memory_mib"].as_u64().unwrap() / 2 + 512;
    let big = big.to_string();
    n0.ctl(&["vm", "create", "big", "--memory", &big])
        .await
        .unwrap();
    let t = Instant::now();
    let err = n0.ctl(&["vm", "start", "big"]).await.unwrap_err();
    assert!(
        err.to_string().contains("no_node") || err.to_string().contains("capacity"),
        "{err}"
    );
    rig.wait_phase(&[], a, "active", true).await;
    let acts = rig.actions(&[]).await;
    assert!(
        acts.iter()
            .any(|(k, n, why)| k == "wake" && n == a && why == "shortfall"),
        "{acts:?}"
    );
    rig.probe(&format!("shortfall wake of {a} (WoL)"), t);
    rig.until("big VM placed on A", STEP, || async {
        match n0.ctl(&["vm", "start", "big"]).await {
            Ok(_) => Ok(rig.vm_on(&[], "big").await?.as_deref() == Some(a)),
            Err(e) => Err(e),
        }
    })
    .await;
    rig.probe("big VM placed", t);

    // 5. 미리 보기: 투표 멤버는 `voter`(리더는 `leader`일 수 있음), 로컬 디스크 VM이 있는 B는 `local_disks`
    let preview = api.post("/dpm/preview", &json!({})).await.unwrap();
    let skipped = preview["plan"]["skipped"].as_array().unwrap();
    let code = |name: &str| {
        let id = &rig.node(name).id;
        skipped
            .iter()
            .find(|s| s["node"] == id.as_str())
            .map(|s| s["code"].as_str().unwrap().to_string())
    };
    for v in &voters {
        let c = code(v);
        assert!(
            matches!(c.as_deref(), Some("voter" | "leader")),
            "{v}: {c:?} {preview}"
        );
    }
    assert_eq!(code(b).as_deref(), Some("local_disks"), "{preview}");
    let err = rig
        .api(&[])
        .post(&format!("/nodes/{b}/standby?dry_run=true"), &json!({}))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("local_disks"), "{err}");

    // 6. 큰 VM을 지우면 A가 다시 대기(깨운 뒤 10초·끄기 사이 5초 뒤).
    n0.ctl(&["vm", "stop", "big", "--force"]).await.unwrap();
    n0.ctl(&["vm", "delete", "big"]).await.unwrap();
    let t = Instant::now();
    rig.wait_phase(&[a], a, "standby", false).await;
    rig.probe(&format!("second auto standby of {a}"), t);

    // 7. 켜진 learner B kill -9 → 노드 장애 → A를 깨움. B는 다시 띄운다(운영자가 고침).
    let t = Instant::now();
    rig.node(b).kill();
    rig.wait_phase(&[a, b], a, "active", true).await;
    // 다음 끄기(8)는 A에 VM을 둔 뒤에 — 깨운 뒤 10초가 지나기 전에 추천으로 돌린다(안전 깨우기는 추천에서도 스스로 한다).
    rig.api(&[b])
        .patch(
            "/settings",
            &json!({ "energy": { "dpm": { "mode": "recommend" } } }),
        )
        .await
        .unwrap();
    let acts = rig.actions(&[b]).await;
    assert!(
        acts.iter()
            .any(|(k, n, why)| k == "wake" && n == a && why == "node_failure"),
        "{acts:?}"
    );
    rig.probe(&format!("node failure ({b} killed) wake of {a}"), t);
    assert!(rig.node(b).respawn());
    rig.until(&format!("{b} back online"), STEP, || async {
        rig.online(&[b], b).await
    })
    .await;

    // 8. A를 비우는 중에 리더 kill -9 → 새 리더가 잇거나 되돌린다(어느 쪽이든 `evacuating`에 남지 않음).
    for vm in ["vm1", "vm2", "vm3"] {
        if rig.vm_on(&[], vm).await.unwrap().as_deref() != Some(a) {
            n0.ctl(&["vm", "migrate", vm, a]).await.unwrap();
        }
    }
    let leader = rig.leader(&[]).await.unwrap().unwrap();
    let survivors: Vec<&str> = voters
        .iter()
        .map(String::as_str)
        .filter(|v| *v != leader)
        .collect();
    let skip = [leader.as_str(), a];
    rig.api(&skip)
        .patch(
            "/settings",
            &json!({ "energy": { "dpm": { "mode": "auto" } } }),
        )
        .await
        .unwrap();
    let t = Instant::now();
    rig.until(&format!("{a} evacuating"), STEP, || async {
        Ok(rig.phase(&skip, a).await? == "evacuating")
    })
    .await;
    rig.probe(&format!("{a} evacuating (3 VMs)"), t);
    rig.node(&leader).kill();
    let t = Instant::now();
    rig.until("a new leader", STEP, || async {
        Ok(rig
            .leader(&skip)
            .await?
            .is_some_and(|l| l != leader && survivors.contains(&l.as_str())))
    })
    .await;
    rig.probe(&format!("new leader after killing {leader}"), t);
    // 본 그 값을 쓴다 — 되돌린 뒤 auto가 곧 다시 비우기를 시작할 수 있다(다시 읽으면 또 `evacuating`).
    let seen = std::sync::Mutex::new(Value::Null);
    rig.until(&format!("{a} out of evacuating"), STEP, || async {
        let p = rig.power(&skip, a).await?;
        let out = !matches!(
            p["status"]["phase"].as_str().unwrap_or(""),
            "evacuating" | "powering_off"
        );
        *seen.lock().unwrap() = p;
        Ok(out)
    })
    .await;
    let p = seen.into_inner().unwrap();
    let outcome = p["status"]["phase"].as_str().unwrap().to_string();
    assert!(matches!(outcome.as_str(), "standby" | "active"), "{p}");
    rig.probe(
        &format!(
            "new leader took over the evacuation of {a} -> {outcome} ({})",
            p["status"]["last_error"].as_str().unwrap_or("no error")
        ),
        t,
    );
    assert!(rig.node(&leader).respawn());
    rig.until(&format!("{leader} back online"), STEP, || async {
        rig.online(&[leader.as_str()], &leader).await
    })
    .await;

    // 9. A가 (다시) 대기에 든 뒤 모드 off → 대기 노드를 모두 깨운다.
    let t = Instant::now();
    rig.wait_phase(&[a], a, "standby", false).await;
    rig.probe(&format!("{a} in standby before mode off"), t);
    let t = Instant::now();
    rig.api(&[a])
        .patch(
            "/settings",
            &json!({ "energy": { "dpm": { "mode": "off" } } }),
        )
        .await
        .unwrap();
    for n in [a, b] {
        rig.wait_phase(&[n], n, "active", true).await;
    }
    rig.until("every node online", STEP, || async {
        let nodes = rig.api(&[]).get("/nodes").await?;
        Ok(nodes["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["status"]["online"] == true))
    })
    .await;
    rig.probe("mode off: every node awake", t);
    let acts = rig.actions(&[]).await;
    assert!(
        acts.iter()
            .any(|(k, n, why)| k == "wake" && n == a && why == "mode_off"),
        "{acts:?}"
    );

    // 에너지: 고정 전력 150 W(`[test] power_w` — 깨어난 A는 첫 표본까지 몇 초)와 A의 대기 초
    rig.until("A's power and standby seconds in /energy", STEP, || async {
        let energy = rig.api(&[]).get("/energy").await?;
        let row = energy["nodes"]
            .as_array()
            .and_then(|r| r.iter().find(|r| r["name"] == a).cloned())
            .unwrap_or_default();
        Ok(row["power_w"] == 150.0 && row["today"]["standby_s"].as_u64().unwrap_or(0) > 0)
    })
    .await;
    let dpm = rig.api(&[]).get("/dpm").await.unwrap();
    let a_view = dpm["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == a)
        .unwrap();
    assert!(a_view["cycles"].as_u64().unwrap() >= 3, "{dpm}");
    rig.probe("whole scenario", started);
    let _ = std::fs::remove_file(&fence);
}
