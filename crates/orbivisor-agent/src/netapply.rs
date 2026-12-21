//! `orbivisor-net-apply`(계획 128 §6): 호스트가 보낸 이 VM NIC의 주소(Orbivisor IPAM 주소)를 게스트 안에서 다시 올린다. NIC는
//! MAC으로만 찾고, 셸 없이 정해진 프로그램을 argv로 돌린다. 값은 여기서 다시 검사한다(주소 꼴·수, MAC). 정책 파일의
//! `deny = ["orbivisor-net-apply"]`로 막는다.
//!
//! - Linux DHCP: NetworkManager가 그 장치를 다루면 `nmcli device up`, systemd-networkd면 `networkctl reconfigure`
//!   (DHCP를 다시 시작해 브로드캐스트로 묻는다 — `renew`는 옛 임대의 갱신이라 바뀐 주소를 받지 못함), 아니면 `dhclient`.
//! - Linux 정적: NetworkManager면 `nmcli device modify`(이번 켜짐에만), 아니면 `ip`(이번 켜짐에만 — 다시 켜면 게스트 설정·cloud-init).
//! - Windows: DHCP `ipconfig /release`·`/renew`, 정적 `netsh interface ipv4 set address`·`set dnsservers`.

use std::net::IpAddr;
use std::time::Duration;

use serde_json::Value;

use crate::proto::CmdError;

/// 단계 하나의 시간 제한(호스트는 45초 기다린다)
pub const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// 주소·DNS 수 상한
const MAX_ITEMS: usize = 4;

/// 호스트의 요청(검사한 것)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// 소문자 `aa:bb:cc:dd:ee:ff`
    pub mac: String,
    pub dhcp: bool,
    pub addresses: Vec<(IpAddr, u8)>,
    pub gateways: Vec<IpAddr>,
    pub dns: Vec<IpAddr>,
}

/// 돌릴 일: 방법 이름, 게스트 설정에 남는지, 단계(argv)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub method: &'static str,
    pub persistent: bool,
    pub steps: Vec<Vec<String>>,
}

fn param(name: &str) -> CmdError {
    CmdError::param(name)
}

/// 인자를 풀고 검사한다.
pub fn parse(a: &Value) -> Result<Request, CmdError> {
    let mac = a["mac"]
        .as_str()
        .ok_or_else(|| param("mac"))?
        .to_ascii_lowercase();
    let parts: Vec<&str> = mac.split(':').collect();
    if parts.len() != 6
        || !parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(param("mac"));
    }
    let dhcp = a["dhcp"].as_bool().ok_or_else(|| param("dhcp"))?;
    let list = |key: &str| -> Result<Vec<&str>, CmdError> {
        match &a[key] {
            Value::Null => Ok(Vec::new()),
            Value::Array(v) if v.len() <= MAX_ITEMS => v
                .iter()
                .map(|x| x.as_str().ok_or_else(|| param(key)))
                .collect(),
            _ => Err(param(key)),
        }
    };
    let mut addresses = Vec::new();
    for s in list("addresses")? {
        let (ip, prefix) = s.split_once('/').ok_or_else(|| param("addresses"))?;
        let ip: IpAddr = ip.parse().map_err(|_| param("addresses"))?;
        let prefix: u8 = prefix.parse().map_err(|_| param("addresses"))?;
        if prefix > if ip.is_ipv4() { 32 } else { 128 } || ip.is_unspecified() || ip.is_multicast()
        {
            return Err(param("addresses"));
        }
        addresses.push((ip, prefix));
    }
    let ips = |key: &str| -> Result<Vec<IpAddr>, CmdError> {
        list(key)?
            .into_iter()
            .map(|s| s.parse::<IpAddr>().map_err(|_| param(key)))
            .collect()
    };
    let gateways = ips("gateways")?;
    let dns = ips("dns")?;
    if !dhcp && !addresses.iter().any(|(ip, _)| ip.is_ipv4()) {
        return Err(param("addresses"));
    }
    Ok(Request {
        mac,
        dhcp,
        addresses,
        gateways,
        dns,
    })
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|a| (*a).to_string()).collect()
}

fn cidr(ip: &IpAddr, prefix: u8) -> String {
    format!("{ip}/{prefix}")
}

/// Linux에서 쓸 수 있는 도구(찾은 절대 경로)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinuxTools {
    /// NetworkManager가 이 장치를 다룬다(`nmcli` 경로)
    pub nmcli: Option<String>,
    /// systemd-networkd가 이 장치를 다룬다(`networkctl` 경로)
    pub networkctl: Option<String>,
    pub dhclient: Option<String>,
    pub ip: Option<String>,
}

