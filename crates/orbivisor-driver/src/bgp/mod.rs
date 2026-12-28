//! 라우터 BGP(계획 184 §4)와 EVPN(계획 185 §4)의 노드 쪽. ovn-controller가 이 노드에 라우터의 VRF를 만들면(= 지금 게이트웨이) 그 VRF에 라우터의
//! 외부 주소를 가진 장치를 붙이고, Orbivisor 전용 FRR(경로 공간 [`SPACE`])이 그 주소로 물리 라우터와 이야기한다. 관리하는 것은
//! `br-int`의 `oplb…` 포트, [`DAEMONS`]의 단위, [`RUN`] 아래의 파일, nftables 표 둘뿐이다. EVPN은 같은 FRR이 노드의 underlay
//! 주소로 물리망과 이야기해 `oplx<vni>`의 FDB에 클러스터 밖의 VTEP을 넣는다.

mod config;

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::Path;

use orbivisor_types::network::VXLAN_PORT;
use orbivisor_types::router::bgp::{port_name, vrf_name, vrf_table};
use orbivisor_types::vm::MacAddr;
use serde::Deserialize;
use uuid::Uuid;

pub use config::{Evpn, Speaker, changes, config};

use crate::error::DriverError;
use crate::wire::{EVPN_MARK, run_in};

/// FRR의 경로 공간(`-N`). 관리자의 FRR과 소켓을 나눈다.
const SPACE: &str = "orbivisor";
/// 설정을 두는 곳. root 소유다: frr 권한을 얻은 프로세스가 링크를 놓아 root가 다른 파일을 쓰게 하지 못한다.
const RUN: &str = "/run/orbivisor-bgp";
/// FRR의 소켓 자리(frr 소유). `systemd-tmpfiles`는 링크를 따라가지 않고 SELinux 레이블도 맞춘다.
const SOCKETS: &str = "d /run/frr 0755 frr frr -\nd /run/frr/orbivisor 0755 frr frr -\n";
/// 우리 포트의 표시(`external_ids`의 열쇠, 값은 클러스터 태그)
const PORT_KEY: &str = "orbivisor-bgp";
/// 배포판마다 다른 FRR 데몬의 자리
const DIRS: [&str; 2] = ["/usr/libexec/frr", "/usr/lib/frr"];
/// 띄우는 차례
const DAEMONS: [&str; 4] = ["mgmtd", "zebra", "bfdd", "bgpd"];

/// OVN은 라우터 주소의 179·BFD 포트뿐 아니라 출발 포트가 179인 것도 넘긴다. 외부 서브넷에서 그것으로 노드의 다른 서비스에 닿지
/// 못하게 이 장치로는 BGP·BFD·이웃 찾기만 받고, 아무것도 전달하지 않는다. VRF에 든 장치로 온 것은 VRF의 이름(`oplr…`)으로 보인다.
const FILTER: &str = r#"table inet orbivisor_bgp
delete table inet orbivisor_bgp
table inet orbivisor_bgp {
    chain input {
        type filter hook input priority filter - 10;
        iifname != { "oplb*", "oplr*" } return
        tcp dport 179 accept
        tcp sport 179 ct state established accept
        udp dport { 3784, 3785 } accept
        icmpv6 type { nd-neighbor-solicit, nd-neighbor-advert } accept
        drop
    }
    chain forward {
        type filter hook forward priority filter - 10;
        iifname { "oplb*", "oplr*" } drop
        oifname { "oplb*", "oplr*" } drop
    }
}
"#;

