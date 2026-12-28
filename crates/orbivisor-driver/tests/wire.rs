//! 노드 간 암호화(계획 182)를 네트워크 이름공간 두 개로 확인한다. `cargo test -p orbivisor-driver --features net-it --test wire`
//! Linux에서 root, iproute2, nftables, wireguard-tools, ping이 필요하다. 호스트 네트워크는 건드리지 않는다.
#![cfg(all(feature = "net-it", target_os = "linux"))]

use std::net::IpAddr;
use std::process::{Command, Stdio};
use std::time::Duration;

use orbivisor_driver::wire::{DEVICE, Wire, WirePeerKey, WireSet};
use orbivisor_types::wire::WireStage::{self, *};
use uuid::Uuid;

/// 노드 하나: 이름공간, 물리망 장치 `u0`, Geneve `g0`(10.1.0.x)와 VXLAN `x0`(10.2.0.x)
struct Node {
    ns: String,
    addr: IpAddr,
    wire: Wire,
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = Command::new("ip").args(["netns", "del", &self.ns]).status();
    }
}

fn ok(cmd: &str) -> String {
    let out = Command::new("sh").args(["-c", cmd]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{cmd}: {err}");
    String::from_utf8(out.stdout).unwrap()
}

impl Node {
    fn sh(&self, cmd: &str) -> String {
        ok(&format!("ip netns exec {} {cmd}", self.ns))
    }

    async fn stage(&self, stage: WireStage, peer: &WirePeerKey) {
        let set = WireSet {
            stage,
            local: self.addr,
            mtu: 1500,
            peers: vec![peer.clone()],
        };
        self.wire.apply(&set).await.unwrap();
    }

    /// 물리망으로 나간 터널 포트의 평문 패킷 수(센 뒤 0으로)
    fn plaintext_sent(&self) -> u64 {
        let out = self.sh("nft reset counter inet count plain");
        let words: Vec<&str> = out.split_whitespace().collect();
        let i = words.iter().position(|w| *w == "packets").unwrap();
        words[i + 1].parse().unwrap()
    }
}

/// 물리망으로 이은 노드 둘. `v6`이면 터널 주소가 IPv6이다.
fn pair(v6: bool) -> [Node; 2] {
    let id = &Uuid::new_v4().simple().to_string()[..8];
    let nodes = [1, 2].map(|i| {
        let addr = if v6 {
            format!("fd99::{i}")
        } else {
            format!("10.99.0.{i}")
        };
        let ns = format!("oplw-{id}-{i}");
        ok(&format!("ip netns add {ns}"));
        Node {
            wire: Wire::new("test").in_netns(&ns),
            addr: addr.parse().unwrap(),
            ns,
        }
    });
    let (a, b) = (&nodes[0], &nodes[1]);
    ok(&format!(
        "ip link add u0 netns {} type veth peer name u0 netns {}",
        a.ns, b.ns
    ));
    for (n, o, i) in [(a, b, 1), (b, a, 2)] {
        let len = if v6 { "64 nodad" } else { "24" };
        n.sh("ip link set lo up");
        n.sh(&format!("ip addr add {}/{len} dev u0", n.addr));
        n.sh("ip link set u0 up");
        n.sh("sysctl -qw net.ipv4.conf.all.rp_filter=1");
        for (dev, kind, net) in [
            ("g0", "geneve id 7 dstport 6081", 1),
            ("x0", "vxlan id 8 dstport 4789", 2),
        ] {
            n.sh(&format!(
                "ip link add {dev} type {kind} remote {} {}",
                o.addr,
                if dev == "x0" {
                    format!("local {}", n.addr)
                } else {
                    String::new()
                }
            ));
            n.sh(&format!("ip addr add 10.{net}.0.{i}/24 dev {dev}"));
            n.sh(&format!("ip link set {dev} mtu 1400 up"));
        }
        n.sh(
            "nft 'table inet count { counter plain { }; chain o { type filter hook postrouting priority 300; \
             oifname \"u0\" udp dport { 6081, 4789 } counter name plain; }; }'",
        );
    }
    nodes
}

fn ping(from: &Node, to: &str, size: u32) -> bool {
    let cmd = format!(
        "ip netns exec {} ping -c 3 -i 0.1 -W 1 -s {size} -M do {to}",
        from.ns
    );
    let out = Command::new("sh").args(["-c", &cmd]).output().unwrap();
    out.status.success()
}

async fn keys(nodes: &[Node; 2]) -> [WirePeerKey; 2] {
    let mut keys = Vec::new();
    for n in nodes {
        keys.push(WirePeerKey {
            public_key: n.wire.ensure_device(1500).await.unwrap(),
            addr: n.addr,
        });
    }
    keys.try_into().unwrap()
}

async fn through(v6: bool) {
    let nodes = pair(v6);
    let [a, b] = &nodes;
    assert!(ping(a, "10.1.0.2", 56) && ping(a, "10.2.0.2", 56));
    assert!(a.plaintext_sent() > 0, "the counter must see plaintext");
    let [ka, kb] = keys(&nodes).await;

    // 켜고 끄는 동안 계속 보낸다. 이웃한 단계가 섞여도 잃지 않는다.
    let pinging = ["10.1.0.2", "10.2.0.2"].map(|to| {
        Command::new("ip")
            .args(["netns", "exec", &a.ns, "ping", "-i", "0.02", "-c", "250"])
            .args(["-q", "-W", "1", to])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    });
    for stage in [Keys, Sending, Enforced, Sending, Keys, Sending, Enforced] {
        a.stage(stage, &kb).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        b.stage(stage, &ka).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        if stage == Keys {
            // 단계는 상대와 연결된 뒤에 오른다.
            for _ in 0..50 {
                if a.wire
                    .handshakes()
                    .await
                    .unwrap()
                    .get(&kb.public_key)
                    .is_some_and(|t| *t > 0)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
    for p in pinging {
        let out = String::from_utf8(p.wait_with_output().unwrap().stdout).unwrap();
        assert!(out.contains(" 0% packet loss"), "{out}");
    }

    // 모두 암호화되고, 꽉 찬 패킷도 지나간다.
    a.plaintext_sent();
    for to in ["10.1.0.2", "10.2.0.2"] {
        assert!(ping(a, to, 56) && ping(a, to, 1372), "{to}");
    }
    assert_eq!(a.plaintext_sent(), 0);

    // 상대의 키를 모르면 막힌다. 평문으로 물러서지 않는다.
    let alone = WireSet {
        stage: Enforced,
        local: a.addr,
        mtu: 1500,
        peers: vec![],
    };
    a.wire.apply(&alone).await.unwrap();
    assert!(!ping(a, "10.1.0.2", 56) && !ping(a, "10.2.0.2", 56));
    assert_eq!(a.plaintext_sent(), 0, "plaintext left the node");

    // 노드가 재부팅한 뒤 장치를 만들기 전에도 막는다.
    a.wire.remove().await.unwrap();
    a.wire.block_plaintext().await.unwrap();
    assert!(!ping(a, "10.1.0.2", 56) && !ping(a, "10.2.0.2", 56));
    assert_eq!(a.plaintext_sent(), 0, "plaintext left the node");

    // 다른 곳에서 온 평문도 받지 않는다.
    a.wire.remove().await.unwrap();
    assert!(!ping(a, "10.1.0.2", 56));
    assert!(a.plaintext_sent() > 0);

    // 다 끄면 남는 것이 없고 평문으로 통한다. 두 번 불러도 된다.
    b.wire.remove().await.unwrap();
    b.wire.remove().await.unwrap();
    assert!(ping(a, "10.1.0.2", 56) && ping(a, "10.2.0.2", 56));
    for n in &nodes {
        assert!(!n.sh("ip link show").contains(DEVICE));
        assert!(!n.sh("ip rule show").contains("6081"));
        assert!(!n.sh("ip -6 rule show").contains("6081"));
        assert!(!n.sh("nft list tables").contains("opl_wire"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_it_on_and_off_loses_nothing_and_leaves_no_plaintext() {
    through(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_works_over_an_ipv6_underlay() {
    through(true).await;
}

/// 데몬이 다시 시작하면 키를 이어 쓰고, 상대의 키가 바뀌면(노드 재부팅) 새 키로만 통한다. 다른 클러스터의 장치는 건드리지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn keys_survive_a_daemon_restart_and_follow_a_node_reboot() {
    let nodes = pair(false);
    let [a, b] = &nodes;
    let [ka, kb] = keys(&nodes).await;
    a.stage(Enforced, &kb).await;
    b.stage(Enforced, &ka).await;
    assert!(ping(a, "10.1.0.2", 56));
    assert_eq!(a.wire.ensure_device(1500).await.unwrap(), ka.public_key);

    b.wire.remove().await.unwrap();
    let new = WirePeerKey {
        public_key: b.wire.ensure_device(1500).await.unwrap(),
        addr: b.addr,
    };
    assert_ne!(new, kb);
    b.stage(Enforced, &ka).await;
    assert!(!ping(a, "10.1.0.2", 56));
    a.stage(Enforced, &new).await;
    assert!(ping(a, "10.1.0.2", 56));
    // 누가 중계하며 바꾼 상대의 주소는 다시 맞출 때 되돌아온다. 터널 포트로 바뀌어도 패킷이 장치 안을 맴돌지 않는다.
    a.sh(&format!(
        "wg set oplwg0 peer {} endpoint 10.99.0.2:6081",
        new.public_key
    ));
    assert!(!ping(a, "10.1.0.2", 56));
    a.stage(Enforced, &new).await;
    assert!(ping(a, "10.1.0.2", 56));
    assert_eq!(a.wire.peers().await.unwrap(), std::slice::from_ref(&new));
    let known = a.wire.handshakes().await.unwrap();
    assert_eq!(known.keys().collect::<Vec<_>>(), [&new.public_key]);

    let other = Wire::new("other").in_netns(&a.ns);
    assert!(other.ensure_device(1500).await.is_err());
    other.remove().await.unwrap();
    assert!(ping(a, "10.1.0.2", 56));
}
