//! 게스트 안 NIC 주소 다시 올리기(계획 128 §6 — "에이전트로 적용"). 호스트가 IPAM 주소로 요청을 만들고, Orbivisor 에이전트의
//! `orbivisor-net-apply`가 받거나, 아니면 qemu-ga `guest-exec`로 정해진 명령만 돌린다([`exec_plan`]). 사용자 글은 받지 않는다 —
//! 값은 모두 서버가 정하고 argv로만 넘긴다(셸 없음).

use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::file_restore::GuestOsKind;

/// Orbivisor 에이전트의 주소 다시 올리기 명령
pub const NET_APPLY_COMMAND: &str = "orbivisor-net-apply";
/// 요청의 주소·DNS 수 상한(에이전트도 같은 수로 자른다)
pub const MAX_NET_APPLY_ITEMS: usize = 4;

/// 게스트의 NIC 하나(MAC으로 찾음)에 다시 올릴 주소
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NetApplyRequest {
    /// NIC의 MAC(`52:54:00:…`, 소문자)
    pub mac: String,
    /// IPv4를 DHCP로 받는다(갱신). 거짓이면 `addresses`의 IPv4를 정적으로 둔다.
    pub dhcp: bool,
    /// 정적으로 둘 주소(`주소/접두사`). DHCP면 IPv6 정적 주소만 든다.
    #[serde(default)]
    pub addresses: Vec<String>,
    /// 기본 경로(체계마다 하나까지)
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub gateways: Vec<IpAddr>,
    /// DNS 서버
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub dns: Vec<IpAddr>,
}

impl NetApplyRequest {
    /// 서버가 만든 요청의 꼴을 다시 본다(주소 꼴·수). 맞지 않으면 까닭.
    pub fn validate(&self) -> Result<(), String> {
        if self.mac.parse::<crate::vm::MacAddr>().is_err() {
            return Err(format!("bad MAC {:?}", self.mac));
        }
        if self.addresses.len() > MAX_NET_APPLY_ITEMS
            || self.gateways.len() > 2
            || self.dns.len() > MAX_NET_APPLY_ITEMS
        {
            return Err("too many addresses".into());
        }
        for a in &self.addresses {
            parse_cidr(a).ok_or_else(|| format!("bad address {a:?}"))?;
        }
        if !self.dhcp && !self.addresses.iter().any(|a| a.contains('.')) {
            return Err("a static IPv4 address is needed without DHCP".into());
        }
        Ok(())
    }
}

/// `주소/접두사`를 푼다(접두사는 체계의 범위 안).
pub fn parse_cidr(s: &str) -> Option<(IpAddr, u8)> {
    let (ip, prefix) = s.split_once('/')?;
    let ip: IpAddr = ip.parse().ok()?;
    let prefix: u8 = prefix.parse().ok()?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    (prefix <= max).then_some((ip, prefix))
}

/// IPv4 접두사의 마스크(`255.255.255.0`)
pub fn ipv4_mask(prefix: u8) -> std::net::Ipv4Addr {
    let bits = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix.min(32)))
    };
    std::net::Ipv4Addr::from(bits)
}

/// 게스트가 알린 인터페이스 이름을 argv로 넘겨도 되는지(게스트 값은 믿지 않는다): Linux는 커널 이름 규칙 안
/// (`[A-Za-z0-9_.:@-]`, 1~15바이트, `-`로 시작하지 않음 — 옵션으로 읽히지 않게), Windows는 1~128글자에 제어 글자·따옴표 없음.
pub fn valid_ifname(os: GuestOsKind, name: &str) -> bool {
    match os {
        GuestOsKind::Windows => {
            let n = name.chars().count();
            (1..=128).contains(&n)
                && !name.starts_with('-')
                && !name.starts_with('/')
                && !name.chars().any(|c| c.is_control() || c == '"')
        }
        _ => {
            (1..=15).contains(&name.len())
                && !name.starts_with('-')
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:@-".contains(&b))
        }
    }
}