/// 클러스터 밖의 VTEP과는 evpn 영역의 VNI만 주고받는다(FRR의 경로 필터는 상대가 보내는 패킷을 막지 못한다). 통과한 것은
/// 표시해, 암호화가 강제여도 나가고 들어오게 한다. 커널은 캡슐을 풀고 씌울 때 표시를 지우지 않으므로 먼저 지운다: VTEP에서 온
/// 패킷의 미러링 복사본이 평문으로 나가지 않는다. BGP는 이웃에게서만 받는다. `None`이면 표를 없앤다.
fn evpn_filter(evpn: Option<&Evpn>) -> String {
    let mut text = "table inet orbivisor_evpn\ndelete table inet orbivisor_evpn\n".to_string();
    let Some(e) = evpn else {
        return text;
    };
    let join = |l: Vec<String>| l.join(", ");
    let vteps = join(e.fabric.vteps.iter().map(|v| v.to_string()).collect());
    let vnis = join(e.vnis.iter().map(|v| v.to_string()).collect());
    let neighbors = e.fabric.neighbors.iter().map(|n| n.address.to_string());
    let neighbors = join(neighbors.collect());
    // VXLAN 머리는 UDP 머리(64비트) 뒤에 있고, VNI는 그 33번째 비트부터다.
    let side = |way: &str| {
        let ours = match e.vnis.is_empty() {
            true => String::new(),
            false => format!(
                "        ip {way} {{ {vteps} }} udp dport {VXLAN_PORT} @th,96,24 {{ {vnis} }} meta mark set {EVPN_MARK} accept\n"
            ),
        };
        ours + &format!("        ip {way} {{ {vteps} }} udp dport {VXLAN_PORT} counter drop\n")
    };
    text += &format!(
        r#"table inet orbivisor_evpn {{
    chain output {{
        type filter hook output priority filter - 10;
        meta mark {EVPN_MARK} meta mark set 0
{}    }}
    chain input {{
        type filter hook input priority filter - 10;
        meta mark {EVPN_MARK} meta mark set 0
{}        iifname {{ "oplb*", "oplr*" }} return
        tcp dport 179 ip saddr != {{ {neighbors} }} drop
        tcp dport 179 meta nfproto ipv6 drop
    }}
}}
"#,
        side("daddr"),
        side("saddr")
    );
    text
}

/// 이웃 하나의 세션
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub neighbor: IpAddr,
    pub established: bool,
    /// 받아들인 경로와 알린 경로의 수
    pub received: u32,
    pub sent: u32,
}

/// 라우터 BGP의 장치와 FRR
#[derive(Debug, Clone)]
pub struct Bgp {
    tag: String,
}

/// 라우터의 BGP 장치 이름(15자)
fn device(router: Uuid) -> String {
    vrf_name(router).replacen("oplr", "oplb", 1)
}

fn unit(daemon: &str) -> String {
    format!("orbivisor-bgp-{daemon}.service")
}

impl Bgp {
    pub fn new(tag: impl Into<String>) -> Self {
        Self { tag: tag.into() }
    }

    /// 이 노드에 있는 VRF 장치의 이름과 번호. 같은 이름으로 다시 만든 VRF는 번호가 다르다.
    pub async fn vrfs(&self) -> Result<BTreeMap<String, u32>, DriverError> {
        #[derive(Deserialize)]
        struct Link {
            #[serde(default)]
            ifname: String,
            #[serde(default)]
            ifindex: u32,
        }
        let out = run("ip", &["-j", "link", "show", "type", "vrf"]).await?;
        let links: Vec<Link> = serde_json::from_str(&out).map_err(|e| DriverError::ToolFailed {
            tool: "ip",
            stderr: format!("unexpected output: {e}"),
        })?;
        Ok(links.into_iter().map(|l| (l.ifname, l.ifindex)).collect())
    }

    /// 이 노드에서 BGP를 쓸 수 없는 까닭
    pub async fn unsupported(&self) -> Option<String> {
        if frr_dir().is_none() {
            return Some("FRR is not installed on this node; install the frr package".into());
        }
        // 두 zebra는 서로의 경로를 지운다.
        let theirs = run("systemctl", &["is-active", "frr.service"]).await;
        theirs.is_ok().then(|| {
            "frr.service is running on this node; stop it so that Orbivisor can run its own FRR"
                .into()
        })
    }

