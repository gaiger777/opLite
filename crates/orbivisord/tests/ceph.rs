//! 실제 Ceph 자동 구성(계획 56): Ceph가 없는 깨끗한 호스트에서 orbivisord가 apt로 Ceph 꾸러미를 설치하고 노드
//! 하나에 모니터·매니저를 세운다(`ceph init`). 시험이 만든 루프 장치에 OSD(ceph-volume LVM, BlueStore)를 만들고,
//! Ceph 풀을 만들어 Orbivisor RBD 풀로 등록하고, 그 풀의 볼륨으로 VM을 켠다. 디스크 안전(쓰는 중인 디스크·파일
//! 시스템이 든 디스크 — 지우라고 하면 지우고 그 위에 둘째 OSD)과 두 번째 `ceph init`을 거절하는지도 본다. 끝에 Ceph 명령들의 실제 JSON을 stderr에 찍고
//! orbivisor-driver 해석기로 읽어 본다(시험 고정 JSON과 견주기). 실패하면 `ceph -s`, Ceph 데몬 저널과 opld 로그를 찍는다.
//! `sudo -E env "PATH=$PATH" cargo test -p orbivisord --features ceph-it,qemu-it --test ceph -- --nocapture`
//! Linux(Ubuntu 24.04 = ceph 19.2)에서 root, apt로 Ceph를 받을 수 있는 네트워크, QEMU(`qemu-it`와 같다)와
//! qemu-block-extra가 필요하다. Ceph가 설치·구성되지 않은 호스트여야 하고(`/etc/ceph/ceph.conf`가 없어야 한다),
//! 시험은 이 호스트에 Ceph 꾸러미와 데몬을 남긴다(CI 러너용). 루프 장치는 시험이 만들고 끝에 뗀다.
#![cfg(all(feature = "ceph-it", target_os = "linux"))]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common::Daemon;
use orbivisor_driver::ceph::json::{parse_osd_perf, parse_pg_ls};
use orbivisor_driver::ceph::{
    LSBLK_COLUMNS, ReportInput, parse_lsblk, parse_mgr_dump, parse_pg_stat, parse_pool_ls,
    parse_version, parse_volume_list, report,
};
use orbivisorctl::Client;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

/// 노드가 풀을 준비하는 것 같은 느린 일을 기다리는 시간
const SLOW_WAIT: Duration = Duration::from_secs(180);

/// `oplctl login`이 저장한 로그인 정보로 API 클라이언트를 만든다.
fn client(d: &Daemon) -> Client {
    let config: Value =
        serde_json::from_slice(&std::fs::read(d.path("oplctl.json")).unwrap()).unwrap();
    Client::new(
        config["server"].as_str().unwrap(),
        config["token"].as_str().map(str::to_string),
        config["ca_pem"].as_str().map(str::to_string),
    )
    .unwrap()
}

