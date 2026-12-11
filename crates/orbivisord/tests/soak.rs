//! 장시간 측정 시험(계획 79 설계 §2): orbivisord 셋(가짜 하이퍼바이저 `[test] fake_hypervisor`, 가짜 qemu-img — QEMU 없음)에서
//! 노드마다 일꾼 하나가 볼륨 만들기 → VM 만들고 켜기 → 스냅샷 → 백업 → 스냅샷 지우기 → 끄기 → 백업·VM·볼륨 지우기를 되풀이하고,
//! 1분마다 노드별 RSS·열린 FD·스레드 수·실행기별 tokio 작업 수(`GET /v1/test/runtime`)·Raft 파일 크기·Raft 로그 창(`GET
//! /v1/test/raft`의 마지막·지운 인덱스)·계량 곁 장부(`metering.redb`, 계획 87) 크기·API 읽기 지연(p50·p99)과 읽기 실패 수를 CSV(환경 변수
//! `SOAK_REPORT`)에 적는다. 끝에
//! 데우기 뒤 표본의 최소제곱 기울기(RSS는 저장소 크기에 맞춘 천장도)로 새는 것이 없는지, 읽기 실패가 1%를
//! 넘지 않는지, 지운 VM의 상태 디렉터리가 남지 않았는지 판정한다. 판정 전에 노드를 멈추고 Raft
//! 파일과 곁 장부를 표별 항목 수·바이트와 redb 할당으로 적는다(`soak nodeN store: …`·`soak nodeN ledger: …` — 파일이 무엇으로 자랐는지).
//!
//! 시간은 `SOAK_MINUTES`(기본 20분). 되풀이한 일은 모두 성공해야 한다.
//! `SOAK_MINUTES=10 SOAK_REPORT=/tmp/soak.csv cargo test -p orbivisord --features soak-it --test soak -- --nocapture`
#![cfg(feature = "soak-it")]

mod common;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Daemon, eventually};
use serde_json::Value;

/// 노드 설정. 끝난 Task는 보통 1000개를 넘으면 지우되 끝난 뒤 10분은 남긴다 — 한 바퀴에 Task 여덟, 분에 바퀴 서른이면 Task가
/// 10분 넘게 자라 그동안 Raft 파일·메모리가 따라 자란다(정해진 상한까지 차는 것이지 새는 것이 아니다). 상한 200·유예 30초로
/// 줄여 처음 몇 분 안에 고르게 한다.
/// 저장소 페이지 캐시도 작게(16 MiB — 계량 장부는 그 1/4, 최소 8 MiB) 둬 데우기 안에 차게 한다: 기본(32~256 MiB, 장부 64 MiB)이면
/// 20분 동안 캐시가 차는 것이 기울기에 실려 새는 것과 가리지 못한다(2026-12-12 jemalloc 힙 프로파일 — 자람의 87%가 redb 캐시).
const CONFIG: &str = "[janitor]\ntask_max_finished = 200\n[runtime]\nstore_cache_mib = 16\n[test]\nfake_hypervisor = true\ntask_finished_grace_secs = 30\n";

/// 데우기: 처음 이만큼(분)은 기울기에서 뺀다 — 할당자 풀·연결 풀·끝난 Task 상한(위 `CONFIG`)처럼 처음 몇 분 동안 한 번 자라고
/// 멈추는 것이 새는 것으로 보이지 않게. 짧은 실행(10분)에서도 판정할 표본이 6개 넘게 남도록 전체의 1/5(2분 이상).
fn warmup_minutes(minutes: u64) -> u64 {
    (minutes / 5).max(2)
}