/// qemu-ga `guest-exec` 길(계획 128 §6.2)의 명령: 갈래 차례대로 해 보고 처음 끝까지 된 갈래에서 멈춘다. 갈래는 단계(argv — 첫
/// 칸이 절대 경로 프로그램)의 목록이다. 정적 주소는 NetworkManager(`nmcli device modify` — 이번 켜짐에만)와 Windows `netsh`만
/// 한다. 할 수 있는 것이 없으면 빈 목록(콘솔에서).
pub fn exec_plan(os: GuestOsKind, ifname: &str, req: &NetApplyRequest) -> Vec<Vec<Vec<String>>> {
    let s = |v: &[&str]| v.iter().map(|a| (*a).to_string()).collect::<Vec<String>>();
    let v4: Vec<(IpAddr, u8)> = req
        .addresses
        .iter()
        .filter_map(|a| parse_cidr(a))
        .filter(|(ip, _)| ip.is_ipv4())
        .collect();
    let gw4 = req.gateways.iter().find(|g| g.is_ipv4());
    match os {
        GuestOsKind::Linux if req.dhcp => vec![
            vec![s(&["/usr/bin/networkctl", "reconfigure", ifname])],
            vec![s(&["/usr/bin/nmcli", "device", "up", ifname])],
            vec![
                s(&["/usr/sbin/dhclient", "-r", ifname]),
                s(&["/usr/sbin/dhclient", ifname]),
            ],
        ],
        GuestOsKind::Linux => {
            let Some((ip, prefix)) = v4.first() else {
                return Vec::new();
            };
            let mut argv = s(&[
                "/usr/bin/nmcli",
                "device",
                "modify",
                ifname,
                "ipv4.method",
                "manual",
                "ipv4.addresses",
            ]);
            argv.push(format!("{ip}/{prefix}"));
            if let Some(g) = gw4 {
                argv.push("ipv4.gateway".into());
                argv.push(g.to_string());
            }
            let dns: Vec<String> = req
                .dns
                .iter()
                .filter(|d| d.is_ipv4())
                .map(ToString::to_string)
                .collect();
            if !dns.is_empty() {
                argv.push("ipv4.dns".into());
                argv.push(dns.join(","));
            }
            vec![vec![argv]]
        }
        GuestOsKind::Windows if req.dhcp => vec![vec![
            s(&[r"C:\Windows\System32\ipconfig.exe", "/release", ifname]),
            s(&[r"C:\Windows\System32\ipconfig.exe", "/renew", ifname]),
        ]],
        GuestOsKind::Windows => {
            let Some((ip, prefix)) = v4.first() else {
                return Vec::new();
            };
            let netsh = r"C:\Windows\System32\netsh.exe";
            let mut set = s(&[netsh, "interface", "ipv4", "set", "address"]);
            set.push(format!("name={ifname}"));
            set.push("static".into());
            set.push(ip.to_string());
            set.push(ipv4_mask(*prefix).to_string());
            if let Some(g) = gw4 {
                set.push(g.to_string());
            }
            let mut steps = vec![set];
            if let Some(d) = req.dns.iter().find(|d| d.is_ipv4()) {
                let mut dns = s(&[netsh, "interface", "ipv4", "set", "dnsservers"]);
                dns.push(format!("name={ifname}"));
                dns.push("static".into());
                dns.push(d.to_string());
                dns.push("primary".into());
                steps.push(dns);
            }
            vec![steps]
        }
        GuestOsKind::Other => Vec::new(),
    }
}