    /// 장치와 FRR을 `speakers`(이 노드가 게이트웨이인 라우터와 그 외부 포트의 MAC)와 `evpn`에 맞춘다. 둘 다 없으면 모두 치운다.
    /// 장치를 맞추지 못한 라우터와 까닭을 돌려준다. 그 라우터도 FRR 설정에는 남긴다: 명령 하나가 잠깐 실패했다고 돌던 세션과
    /// 광고를 거두지 않는다.
    pub async fn sync(
        &self,
        speakers: &[(Speaker, MacAddr)],
        evpn: Option<&Evpn>,
    ) -> Result<BTreeMap<Uuid, String>, DriverError> {
        let wanted: BTreeSet<String> = speakers.iter().map(|(s, _)| device(s.router)).collect();
        let pruned = self.prune_ports(&wanted).await;
        // EVPN은 OVS를 쓰지 않는다. OVS가 멈춘 노드에서도 필터를 맞추고, 남은 포트는 다음에 치운다.
        if evpn.is_none() {
            pruned?;
        }
        let load = ["-f", "/dev/stdin"];
        if !speakers.is_empty() {
            run_in(None, "nft", &load, Some(FILTER.as_bytes())).await?;
        }
        let filter = evpn_filter(evpn);
        if evpn.is_some() {
            run_in(None, "nft", &load, Some(filter.as_bytes())).await?;
        }
        let mut failed = BTreeMap::new();
        for (s, mac) in speakers {
            if let Err(e) = self.ensure_port(s, *mac).await {
                failed.insert(s.router, e.to_string());
            }
        }
        let all: Vec<Speaker> = speakers.iter().map(|(s, _)| s.clone()).collect();
        apply(&config(&all, evpn)).await?;
        if evpn.is_none() {
            // nft가 없는 노드에는 표도 없다.
            let _ = run_in(None, "nft", &load, Some(filter.as_bytes())).await;
        }
        Ok(failed)
    }

    async fn prune_ports(&self, wanted: &BTreeSet<String>) -> Result<(), DriverError> {
        for dev in self.ports().await?.difference(wanted) {
            run(
                "ovs-vsctl",
                &["--timeout=5", "--if-exists", "del-port", "br-int", dev],
            )
            .await?;
        }
        Ok(())
    }

    /// 이 클러스터 표시가 있는 포트. OVS가 없으면 비어 있다.
    async fn ports(&self) -> Result<BTreeSet<String>, DriverError> {
        let mine = format!("external_ids:{PORT_KEY}={}", self.tag);
        let find = [
            "--timeout=5",
            "--bare",
            "--columns=name",
            "find",
            "Interface",
            &mine,
        ];
        match run("ovs-vsctl", &find).await {
            Err(DriverError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(BTreeSet::new())
            }
            out => Ok(out?.split_whitespace().map(String::from).collect()),
        }
    }

    async fn ensure_port(&self, s: &Speaker, mac: MacAddr) -> Result<(), DriverError> {
        let (dev, vrf) = (device(s.router), vrf_name(s.router));
        let table = vrf_table(s.router).to_string();
        let add = [
            "--timeout=5",
            "--may-exist",
            "add-port",
            "br-int",
            &dev,
            "--",
            "set",
            "Interface",
            &dev,
            "type=internal",
            &format!("mac=\"{mac}\""),
            &format!("external_ids:iface-id={}", port_name(s.router)),
            &format!("external_ids:{PORT_KEY}={}", self.tag),
        ];
        run("ovs-vsctl", &add).await?;
        // 게스트 통신이 이 장치를 지나 노드의 다른 곳으로 가지 않게 하고, 링크 전용 주소는 아래에서 직접 넣는다(커널이 만들면
        // 라우터 포트의 답 때문에 중복으로 걸린다).
        run("ip", &["link", "set", &dev, "addrgenmode", "none"]).await?;
        // `arp_ignore`: 외부망에서 노드의 다른 주소(관리 주소 따위)를 묻는 ARP에 라우터의 MAC으로 답하지 않는다.
        for set in ["forwarding=0", "arp_ignore=1"] {
            let set = format!("net.ipv4.conf.{dev}.{set}");
            run("sysctl", &["-q", "-w", &set]).await?;
        }
        // IPv6를 끈 커널에는 없다.
        if Path::new("/proc/sys/net/ipv6").exists() {
            for key in ["forwarding", "accept_ra"] {
                let set = format!("net.ipv6.conf.{dev}.{key}=0");
                run("sysctl", &["-q", "-w", &set]).await?;
            }
        }
        run("ip", &["link", "set", &dev, "master", &vrf, "up"]).await?;
        let mut addresses = s.addresses.clone();
        if addresses.iter().any(|(ip, _)| ip.is_ipv6()) {
            let link: std::net::Ipv6Addr = "fe80::".parse().expect("constant");
            addresses.push((orbivisor_types::ipam::eui64(link, mac).into(), 64));
        }
        for (ip, prefix) in &addresses {
            let net = orbivisor_types::security_group::Cidr {
                addr: *ip,
                prefix: *prefix,
            };
            // `noprefixroute`: ovn-controller가 VRF를 없애면 커널이 서브넷 경로를 노드의 기본 표로 옮겨 관리 통신을 가로챈다.
            let mut set = vec!["address", "replace"];
            let text = net.to_string();
            set.extend([text.as_str(), "dev", &dev, "noprefixroute"]);
            if ip.is_ipv6() {
                set.push("nodad");
            }
            run("ip", &set).await?;
            let subnet = subnet(*ip, *prefix);
            run(
                "ip",
                &["route", "replace", &subnet, "dev", &dev, "table", &table],
            )
            .await?;
        }
        self.prune_addresses(&dev, &addresses).await?;
        // 이 장치에는 OVN이 넘긴 BGP·BFD만 온다. firewalld가 있으면 기본 zone이 BFD를 막으므로 이 장치만(지금 설정에만) 넣는다.
        for d in [&dev, &vrf] {
            let zone = format!("--change-interface={d}");
            let _ = run("firewall-cmd", &["--zone=trusted", &zone]).await;
        }
        Ok(())
    }

