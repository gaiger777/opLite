//! 계획 107-3 완료 기준(노드 내장 DHCP·포트 보안): DHCP 서브넷이 있는 VXLAN 네트워크의 VM NIC는 IPAM 주소를 받고, 노드 에이전트가
//! 그 tap에서 그 주소만 DHCP로 답한다. 같은 브리지에 다른 주소를 주는 dnsmasq를 띄워도 게스트의 요청은 브리지로 새지 않아
//! (DHCP 가드) 내장 답만 받는다. IPAM 주소가 아닌 보낸 주소의 프레임은 버려진다(포트 보안).
//!
//! 게스트 OS 대신 VM의 tap 이름을 가진 veth(한 끝은 이름공간 "게스트")를 VXLAN 브리지에 붙여 busybox udhcpc로 요청한다
//! (`sdn.rs`의 이름공간 포트와 같은 꾀). VM은 켜지 않는다 — 에이전트·방화벽은 배치되지 않은 VM의 NIC도 대상으로 보고, tap이
//! 이 노드에 있으면 붙는다.
//! `sudo -E env "PATH=$PATH" cargo test -p orbivisord --features qemu-it,net-it --test kernel_dhcp -- --nocapture`
//! Linux에서 root, iproute2, nftables, busybox(udhcpc)가 필요하다. dnsmasq가 있으면 DHCP 가드도 본다(없으면 그 절을 건너뜀).
//! 계획 107-2(커널 네트워크 IPAM — VXLAN 네트워크의 서브넷과 NIC 주소 자동 할당)가 합쳐진 뒤에 돈다.
#![cfg(all(feature = "qemu-it", feature = "net-it", target_os = "linux"))]

mod common;

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use common::Daemon;
use orbivisor_types::network::{tap_name, vxlan_bridge};
use orbivisorctl::Client;
use serde_json::{Value, json};
use uuid::Uuid;

/// 에이전트가 새 tap을 찾기까지(60초 주기)
const AGENT_WAIT: Duration = Duration::from_secs(120);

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

fn try_run(program: &str, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(program)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("cannot run {program}: {e}"));
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn run(program: &str, args: &[&str]) -> String {
    let (ok, stdout, stderr) = try_run(program, args);
    assert!(ok, "{program} {args:?}: {stderr}");
    stdout
}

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

/// 같은 호스트에서 병렬로 도는 다른 시험과 겹치지 않게 무작위로 고른 VNI
fn random_vni() -> u32 {
    1_000_000 + (Uuid::new_v4().as_u128() % 15_000_000) as u32
}

/// 이름공간 하나와 VM tap 이름을 가진 veth(호스트 끝은 브리지에, 다른 끝 `eth0`은 이름공간에 NIC MAC으로). 끝나면 지운다.
struct Guest {
    ns: String,
    tap: String,
}

impl Guest {
    fn new(ns: &str, tap: &str, mac: &str, bridge: &str) -> Self {
        let _ = try_run("ip", &["netns", "del", ns]);
        let _ = try_run("ip", &["link", "del", tap]);
        run("ip", &["netns", "add", ns]);
        run(
            "ip",
            &["link", "add", tap, "type", "veth", "peer", "name", "kdg0"],
        );
        run("ip", &["link", "set", "kdg0", "netns", ns]);
        run("ip", &["link", "set", tap, "master", bridge]);
        run("ip", &["link", "set", tap, "up"]);
        let g = Self {
            ns: ns.into(),
            tap: tap.into(),
        };
        g.ip(&["link", "set", "kdg0", "name", "eth0"]);
        g.ip(&["link", "set", "eth0", "address", mac]);
        g.ip(&["link", "set", "lo", "up"]);
        g.ip(&["link", "set", "eth0", "up"]);
        g
    }

    fn ip(&self, args: &[&str]) -> String {
        let mut all = vec!["netns", "exec", self.ns.as_str(), "ip"];
        all.extend_from_slice(args);
        run("ip", &all)
    }