/// 명령을 실행하고, 성공해야 하며 표준 출력을 돌려준다.
fn run(program: &str, args: &[&str]) -> Vec<u8> {
    let out = Command::new(program)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("cannot run {program}: {e}"));
    assert!(
        out.status.success(),
        "{program} {args:?}: {}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

/// 명령의 출력을 진단으로 stderr에 찍는다(실패해도 계속).
fn show(program: &str, args: &[&str]) {
    match Command::new(program).args(args).output() {
        Ok(out) => eprintln!(
            "$ {program} {}\n{}{}",
            args.join(" "),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
        Err(e) => eprintln!("$ {program} {}: {e}", args.join(" ")),
    }
}

/// 시험이 실패하면(패닉으로 풀릴 때) Ceph 상태, Ceph 데몬 저널과 opld 로그를 찍는다. opld 로그가 든 임시 디렉터리가
/// 지워지기 전에 풀리도록 데몬 다음에 만든다.
struct Diagnostics {
    opld_log: PathBuf,
}

impl Drop for Diagnostics {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        show("ceph", &["--connect-timeout", "10", "-s"]);
        show(
            "journalctl",
            &[
                "--no-pager",
                "-n",
                "100",
                "-u",
                "ceph-mon@*",
                "-u",
                "ceph-mgr@*",
                "-u",
                "ceph-osd@*",
            ],
        );
        let log = std::fs::read_to_string(&self.opld_log).unwrap_or_default();
        eprintln!("opld log:\n{log}");
    }
}

/// 시험이 만든 루프 장치(10 GiB 성긴 파일). 풀릴 때 떼고 파일을 지운다(OSD의 LVM이 쓰고 있으면 커널이 나중에 뗀다).
struct Loop {
    dev: String,
    file: PathBuf,
}

impl Loop {
    /// `ext4`면 파일에 ext4를 만들어 둔다(지우지 않으면 OSD로 쓸 수 없는 디스크).
    fn new(file: &Path, ext4: bool) -> Self {
        let path = file.to_str().unwrap();
        run("truncate", &["-s", "10G", path]);
        if ext4 {
            run("mkfs.ext4", &["-q", "-F", path]);
        }
        let dev = String::from_utf8(run("losetup", &["--find", "--show", path]))
            .unwrap()
            .trim()
            .to_string();
        // lsblk가 파일 시스템 서명을 읽도록 udev가 새 장치를 살필 때까지 기다린다.
        run("udevadm", &["settle"]);
        Self {
            dev,
            file: file.to_path_buf(),
        }
    }
}

impl Drop for Loop {
    fn drop(&mut self) {
        let _ = Command::new("losetup").args(["-d", &self.dev]).status();
        let _ = std::fs::remove_file(&self.file);
    }
}

/// 조건이 맞을 때까지 `limit`만큼 다시 확인한다.
async fn wait_for<F, Fut>(what: &str, limit: Duration, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + limit;
    while !check().await {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// 요청을 보내고 실패한 응답의 상태와 오류 코드를 돌려준다.
async fn refused(c: &Client, path: &str, body: Value) -> (StatusCode, Value) {
    let resp = c
        .request(Method::POST, path)
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or_default();
    (status, body)
}

/// 노드의 디스크 목록에서 `path`인 디스크
async fn node_disk(d: &Daemon, path: &str) -> Value {
    let disks = d.ctl_json(&["node", "disks", "node1"]).await;
    disks
        .as_array()
        .unwrap()
        .iter()
        .find(|disk| disk["path"] == path)
        .cloned()
        .unwrap_or_else(|| panic!("no disk {path} in {disks}"))
}

/// QEMU 명령줄(`/proc/{pid}/cmdline`)
fn cmdline(pid: u64) -> String {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .unwrap()
        .split(|b| *b == 0)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `ceph --connect-timeout 10 ARGS --format json`의 출력. 비교하도록 stderr에도 찍는다.
fn ceph_json(args: &[&str]) -> Vec<u8> {
    let mut argv = vec!["--connect-timeout", "10"];
    argv.extend_from_slice(args);
    argv.extend_from_slice(&["--format", "json"]);
    let out = run("ceph", &argv);
    eprintln!(
        "ceph {}:\n{}",
        args.join(" "),
        String::from_utf8_lossy(&out)
    );
    out
}

/// Ceph 19.2·ceph-volume·lsblk의 실제 JSON을 찍고 orbivisor-driver의 해석기로 읽는다(시험 고정 JSON과 같은 모양인지).
/// OSD는 둘(`loop_dev`와 지우고 만든 디스크)이다.
fn check_real_outputs(loop_dev: &str) {
    let status = ceph_json(&["status"]);
    let quorum = ceph_json(&["quorum_status"]);
    let mgr_dump = ceph_json(&["mgr", "dump"]);
    let osd_tree = ceph_json(&["osd", "tree"]);
    let osd_df = ceph_json(&["osd", "df"]);
    let df = ceph_json(&["df"]);
    let metadata = ceph_json(&["osd", "metadata"]);
    let pool_ls = ceph_json(&["osd", "pool", "ls", "detail"]);
    // 계획 130-5: OSD 지연(mgr가 모으기 전이면 비어 있을 수 있어 모양만 본다)
    let osd_perf = ceph_json(&["osd", "perf"]);
    parse_osd_perf(&osd_perf).unwrap();
    // 계획 131-1: 풀의 규칙(장치 종류·장애 영역)
    let rules = ceph_json(&["osd", "crush", "rule", "dump"]);
    let input = ReportInput {
        status: &status,
        quorum_status: &quorum,
        mgr_dump: &mgr_dump,
        osd_tree: &osd_tree,
        osd_df: &osd_df,
        df: &df,
        osd_metadata: &metadata,
        pool_ls: &pool_ls,
        osd_perf: Some(&osd_perf),
        crush_rules: Some(&rules),
    };
    let r = report(&input, &[("vmpool".into(), "vmpool".into())]).unwrap();
    assert_eq!(r.quorum, ["node1"], "{r:?}");
    assert_eq!(r.mons.len(), 1, "{r:?}");
    assert_eq!(r.mgr.active.as_deref(), Some("node1"), "{r:?}");
    assert_eq!(r.osds.len(), 2, "{r:?}");
    assert!(
        r.osds.iter().any(|o| o.device.as_deref() == Some(loop_dev)),
        "{r:?}"
    );
    assert!(r.osds.iter().all(|o| o.total_bytes > 0), "{r:?}");
    let pool = r.pools.iter().find(|p| p.name == "vmpool").unwrap();
    assert_eq!(pool.size, Some(1), "{r:?}");
    assert_eq!(pool.orbivisor_pool.as_deref(), Some("vmpool"), "{r:?}");
    assert_eq!(pool.min_size, Some(1), "{r:?}");
    assert_eq!(pool.crush_rule.as_deref(), Some("replicated_rule"), "{r:?}");
    assert_eq!(pool.failure_domain.as_deref(), Some("host"), "{r:?}");
    assert!(r.usage.total_bytes > 0, "{r:?}");

    let mgr = parse_mgr_dump(&ceph_json(&["mgr", "stat"])).unwrap();
    assert!(mgr.available, "{mgr:?}");
    // 자동 조정기가 PG 수를 바꾸는 중일 수 있으므로 모두 active인지는 보지 않는다.
    let (total, active) = parse_pg_stat(&ceph_json(&["pg", "stat"])).unwrap();
    assert!(total > 0 && active <= total, "{total} {active}");
    let (total, active) = parse_pg_ls(&ceph_json(&["pg", "ls-by-pool", "vmpool"])).unwrap();
    assert!(total > 0 && active <= total, "{total} {active}");
    let pools = parse_pool_ls(&ceph_json(&["osd", "pool", "ls"])).unwrap();
    assert!(pools.iter().any(|p| p.name == "vmpool"), "{pools:?}");
    // 풀 Task가 단 표시(rbd application의 orbivisor-pool)
    let detail = parse_pool_ls(&pool_ls).unwrap();
    let vmpool = detail.iter().find(|p| p.name == "vmpool").unwrap();
    assert_eq!(
        vmpool.orbivisor_pool.as_deref(),
        Some("vmpool"),
        "{detail:?}"
    );

    let volumes = run("ceph-volume", &["lvm", "list", "--format", "json"]);
    eprintln!(
        "ceph-volume lvm list:\n{}",
        String::from_utf8_lossy(&volumes)
    );
    let volumes = parse_volume_list(&volumes).unwrap();
    assert_eq!(volumes.len(), 2, "{volumes:?}");
    assert!(
        volumes
            .iter()
            .any(|v| v.devices.iter().any(|d| d == loop_dev)),
        "{volumes:?}"
    );

    let lsblk = run(
        "lsblk",
        &["--json", "--bytes", "--paths", "--output", LSBLK_COLUMNS],
    );
    eprintln!("lsblk:\n{}", String::from_utf8_lossy(&lsblk));
    parse_lsblk(&lsblk).unwrap();

    let version = String::from_utf8(run("ceph", &["--version"])).unwrap();
    eprintln!("ceph --version: {version}");
    let version = parse_version(version.trim()).unwrap();
    assert!(version.major >= 18, "{version:?}");
}

#[tokio::test]
async fn orbivisord_sets_up_ceph_and_runs_a_vm_on_its_pool() {
    assert!(
        !Path::new("/etc/ceph/ceph.conf").exists(),
        "this test needs a host without Ceph (/etc/ceph/ceph.conf exists)"
    );
    // 디스크에 OS가 없는 UEFI 게스트는 ACPI 종료에 응하지 않을 수 있다. 루프 장치를 OSD 디스크로 쓴다(시험용 설정).
    let mut d = Daemon::new(
        "node1",
        "[reconciler]\nacpi_timeout_secs = 5\n[ceph]\nallow_loop_devices = true\n",
    );
    let _diagnostics = Diagnostics {
        opld_log: d.path("opld.log"),
    };
    d.start().await;
    d.init("ceph").await;
    d.login().await;
    let c = client(&d);
    let started = Instant::now();

    // 꾸러미 설치부터 모니터 정족수·매니저까지. 노드 주소(127.0.0.1)는 인터페이스 목록에 없으므로 망을 준다.
    let out = d
        .ctl(&["ceph", "init", "node1", "--public-network", "127.0.0.0/8"])
        .await
        .unwrap();
    assert!(
        out.contains("ready (monitor and manager on node1)"),
        "{out}"
    );
    eprintln!("ceph init took {:?}", started.elapsed());
    let ceph = c.get("/ceph").await.unwrap();
    assert_eq!(ceph["phase"], "ready", "{ceph}");
    assert_eq!(ceph["mons"][0]["name"], "node1", "{ceph}");
    assert_eq!(ceph["mons"][0]["addr"], "127.0.0.1", "{ceph}");
    assert!(
        ceph["release"].as_str().is_some_and(|r| !r.is_empty()),
        "{ceph}"
    );
    // 키는 응답에 없다.
    assert!(ceph.get("keys").is_none(), "{ceph}");
    let conf = std::fs::read_to_string("/etc/orbivisor/ceph/ceph.conf").unwrap();
    assert!(
        conf.contains("mon_host = [v2:127.0.0.1:3300,v1:127.0.0.1:6789]"),
        "{conf}"
    );

    // 다시 init하면 거절한다.
    let (status, body) = refused(&c, "/ceph", json!({ "node": "node1" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_exists", "{body}");

    // 빈 루프 장치는 OSD로 쓸 수 있다.
    let osd_loop = Loop::new(&d.path("osd.img"), false);
    let disk = node_disk(&d, &osd_loop.dev).await;
    assert_eq!(disk["state"], "available", "{disk}");

    // 쓰는 중인 디스크(마운트·시스템 디스크)는 거절한다.
    let disks = d.ctl_json(&["node", "disks", "node1"]).await;
    let busy = disks
        .as_array()
        .unwrap()
        .iter()
        .find(|disk| disk["state"] == "in-use")
        .unwrap_or_else(|| panic!("no disk in use in {disks}"))
        .clone();
    let (status, body) = refused(
        &c,
        "/ceph/osds",
        json!({ "node": "node1", "device": busy["path"], "wipe": true }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "disk_in_use", "{body}");

    // 파일 시스템이 든 디스크는 지우라고 해야 쓴다.
    let ext4_loop = Loop::new(&d.path("ext4.img"), true);
    let disk = node_disk(&d, &ext4_loop.dev).await;
    assert_eq!(disk["state"], "wipeable", "{disk}");
    assert!(
        disk["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "ext4 filesystem"),
        "{disk}"
    );
    let (status, body) = refused(
        &c,
        "/ceph/osds",
        json!({ "node": "node1", "device": ext4_loop.dev }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "disk_not_empty", "{body}");

    // OSD를 만들면 Ceph에 up·in으로 보인다.
    let started = Instant::now();
    let out = d
        .ctl(&["ceph", "osd", "add", "node1", &osd_loop.dev])
        .await
        .unwrap();
    assert!(
        out.contains(&format!("on node1 {} is up", osd_loop.dev)),
        "{out}"
    );
    eprintln!("ceph osd add took {:?}", started.elapsed());
    let ceph = c.get("/ceph").await.unwrap();
    assert_eq!(ceph["osd_nodes"].as_array().unwrap().len(), 1, "{ceph}");
    let status = d.ctl_json(&["ceph", "status"]).await;
    let osds = status["osds"].as_array().unwrap();
    assert_eq!(osds.len(), 1, "{status}");
    assert_eq!(osds[0]["up"], true, "{status}");
    assert_eq!(osds[0]["in"], true, "{status}");
    assert_ne!(status["health"]["status"], "HEALTH_ERR", "{status}");
    let disk = node_disk(&d, &osd_loop.dev).await;
    assert_eq!(disk["state"], "in-use", "{disk}");

    // 지우라고 하면(`--wipe --yes`) 파일 시스템이 든 디스크를 지우고(ceph-volume lvm zap) 그 위에 OSD를 만든다.
    let out = d
        .ctl(&[
            "ceph",
            "osd",
            "add",
            "node1",
            &ext4_loop.dev,
            "--wipe",
            "--yes",
        ])
        .await
        .unwrap();
    assert!(
        out.contains(&format!("on node1 {} is up", ext4_loop.dev)),
        "{out}"
    );
    let disk = node_disk(&d, &ext4_loop.dev).await;
    assert_eq!(disk["state"], "in-use", "{disk}");
    let status = d.ctl_json(&["ceph", "status"]).await;
    assert_eq!(status["osds"].as_array().unwrap().len(), 2, "{status}");

    // 호스트가 하나면 size 1을 적어야 한다. 풀은 Orbivisor RBD 풀(사용자 orbivisor, 관리 conf)로 등록된다.
    let (status, body) = refused(&c, "/ceph/pools", json!({ "name": "vmpool" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let out = d
        .ctl(&["ceph", "pool", "create", "vmpool", "--size", "1"])
        .await
        .unwrap();
    assert!(
        out.contains("storage pool vmpool (Ceph pool vmpool, size 1) is ready"),
        "{out}"
    );
    let pool = c.get("/storage-pools/vmpool").await.unwrap();
    let backend = &pool["spec"]["backend"];
    assert_eq!(backend["kind"], "rbd", "{pool}");
    assert_eq!(backend["user"], "orbivisor", "{pool}");
    assert_eq!(backend["conf"], "/etc/orbivisor/ceph/ceph.conf", "{pool}");
    wait_for("pool vmpool ready on node1", SLOW_WAIT, || async {
        let node = c.get("/nodes/node1").await.unwrap();
        node["status"]["pools"]["vmpool"]["ready"] == true
    })
    .await;

    // 그 풀의 볼륨으로 VM을 켠다(QEMU rbd 드라이버, client.orbivisor와 관리 conf).
    d.ctl(&[
        "volume", "create", "root", "--pool", "vmpool", "--size", "64M", "--format", "raw",
    ])
    .await
    .unwrap();
    let volume = c.get("/volumes/root").await.unwrap();
    assert_eq!(volume["status"]["phase"], "ready", "{volume}");
    let image = format!("opl-{}", volume["id"].as_str().unwrap());
    d.ctl(&[
        "vm", "create", "web", "--memory", "256", "--disk", "root", "--start",
    ])
    .await
    .unwrap();
    let web = c.get("/vms/web").await.unwrap();
    assert_eq!(web["status"]["phase"], "running", "{web}");
    let args = cmdline(web["status"]["pid"].as_u64().unwrap());
    assert!(
        args.contains(&format!(
            "driver=rbd,pool=vmpool,image={image},user=orbivisor,conf=/etc/orbivisor/ceph/ceph.conf"
        )),
        "{args}"
    );
    d.ctl(&["vm", "stop", "web", "--force"]).await.unwrap();
    d.ctl(&["vm", "delete", "web"]).await.unwrap();
    d.ctl(&["volume", "delete", "root"]).await.unwrap();

    // 상태의 풀 표가 Ceph 풀을 Orbivisor 풀에 잇는다.
    let out = d.ctl(&["ceph", "status"]).await.unwrap();
    eprintln!("{out}");
    assert!(out.contains("mon: 1 (quorum node1)"), "{out}");
    assert!(out.contains("mgr: node1 (active)"), "{out}");
    assert!(out.contains("osd: 2 up, 2 in, 1 host"), "{out}");
    let status = d.ctl_json(&["ceph", "status"]).await;
    let pool = status["pools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "vmpool")
        .unwrap_or_else(|| panic!("no vmpool in {status}"))
        .clone();
    assert_eq!(pool["orbivisor_pool"], "vmpool", "{status}");

    check_real_outputs(&osd_loop.dev);

    // 계획 130-4: 저장 정책. OSD 셋(한 노드라 장애 영역 osd — 시험용)에 이레이저 코딩 2+1 풀을 만들면 데이터 풀
    // ecpool-data(프로필 opl-ec-2-1-osd-CLASS, 덮어쓰기 켬)에 이미지 데이터가 간다.
    let third_loop = Loop::new(&d.path("osd3.img"), false);
    d.ctl(&["ceph", "osd", "add", "node1", &third_loop.dev])
        .await
        .unwrap();
    let status = d.ctl_json(&["ceph", "status"]).await;
    let class = status["osds"][0]["class"].as_str().unwrap().to_string();
    let (status, body) = refused(
        &c,
        "/ceph/pools",
        json!({ "name": "ecpool", "policy": { "ec": { "k": 2, "m": 1 } } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let out = d
        .ctl(&[
            "ceph",
            "pool",
            "create",
            "ecpool",
            "--ec",
            "2+1",
            "--device-class",
            &class,
            "--failure-domain",
            "osd",
        ])
        .await
        .unwrap();
    assert!(out.contains("storage pool ecpool"), "{out}");
    let detail = parse_pool_ls(&ceph_json(&["osd", "pool", "ls", "detail"])).unwrap();
    let data = detail.iter().find(|p| p.name == "ecpool-data").unwrap();
    let profile = format!("opl-ec-2-1-osd-{class}");
    assert_eq!(
        data.erasure_code_profile.as_deref(),
        Some(profile.as_str()),
        "{detail:?}"
    );
    assert_eq!(data.orbivisor_pool.as_deref(), Some("ecpool"), "{detail:?}");
    let rule = format!("opl-rep-{class}-osd");
    let meta_rule = String::from_utf8(run(
        "ceph",
        &[
            "--connect-timeout",
            "10",
            "osd",
            "pool",
            "get",
            "ecpool",
            "crush_rule",
        ],
    ))
    .unwrap();
    assert!(meta_rule.contains(&rule), "{meta_rule}");
    wait_for("pool ecpool ready on node1", SLOW_WAIT, || async {
        let node = c.get("/nodes/node1").await.unwrap();
        node["status"]["pools"]["ecpool"]["ready"] == true
    })
    .await;
    d.ctl(&[
        "volume", "create", "ecroot", "--pool", "ecpool", "--size", "64M", "--format", "raw",
    ])
    .await
    .unwrap();
    let volume = c.get("/volumes/ecroot").await.unwrap();
    let image = format!("ecpool/opl-{}", volume["id"].as_str().unwrap());
    let info = String::from_utf8(run("rbd", &["info", &image, "--format", "json"])).unwrap();
    assert!(info.contains("\"data_pool\":\"ecpool-data\""), "{info}");
    d.ctl(&["volume", "delete", "ecroot"]).await.unwrap();
    d.ctl(&["pool", "delete", "ecpool"]).await.unwrap();

    // 계획 131-1: 이미 있는 풀 vmpool(size 1, host)을 size 2·장애 영역 osd로 바꾼다(OSD 셋이 한 노드). size 2의 기본
    // min_size 1은 확인이 있어야 하고, 규칙 opl-rep-any-osd가 걸린다.
    let (status, body) = refused(
        &c,
        "/ceph/pools/vmpool/policy",
        json!({ "size": 2, "placement": { "failure_domain": "osd" } }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_min_size_one", "{body}");
    let out = d
        .ctl(&[
            "ceph",
            "pool",
            "policy",
            "vmpool",
            "--size",
            "2",
            "--failure-domain",
            "osd",
            "--allow-min-size-one",
            "--yes",
        ])
        .await
        .unwrap();
    assert!(out.contains("policy of vmpool changed"), "{out}");
    let detail = parse_pool_ls(&ceph_json(&["osd", "pool", "ls", "detail"])).unwrap();
    let vm = detail.iter().find(|p| p.name == "vmpool").unwrap();
    assert_eq!((vm.size, vm.min_size), (Some(2), Some(1)), "{detail:?}");
    let rule = String::from_utf8(run(
        "ceph",
        &[
            "--connect-timeout",
            "10",
            "osd",
            "pool",
            "get",
            "vmpool",
            "crush_rule",
        ],
    ))
    .unwrap();
    assert!(rule.contains("opl-rep-any-osd"), "{rule}");

    // 계획 131-2: 노드 레이블 rack=r1로 CRUSH를 맞추면 osd tree에 rack 버킷 r1이 생기고 node1이 그 아래로 간다. 그 뒤 OSD는
    // 랙을 알고, 랙 하나뿐이라 장애 영역 rack의 size 2는 거절된다.
    d.ctl(&["node", "label", "node1", "rack=r1"]).await.unwrap();
    let out = d.ctl(&["ceph", "crush"]).await.unwrap();
    assert!(out.contains("rack=r1"), "{out}");
    let out = d.ctl(&["ceph", "crush", "apply", "--yes"]).await.unwrap();
    assert!(out.contains("CRUSH hosts moved"), "{out}");
    let tree = String::from_utf8(ceph_json(&["osd", "tree"])).unwrap();
    let osds = orbivisor_driver::ceph::parse_osd_tree(tree.as_bytes()).unwrap();
    assert!(
        osds.iter().all(|o| o.crush.rack.as_deref() == Some("r1")),
        "{tree}"
    );
    // 잠깐 둔 상태 보고서를 새로 읽게 한다.
    let status = c.get("/ceph/status?refresh=true").await.unwrap();
    assert_eq!(status["osds"][0]["crush"]["rack"], "r1", "{status}");
    let (status, body) = refused(
        &c,
        "/ceph/pools/vmpool/preview",
        json!({ "placement": { "failure_domain": "rack" } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("racks (now 1)"),
        "{body}"
    );
    let (status, body) = refused(&c, "/ceph/crush", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "ceph_crush_in_sync", "{body}");

    // 계획 131-3: 클라이언트 키를 바꾸면 Ceph에 client.orbivisor-1이 생기고 vmpool이 그 이름을 쓴다. 새 이름으로 볼륨을
    // 만들 수 있고, 옛 이름으로 붙은 세션이 없으므로 옛 키를 지울 수 있다(그 뒤 Ceph에 client.orbivisor가 없다).
    let out = d.ctl(&["ceph", "key", "rotate", "--yes"]).await.unwrap();
    assert!(out.contains("now client.orbivisor-1"), "{out}");
    run(
        "ceph",
        &[
            "--connect-timeout",
            "10",
            "auth",
            "get",
            "client.orbivisor-1",
        ],
    );
    let pool = c.get("/storage-pools/vmpool").await.unwrap();
    assert_eq!(pool["spec"]["backend"]["user"], "orbivisor-1", "{pool}");
    let keyring = std::fs::read_to_string("/etc/orbivisor/ceph/ceph.client.orbivisor.keyring")
        .unwrap_or_default();
    assert!(
        keyring.contains("[client.orbivisor-1]"),
        "no new key in the keyring"
    );
    d.ctl(&[
        "volume", "create", "rotated", "--pool", "vmpool", "--size", "64M", "--format", "raw",
    ])
    .await
    .unwrap();
    d.ctl(&["volume", "delete", "rotated"]).await.unwrap();
    let out = d.ctl(&["ceph", "key", "revoke", "--yes"]).await.unwrap();
    assert!(out.contains("old client keys revoked"), "{out}");
    let gone = Command::new("ceph")
        .args(["--connect-timeout", "10", "auth", "get", "client.orbivisor"])
        .output()
        .unwrap();
    assert!(!gone.status.success(), "client.orbivisor is still in Ceph");
    let out = d.ctl(&["ceph", "key"]).await.unwrap();
    assert_eq!(out.trim(), "client: client.orbivisor-1", "{out}");

    d.ctl(&["pool", "delete", "vmpool"]).await.unwrap();
    d.stop();
}