    /// 바뀐 라우터의 옛 주소를 뺀다.
    async fn prune_addresses(&self, dev: &str, keep: &[(IpAddr, u8)]) -> Result<(), DriverError> {
        #[derive(Deserialize)]
        struct Link {
            #[serde(default)]
            addr_info: Vec<Addr>,
        }
        #[derive(Deserialize)]
        struct Addr {
            local: IpAddr,
            prefixlen: u8,
        }
        let out = run("ip", &["-j", "address", "show", "dev", dev]).await?;
        let links: Vec<Link> = serde_json::from_str(&out).unwrap_or_default();
        for a in links.iter().flat_map(|l| &l.addr_info) {
            if !keep.contains(&(a.local, a.prefixlen)) {
                let old = format!("{}/{}", a.local, a.prefixlen);
                run("ip", &["address", "del", &old, "dev", dev]).await?;
            }
        }
        Ok(())
    }

    /// 라우터 `router`의 세션들
    pub async fn sessions(&self, router: Uuid) -> Result<Vec<Session>, DriverError> {
        let show = format!("show bgp vrf {} summary json", vrf_name(router));
        let out = run("vtysh", &["-N", SPACE, "-c", &show]).await?;
        parse_sessions(&out).map_err(unexpected)
    }

    /// EVPN 이웃들과의 세션
    pub async fn evpn_sessions(&self) -> Result<Vec<Session>, DriverError> {
        let show = "show bgp l2vpn evpn summary json";
        let out = run("vtysh", &["-N", SPACE, "-c", show]).await?;
        // 주소 체계 하나만 물으면 이웃이 맨 바깥에 있다.
        parse_sessions(&format!(r#"{{"evpn":{out}}}"#)).map_err(unexpected)
    }
}

fn unexpected(e: serde_json::Error) -> DriverError {
    DriverError::ToolFailed {
        tool: "vtysh",
        stderr: format!("unexpected output: {e}"),
    }
}

fn parse_sessions(json: &str) -> Result<Vec<Session>, serde_json::Error> {
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct Family {
        peers: BTreeMap<IpAddr, Peer>,
    }
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct Peer {
        state: String,
        pfx_rcd: u32,
        pfx_snt: u32,
    }
    let families: BTreeMap<String, serde_json::Value> = serde_json::from_str(json)?;
    let mut out = Vec::new();
    for family in families.into_values() {
        let family: Family = serde_json::from_value(family).unwrap_or_default();
        out.extend(family.peers.into_iter().map(|(neighbor, p)| Session {
            neighbor,
            established: p.state == "Established",
            received: p.pfx_rcd,
            sent: p.pfx_snt,
        }));
    }
    Ok(out)
}

/// 주소가 든 서브넷(`주소/길이`)
fn subnet(ip: IpAddr, prefix: u8) -> String {
    let net: IpAddr = match ip {
        IpAddr::V4(a) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
            std::net::Ipv4Addr::from(u32::from(a) & mask).into()
        }
        IpAddr::V6(a) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);
            std::net::Ipv6Addr::from(u128::from(a) & mask).into()
        }
    };
    format!("{net}/{prefix}")
}