    /// udhcpc로 주소를 받는다. 스크립트가 받은 `ip mask router dns mtu`를 돌려준다(받지 못하면 None).
    fn udhcpc(&self, script: &std::path::Path, out: &std::path::Path) -> Option<String> {
        let _ = std::fs::remove_file(out);
        let (ok, stdout, stderr) = try_run(
            "ip",
            &[
                "netns",
                "exec",
                &self.ns,
                "busybox",
                "udhcpc",
                "-i",
                "eth0",
                "-f",
                "-q",
                "-n",
                "-t",
                "5",
                "-T",
                "1",
                "-O",
                "mtu",
                "-s",
                &script.to_string_lossy(),
            ],
        );
        eprintln!("udhcpc {}: ok={ok}\n{stdout}{stderr}", self.ns);
        std::fs::read_to_string(out)
            .ok()
            .map(|s| s.trim().to_string())
    }

    fn ping(&self, to: &str) -> bool {
        try_run(
            "ip",
            &["netns", "exec", &self.ns, "ping", "-c", "2", "-W", "2", to],
        )
        .0
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let _ = Command::new("ip").args(["link", "del", &self.tap]).status();
        let _ = Command::new("ip").args(["netns", "del", &self.ns]).status();
    }
}

/// 시험이 띄운 dnsmasq(끝나면 죽인다)
struct Dnsmasq(Child);

