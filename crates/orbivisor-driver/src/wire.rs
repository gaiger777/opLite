//! 노드 간 암호화의 노드 쪽(계획 182 §5): WireGuard 장치 하나를 두고, VM 네트워크 터널(Geneve·VXLAN)의 UDP 포트만 경로 규칙으로
//! 그 장치에 보낸다. 터널 주소는 바뀌지 않는다. 개인 키는 디스크와 명령 인자에 남기지 않는다(표준 입력). 관리하는 것은
//! 장치 [`DEVICE`], 경로 표 [`TABLE`]과 규칙 우선순위 [`MARK_PREF`]·[`TABLE`], nftables 표 `inet opl_wire_<태그>`, 부팅 때 평문을 막는
//! [`BOOT_RULES`]·[`BOOT_UNIT`]뿐이다.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::process::Stdio;

use orbivisor_types::network::VXLAN_PORT;
use orbivisor_types::sdn::GENEVE_PORT;
use orbivisor_types::security_group::Cidr;
use orbivisor_types::wire::{WireStage, WireUnsupported};
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use crate::error::DriverError;
use crate::net::failure_text;

/// WireGuard 장치 이름
pub const DEVICE: &str = "oplwg0";
/// WireGuard가 듣는 UDP 포트
pub const PORT: u16 = 51820;
/// 경로 표의 번호이자 규칙의 우선순위
const TABLE: &str = "6081";
/// 장치가 내보내는 바깥 패킷의 표시와, 그것을 원래 경로로 보내는 규칙의 우선순위. 상대가 터널 포트에서 보낸 것처럼 꾸민 패킷에
/// 답할 때도 다시 장치로 들어가지 않는다.
const MARK: &str = "0x17c1";
const MARK_PREF: &str = "6080";
/// `enforced`인 노드가 재부팅했을 때, 배포판의 OVS·OVN이 데몬보다 먼저 떠도 평문을 막는 규칙과 systemd 단위
const BOOT_RULES: &str = "/etc/orbivisor/wire-block.nft";
const BOOT_UNIT: &str = "orbivisor-wire-block.service";
/// 장치의 주소. 주소가 하나도 없으면 커널이 `rp_filter=2`에서도 받은 패킷을 버린다.
const LINK_ADDR: &str = "169.254.60.81/32";
/// 암호화해 보내는 터널 포트
/// 클러스터 밖의 VTEP과 평문으로 주고받아도 되는 VXLAN의 표시("OEVN")
pub(crate) const EVPN_MARK: u32 = 0x4f45_564e;
const TUNNEL_PORTS: [u16; 2] = [GENEVE_PORT, VXLAN_PORT];

/// 상대 노드 하나: 그 노드에게서 직접 받은 공개 키와 터널 주소
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WirePeerKey {
    pub public_key: String,
    pub addr: IpAddr,
}

/// 이 노드가 갖춰야 할 모습(`off`가 아닌 단계)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireSet {
    pub stage: WireStage,
    /// 이 노드의 터널 주소
    pub local: IpAddr,
    /// 물리망 장치의 MTU. 장치도 같게 두어 VM의 MTU를 바꾸지 않는다(조각내기는 바깥 패킷에서 일어난다).
    pub mtu: u32,
    pub peers: Vec<WirePeerKey>,
}

/// `wg`·`ip`·`nft`로 맞춘다.
#[derive(Debug, Clone)]
pub struct Wire {
    tag: String,
    /// 있으면 모든 명령을 이 네트워크 이름공간에서 부른다(시험용).
    netns: Option<String>,
}

impl Wire {
    pub fn new(tag: impl Into<String>) -> Self {
        Self {
            tag: tag.into(),
            netns: None,
        }
    }

    pub fn in_netns(mut self, name: impl Into<String>) -> Self {
        self.netns = Some(name.into());
        self
    }

    /// 이 노드에서 켤 수 없는 까닭
    pub async fn unsupported(&self) -> Option<WireUnsupported> {
        let fips = tokio::fs::read_to_string("/proc/sys/crypto/fips_enabled").await;
        if fips.is_ok_and(|v| v.trim() == "1") {
            return Some(WireUnsupported::Fips);
        }
        if !Path::new("/sys/module/wireguard").exists()
            && self
                .run("modprobe", &["-n", "-q", "wireguard"])
                .await
                .is_err()
        {
            return Some(WireUnsupported::NoModule);
        }
        let tool = self.run("wg", &["--version"]).await;
        tool.is_err().then_some(WireUnsupported::NoTool)
    }