/// RSS 기울기 문턱(MiB/시간, 노드마다). 리뷰 1 전에는 이 Mac(디버그 빌드)에서 데우기 뒤에도 RSS가 시간당 55~80 MiB 자랐고
/// Raft 파일(`cluster.redb`)과 같이 자랐다 — redb 페이지 캐시 기본 1 GiB가 파일을 따라 차는 것으로 보고 캐시를 명시했다
/// (`[runtime] store_cache_mib`, 기본 32~256 MiB). 끝난 Task(상한)·설정 이력·tokio 작업·FD는 고르다. 문턱은 큰 누수만 잡는다:
/// 노드 자신만 쓰는 것(일꾼 하나, 노드마다 시간당 약 600바퀴)이면 한 바퀴에 약 200 KiB, 모든 노드가 적용하는 복제 상태(Raft에
/// 적히는 것 — 세 일꾼의 바퀴 합, 시간당 약 1800)면 한 바퀴에 약 73 KiB 넘게 새면 넘는다(`docs/reliability.md`) — 이 셈은 문턱이
/// 128이던 때의 것이다. 128은 macOS에서만 맞춘 값이었고 Linux(glibc, svc02 디버그 빌드, 스냅샷 뒤 `malloc_trim` 고침 뒤)에서는
/// 20분 실행이 +138·+100·+90 MiB/시간이었다(10분: +128·+56·+47). 그 자람은 glibc malloc arena였다(svc01 jemalloc 힙
/// 프로파일: 산 힙 자람의 87 %가 redb 페이지 캐시인데, 캐시 상한만으로는 RSS가 그대로였고 arena를 2개로 줄이자 +160~264가
/// +38·+101·+113으로 줄었다). 그래서 데몬은 arena를 2개로 두고(`limit_malloc_arenas`) 계량 장부 캐시에도 상한을 둔다.
/// 문턱은 그 가장 큰 값의 두 배쯤이다. 한 바퀴에 약 55 KiB(노드 자신만 쓰는 것, 시간당 약 1460바퀴) 넘게 새면 넘는다.
const RSS_MIB_PER_HOUR: f64 = 230.0;
/// 이보다 짧은 실행은 RSS 기울기를 적기만 한다(천장·FD·작업 수가 판정한다): 10분 실행은 데우기 뒤 표본이 여덟이라 마지막 1분의
/// 표본 하나(svc02: +9 MiB)가 기울기를 문턱까지 올린다.
const RSS_SLOPE_MIN_MINUTES: u64 = 20;
/// RSS 천장의 여유(MiB): 가장 큰 RSS는 첫 표본 + 이 여유 + 끝의 Raft 파일 크기를 넘지 않아야 한다. 12시간 실험실 soak에서
/// RSS는 새지 않고 저장소를 따라 한 번 찼다(124 → 826 MiB, 뒤 절반은 내려감) — 기울기만으로는 "차는 중"과 "새는 중"을 못
/// 가린다. 기울기를 뒤 절반에서만 보는 것(실험실 스크립트)은 10~20분 실행에서는 표본이 적어 오히려 흔들려(svc02 10분: 표본
/// 다섯에 +174 MiB/시간, 여덟이면 +128) 여기서는 쓰지 않는다. 저장소에 묶인 것은 redb 페이지 캐시(`store_cache_mib`, 기본값의 상한 256 MiB — 이 여유)와 스냅샷 사본(본문은 파일의
/// 절반을 넘지 않는다 — 파일 크기 하나로 넉넉히 덮는다)뿐이라, 그 합을 넘으면 저장소로 설명되지 않는 메모리다.
const RSS_HEADROOM_MIB: f64 = 256.0;
/// 열린 FD 기울기 문턱(개/시간). 노드마다 시간당 600바퀴라 열 바퀴에 FD 하나만 새도 60/시간이다. 재 본 값은 −10~+7/시간
/// (연결 풀·keep-alive가 한두 개 오르내림 — 10분 창에서 하나가 시간당 7쯤).
const FD_PER_HOUR: f64 = 30.0;
/// tokio 작업 기울기 문턱(개/시간, 실행기 셋 합). 한 바퀴에 Task 여덟이라 Task마다 작업 하나가 남으면 시간당 수천이다. 재 본
/// 값은 −1~+24/시간(도는 Task 수가 표본마다 ±5쯤).
const TASKS_PER_HOUR: f64 = 120.0;