impl Drop for Dnsmasq {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// 실패해 남은 이 클러스터의 방화벽 테이블을 지운다(데몬보다 먼저 만들어 나중에 지워지게).
struct Table(Option<String>);

impl Drop for Table {
    fn drop(&mut self) {
        if let Some(tag) = &self.0 {
            let _ = Command::new("nft")
                .args(["delete", "table", "bridge", &format!("opl_{tag}")])
                .status();
        }
    }
}

fn tag_of(d: &Daemon) -> String {
    let fingerprint = d.ca_fingerprint.as_deref().unwrap();
    let hex = fingerprint.rsplit(':').next().unwrap();
    hex.chars()
        .filter(char::is_ascii_hexdigit)
        .map(|c| c.to_ascii_lowercase())
        .take(12)
        .collect()
}

#[tokio::test]
async fn kernel_dhcp_serves_ipam_addresses_on_the_tap() {
    let mut leftover = Table(None);
    let mut d = Daemon::new("node1", "[reconciler]\nacpi_timeout_secs = 5\n");
    d.start().await;
    d.init("p107").await;
    d.login().await;
    leftover.0 = Some(tag_of(&d));
    let c = client(&d);

    // 노드가 내장 DHCP를 알린다(Linux).
    let node = d.ctl_json(&["node", "get", "node1"]).await;
    assert!(
        node["status"]["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "kernel-dhcp"),
        "{node}"
    );
    assert_eq!(node["status"]["firewall"], true, "{node}");

    let vni = random_vni();
    let bridge = vxlan_bridge(vni);
    c.post(
        "/networks",
        &json!({ "name": "kd", "spec": {
            "vxlan": { "vni": vni },
            "subnets": [{ "cidr": "10.79.0.0/24", "dns_servers": ["10.79.0.53"] }]
        } }),
    )
    .await
    .unwrap();
    wait_for("the VXLAN bridge", AGENT_WAIT, || async {
        try_run("ip", &["link", "show", "dev", &bridge]).0
    })
    .await;

    // NIC 주소는 IPAM이 고른다(게이트웨이로 예약된 첫 호스트 다음부터).
    let mut guests = Vec::new();
    for (i, name) in ["kd-a", "kd-b"].iter().enumerate() {
        let vm = c
            .post(
                "/vms",
                &json!({ "name": name, "spec": {
                    "cpu": { "cores": 1 }, "memory_mib": 256,
                    "nics": [{ "network": "kd", "model": "virtio" }]
                } }),
            )
            .await
            .unwrap();
        let id: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
        let mac = vm["spec"]["nics"][0]["mac"].as_str().unwrap().to_string();
        let ip = vm["spec"]["nics"][0]["ips"][0]
            .as_str()
            .unwrap_or_else(|| panic!("no IPAM address: {vm}"))
            .to_string();
        assert_eq!(ip, format!("10.79.0.{}", i + 2), "{vm}");
        let tap = tap_name(id, 0);
        guests.push((
            Guest::new(&format!("oplkd{i}"), &tap, &mac, &bridge),
            ip,
            tap,
        ));
    }

    // 같은 브리지에 다른 주소를 주는 dnsmasq(있으면). DHCP 가드가 게스트의 요청을 브리지로 넘기지 않는다.
    let dnsmasq_log = d.path("dnsmasq.log");
    let dnsmasq = try_run("sh", &["-c", "command -v dnsmasq"]).0.then(|| {
        run("ip", &["addr", "add", "10.79.0.250/24", "dev", &bridge]);
        Dnsmasq(
            Command::new("dnsmasq")
                .args([
                    "--keep-in-foreground",
                    "--no-resolv",
                    "--no-hosts",
                    "--port=0",
                    "--bind-interfaces",
                    &format!("--interface={bridge}"),
                    "--except-interface=lo",
                    "--dhcp-range=10.79.0.100,10.79.0.150,1h",
                    "--log-dhcp",
                    &format!("--log-facility={}", dnsmasq_log.display()),
                    &format!("--pid-file={}", d.path("dnsmasq.pid").display()),
                    &format!("--dhcp-leasefile={}", d.path("dnsmasq.leases").display()),
                ])
                .spawn()
                .unwrap(),
        )
    });

    let script = d.path("udhcpc.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$1\" in\nbound|renew)\n  ip addr flush dev \"$interface\"\n  ip addr add \"$ip/$mask\" dev \"$interface\"\n  echo \"$ip $mask ${{router:-none}} $dns $mtu\" > \"{}.$interface\"\n  ;;\nesac\n",
            d.path("lease").display()
        ),
    )
    .unwrap();
    run("chmod", &["755", &script.to_string_lossy()]);
    let out = d.path("lease.eth0");
    for (guest, ip, _) in &guests {
        let mut lease = None;
        wait_for("a built-in DHCP lease", AGENT_WAIT, || {
            let got = guest.udhcpc(&script, &out);
            let ok = got.is_some();
            if ok {
                lease = got;
            }
            async move { ok }
        })
        .await;
        // 게이트웨이를 주지 않은 격리 망: 기본 경로 없음. VXLAN MTU.
        assert_eq!(lease.unwrap(), format!("{ip} 24 none 10.79.0.53 1450"));
    }
    if dnsmasq.is_some() {
        let log = std::fs::read_to_string(&dnsmasq_log).unwrap_or_default();
        eprintln!("dnsmasq log:\n{log}");
        assert!(!log.contains("DHCPDISCOVER"), "{log}");
    } else {
        eprintln!("dnsmasq is not installed; skipping the DHCP guard check");
    }
    drop(dnsmasq);

    // 노드 상태: 두 tap에 답하고 오류가 없다.
    wait_for("the node DHCP status", AGENT_WAIT, || async {
        let node = d.ctl_json(&["node", "get", "node1"]).await;
        node["status"]["dhcp"]["serving"] == 2 && node["status"]["dhcp"]["errors"].is_null()
    })
    .await;

    // 포트 보안: 제 주소로는 닿고, IPAM 주소가 아닌 보낸 주소는 버려진다.
    let (a, ip_a, tap_a) = &guests[0];
    let ip_b = guests[1].1.clone();
    assert!(a.ping(&ip_b), "ping {ip_a} -> {ip_b}");
    let items = run(
        "nft",
        &["list", "table", "bridge", &format!("opl_{}", tag_of(&d))],
    );
    assert!(items.contains(&format!("chain o_{tap_a}")), "{items}");
    assert!(items.contains("udp dport 67 drop"), "{items}");
    a.ip(&["addr", "flush", "dev", "eth0"]);
    a.ip(&["addr", "add", "10.79.0.200/24", "dev", "eth0"]);
    assert!(!a.ping(&ip_b), "a spoofed source got through");
    a.ip(&["addr", "flush", "dev", "eth0"]);
    a.ip(&["addr", "add", &format!("{ip_a}/24"), "dev", "eth0"]);
    assert!(a.ping(&ip_b), "ping {ip_a} -> {ip_b} after restoring");

    drop(guests);
    for name in ["kd-a", "kd-b"] {
        d.ctl(&["vm", "delete", name]).await.unwrap();
    }
    c.delete("/networks/kd").await.unwrap();
}