    /// 터널 주소 `addr`이 있는 장치와 그 MTU
    pub async fn underlay(&self, addr: IpAddr) -> Result<Option<(String, u32)>, DriverError> {
        let out = self.run("ip", &["-j", "address", "show"]).await?;
        underlay_link(&out, addr)
    }

    /// 장치와 키를 만들고(있으면 이어 쓰고) 공개 키를 돌려준다.
    pub async fn ensure_device(&self, mtu: u32) -> Result<String, DriverError> {
        let alias = format!("opl:{}", self.tag);
        match self.alias().await? {
            None => {
                let add = ["link", "add", "dev", DEVICE, "type", "wireguard"];
                self.run("ip", &add).await?;
            }
            // 만들다 멈춘 것은 alias가 비어 있다.
            Some(a) if a.is_empty() || a == alias => {}
            Some(_) => {
                return Err(DriverError::Overlay(format!(
                    "{DEVICE} belongs to another cluster"
                )));
            }
        }
        self.run("ip", &["link", "set", "dev", DEVICE, "alias", &alias])
            .await?;
        let mut key = self.public_key().await?;
        if key.is_none() {
            let private = self.run("wg", &["genkey"]).await?;
            let port = PORT.to_string();
            let set = [
                "set",
                DEVICE,
                "private-key",
                "/dev/stdin",
                "listen-port",
                &port,
                "fwmark",
                MARK,
            ];
            self.run_with("wg", &set, Some(private.as_bytes())).await?;
            key = self.public_key().await?;
        }
        let rp_filter = format!("net.ipv4.conf.{DEVICE}.rp_filter=2");
        self.run("sysctl", &["-q", "-w", &rp_filter]).await?;
        self.run("ip", &["address", "replace", LINK_ADDR, "dev", DEVICE])
            .await?;
        self.run(
            "ip",
            &["link", "set", "dev", DEVICE, "mtu", &mtu.to_string(), "up"],
        )
        .await?;
        key.ok_or_else(|| DriverError::Overlay(format!("{DEVICE} has no key")))
    }

    /// 장치([`Self::ensure_device`]가 만든 것)의 상대·경로·규칙·평문 거절을 `set`에 맞춘다. 어느 순간에도 평문을 버리면서
    /// 평문으로 보내지 않게, 올릴 때는 규칙 다음에 거절을, 내릴 때는 거절을 푼 다음에 규칙을 바꾼다.
    pub async fn apply(&self, set: &WireSet) -> Result<(), DriverError> {
        self.sync_peers(&set.peers).await?;
        self.sync_routes(set.local, &set.peers).await?;
        if set.stage < WireStage::Enforced {
            self.accept_plaintext().await?;
        }
        self.sync_rules(set.local, set.stage >= WireStage::Sending)
            .await?;
        if set.stage == WireStage::Enforced {
            self.block_plaintext().await?;
        }
        Ok(())
    }

    /// 평문 터널 패킷을 보내지도 받지도 않게 한다. 장치나 키가 없어도 된다.
    pub async fn block_plaintext(&self) -> Result<(), DriverError> {
        let rules = ruleset(&self.tag);
        self.run_with("nft", &["-f", "-"], Some(rules.as_bytes()))
            .await?;
        if self.netns.is_none() {
            let unit = format!("/etc/systemd/system/{BOOT_UNIT}");
            if write_changed(BOOT_RULES, &rules)? | write_changed(&unit, &boot_unit())? {
                self.run("systemctl", &["daemon-reload"]).await?;
            }
            self.run("systemctl", &["enable", "-q", BOOT_UNIT]).await?;
        }
        Ok(())
    }

    /// 평문 거절 표가 지금 있는지(누가 규칙을 모두 비웠을 수 있다)
    pub async fn blocks_plaintext(&self) -> bool {
        let table = table(&self.tag);
        let list = ["list", "table", "inet", &table];
        self.run("nft", &list).await.is_ok()
    }