/// 가짜 qemu-img: `create`는 경로 인자에 빈 파일을 만들고, `info`는 64 MiB qcow2라고 답한다. 나머지는 실패한다(쓰지 않음을
/// 드러낸다).
const FAKE_QEMU_IMG: &str = r#"#!/bin/sh
path=""
for a in "$@"; do case "$a" in /*) path="$a" ;; esac; done
case "$1" in
  --version) echo "qemu-img version 9.2.0"; exit 0 ;;
  create) : > "$path"; exit 0 ;;
  info) echo "{\"filename\": \"$path\", \"format\": \"qcow2\", \"virtual-size\": 67108864, \"actual-size\": 0}"; exit 0 ;;
  *) echo "fake qemu-img: $* is not supported" >&2; exit 1 ;;
esac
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

/// 노드 셋 클러스터. 모든 노드에 로그인하고 투표 멤버가 셋이 될 때까지 기다린다.
async fn three(config: &str) -> Vec<Daemon> {
    let mut nodes = vec![
        Daemon::new("node1", config),
        Daemon::new("node2", config),
        Daemon::new("node3", config),
    ];
    for d in &mut nodes {
        d.start().await;
    }
    nodes[0].init("soak").await;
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
    eventually("three voters", || async {
        let status = nodes[0].ctl_json(&["cluster", "status"]).await;
        status["members"]
            .as_array()
            .is_some_and(|m| m.iter().filter(|m| m["voter"] == true).count() == 3)
    })
    .await;
    nodes
}

/// 계량 곁 장부(`cluster.redb` 옆)
fn ledger_file(dir: &Path) -> PathBuf {
    raft_file(dir).with_file_name(orbivisor_cluster::metering::METERING_FILE)
}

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

/// 프로세스의 (RSS KiB, 열린 FD, 스레드). Linux는 `/proc`, 그 밖(macOS)은 `ps`·`lsof`.
fn proc_stats(pid: u32) -> (u64, u64, u64) {
    if cfg!(target_os = "linux") {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        let field = |name: &str| {
            status
                .lines()
                .find_map(|l| l.strip_prefix(name))
                .and_then(|v| v.split_whitespace().next())
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("no {name} in /proc/{pid}/status"))
        };
        let fds = std::fs::read_dir(format!("/proc/{pid}/fd"))
            .unwrap()
            .count() as u64;
        (field("VmRSS:"), fds, field("Threads:"))
    } else {
        let run = |cmd: &str, args: &[&str]| {
            let out = std::process::Command::new(cmd).args(args).output().unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        let pid = pid.to_string();
        let rss = run("ps", &["-o", "rss=", "-p", &pid])
            .trim()
            .parse()
            .unwrap();
        // 머리줄 하나를 뺀다.
        let threads = run("ps", &["-M", "-p", &pid]).lines().count() as u64 - 1;
        let fds = run("lsof", &["-n", "-P", "-p", &pid]).lines().count() as u64 - 1;
        (rss, fds, threads)
    }
}

/// 실행기별 살아 있는 tokio 작업 수(`GET /v1/test/runtime`)
async fn tokio_tasks(d: &Daemon) -> BTreeMap<String, u64> {
    let http = reqwest::Client::builder()
        .unix_socket(d.path("opld.sock"))
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let body: Value = http
        .get("http://opld/v1/test/runtime")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    serde_json::from_value(body["tasks"].clone()).unwrap()
}

/// 로그인한 토큰으로 한 노드의 API를 읽는다(지연 재기).
struct Api {
    http: reqwest::Client,
    url: String,
    token: String,
}

impl Api {
    fn of(d: &Daemon) -> Self {
        let config: Value =
            serde_json::from_str(&std::fs::read_to_string(d.path("oplctl.json")).unwrap()).unwrap();
        Self {
            http: reqwest::Client::builder()
                .tls_danger_accept_invalid_certs(true)
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap(),
            url: format!("{}/api/v1/vms", d.server()),
            token: config["token"].as_str().unwrap().to_string(),
        }
    }

    /// VM 목록 읽기 한 번의 지연. 실패(연결·시간 초과·200이 아님)하면 `None`.
    async fn read(&self) -> Option<Duration> {
        let t = Instant::now();
        let resp = self
            .http
            .get(&self.url)
            .bearer_auth(&self.token)
            .send()
            .await
            .ok()?;
        (resp.status() == reqwest::StatusCode::OK).then(|| t.elapsed())
    }
}

/// 백분위(0~1, 밀리초)
fn percentile(samples: &[Duration], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut ms: Vec<f64> = samples.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    ms.sort_by(f64::total_cmp);
    let i = ((p * ms.len() as f64).ceil() as usize).clamp(1, ms.len()) - 1;
    ms[i]
}

/// 최소제곱 기울기(y/x)
fn slope(points: &[(f64, f64)]) -> f64 {
    let n = points.len() as f64;
    let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let sxy: f64 = points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let sxx: f64 = points.iter().map(|p| (p.0 - mx) * (p.0 - mx)).sum();
    sxy / sxx
}

/// 한 바퀴: 볼륨 → VM 만들고 켜기 → 스냅샷 → 백업 → 스냅샷 지우기 → 끄기 → 백업·VM·볼륨 지우기. 이름은 `soak-{worker}-{n}`,
/// 저장소는 일꾼의 노드에 있는 `st{worker}`(로컬 풀의 볼륨과 VM은 요청을 받은 노드에 놓인다).
async fn cycle(d: &Daemon, worker: usize, n: u64) -> anyhow::Result<()> {
    let vm = format!("soak-{worker}-{n}");
    let root = format!("{vm}-root");
    let backup = format!("{vm}-b");
    d.ctl(&[
        "volume", "create", &root, "--pool", "local", "--size", "64M", "--format", "qcow2",
    ])
    .await?;
    d.ctl(&[
        "vm", "create", &vm, "--memory", "256", "--disk", &root, "--start",
    ])
    .await?;
    // 가짜 하이퍼바이저는 UEFI 변수를 만들지 않으므로 드라이버가 두는 자리에 직접 둔다(끝에 남지 않았는지 본다).
    let id = d.ctl_json(&["vm", "get", &vm]).await["id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("no id for {vm}"))?;
    let state = d.data_dir().join("vm").join(id);
    std::fs::create_dir_all(&state)?;
    std::fs::write(state.join("uefi-vars.fd"), b"vars")?;
    d.ctl(&["vm", "snapshot", "create", &vm, "s1"]).await?;
    d.ctl(&[
        "backup",
        "create",
        &vm,
        "--store",
        &format!("st{worker}"),
        "--name",
        &backup,
    ])
    .await?;
    d.ctl(&["vm", "snapshot", "delete", &vm, "s1"]).await?;
    d.ctl(&["vm", "stop", &vm, "--force"]).await?;
    d.ctl(&["backup", "delete", &backup]).await?;
    d.ctl(&["vm", "delete", &vm]).await?;
    d.ctl(&["volume", "delete", &root]).await?;
    Ok(())
}

/// 노드 하나의 1분 표본
struct Sample {
    minute: u64,
    node: String,
    rss_kib: u64,
    fds: u64,
    threads: u64,
    tasks: BTreeMap<String, u64>,
    raft_bytes: u64,
    /// 계량 곁 장부 파일 크기(계량을 켜기 전이면 0)
    ledger_bytes: u64,
    /// Raft 로그의 마지막 인덱스와 지운(purge) 인덱스 — 그 차이가 저장소에 남은 로그 길이
    raft_last: u64,
    raft_purged: u64,
    p50_ms: f64,
    p99_ms: f64,
    reads: usize,
    read_failures: usize,
}

/// Raft 로그의 (마지막, 지운) 인덱스(`GET /v1/test/raft`)
async fn raft_log(d: &Daemon) -> (u64, u64) {
    let http = reqwest::Client::builder()
        .unix_socket(d.path("opld.sock"))
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let body: Value = http
        .get("http://opld/v1/test/raft")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    (
        body["last_log_index"].as_u64().unwrap_or_default(),
        body["purged_index"].as_u64().unwrap_or_default(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_nodes_do_not_leak_over_time() {
    let minutes: u64 = std::env::var("SOAK_MINUTES")
        .ok()
        .map(|m| m.parse().expect("SOAK_MINUTES is a number of minutes"))
        .unwrap_or(20);
    let warmup = warmup_minutes(minutes);
    assert!(
        minutes >= warmup + 3,
        "SOAK_MINUTES={minutes} leaves too few samples after {warmup} warm-up minutes"
    );
    let (_tool, line) = fake_qemu_img();
    let mut nodes = three(&format!("{line}{CONFIG}")).await;

    // 볼륨 풀 하나(노드마다 같은 디렉터리 — 볼륨 파일 이름이 id라 겹치지 않는다)와 백업 풀·저장소를 일꾼마다 하나(저장소는
    // 풀 하나에 하나이고 만든 노드의 것이다 — 풀이 공유가 아님)
    let pools = tempfile::Builder::new()
        .prefix("opls")
        .tempdir_in("/tmp")
        .unwrap();
    let mut made = vec![("local".to_string(), None)];
    made.extend((0..nodes.len()).map(|w| (format!("bk{w}"), Some("--backups"))));
    for (name, extra) in &made {
        let dir = pools.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        let mut args = vec!["pool", "create", name, "--path", dir.to_str().unwrap()];
        args.extend(extra);
        nodes[0].ctl(&args).await.unwrap();
        for d in &nodes {
            d.wait_pool_ready(name).await;
        }
    }
    for (w, d) in nodes.iter().enumerate() {
        d.ctl(&[
            "backup-store",
            "create",
            &format!("st{w}"),
            "--pool",
            &format!("bk{w}"),
        ])
        .await
        .unwrap();
    }

    let stop = Arc::new(AtomicBool::new(false));
    let cycles = AtomicU64::new(0);
    let failure: Mutex<Option<String>> = Mutex::default();
    // orbivisorctl의 future는 Send가 아니라 일꾼은 띄우지 않고 이 작업 안에서 함께 돌린다.
    let worker = |w: usize| {
        let (nodes, stop, cycles, failure) = (&nodes, &stop, &cycles, &failure);
        async move {
            let mut n = 0;
            while !stop.load(Ordering::SeqCst) {
                if let Err(e) = cycle(&nodes[w], w, n).await {
                    *failure.lock().unwrap() = Some(format!("worker {w} cycle {n}: {e:#}"));
                    stop.store(true, Ordering::SeqCst);
                    return;
                }
                n += 1;
                cycles.fetch_add(1, Ordering::SeqCst);
            }
        }
    };
    // 읽기 지연: 노드마다 250ms마다 VM 목록
    let latencies: Arc<Vec<Mutex<Vec<Duration>>>> =
        Arc::new(nodes.iter().map(|_| Mutex::default()).collect());
    let read_failures: Arc<Vec<AtomicU64>> =
        Arc::new(nodes.iter().map(|_| AtomicU64::new(0)).collect());
    let mut probes = Vec::new();
    for (i, d) in nodes.iter().enumerate() {
        let (api, stop, latencies, read_failures) = (
            Api::of(d),
            stop.clone(),
            latencies.clone(),
            read_failures.clone(),
        );
        probes.push(tokio::spawn(async move {
            while !stop.load(Ordering::SeqCst) {
                match api.read().await {
                    Some(t) => latencies[i].lock().unwrap().push(t),
                    None => {
                        read_failures[i].fetch_add(1, Ordering::SeqCst);
                    }
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }));
    }

    let sampler = async {
        let mut csv = std::env::var_os("SOAK_REPORT").map(|path| {
            let mut f = std::fs::File::create(path).unwrap();
            writeln!(
                f,
                "minute,node,rss_kib,fds,threads,tasks_core,tasks_api,tasks_work,raft_bytes,raft_log_last,raft_log_purged,raft_log_len,read_p50_ms,read_p99_ms,reads,read_failures,cycles,ledger_bytes"
            )
            .unwrap();
            f
        });
        let started = Instant::now();
        let mut samples: Vec<Sample> = Vec::new();
        for minute in 1..=minutes {
            let at = started + Duration::from_secs(60 * minute);
            while Instant::now() < at && !stop.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let done = cycles.load(Ordering::SeqCst);
            for (i, d) in nodes.iter().enumerate() {
                let (rss_kib, fds, threads) = proc_stats(d.pid().unwrap());
                let reads = std::mem::take(&mut *latencies[i].lock().unwrap());
                let (raft_last, raft_purged) = raft_log(d).await;
                let s = Sample {
                    minute,
                    node: d.name.clone(),
                    rss_kib,
                    fds,
                    threads,
                    tasks: tokio_tasks(d).await,
                    raft_bytes: std::fs::metadata(raft_file(&d.data_dir())).unwrap().len(),
                    ledger_bytes: std::fs::metadata(ledger_file(&d.data_dir()))
                        .map_or(0, |m| m.len()),
                    raft_last,
                    raft_purged,
                    p50_ms: percentile(&reads, 0.5),
                    p99_ms: percentile(&reads, 0.99),
                    reads: reads.len(),
                    read_failures: read_failures[i].swap(0, Ordering::SeqCst) as usize,
                };
                let line = format!(
                    "{},{},{},{},{},{},{},{},{},{},{},{},{:.1},{:.1},{},{},{done},{}",
                    s.minute,
                    s.node,
                    s.rss_kib,
                    s.fds,
                    s.threads,
                    s.tasks["core"],
                    s.tasks["api"],
                    s.tasks["work"],
                    s.raft_bytes,
                    s.raft_last,
                    s.raft_purged,
                    s.raft_last.saturating_sub(s.raft_purged),
                    s.p50_ms,
                    s.p99_ms,
                    s.reads,
                    s.read_failures,
                    s.ledger_bytes
                );
                eprintln!("soak {line}");
                if let Some(f) = &mut csv {
                    writeln!(f, "{line}").unwrap();
                }
                samples.push(s);
            }
        }
        stop.store(true, Ordering::SeqCst);
        samples
    };
    let ((), (), (), samples) = tokio::join!(worker(0), worker(1), worker(2), sampler);
    for p in probes {
        p.await.unwrap();
    }
    if let Some(e) = failure.lock().unwrap().take() {
        let logs: Vec<String> = nodes
            .iter()
            .map(|d| {
                let log = d.log();
                let tail: Vec<&str> = log.lines().rev().take(40).collect();
                let tail: Vec<&str> = tail.into_iter().rev().collect();
                format!("--- {} ---\n{}", d.name, tail.join("\n"))
            })
            .collect();
        panic!("{e}\n{}", logs.join("\n"));
    }

    // 판정: 데우기 뒤 표본의 노드별 기울기(시간당)
    let total = cycles.load(Ordering::SeqCst);
    let mut verdicts = Vec::new();
    for d in &nodes {
        let mine: Vec<&Sample> = samples
            .iter()
            .filter(|s| s.node == d.name && s.minute > warmup)
            .collect();
        let per_hour = |y: &dyn Fn(&Sample) -> f64| {
            let points: Vec<(f64, f64)> = mine
                .iter()
                .map(|s| (s.minute as f64 / 60.0, y(s)))
                .collect();
            slope(&points)
        };
        let rss = per_hour(&|s| s.rss_kib as f64 / 1024.0);
        let all = || samples.iter().filter(|s| s.node == d.name);
        let mib = |kib: u64| kib as f64 / 1024.0;
        let first = all().next().map_or(0.0, |s| mib(s.rss_kib));
        let peak = all().map(|s| mib(s.rss_kib)).fold(0.0, f64::max);
        let ceiling =
            first + RSS_HEADROOM_MIB + all().next_back().map_or(0.0, |s| mib(s.raft_bytes / 1024));
        let fds = per_hour(&|s| s.fds as f64);
        let tasks = per_hour(&|s| s.tasks.values().sum::<u64>() as f64);
        let threads = per_hour(&|s| s.threads as f64);
        let raft = per_hour(&|s| s.raft_bytes as f64 / (1 << 20) as f64);
        let p99 = mine.iter().map(|s| s.p99_ms).fold(0.0, f64::max);
        let log_len = per_hour(&|s| s.raft_last.saturating_sub(s.raft_purged) as f64);
        // 읽기 실패는 데우기를 빼지 않고 센다(표본이 없으면 p99가 0으로 보이므로).
        let (reads, failed) = samples
            .iter()
            .filter(|s| s.node == d.name)
            .fold((0, 0), |(r, f), s| (r + s.reads, f + s.read_failures));
        eprintln!(
            "soak {}: rss {rss:+.2} MiB/h{}, {first:.0} MiB at first, peak {peak:.0} MiB \
             (ceiling {ceiling:.0}), fds {fds:+.2}/h, tokio tasks {tasks:+.2}/h, threads {threads:+.2}/h, \
             raft {raft:+.2} MiB/h, raft log {log_len:+.0} entries/h, worst read p99 {p99:.1} ms, \
             read failures {failed}/{}",
            d.name,
            if minutes >= RSS_SLOPE_MIN_MINUTES {
                ""
            } else {
                " (not judged: short run)"
            },
            reads + failed
        );
        if failed * 100 > reads + failed {
            verdicts.push(format!(
                "{}: {failed} of {} reads failed",
                d.name,
                reads + failed
            ));
        }
        if minutes >= RSS_SLOPE_MIN_MINUTES && rss > RSS_MIB_PER_HOUR {
            verdicts.push(format!("{}: RSS grows {rss:.2} MiB/h", d.name));
        }
        if peak > ceiling {
            verdicts.push(format!(
                "{}: RSS peaked at {peak:.0} MiB, above the ceiling of {ceiling:.0} MiB",
                d.name
            ));
        }
        if fds > FD_PER_HOUR {
            verdicts.push(format!("{}: open FDs grow {fds:.2}/h", d.name));
        }
        if tasks > TASKS_PER_HOUR {
            verdicts.push(format!("{}: tokio tasks grow {tasks:.2}/h", d.name));
        }
    }
    // 지운 VM의 상태 디렉터리(`{data}/vm/{id}`)가 남지 않는다(12시간 실험실 soak의 발견 — 일꾼은 바퀴를 끝내고 멈추므로 남은
    // VM이 없다). 바퀴마다 변수 파일을 그 자리에 두었으므로(`cycle`) 디렉터리 뿌리는 반드시 있다.
    let vms = nodes[0].ctl_json(&["vm", "list"]).await;
    assert_eq!(vms.as_array().map(Vec::len), Some(0), "{vms}");
    for d in &nodes {
        eventually("no state directory of a deleted VM", || async {
            std::fs::read_dir(d.data_dir().join("vm")).is_ok_and(|dir| dir.count() == 0)
        })
        .await;
    }
    for d in &mut nodes {
        d.stop();
        let path = raft_file(&d.data_dir());
        match orbivisor_cluster::store::describe_file(&path) {
            Ok(report) => eprintln!("soak {} store: {report}", d.name),
            Err(e) => eprintln!("soak {} store: {e}", d.name),
        }
        match orbivisor_cluster::store::describe_file(&ledger_file(&d.data_dir())) {
            Ok(report) => eprintln!("soak {} ledger: {report}", d.name),
            Err(e) => eprintln!("soak {} ledger: {e}", d.name),
        }
    }
    eprintln!(
        "soak: {minutes} min ({warmup} warm-up), {total} cycles ({:.1}/min)",
        total as f64 / minutes as f64
    );
    assert!(total > 0, "no cycle finished");
    assert!(verdicts.is_empty(), "{}", verdicts.join("\n"));
}