fn frr_dir() -> Option<&'static str> {
    DIRS.into_iter()
        .find(|d| Path::new(d).join("bgpd").exists())
}

/// FRR이 `text`로 돌게 한다. 도는 bgpd에는 바뀐 줄만 준다. 비면 멈춘다.
async fn apply(text: &str) -> Result<(), DriverError> {
    let file = format!("{RUN}/bgpd.conf");
    // 바꾸다 멈춘 표시: 도는 bgpd가 파일과 다를 수 있다.
    let dirty = format!("{RUN}/changing");
    let units = DAEMONS.map(unit);
    let units: Vec<&str> = units.iter().map(String::as_str).collect();
    if text.is_empty() {
        if Path::new(RUN).exists() {
            let stop: Vec<&str> = std::iter::once("stop").chain(units).collect();
            run("systemctl", &stop).await?;
            let _ = run("nft", &["delete", "table", "inet", "orbivisor_bgp"]).await;
            std::fs::remove_dir_all(RUN)?;
        }
        return Ok(());
    }
    let Some(dir) = frr_dir() else {
        return Err(DriverError::Overlay("FRR is not installed".into()));
    };
    run("install", &["-d", "-m", "755", RUN]).await?;
    // SELinux가 켜진 노드에서 bgpd가 읽을 수 있게(없으면 실패해도 된다)
    let _ = run("chcon", &["-t", "frr_var_run_t", RUN]).await;
    run_in(
        None,
        "systemd-tmpfiles",
        &["--create", "-"],
        Some(SOCKETS.as_bytes()),
    )
    .await?;
    let mut reload = false;
    for d in DAEMONS {
        let path = format!("/etc/systemd/system/{}", unit(d));
        let want = unit_text(dir, d);
        if std::fs::read_to_string(&path).is_ok_and(|now| now == want) {
            continue;
        }
        std::fs::write(&path, want)?;
        reload = true;
    }
    if reload {
        run("systemctl", &["daemon-reload"]).await?;
    }
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let running = run("systemctl", &["is-active", &unit("bgpd")])
        .await
        .is_ok();
    let mut restart = !running || Path::new(&dirty).exists();
    if old != text {
        std::fs::write(&dirty, "")?;
        write_config(&file, text).await?;
        restart = restart || {
            // `--no-fork`가 없으면 vtysh가 데몬마다 만든 자식들이 표준 입력을 나눠 읽어, 적용되지 않은 채 성공을 돌려준다.
            let load = ["-N", SPACE, "--no-fork", "-f", "/dev/stdin"];
            let commands = changes(&old, text);
            let done = run_in(None, "vtysh", &load, Some(commands.as_bytes())).await;
            // 오류 글에는 거절된 줄이 있고, 그 줄에 비밀번호가 있을 수 있다.
            done.inspect_err(|_| tracing::warn!("bgpd refused a change; restarting it"))
                .is_err()
        };
    }
    let start: Vec<&str> = std::iter::once("start").chain(units).collect();
    if restart && running {
        run("systemctl", &["restart", &unit("bgpd")]).await?;
    }
    run("systemctl", &start).await?;
    match std::fs::remove_file(&dirty) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// 비밀번호가 든 파일이라 만들 때부터 0600이다. 권한을 버린 bgpd가 읽는다.
async fn write_config(file: &str, text: &str) -> Result<(), DriverError> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let new = format!("{file}.new");
    let _ = std::fs::remove_file(&new);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    f.write_all(text.as_bytes())?;
    run("chown", &["frr:frr", &new]).await?;
    std::fs::rename(&new, file)?;
    Ok(())
}