    /// 장치에 이미 있는 상대([`Self::ensure_device`] 뒤에 부른다)
    pub async fn peers(&self) -> Result<Vec<WirePeerKey>, DriverError> {
        let out = self.run("wg", &["show", DEVICE, "allowed-ips"]).await?;
        Ok(columns(&out)
            .filter_map(|(key, ips)| {
                Some(WirePeerKey {
                    public_key: key.to_string(),
                    addr: ips.split('/').next()?.parse().ok()?,
                })
            })
            .collect())
    }

    /// 물리망 장치 `underlay`의 firewalld zone은 받는데 [`DEVICE`]의 zone은 막는 터널 포트가 있으면 그 까닭과 여는 명령. 풀려서
    /// 나온 패킷은 [`DEVICE`]로 들어오므로, 그대로 켜면 지금 되던 통신이 끊긴다. 설정은 바꾸지 않는다. firewalld가 없거나 읽지
    /// 못하면 None이다. `peers`(상대 노드)의 주소가 모두 zone의 소스로 묶여 있으면 어느 장치로 들어와도 zone이 같다.
    pub async fn firewall_problem(&self, underlay: &str, peers: &[IpAddr]) -> Option<String> {
        let state = self.run("firewall-cmd", &["--state"]).await.ok()?;
        if state.trim() != "running" {
            return None;
        }
        let sources = self.source_zones().await;
        if !peers.is_empty() && peers.iter().all(|p| source_zone(&sources, *p).is_some()) {
            return None;
        }
        let (from, to) = (self.zone(underlay).await?, self.zone(DEVICE).await?);
        if from == to || self.accepts_all(&to).await {
            return None;
        }
        let open_before = self.accepts_all(&from).await;
        let mut closed = Vec::new();
        for port in TUNNEL_PORTS {
            if (open_before || self.port_open(&from, port).await)
                && !self.port_open(&to, port).await
            {
                closed.push(port);
            }
        }
        if closed.is_empty() {
            return None;
        }
        let join = |f: fn(&u16) -> String| closed.iter().map(f).collect::<Vec<_>>().join(" ");
        Some(format!(
            "firewalld zone {to:?} (interface {DEVICE}) does not allow tunnel port(s) {}; open them with \
             `firewall-cmd --permanent --zone={to} {}` and `firewall-cmd --reload`",
            join(|p| format!("{p}/udp")),
            join(|p| format!("--add-port={p}/udp")),
        ))
    }

    /// 장치 `dev`로 들어오는 `peers`(상대 노드)의 UDP `port`를 firewalld가 받지 않으면 그 까닭과 여는 명령(포트 미러링, 계획
    /// 183). 설정은 바꾸지 않는다. firewalld가 없거나 읽지 못하면 None이다.
    pub async fn closed_port(&self, dev: &str, peers: &[IpAddr], port: u16) -> Option<String> {
        let state = self.run("firewall-cmd", &["--state"]).await.ok()?;
        if state.trim() != "running" {
            return None;
        }
        let sources = self.source_zones().await;
        let mut zones = BTreeMap::new();
        for peer in peers {
            match source_zone(&sources, *peer) {
                Some(zone) => zones.insert(zone.to_owned(), format!("source {peer}")),
                None => zones.insert(self.zone(dev).await?, format!("interface {dev}")),
            };
        }
        for (zone, of) in zones {
            if !self.accepts_all(&zone).await && !self.port_open(&zone, port).await {
                return Some(format!(
                    "firewalld zone {zone:?} ({of}) does not allow UDP port {port}; open it with \
                     `firewall-cmd --permanent --zone={zone} --add-port={port}/udp` and `firewall-cmd --reload`"
                ));
            }
        }
        None
    }

    /// 소스 주소로 묶은 zone들. firewalld는 이것을 장치의 zone보다 먼저 쓴다.
    async fn source_zones(&self) -> Vec<(Cidr, String)> {
        let out = self.run("firewall-cmd", &["--get-active-zones"]).await;
        parse_source_zones(&out.unwrap_or_default())
    }