/// 에이전트로 적용(`POST /vms/{key}/nics/{index}/guest-apply`)의 답
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GuestApplyResponse {
    /// 쓴 길: `orbivisor-agent`(`orbivisor-net-apply`) 또는 `guest-exec`(qemu-ga 등)
    pub via: String,
    /// 게스트 안에서 쓴 방법(`nmcli`·`networkctl`·`dhclient`·`ip`·`netsh`·`ipconfig`)
    pub method: String,
    /// 게스트 설정에 남는지(거짓이면 이번 켜짐에만 — 다시 켜면 게스트 설정·cloud-init이 다시 적용)
    pub persistent: bool,
    /// 돌린 명령(보기용)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub commands: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(dhcp: bool) -> NetApplyRequest {
        NetApplyRequest {
            mac: "52:54:00:12:34:56".into(),
            dhcp,
            addresses: vec!["10.0.0.9/24".into(), "fd00::9/64".into()],
            gateways: vec!["10.0.0.1".parse().unwrap()],
            dns: vec!["10.0.0.53".parse().unwrap()],
        }
    }

    #[test]
    fn requests_are_checked() {
        req(true).validate().unwrap();
        req(false).validate().unwrap();
        let mut r = req(false);
        r.addresses = vec!["fd00::9/64".into()];
        assert!(r.validate().is_err(), "static without IPv4");
        let mut r = req(true);
        r.addresses = vec!["10.0.0.9/33".into()];
        assert!(r.validate().is_err());
        let mut r = req(true);
        r.mac = "52:54:00:12:34".into();
        assert!(r.validate().is_err());
        assert_eq!(ipv4_mask(24).to_string(), "255.255.255.0");
        assert_eq!(ipv4_mask(0).to_string(), "0.0.0.0");
        assert_eq!(ipv4_mask(32).to_string(), "255.255.255.255");
    }

    /// 게스트가 알린 이름은 옵션·셸 글자가 아닐 때만 argv로 넘긴다.
    #[test]
    fn interface_names_from_the_guest_are_checked() {
        let linux = GuestOsKind::Linux;
        assert!(
            valid_ifname(linux, "eth0")
                && valid_ifname(linux, "enp1s0")
                && valid_ifname(linux, "br-x.10")
        );
        for bad in [
            "",
            "-h",
            "eth0; rm -rf /",
            "a b",
            "averyveryverylongname",
            "$(x)",
        ] {
            assert!(!valid_ifname(linux, bad), "{bad}");
        }
        let win = GuestOsKind::Windows;
        assert!(valid_ifname(win, "Ethernet 2"));
        for bad in ["", "/all", "a\"b", "a\nb"] {
            assert!(!valid_ifname(win, bad), "{bad:?}");
        }
    }

    #[test]
    fn exec_plans_are_fixed_argv() {
        let p = exec_plan(GuestOsKind::Linux, "eth0", &req(true));
        assert_eq!(p.len(), 3);
        assert_eq!(
            p[0],
            vec![vec!["/usr/bin/networkctl", "reconfigure", "eth0"]]
        );
        assert_eq!(p[2].len(), 2);
        let p = exec_plan(GuestOsKind::Linux, "eth0", &req(false));
        assert_eq!(
            p,
            vec![vec![vec![
                "/usr/bin/nmcli",
                "device",
                "modify",
                "eth0",
                "ipv4.method",
                "manual",
                "ipv4.addresses",
                "10.0.0.9/24",
                "ipv4.gateway",
                "10.0.0.1",
                "ipv4.dns",
                "10.0.0.53"
            ]]]
        );
        let p = exec_plan(GuestOsKind::Windows, "Ethernet", &req(false));
        assert_eq!(
            p[0][0],
            vec![
                r"C:\Windows\System32\netsh.exe",
                "interface",
                "ipv4",
                "set",
                "address",
                "name=Ethernet",
                "static",
                "10.0.0.9",
                "255.255.255.0",
                "10.0.0.1"
            ]
        );
        assert_eq!(p[0].len(), 2);
        assert_eq!(
            exec_plan(GuestOsKind::Windows, "Ethernet", &req(true))[0].len(),
            2
        );
        assert!(exec_plan(GuestOsKind::Other, "x", &req(true)).is_empty());
    }
}