/// FRR 데몬은 준비를 `sd_notify`가 아니라 `-d`의 갈라짐으로 알린다. TCP 관리 포트는 열지 않는다(`-P 0`). 켜고 끄는 것은 에이전트가 하므로 부팅 때 저절로 뜨지 않는다.
fn unit_text(dir: &str, daemon: &str) -> String {
    let (after, extra) = match daemon {
        "mgmtd" => (String::new(), String::new()),
        "bgpd" => (
            format!("After={} {}\n", unit("zebra"), unit("bfdd")),
            format!(" -f {RUN}/bgpd.conf"),
        ),
        _ => (format!("After={}\n", unit("mgmtd")), String::new()),
    };
    format!(
        "[Unit]\n\
         Description=Orbivisor BGP ({daemon})\n\
         {after}\n\
         [Service]\n\
         Type=forking\n\
         LimitCORE=0\n\
         ExecStart={dir}/{daemon} -d -N {SPACE} -P 0{extra}\n\
         Restart=always\n\
         RestartSec=1\n"
    )
}

async fn run(program: &'static str, args: &[&str]) -> Result<String, DriverError> {
    run_in(None, program, args, None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_and_subnet_names() {
        let id = Uuid::from_u128(0xabc);
        assert_eq!(device(id), "oplb00000000abc");
        assert_eq!(subnet("172.24.4.10".parse().unwrap(), 24), "172.24.4.0/24");
        assert_eq!(subnet("172.24.4.10".parse().unwrap(), 0), "0.0.0.0/0");
        assert_eq!(subnet("fd24::10".parse().unwrap(), 64), "fd24::/64");
    }

    #[test]
    fn only_evpn_vnis_pass_to_outside_vteps() {
        let mut e = Evpn {
            local: "10.0.0.1".parse().unwrap(),
            fabric: serde_json::from_str(
                r#"{"asn": 65010, "neighbors": [{"address": "10.0.0.3", "asn": 65000}], "vteps": ["10.0.0.3", "10.0.0.4"]}"#,
            )
            .unwrap(),
            vnis: vec![100, 200],
            others: vec![300],
        };
        let text = evpn_filter(Some(&e));
        let ours = |way| {
            format!(
                "ip {way} {{ 10.0.0.3, 10.0.0.4 }} udp dport 4789 @th,96,24 {{ 100, 200 }} meta mark set {EVPN_MARK} accept\n        ip {way} {{ 10.0.0.3, 10.0.0.4 }} udp dport 4789 counter drop\n"
            )
        };
        assert!(
            text.contains(&ours("daddr")) && text.contains(&ours("saddr")),
            "{text}"
        );
        assert!(
            text.contains("tcp dport 179 ip saddr != { 10.0.0.3 } drop"),
            "{text}"
        );
        // 두 방향 모두 앞서 붙은 표시부터 지운다.
        let clear =
            format!("priority filter - 10;\n        meta mark {EVPN_MARK} meta mark set 0\n");
        assert_eq!(text.matches(&clear).count(), 2, "{text}");
        // 네트워크가 없으면 아무 VNI도 지나지 않는다(빈 집합은 nft가 거절한다).
        e.vnis.clear();
        let text = evpn_filter(Some(&e));
        assert!(!text.contains("accept") && text.matches("counter drop").count() == 2);
        assert!(!evpn_filter(None).contains("chain"));
    }

    #[test]
    fn sessions_are_read_from_the_summary() {
        let json = r#"{"ipv4Unicast": {"routerId": "172.24.4.10", "as": 65010, "peers": {
            "172.24.4.1": {"remoteAs": 65000, "state": "Established", "pfxRcd": 3, "pfxSnt": 2},
            "172.24.4.2": {"remoteAs": 65000, "state": "Active", "pfxRcd": 0, "pfxSnt": 0}}},
            "ipv6Unicast": {"warning": "no neighbors"}}"#;
        let s = parse_sessions(json).unwrap();
        assert_eq!(s.len(), 2);
        assert!(s[0].established && !s[1].established);
        assert_eq!((s[0].received, s[0].sent), (3, 2));
        assert!(parse_sessions("{}").unwrap().is_empty());
    }
}