    /// 장치의 zone. 정하지 않은 장치는 기본 zone이다.
    async fn zone(&self, dev: &str) -> Option<String> {
        let of = format!("--get-zone-of-interface={dev}");
        let zone = match self.run("firewall-cmd", &[&of]).await {
            Ok(zone) => zone,
            Err(_) => {
                let default = ["--get-default-zone"];
                self.run("firewall-cmd", &default).await.ok()?
            }
        };
        let zone = zone.trim();
        (!zone.is_empty()).then(|| zone.to_string())
    }

    async fn accepts_all(&self, zone: &str) -> bool {
        let arg = format!("--zone={zone}");
        let get = ["--permanent", arg.as_str(), "--get-target"];
        let target = self.run("firewall-cmd", &get).await;
        zone == "trusted" || target.is_ok_and(|t| t.trim() == "ACCEPT")
    }

    async fn port_open(&self, zone: &str, port: u16) -> bool {
        let zone = format!("--zone={zone}");
        let query = format!("--query-port={port}/udp");
        self.run("firewall-cmd", &[&zone, &query]).await.is_ok()
    }

    /// 모두 치운다(`off`이거나 클러스터에서 빠짐). 없으면 아무것도 하지 않는다. 다른 클러스터의 장치는 두고, 그때는
    /// 규칙도 그 클러스터의 것이므로 건드리지 않는다.
    pub async fn remove(&self) -> Result<(), DriverError> {
        let alias = self.alias().await?;
        let mine = format!("opl:{}", self.tag);
        if alias.as_ref().is_some_and(|a| !a.is_empty() && *a != mine) {
            return Ok(());
        }
        self.accept_plaintext().await?;
        for v6 in [false, true] {
            self.set_rules(v6, false).await?;
        }
        if alias.is_some() {
            self.run("ip", &["link", "del", "dev", DEVICE]).await?;
        }
        Ok(())
    }

    /// 상대의 공개 키 → 마지막 연결 시각(유닉스 초). 한 번도 연결되지 않았으면 0이다.
    pub async fn handshakes(&self) -> Result<BTreeMap<String, u64>, DriverError> {
        let out = self
            .run("wg", &["show", DEVICE, "latest-handshakes"])
            .await?;
        Ok(columns(&out)
            .filter_map(|(key, at)| Some((key.to_string(), at.parse().ok()?)))
            .collect())
    }

    /// 장치의 alias(없으면 빈 글자). 장치가 없으면 None.
    async fn alias(&self) -> Result<Option<String>, DriverError> {
        #[derive(Deserialize)]
        struct Link {
            ifname: String,
            #[serde(default)]
            ifalias: String,
        }
        let out = self.run("ip", &["-j", "link", "show"]).await?;
        let links: Vec<Link> = serde_json::from_str(&out).map_err(bad_output)?;
        let mut links = links.into_iter();
        Ok(links.find(|l| l.ifname == DEVICE).map(|l| l.ifalias))
    }

    async fn public_key(&self) -> Result<Option<String>, DriverError> {
        let out = self.run("wg", &["show", DEVICE, "public-key"]).await?;
        let key = out.trim();
        Ok(is_public_key(key).then(|| key.to_string()))
    }

    async fn sync_peers(&self, peers: &[WirePeerKey]) -> Result<(), DriverError> {
        let out = self.run("wg", &["show", DEVICE, "allowed-ips"]).await?;
        let now: BTreeMap<&str, &str> = columns(&out).collect();
        let ends = self.run("wg", &["show", DEVICE, "endpoints"]).await?;
        let ends: BTreeMap<&str, &str> = columns(&ends).collect();
        for p in peers {
            if !is_public_key(&p.public_key) {
                return Err(DriverError::Overlay(format!(
                    "{} sent a malformed WireGuard key",
                    p.addr
                )));
            }
            let host = host_route(p.addr);
            let endpoint = SocketAddr::new(p.addr, PORT).to_string();
            let key = p.public_key.as_str();
            // 장치는 상대가 보낸 주소를 따라가므로, 누가 주소를 바꿔 중계했으면 되돌린다.
            if now.get(key) != Some(&host.as_str()) || ends.get(key) != Some(&endpoint.as_str()) {
                let set = [
                    "set",
                    DEVICE,
                    "peer",
                    &p.public_key,
                    "endpoint",
                    &endpoint,
                    "allowed-ips",
                    &host,
                    "persistent-keepalive",
                    "25",
                ];
                self.run("wg", &set).await?;
            }
        }
        let wanted: BTreeSet<&str> = peers.iter().map(|p| p.public_key.as_str()).collect();
        for key in now.keys().filter(|k| !wanted.contains(**k)) {
            self.run("wg", &["set", DEVICE, "peer", key, "remove"])
                .await?;
        }
        Ok(())
    }