/// Linux 장치 `dev`에 할 일
pub fn plan_linux(dev: &str, req: &Request, t: &LinuxTools) -> Result<Plan, String> {
    let v4: Vec<&(IpAddr, u8)> = req
        .addresses
        .iter()
        .filter(|(ip, _)| ip.is_ipv4())
        .collect();
    let v6: Vec<&(IpAddr, u8)> = req
        .addresses
        .iter()
        .filter(|(ip, _)| !ip.is_ipv4())
        .collect();
    if req.dhcp {
        if let Some(nm) = &t.nmcli {
            return Ok(Plan {
                method: "nmcli",
                persistent: true,
                steps: vec![s(&[nm, "device", "up", dev])],
            });
        }
        if let Some(nc) = &t.networkctl {
            return Ok(Plan {
                method: "networkctl",
                persistent: true,
                steps: vec![s(&[nc, "reconfigure", dev])],
            });
        }
        if let Some(dh) = &t.dhclient {
            return Ok(Plan {
                method: "dhclient",
                persistent: true,
                steps: vec![s(&[dh, "-r", dev]), s(&[dh, dev])],
            });
        }
        return Err("no DHCP client found (NetworkManager, systemd-networkd or dhclient)".into());
    }
    if let Some(nm) = &t.nmcli {
        let mut argv = s(&[
            nm,
            "device",
            "modify",
            dev,
            "ipv4.method",
            "manual",
            "ipv4.addresses",
        ]);
        argv.push(
            v4.iter()
                .map(|(ip, p)| cidr(ip, *p))
                .collect::<Vec<_>>()
                .join(","),
        );
        if let Some(g) = req.gateways.iter().find(|g| g.is_ipv4()) {
            argv.extend(["ipv4.gateway".to_string(), g.to_string()]);
        }
        let dns4: Vec<String> = req
            .dns
            .iter()
            .filter(|d| d.is_ipv4())
            .map(ToString::to_string)
            .collect();
        if !dns4.is_empty() {
            argv.extend(["ipv4.dns".to_string(), dns4.join(",")]);
        }
        if !v6.is_empty() {
            argv.extend(s(&["ipv6.method", "manual", "ipv6.addresses"]));
            argv.push(
                v6.iter()
                    .map(|(ip, p)| cidr(ip, *p))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            if let Some(g) = req.gateways.iter().find(|g| !g.is_ipv4()) {
                argv.extend(["ipv6.gateway".to_string(), g.to_string()]);
            }
        }
        return Ok(Plan {
            method: "nmcli",
            persistent: false,
            steps: vec![argv],
        });
    }
    let Some(ip) = &t.ip else {
        return Err("neither NetworkManager nor the ip command was found".into());
    };
    let mut steps = vec![s(&[
        ip, "-4", "addr", "flush", "dev", dev, "scope", "global",
    ])];
    for (a, p) in &v4 {
        steps.push(s(&[ip, "addr", "add", &cidr(a, *p), "dev", dev]));
    }
    if let Some(g) = req.gateways.iter().find(|g| g.is_ipv4()) {
        steps.push(s(&[
            ip,
            "-4",
            "route",
            "replace",
            "default",
            "via",
            &g.to_string(),
            "dev",
            dev,
        ]));
    }
    if !v6.is_empty() {
        steps.push(s(&[
            ip, "-6", "addr", "flush", "dev", dev, "scope", "global",
        ]));
        for (a, p) in &v6 {
            steps.push(s(&[ip, "addr", "add", &cidr(a, *p), "dev", dev]));
        }
    }
    Ok(Plan {
        method: "ip",
        persistent: false,
        steps,
    })
}

/// IPv4 접두사의 마스크
fn mask(prefix: u8) -> String {
    let bits = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix.min(32)))
    };
    std::net::Ipv4Addr::from(bits).to_string()
}

