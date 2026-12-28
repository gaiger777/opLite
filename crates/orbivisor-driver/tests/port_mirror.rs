//! 포트 미러링(계획 183)을 네트워크 이름공간으로 확인한다. `cargo test -p orbivisor-driver --features net-it --test port_mirror`
//! Linux에서 root, iproute2, ping이 필요하다. 호스트 네트워크는 건드리지 않는다.
#![cfg(all(feature = "net-it", target_os = "linux"))]

use std::collections::BTreeMap;
use std::process::Command;

use orbivisor_driver::HostNet;
use orbivisor_driver::net::IpRoute;
use orbivisor_types::port_mirror::{MirrorDevice, MirrorPlan, MirrorProtocol, TapMirror};
use uuid::Uuid;

const TAG: &str = "0123456789ab";
/// 원본 VM과 센서 VM의 tap(이름공간에서는 veth)
const SRC: &str = "op0000000001n0";
const SENSOR: &str = "op0000000002n0";

fn ok(cmd: &str) -> String {
    let out = Command::new("sh").args(["-c", cmd]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{cmd}: {err}");
    String::from_utf8(out.stdout).unwrap()
}

/// 이름공간 하나(끝나면 지운다)
struct Ns(String);

impl Drop for Ns {
    fn drop(&mut self) {
        let _ = Command::new("ip").args(["netns", "del", &self.0]).status();
    }
}

impl Ns {
    fn new(name: String) -> Self {
        ok(&format!("ip netns add {name}"));
        let ns = Self(name);
        ns.sh("ip link set lo up");
        ns
    }

    fn sh(&self, cmd: &str) -> String {
        ok(&format!("ip netns exec {} {cmd}", self.0))
    }

    fn stat(&self, dev: &str, what: &str) -> u64 {
        self.sh(&format!("cat /sys/class/net/{dev}/statistics/{what}"))
            .trim()
            .parse()
            .unwrap()
    }

    async fn sync(&self, plan: &MirrorPlan) {
        let net = IpRoute::in_netns(&self.0);
        let done = net.sync_mirrors(TAG, plan).await.unwrap();
        assert!(done.devices.is_empty() && done.taps.is_empty(), "{done:?}");
    }

    fn links(&self) -> String {
        self.sh("ip -br link show")
    }
}

/// 노드 a·b, 원본 VM, 센서 VM. 원본은 a에, 센서는 `sensor_on_b`면 b에 붙는다. 물리망 MTU는 1500이다.
struct Lab {
    a: Ns,
    b: Ns,
    vm: Ns,
    sensor: Ns,
}

fn lab(sensor_on_b: bool) -> Lab {
    let id = &Uuid::new_v4().simple().to_string()[..8];
    let [a, b, vm, sensor] = ["a", "b", "v", "s"].map(|x| Ns::new(format!("pm{id}{x}")));
    let host = if sensor_on_b { &b } else { &a };
    ok(&format!(
        "ip link add u0 netns {} type veth peer name u0 netns {}",
        a.0, b.0
    ));
    ok(&format!(
        "ip link add {SRC} netns {} type veth peer name eth0 netns {}",
        a.0, vm.0
    ));
    ok(&format!(
        "ip link add {SENSOR} netns {} type veth peer name eth0 netns {}",
        host.0, sensor.0
    ));
    for (ns, n) in [(&a, 1), (&b, 2)] {
        ns.sh(&format!("ip addr add 172.31.0.{n}/24 dev u0"));
        ns.sh("ip link set u0 up");
    }
    a.sh(&format!("ip addr add 10.9.0.1/24 dev {SRC}"));
    a.sh(&format!("ip link set {SRC} up"));
    host.sh(&format!("ip link set {SENSOR} up"));
    vm.sh("ip addr add 10.9.0.2/24 dev eth0");
    vm.sh("ip link set eth0 up");
    sensor.sh("ip link set eth0 up");
    Lab { a, b, vm, sensor }
}

/// 이더넷에 꽉 찬(1500) ping 다섯 번. 원본은 하나도 잃지 않아야 한다.
fn full_pings(lab: &Lab) {
    let out = lab.vm.sh("ping -q -c 5 -i 0.05 -s 1472 -M do 10.9.0.1");
    assert!(out.contains(" 0% packet loss"), "{out}");
}

fn source(to: &str) -> BTreeMap<String, Vec<TapMirror>> {
    let m = TapMirror {
        slot: 0,
        to: to.into(),
        out: true,
        r#in: true,
    };
    BTreeMap::from([(SRC.to_owned(), vec![m])])
}

fn plan(devices: Vec<MirrorDevice>, taps: BTreeMap<String, Vec<TapMirror>>) -> MirrorPlan {
    MirrorPlan {
        devices,
        taps,
        report: vec![],
    }
}

/// 다른 노드의 센서: 꽉 찬 패킷이 그대로 가고, NIC의 속도 제한은 계속 돌고, 다시 맞춰도 장치를 새로 만들지 않는다.
#[tokio::test]
async fn copies_reach_a_sensor_on_another_node() {
    let lab = lab(true);
    lab.a.sh(&format!("tc qdisc add dev {SRC} clsact"));
    lab.a.sh(&format!(
        "tc filter add dev {SRC} ingress pref 49152 matchall action police rate 100mbit burst 1000000 conform-exceed drop"
    ));
    let to_b = plan(
        vec![MirrorDevice::VxlanOut {
            name: "oplm00000001o".into(),
            vni: 0xff_ffff,
            local: "172.31.0.1".parse().unwrap(),
            remote: "172.31.0.2".parse().unwrap(),
            limit_mbps: 1000,
        }],
        source("oplm00000001o"),
    );
    let from_a = plan(
        vec![MirrorDevice::VxlanIn {
            name: "oplm00000001i".into(),
            vni: 0xff_ffff,
            local: "172.31.0.2".parse().unwrap(),
            tap: SENSOR.into(),
        }],
        BTreeMap::new(),
    );
    lab.b.sync(&from_a).await;
    lab.a.sync(&to_b).await;
    let drop = lab.a.sh("tc filter show dev oplm00000001o ingress");
    assert!(drop.contains("action drop"), "{drop}");
    let before = lab.sensor.stat("eth0", "rx_bytes");
    full_pings(&lab);
    let copied = lab.sensor.stat("eth0", "rx_bytes") - before;
    // 가는 것 다섯과 오는 것 다섯
    assert!(copied >= 10 * 1514, "{copied}");
    let police = || {
        let text = lab
            .a
            .sh(&format!("tc -s filter show dev {SRC} ingress pref 49152"));
        let sent = text.split("Sent ").nth(1).unwrap();
        sent.split(' ').next().unwrap().parse::<u64>().unwrap()
    };
    assert!(police() >= 5 * 1514, "{}", police());

    let (a, b) = (lab.a.links(), lab.b.links());
    let index = |ns: &Ns, dev: &str| ns.sh(&format!("cat /sys/class/net/{dev}/ifindex"));
    let was = index(&lab.a, "oplm00000001o");
    lab.a.sync(&to_b).await;
    lab.b.sync(&from_a).await;
    assert_eq!((a, b), (lab.a.links(), lab.b.links()));
    assert_eq!(index(&lab.a, "oplm00000001o"), was);

    // 한도를 바꾸면 장치를 새로 만들고 필터도 새 장치로 옮긴다.
    let mut slower = to_b.clone();
    if let MirrorDevice::VxlanOut { limit_mbps, .. } = &mut slower.devices[0] {
        *limit_mbps = 10;
    }
    lab.a.sync(&slower).await;
    let before = lab.sensor.stat("eth0", "rx_bytes");
    full_pings(&lab);
    assert!(lab.sensor.stat("eth0", "rx_bytes") - before >= 10 * 1514);

    // 끝내면 장치와 미러 필터만 없어지고 속도 제한은 남는다.
    lab.a.sync(&MirrorPlan::default()).await;
    lab.b.sync(&MirrorPlan::default()).await;
    assert!(!lab.a.links().contains("oplm") && !lab.b.links().contains("oplm"));
    let filters = lab.a.sh(&format!("tc filter show dev {SRC} ingress"));
    assert!(filters.contains("pref 49152") && !filters.contains("mirred"));
    full_pings(&lab);
}

/// 같은 노드의 센서. 센서 VM이 다시 켜져 tap이 바뀌면 새 tap으로 이어진다.
#[tokio::test]
async fn copies_reach_a_sensor_on_the_same_node() {
    let lab = lab(false);
    let p = plan(
        vec![MirrorDevice::Pair {
            name: "oplm00000001p".into(),
            peer: "oplm00000001q".into(),
            tap: SENSOR.into(),
            limit_mbps: 1000,
        }],
        source("oplm00000001p"),
    );
    for round in 0..2 {
        lab.a.sync(&p).await;
        let before = lab.sensor.stat("eth0", "rx_bytes");
        full_pings(&lab);
        let copied = lab.sensor.stat("eth0", "rx_bytes") - before;
        assert!(copied >= 10 * 1514, "round {round}: {copied}");
        if round == 0 {
            lab.a.sh(&format!("ip link del {SENSOR}"));
            // 센서가 없는 동안에도 원본은 그대로다.
            full_pings(&lab);
            ok(&format!(
                "ip link add {SENSOR} netns {} type veth peer name eth0 netns {}",
                lab.a.0, lab.sensor.0
            ));
            lab.a.sh(&format!("ip link set {SENSOR} up"));
            lab.sensor.sh("ip link set eth0 up");
        }
    }
    lab.a.sync(&MirrorPlan::default()).await;
    assert!(!lab.a.links().contains("oplm"));
}

/// 외부 수집기: 물리망 MTU를 넘는 복사본도 나간다.
#[tokio::test]
async fn copies_leave_for_a_collector() {
    let lab = lab(true);
    for protocol in [
        MirrorProtocol::Erspan,
        MirrorProtocol::Erspan3,
        MirrorProtocol::Gre,
    ] {
        let p = plan(
            vec![MirrorDevice::Collector {
                name: "oplm00000001e".into(),
                protocol,
                id: 7,
                local: "172.31.0.1".parse().unwrap(),
                remote: "172.31.0.2".parse().unwrap(),
                limit_mbps: 1000,
            }],
            source("oplm00000001e"),
        );
        lab.a.sync(&p).await;
        let before = lab.b.stat("u0", "rx_bytes");
        full_pings(&lab);
        let sent = lab.b.stat("u0", "rx_bytes") - before;
        assert!(sent >= 10 * 1514, "{protocol:?}: {sent}");
    }
}
