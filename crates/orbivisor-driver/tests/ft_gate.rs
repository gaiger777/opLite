//! FT tap 막기를 실제 nftables로 본다. `cargo test -p orbivisor-driver --features net-it --test ft_gate`. Linux root, iproute2, nftables,
//! python3가 필요하다. 이름공간 안에서만 돌아 호스트의 네트워크와 규칙은 건드리지 않는다.
#![cfg(all(feature = "net-it", target_os = "linux"))]

use std::process::Command;
use std::time::Duration;

use orbivisor_driver::Nft;
use orbivisor_driver::ft_gate::{ALIVE, FtGate, Gate};
use uuid::Uuid;

/// 손님(`g0`~`g2`)마다 tap 자리의 veth(`opft0`~`opft2`)가 브리지 하나에 붙은 이름공간. tap에서 바로 엿들으면 막기 전의 프레임이 보이므로
/// 브리지 건너 손님이 받은 것을 센다.
struct Net(String);

impl Net {
    fn new() -> Self {
        let net = Self(format!(
            "oplt-{}",
            &Uuid::new_v4().simple().to_string()[..10]
        ));
        run("ip", &["netns", "add", &net.0]);
        // br_netfilter가 있는 호스트(도커)에서는 브리지가 머리말이 온전하지 않은 IP 프레임을 먼저 버린다. 이 이름공간에서만 끈다.
        let off = "for f in /proc/sys/net/bridge/bridge-nf-call-ip*tables; do [ ! -e $f ] || echo 0 > $f; done";
        run("ip", &["netns", "exec", &net.0, "sh", "-c", off]);
        net.ip(&["link", "add", "br0", "type", "bridge"]);
        net.up("br0");
        for i in ["0", "1", "2"] {
            let (tap, guest) = (format!("opft{i}"), format!("g{i}"));
            net.ip(&["link", "add", &tap, "type", "veth", "peer", "name", &guest]);
            net.ip(&["link", "set", &tap, "master", "br0"]);
            net.up(&tap);
            net.up(&guest);
        }
        net
    }

    fn up(&self, dev: &str) {
        self.ip(&["link", "set", dev, "up"]);
    }

    fn ip(&self, args: &[&str]) {
        run("ip", &[&["-n", &self.0][..], args].concat());
    }

    /// `from`에서 종류마다 다섯 프레임을 보내고 `to`가 받은 수(IPv4, ARP, IPv6, VLAN 안의 IPv4, VLAN 안의 IPv6, 그 밖)
    fn send(&self, from: &str, to: &str) -> [u32; 6] {
        let args = ["netns", "exec", &self.0, "python3", "-c", SEND, from, to];
        let out = run("ip", &args);
        let counts: Vec<u32> = out.split_whitespace().map(|n| n.parse().unwrap()).collect();
        counts.try_into().unwrap()
    }

    fn rules(&self) -> String {
        run("ip", &["netns", "exec", &self.0, "nft", "list", "ruleset"])
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        let _ = Command::new("ip").args(["netns", "del", &self.0]).status();
    }
}

fn run(cmd: &str, args: &[&str]) -> String {
    let out = Command::new(cmd).args(args).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{cmd} {args:?}: {err}");
    String::from_utf8(out.stdout).unwrap()
}

/// 받는 쪽은 VLAN 꼬리표를 auxdata로 받으므로 꼬리표가 아니라 짐의 번호로 센다.
const SEND: &str = "
import socket, sys, time
src, dst = sys.argv[1:]
kinds = ['0800', '0806', '86dd', '810000050800', '8100000586dd', '88cc']
rx = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(3)); rx.bind((dst, 0)); rx.settimeout(.4)
tx = socket.socket(socket.AF_PACKET, socket.SOCK_RAW); tx.bind((src, 0))
for i, k in enumerate(kinds):
    for _ in range(5):
        tx.send(b'\\xff' * 6 + b'\\x02\\0\\0\\0\\0\\x01' + bytes.fromhex(k) + b'\\x45' + b'KIND%d' % i + bytes(60))
got = [0] * len(kinds)
try:
    while True:
        p, a = rx.recvfrom(2048)
        at = p.find(b'KIND')
        if at > 0 and a[2] != socket.PACKET_OUTGOING: got[p[at + 4] - 48] += 1
except TimeoutError: pass
print(*got)
";

const NONE: [u32; 6] = [0; 6];
const ALL: [u32; 6] = [5; 6];

#[tokio::test]
async fn the_kernel_decides_what_leaves_the_tap() {
    let net = Net::new();
    let nft = Nft::in_netns(&net.0);
    assert_eq!(net.send("g0", "g2"), ALL, "규칙이 없을 때");

    nft.set("opft0", Gate::Closed).await.unwrap();
    assert_eq!(net.send("g0", "g2"), NONE);
    assert_eq!(net.send("g2", "g0"), NONE);
    assert_eq!(net.send("g1", "g2"), ALL, "다른 tap은 그대로");

    nft.set("opft0", Gate::Paired).await.unwrap();
    assert_eq!(net.send("g0", "g2"), [5, 5, 0, 5, 0, 0]);
    let inward = net.send("g2", "g0");
    assert_eq!((inward[0], inward[1], inward[2], inward[4]), (5, 5, 0, 0));

    // 새로 고치는 동안은 살아 있고, 멈추면 ARP만 막힌다.
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        nft.refresh(&["opft0".into()], ALIVE).await.unwrap();
    }
    assert_eq!(net.send("g0", "g2")[1], 5);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(net.send("g0", "g2"), [5, 0, 0, 5, 0, 0]);

    // 데몬이 다시 뜨는 동안은 길게 살려 두고, 돌아오면 다시 짧게 한다.
    let long = Duration::from_secs(10);
    nft.refresh(&["opft0".into()], long).await.unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(net.send("g0", "g2")[1], 5);
    nft.refresh(&["opft0".into()], ALIVE).await.unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(net.send("g0", "g2")[1], 0);

    // 짝이 없으면 아무도 새로 고치지 않아도 ARP가 나간다.
    nft.set("opft0", Gate::Open).await.unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(net.send("g0", "g2"), [5, 5, 0, 5, 0, 0]);

    // 다시 닫으면 남은 새로 고침과 상관없이 막힌다.
    nft.set("opft0", Gate::Paired).await.unwrap();
    nft.refresh(&["opft0".into()], long).await.unwrap();
    nft.set("opft0", Gate::Closed).await.unwrap();
    assert_eq!(net.send("g0", "g2"), NONE);

    nft.set("opft1", Gate::Open).await.unwrap();
    nft.remove("opft0").await.unwrap();
    assert!(!net.rules().contains("opft0"), "{}", net.rules());
    assert_eq!(net.send("g0", "g2"), ALL);
    assert_eq!(net.send("g1", "g2")[2], 0);
    // 없는 것을 또 지워도 된다.
    nft.remove("opft0").await.unwrap();

    // tap이 사라졌다 같은 이름으로 다시 생겨도 넣을 수 있다.
    net.ip(&["link", "del", "opft1"]);
    net.ip(&["link", "add", "opft1", "type", "veth", "peer", "name", "g1"]);
    nft.set("opft1", Gate::Closed).await.unwrap();
    net.ip(&["link", "set", "opft1", "master", "br0"]);
    net.up("opft1");
    net.up("g1");
    assert_eq!(net.send("g1", "g2"), NONE);
}