/// Windows 어댑터 `name`(FriendlyName)에 할 일. 정적 IPv6는 하지 않는다(콘솔에서).
pub fn plan_windows(name: &str, req: &Request, system32: &str) -> Plan {
    let exe = |n: &str| format!("{system32}\\{n}");
    if req.dhcp {
        return Plan {
            method: "ipconfig",
            persistent: true,
            steps: vec![
                vec![exe("ipconfig.exe"), "/release".into(), name.into()],
                vec![exe("ipconfig.exe"), "/renew".into(), name.into()],
            ],
        };
    }
    let (ip, prefix) = req
        .addresses
        .iter()
        .find(|(ip, _)| ip.is_ipv4())
        .copied()
        .expect("checked by parse");
    let mut set = vec![exe("netsh.exe")];
    set.extend(s(&["interface", "ipv4", "set", "address"]));
    set.push(format!("name={name}"));
    set.extend(["static".to_string(), ip.to_string(), mask(prefix)]);
    if let Some(g) = req.gateways.iter().find(|g| g.is_ipv4()) {
        set.push(g.to_string());
    }
    let mut steps = vec![set];
    if let Some(d) = req.dns.iter().find(|d| d.is_ipv4()) {
        let mut dns = vec![exe("netsh.exe")];
        dns.extend(s(&["interface", "ipv4", "set", "dnsservers"]));
        dns.push(format!("name={name}"));
        dns.extend(["static".to_string(), d.to_string(), "primary".to_string()]);
        steps.push(dns);
    }
    Plan {
        method: "netsh",
        persistent: true,
        steps,
    }
}

/// 단계 하나를 셸 없이 돌린다(표준 입력 없음, 시간 제한, 표준 오류 512바이트까지).
#[cfg(any(target_os = "linux", windows))]
fn run(argv: &[String]) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", argv[0]))?;
    let deadline = std::time::Instant::now() + STEP_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    use std::io::Read;
                    let mut buf = vec![0u8; 512];
                    let n = e.read(&mut buf).unwrap_or(0);
                    err = String::from_utf8_lossy(&buf[..n]).trim().to_string();
                }
                return Err(format!("{} failed ({status}): {err}", argv[0]));
            }
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} did not finish in {} s",
                    argv[0],
                    STEP_TIMEOUT.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("{}: {e}", argv[0])),
        }
    }
}

#[cfg(target_os = "linux")]
fn first_existing(paths: &[&str]) -> Option<String> {
    paths
        .iter()
        .find(|p| std::path::Path::new(p).exists())
        .map(|p| (*p).to_string())
}

/// Linux: MAC이 같은 장치 이름(`/sys/class/net`). VLAN·bridge·bond는 MAC을 같이 쓰므로 그중 실제 장치(`device` 링크가 있는 것)를
/// 고르고, 그래도 둘 이상이면 고르지 않는다(엉뚱한 장치의 주소를 바꾸지 않게).
#[cfg(target_os = "linux")]
fn device_by_mac(mac: &str) -> Result<String, String> {
    let found: Vec<(String, bool)> = std::fs::read_dir("/sys/class/net")
        .map_err(|e| format!("/sys/class/net: {e}"))?
        .flatten()
        .filter_map(|e| {
            let addr = std::fs::read_to_string(e.path().join("address")).ok()?;
            addr.trim().eq_ignore_ascii_case(mac).then(|| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    e.path().join("device").exists(),
                )
            })
        })
        .collect();
    pick_device(mac, &found)
}