    async fn sync_routes(&self, local: IpAddr, peers: &[WirePeerKey]) -> Result<(), DriverError> {
        let f = family(local.is_ipv6());
        let src = local.to_string();
        // 표가 아직 없으면 실패한다.
        let show = [f, "route", "show", "table", TABLE];
        let now = self.run("ip", &show).await.unwrap_or_default();
        let wanted: BTreeSet<IpAddr> = peers.iter().map(|p| p.addr).collect();
        for addr in &wanted {
            let host = host_route(*addr);
            let route = [
                f, "route", "replace", &host, "dev", DEVICE, "src", &src, "table", TABLE,
            ];
            self.run("ip", &route).await?;
        }
        let stale = now
            .lines()
            .filter_map(|l| l.split_whitespace().next()?.parse::<IpAddr>().ok())
            .filter(|a| !wanted.contains(a));
        for addr in stale {
            let host = host_route(addr);
            self.run("ip", &[f, "route", "del", &host, "table", TABLE])
                .await?;
        }
        Ok(())
    }

    /// 터널 주소와 같은 주소 체계의 규칙을 `on`에 맞추고, 다른 체계의 것은 치운다.
    async fn sync_rules(&self, local: IpAddr, on: bool) -> Result<(), DriverError> {
        self.set_rules(local.is_ipv6(), on).await?;
        self.set_rules(!local.is_ipv6(), false).await
    }

    async fn set_rules(&self, v6: bool, on: bool) -> Result<(), DriverError> {
        let f = family(v6);
        // IPv6를 끈 노드에서는 실패한다. 그런 노드에는 규칙도 없다.
        let show = [f, "rule", "show", "pref", TABLE];
        let now = self.run("ip", &show).await.unwrap_or_default();
        if on {
            self.set_mark_rule(f, true).await?;
        }
        for port in TUNNEL_PORTS {
            let port = port.to_string();
            let has = now
                .lines()
                .any(|l| l.contains(&format!("dport {port} lookup {TABLE}")));
            if has == on {
                continue;
            }
            // `iif lo`: 이 노드가 보내는 것만(지나가는 게스트 통신은 아님)
            let rule = [
                f,
                "rule",
                if on { "add" } else { "del" },
                "pref",
                TABLE,
                "iif",
                "lo",
                "ipproto",
                "udp",
                "dport",
                &port,
                "lookup",
                TABLE,
            ];
            self.run("ip", &rule).await?;
        }
        if !on {
            self.set_mark_rule(f, false).await?;
        }
        Ok(())
    }

    /// 장치가 내보내는 바깥 패킷([`MARK`])은 원래 경로로
    async fn set_mark_rule(&self, f: &str, on: bool) -> Result<(), DriverError> {
        let show = [f, "rule", "show", "pref", MARK_PREF];
        let now = self.run("ip", &show).await.unwrap_or_default();
        if now.contains(&format!("fwmark {MARK} ")) != on {
            let verb = if on { "add" } else { "del" };
            let rule = [
                f, "rule", verb, "pref", MARK_PREF, "fwmark", MARK, "lookup", "main",
            ];
            self.run("ip", &rule).await?;
        }
        Ok(())
    }

    /// 평문 거절 표가 있으면 지운다.
    async fn accept_plaintext(&self) -> Result<(), DriverError> {
        let unit = format!("/etc/systemd/system/{BOOT_UNIT}");
        if self.netns.is_none() && Path::new(&unit).exists() {
            self.run("systemctl", &["disable", "-q", BOOT_UNIT]).await?;
            std::fs::remove_file(&unit)?;
            std::fs::remove_file(BOOT_RULES).or_else(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(e),
            })?;
            self.run("systemctl", &["daemon-reload"]).await?;
        }
        let table = table(&self.tag);
        if self.blocks_plaintext().await {
            self.run("nft", &["delete", "table", "inet", &table])
                .await?;
        }
        Ok(())
    }

    async fn run(&self, program: &'static str, args: &[&str]) -> Result<String, DriverError> {
        self.run_with(program, args, None).await
    }

    /// 명령 하나. `input`은 표준 입력으로 준다(키가 인자·디스크에 남지 않게).
    async fn run_with(
        &self,
        program: &'static str,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<String, DriverError> {
        run_in(self.netns.as_deref(), program, args, input).await
    }
}

/// 명령 하나를 이름공간 `netns`(없으면 호스트)에서 돌린다. `input`은 표준 입력으로 준다.
pub(crate) async fn run_in(
    netns: Option<&str>,
    program: &'static str,
    args: &[&str],
    input: Option<&[u8]>,
) -> Result<String, DriverError> {
    let mut cmd = match netns {
        None => tokio::process::Command::new(program),
        Some(ns) => {
            let mut c = tokio::process::Command::new("ip");
            c.args(["netns", "exec", ns, program]);
            c
        }
    };
    let mut child = cmd
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
        // 명령이 먼저 끝났으면 아래의 종료 상태가 까닭을 말한다.
        let _ = stdin.write_all(input).await;
    }
    let output = child.wait_with_output().await?;
    if !output.status.success() {
        return Err(DriverError::ToolFailed {
            tool: program,
            stderr: failure_text(&output.stderr, output.status),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn bad_output(e: serde_json::Error) -> DriverError {
    DriverError::ToolFailed {
        tool: "ip",
        stderr: format!("unexpected output: {e}"),
    }
}

fn family(v6: bool) -> &'static str {
    if v6 { "-6" } else { "-4" }
}

fn host_route(addr: IpAddr) -> String {
    format!("{addr}/{}", if addr.is_ipv6() { 128 } else { 32 })
}

/// `키<탭>값` 줄들(`wg show <장치> <칸>`)
fn columns(out: &str) -> impl Iterator<Item = (&str, &str)> {
    out.lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(k, v)| (k, v.trim()))
}

/// WireGuard 공개 키의 모양(32바이트의 base64, 44글자)인지
pub fn is_public_key(key: &str) -> bool {
    key.len() == 44
        && key.ends_with('=')
        && key[..43]
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
}

fn underlay_link(json: &str, addr: IpAddr) -> Result<Option<(String, u32)>, DriverError> {
    #[derive(Deserialize)]
    struct Link {
        ifname: String,
        mtu: u32,
        #[serde(default)]
        addr_info: Vec<Addr>,
    }
    #[derive(Deserialize)]
    struct Addr {
        #[serde(default)]
        local: Option<IpAddr>,
    }
    let links: Vec<Link> = serde_json::from_str(json).map_err(bad_output)?;
    Ok(links
        .into_iter()
        .find(|l| l.addr_info.iter().any(|a| a.local == Some(addr)))
        .map(|l| (l.ifname, l.mtu)))
}

fn table(tag: &str) -> String {
    format!("opl_wire_{tag}")
}

/// 다르면 쓴다. 썼는지를 돌려준다.
fn write_changed(path: &str, text: &str) -> Result<bool, DriverError> {
    if std::fs::read_to_string(path).is_ok_and(|now| now == text) {
        return Ok(false);
    }
    std::fs::write(path, text)?;
    Ok(true)
}

/// OVS·OVN보다 먼저, 규칙을 비우는 방화벽 서비스보다는 나중에 돈다.
fn boot_unit() -> String {
    format!(
        "[Unit]\n\
         Description=Drop plaintext VM tunnel traffic until Orbivisor encrypts it\n\
         ConditionPathExists={BOOT_RULES}\n\
         After=nftables.service firewalld.service\n\
         Before=ovsdb-server.service ovs-vswitchd.service ovn-controller.service orbivisord.service\n\n\
         [Service]\n\
         Type=oneshot\n\
         RemainAfterExit=yes\n\
         ExecStart=nft -f {BOOT_RULES}\n\n\
         [Install]\n\
         WantedBy=multi-user.target\n"
    )
}

/// 터널 포트의 평문을 나가는 쪽과 들어오는 쪽에서 버리는 규칙. 한 번에 바뀐다. EVPN 필터(계획 185)가 [`EVPN_MARK`]로 표시한
/// 것(클러스터 밖의 VTEP과 주고받는 evpn 영역의 VNI)만 뺀다. 그 상대는 WireGuard를 하지 못한다.
fn ruleset(tag: &str) -> String {
    let table = table(tag);
    let ports = TUNNEL_PORTS.map(|p| p.to_string()).join(", ");
    format!(
        "table inet {table} {{}}\n\
         delete table inet {table}\n\
         table inet {table} {{\n\
         \tchain out {{\n\
         \t\ttype filter hook output priority 0; policy accept;\n\
         \t\tmeta mark {EVPN_MARK} accept\n\
         \t\toifname != \"{DEVICE}\" udp dport {{ {ports} }} counter drop\n\
         \t}}\n\
         \tchain in {{\n\
         \t\ttype filter hook input priority 0; policy accept;\n\
         \t\tmeta mark {EVPN_MARK} accept\n\
         \t\tiifname != \"{DEVICE}\" udp dport {{ {ports} }} counter drop\n\
         \t}}\n\
         }}\n"
    )
}

/// `firewall-cmd --get-active-zones`의 소스 주소와 zone(ipset·MAC 소스는 뺀다)
fn parse_source_zones(out: &str) -> Vec<(Cidr, String)> {
    let mut zone = "";
    let mut found = Vec::new();
    for line in out.lines() {
        if let Some(sources) = line.trim_start().strip_prefix("sources:") {
            let cidrs = sources.split_whitespace().filter_map(|s| s.parse().ok());
            found.extend(cidrs.map(|c| (c, zone.to_owned())));
        } else if !line.starts_with(' ') {
            zone = line.split_whitespace().next().unwrap_or_default();
        }
    }
    found
}

fn source_zone(zones: &[(Cidr, String)], ip: IpAddr) -> Option<&str> {
    let found = zones.iter().find(|(c, _)| c.contains(ip));
    found.map(|(_, zone)| zone.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_bound_to_the_peer_address_wins_over_the_interface() {
        let zones = parse_source_zones(
            "public (default)\n  interfaces: enp0s1 vmbr0\ntrusted\n  interfaces: tailscale0\n  \
             sources: 192.0.2.1/32 198.51.100.0/24 ipset:peers\n",
        );
        let of = |ip: &str| source_zone(&zones, ip.parse().unwrap());
        assert_eq!(of("192.0.2.1"), Some("trusted"));
        assert_eq!(of("198.51.100.7"), Some("trusted"));
        assert_eq!(of("192.0.2.2"), None);
        assert!(parse_source_zones("public\n  interfaces: eth0\n").is_empty());
    }

    #[test]
    fn public_keys_are_checked_before_they_reach_a_command() {
        assert!(is_public_key(
            "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg="
        ));
        for bad in [
            "",
            "(none)",
            "--help",
            "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg",
            "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8 g=",
            "가나다라마바사아자차카타파하=",
        ] {
            assert!(!is_public_key(bad), "{bad}");
        }
    }

    #[test]
    fn plaintext_is_refused_in_both_directions() {
        let text = ruleset("abc");
        assert!(text.starts_with("table inet opl_wire_abc {}\ndelete table inet opl_wire_abc\n"));
        assert!(text.contains("oifname != \"oplwg0\" udp dport { 6081, 4789 } counter drop"));
        assert!(text.contains("iifname != \"oplwg0\" udp dport { 6081, 4789 } counter drop"));
    }

    #[test]
    fn the_underlay_device_is_found_by_its_address() {
        let json = r#"[
            {"ifname":"lo","mtu":65536,"addr_info":[{"local":"127.0.0.1"}]},
            {"ifname":"eth0","mtu":1500,"addr_info":[{"local":"192.0.2.1"},{"local":"fd00::1"}]},
            {"ifname":"oplwg0","mtu":1500,"addr_info":[{}]}]"#;
        let find = |a: &str| underlay_link(json, a.parse().unwrap()).unwrap();
        assert_eq!(find("192.0.2.1"), Some(("eth0".into(), 1500)));
        assert_eq!(find("fd00::1"), Some(("eth0".into(), 1500)));
        assert_eq!(find("192.0.2.9"), None);
    }
}