/// MAC이 맞은 장치들(이름, 실제 장치인지)에서 하나를 고른다.
#[cfg(any(target_os = "linux", test))]
fn pick_device(mac: &str, found: &[(String, bool)]) -> Result<String, String> {
    let physical: Vec<&String> = found.iter().filter(|(_, p)| *p).map(|(n, _)| n).collect();
    match (found, physical.as_slice()) {
        ([], _) => Err(format!("no network device with MAC {mac}")),
        ([(only, _)], _) => Ok(only.clone()),
        (_, [only]) => Ok((*only).clone()),
        _ => Err(format!(
            "several network devices share MAC {mac} ({}); change the address inside the guest",
            found
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Linux: 이 장치를 다루는 도구를 찾는다. NetworkManager는 `nmcli -g GENERAL.STATE device show`가 관리 상태(30 이상)일 때,
/// systemd-networkd는 `/run/systemd/netif/links/<ifindex>`에 `NETWORK_FILE=`이 있을 때다.
#[cfg(target_os = "linux")]
fn linux_tools(dev: &str) -> LinuxTools {
    use std::process::{Command, Stdio};
    let nmcli = first_existing(&["/usr/bin/nmcli", "/bin/nmcli"]).filter(|nm| {
        Command::new(nm)
            .args(["-g", "GENERAL.STATE", "device", "show", dev])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<u32>().ok())
            })
            .is_some_and(|state| state >= 30)
    });
    let networkctl = first_existing(&["/usr/bin/networkctl", "/bin/networkctl"]).filter(|_| {
        std::fs::read_to_string(format!("/sys/class/net/{dev}/ifindex"))
            .ok()
            .and_then(|i| {
                std::fs::read_to_string(format!("/run/systemd/netif/links/{}", i.trim())).ok()
            })
            .is_some_and(|l| {
                l.lines()
                    .any(|x| x.starts_with("NETWORK_FILE=") && x.len() > 13)
            })
    });
    LinuxTools {
        nmcli,
        networkctl,
        dhclient: first_existing(&["/usr/sbin/dhclient", "/sbin/dhclient"]),
        ip: first_existing(&["/usr/sbin/ip", "/sbin/ip", "/usr/bin/ip", "/bin/ip"]),
    }
}

/// 명령을 한다: NIC를 찾아 할 일을 정하고 단계를 차례로 돌린다. 답은 `{method, persistent, device}`.
pub fn apply(a: &Value) -> Result<Value, CmdError> {
    let req = parse(a)?;
    apply_os(&req)
}

#[cfg(target_os = "linux")]
fn apply_os(req: &Request) -> Result<Value, CmdError> {
    let dev = device_by_mac(&req.mac).map_err(CmdError::generic)?;
    let plan = plan_linux(&dev, req, &linux_tools(&dev)).map_err(CmdError::generic)?;
    for step in &plan.steps {
        run(step).map_err(CmdError::generic)?;
    }
    Ok(serde_json::json!({ "method": plan.method, "persistent": plan.persistent, "device": dev }))
}

#[cfg(windows)]
fn apply_os(req: &Request) -> Result<Value, CmdError> {
    let list = crate::sys::interfaces()
        .map_err(|e| CmdError::generic(format!("cannot list adapters: {e}")))?;
    let name = list
        .as_array()
        .into_iter()
        .flatten()
        .find(|n| {
            n["hardware-address"]
                .as_str()
                .is_some_and(|m| m.eq_ignore_ascii_case(&req.mac))
        })
        .and_then(|n| n["name"].as_str())
        .map(str::to_string)
        .ok_or_else(|| CmdError::generic(format!("no adapter with MAC {}", req.mac)))?;
    if name.is_empty() || name.chars().any(|c| c.is_control() || c == '"') {
        return Err(CmdError::generic(
            "the adapter name cannot be passed safely",
        ));
    }
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let plan = plan_windows(&name, req, &format!(r"{root}\System32"));
    for step in &plan.steps {
        run(step).map_err(CmdError::generic)?;
    }
    Ok(serde_json::json!({ "method": plan.method, "persistent": plan.persistent, "device": name }))
}

#[cfg(not(any(target_os = "linux", windows)))]
fn apply_os(_req: &Request) -> Result<Value, CmdError> {
    Err(CmdError::unsupported("orbivisor-net-apply"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(dhcp: bool) -> Value {
        json!({ "mac": "52:54:00:AA:00:01", "dhcp": dhcp,
                "addresses": ["10.0.0.9/24", "fd00::9/64"], "gateways": ["10.0.0.1"], "dns": ["10.0.0.53"] })
    }

    #[test]
    fn requests_are_checked() {
        let r = parse(&args(false)).unwrap();
        assert_eq!(r.mac, "52:54:00:aa:00:01");
        assert_eq!(r.addresses.len(), 2);
        for bad in [
            json!({ "mac": "52:54:00:aa:00", "dhcp": true }),
            json!({ "mac": "52:54:00:aa:00:zz", "dhcp": true }),
            json!({ "mac": "52:54:00:aa:00:01" }),
            json!({ "mac": "52:54:00:aa:00:01", "dhcp": true, "addresses": ["10.0.0.9/33"] }),
            json!({ "mac": "52:54:00:aa:00:01", "dhcp": true, "addresses": ["10.0.0.9"] }),
            json!({ "mac": "52:54:00:aa:00:01", "dhcp": true, "addresses": ["; rm -rf /"] }),
            json!({ "mac": "52:54:00:aa:00:01", "dhcp": true, "dns": ["x"] }),
            json!({ "mac": "52:54:00:aa:00:01", "dhcp": false, "addresses": ["fd00::1/64"] }),
            json!({ "mac": "52:54:00:aa:00:01", "dhcp": true, "dns": ["1.1.1.1","1.1.1.2","1.1.1.3","1.1.1.4","1.1.1.5"] }),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn linux_plans_pick_the_manager_of_the_device() {
        let dhcp = parse(&args(true)).unwrap();
        let fixed = parse(&args(false)).unwrap();
        let nm = LinuxTools {
            nmcli: Some("/usr/bin/nmcli".into()),
            ip: Some("/usr/sbin/ip".into()),
            ..Default::default()
        };
        let p = plan_linux("eth0", &dhcp, &nm).unwrap();
        assert_eq!(
            (p.method, p.steps),
            (
                "nmcli",
                vec![s(&["/usr/bin/nmcli", "device", "up", "eth0"])]
            )
        );
        let p = plan_linux("eth0", &fixed, &nm).unwrap();
        assert_eq!(
            p.steps,
            vec![s(&[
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
                "10.0.0.53",
                "ipv6.method",
                "manual",
                "ipv6.addresses",
                "fd00::9/64"
            ])]
        );
        assert!(!p.persistent);
        let nd = LinuxTools {
            networkctl: Some("/usr/bin/networkctl".into()),
            dhclient: Some("/usr/sbin/dhclient".into()),
            ip: Some("/usr/sbin/ip".into()),
            ..Default::default()
        };
        // renew는 지금 임대의 갱신(서버에 유니캐스트)이라 주소가 바뀐 것을 받지 못하고, 라우터 없는 OVN 서브넷에서는
        // 서버 주소의 ARP에 답이 없어 나가지도 않는다(실험실 2026-12-21) — DHCP를 다시 시작한다.
        let p = plan_linux("eth0", &dhcp, &nd).unwrap();
        assert_eq!(p.method, "networkctl");
        assert_eq!(
            p.steps,
            [s(&["/usr/bin/networkctl", "reconfigure", "eth0"])]
        );
        let p = plan_linux("eth0", &fixed, &nd).unwrap();
        assert_eq!(p.method, "ip");
        assert_eq!(
            p.steps[1],
            s(&["/usr/sbin/ip", "addr", "add", "10.0.0.9/24", "dev", "eth0"])
        );
        let dh = LinuxTools {
            dhclient: Some("/usr/sbin/dhclient".into()),
            ..Default::default()
        };
        assert_eq!(plan_linux("eth0", &dhcp, &dh).unwrap().steps.len(), 2);
        assert!(plan_linux("eth0", &dhcp, &LinuxTools::default()).is_err());
        assert!(plan_linux("eth0", &fixed, &dh).is_err());
    }

    #[test]
    fn windows_plans_use_netsh_and_ipconfig() {
        let p = plan_windows(
            "Ethernet 2",
            &parse(&args(false)).unwrap(),
            r"C:\Windows\System32",
        );
        assert_eq!(
            p.steps[0],
            s(&[
                r"C:\Windows\System32\netsh.exe",
                "interface",
                "ipv4",
                "set",
                "address",
                "name=Ethernet 2",
                "static",
                "10.0.0.9",
                "255.255.255.0",
                "10.0.0.1"
            ])
        );
        assert_eq!(p.steps.len(), 2);
        let p = plan_windows(
            "Ethernet",
            &parse(&args(true)).unwrap(),
            r"C:\Windows\System32",
        );
        assert_eq!(p.method, "ipconfig");
        assert_eq!(p.steps[1][1], "/renew");
    }

    #[test]
    fn pick_device_prefers_the_one_real_device_and_refuses_ambiguity() {
        let m = "52:54:00:00:00:01";
        let d = |n: &str, p: bool| (n.to_string(), p);
        assert!(pick_device(m, &[]).is_err());
        assert_eq!(pick_device(m, &[d("eth0", true)]).unwrap(), "eth0");
        // bridge·VLAN이 MAC을 같이 써도 실제 장치를 고른다
        assert_eq!(
            pick_device(m, &[d("br0", false), d("eth0", true), d("eth0.100", false)]).unwrap(),
            "eth0"
        );
        // 실제 장치가 하나뿐인 VM에 가상 장치 하나만 맞으면 그것(드라이버 없는 장치)
        assert_eq!(pick_device(m, &[d("bond0", false)]).unwrap(), "bond0");
        // 가릴 수 없으면 고르지 않는다
        assert!(pick_device(m, &[d("br0", false), d("eth0.100", false)]).is_err());
        assert!(pick_device(m, &[d("eth0", true), d("eth1", true)]).is_err());
    }
}
