//! DPM 대기·깨우기의 노드 몫(계획 93 §11.1·§11.2):
//!
//! - [`WakeSender`]: Wake-on-LAN 매직 패킷을 보낸다. 실제는 [`UdpWakeSender`](`SO_BROADCAST` UDP 9번, 1초 간격 3번),
//!   시험은 [`MemoryWakeSender`](보낸 것을 기록).
//! - [`HostPower`]: 대기에 들어가는 노드가 WoL을 켜고(`ethtool -s IF wol g`) OS를 정상 종료한다(`systemctl poweroff`).
//!   BMC 강제 끄기는 쓰지 않는다(설계 §11.1). 시험은 [`MemoryHostPower`].

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_types::dpm::magic_packet;

/// WoL의 UDP 포트(discard)
pub const WOL_PORT: u16 = 9;
/// 한 번 깨우기에 보내는 수(UDP는 잃을 수 있다)
pub const WOL_REPEAT: usize = 3;
/// 보내는 사이
pub const WOL_INTERVAL: Duration = Duration::from_secs(1);

/// 매직 패킷 보내기
#[async_trait]
pub trait WakeSender: Send + Sync {
    /// `mac`을 깨우는 패킷을 `address`(IPv4 서브넷 브로드캐스트·IPv6 `ff02::1`)로 이 노드의 `iface`에서 보낸다.
    async fn send(&self, mac: [u8; 6], address: IpAddr, iface: &str) -> Result<(), String>;
}

/// 실제 보내기: UDP 브로드캐스트(IPv6는 `iface`의 링크 범위 멀티캐스트)
pub struct UdpWakeSender {
    /// 받는 곳을 이것으로 바꾼다(시험 빌드 `[test] wol_target` — 가짜 WoL 수신기)
    pub target: Option<SocketAddr>,
    pub repeat: usize,
    pub interval: Duration,
}

impl Default for UdpWakeSender {
    fn default() -> Self {
        Self {
            target: None,
            repeat: WOL_REPEAT,
            interval: WOL_INTERVAL,
        }
    }
}

impl UdpWakeSender {
    /// 보낼 주소(IPv6 링크 범위는 인터페이스 번호를 붙인다)
    fn destination(&self, address: IpAddr, iface: &str) -> Result<SocketAddr, String> {
        if let Some(target) = self.target {
            return Ok(target);
        }
        Ok(match address {
            IpAddr::V4(a) => SocketAddr::new(IpAddr::V4(a), WOL_PORT),
            IpAddr::V6(a) => {
                let name = std::ffi::CString::new(iface)
                    .map_err(|_| format!("bad interface name {iface:?}"))?;
                // SAFETY: NUL로 끝나는 이름을 읽기만 한다.
                let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
                if index == 0 {
                    return Err(format!("no interface {iface}"));
                }
                SocketAddr::V6(std::net::SocketAddrV6::new(a, WOL_PORT, 0, index))
            }
        })
    }
}

#[async_trait]
impl WakeSender for UdpWakeSender {
    async fn send(&self, mac: [u8; 6], address: IpAddr, iface: &str) -> Result<(), String> {
        let to = self.destination(address, iface)?;
        let any: SocketAddr = match to {
            SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
            SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
        };
        let socket = tokio::net::UdpSocket::bind(any)
            .await
            .map_err(|e| format!("cannot open a UDP socket: {e}"))?;
        socket
            .set_broadcast(true)
            .map_err(|e| format!("cannot allow broadcast: {e}"))?;
        let packet = magic_packet(mac);
        for i in 0..self.repeat {
            if i > 0 {
                tokio::time::sleep(self.interval).await;
            }
            socket
                .send_to(&packet, to)
                .await
                .map_err(|e| format!("cannot send the wake packet on {iface}: {e}"))?;
        }
        Ok(())
    }
}

/// 보낸 것을 기록하는 가짜(시험)
#[derive(Default)]
pub struct MemoryWakeSender {
    sent: Mutex<Vec<(String, IpAddr, String)>>,
    /// 이 글로 실패한다.
    pub fail: Mutex<Option<String>>,
}

impl MemoryWakeSender {
    /// 보낸 것(MAC `aa:bb:…`, 주소, 인터페이스)
    pub fn sent(&self) -> Vec<(String, IpAddr, String)> {
        self.sent.lock().unwrap().clone()
    }
}

#[async_trait]
impl WakeSender for MemoryWakeSender {
    async fn send(&self, mac: [u8; 6], address: IpAddr, iface: &str) -> Result<(), String> {
        if let Some(e) = self.fail.lock().unwrap().clone() {
            return Err(e);
        }
        let mac = mac
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(":");
        self.sent
            .lock()
            .unwrap()
            .push((mac, address, iface.to_string()));
        Ok(())
    }
}

/// 이 호스트의 전원(대기 들어가기)
#[async_trait]
pub trait HostPower: Send + Sync {
    /// 포트 `iface`에 Wake-on-LAN(매직 패킷)을 켠다.
    async fn enable_wol(&self, iface: &str) -> Result<(), String>;
    /// OS를 정상 종료한다(돌아오면 종료가 시작된 것).
    async fn poweroff(&self) -> Result<(), String>;
}

/// 실제: `ethtool -s IF wol g`, `systemctl poweroff`
pub struct CommandHostPower {
    pub ethtool: PathBuf,
    pub systemctl: PathBuf,
    /// 끄는 대신 이 프로세스만 끝낸다(시험 빌드 `[test] host_poweroff = "exit"`)
    pub exit_instead: bool,
}

impl Default for CommandHostPower {
    fn default() -> Self {
        Self {
            ethtool: "ethtool".into(),
            systemctl: "systemctl".into(),
            exit_instead: false,
        }
    }
}

/// `ethtool`의 WoL 켜기 인자
pub fn ethtool_wol_args(iface: &str) -> [&str; 4] {
    ["-s", iface, "wol", "g"]
}

async fn run(program: &PathBuf, args: &[&str]) -> Result<(), String> {
    let name = program.display().to_string();
    let out = tokio::process::Command::new(program)
        .args(args)
        .env("LANG", "C")
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(30), out)
        .await
        .map_err(|_| format!("{name} timed out"))?
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let err: String = err.trim().chars().take(300).collect();
    Err(format!(
        "{name} {} failed ({}): {err}",
        args.join(" "),
        out.status
    ))
}

#[async_trait]
impl HostPower for CommandHostPower {
    async fn enable_wol(&self, iface: &str) -> Result<(), String> {
        run(&self.ethtool, &ethtool_wol_args(iface)).await
    }

    async fn poweroff(&self) -> Result<(), String> {
        if self.exit_instead {
            tracing::warn!("test build: exiting instead of powering off the host");
            std::process::exit(0);
        }
        run(&self.systemctl, &["poweroff"]).await
    }
}

/// 기록하는 가짜(시험)
#[derive(Default)]
pub struct MemoryHostPower {
    calls: Mutex<Vec<String>>,
    /// WoL 켜기를 이 글로 실패한다.
    pub fail_wol: Mutex<Option<String>>,
}

impl MemoryHostPower {
    /// 부른 것(`wol eno1`·`poweroff`)
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl HostPower for MemoryHostPower {
    async fn enable_wol(&self, iface: &str) -> Result<(), String> {
        if let Some(e) = self.fail_wol.lock().unwrap().clone() {
            return Err(e);
        }
        self.calls.lock().unwrap().push(format!("wol {iface}"));
        Ok(())
    }

    async fn poweroff(&self) -> Result<(), String> {
        self.calls.lock().unwrap().push("poweroff".into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 실제 UDP 보내기: 매직 패킷 102바이트를 정한 수만큼(받는 곳을 바꾼 가짜 수신기로)
    #[tokio::test]
    async fn the_udp_sender_sends_the_magic_packet_repeatedly() {
        let rx = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let sender = UdpWakeSender {
            target: Some(rx.local_addr().unwrap()),
            repeat: 3,
            interval: Duration::from_millis(10),
        };
        let mac = [0x3c, 0xec, 0xef, 0x12, 0x34, 0x56];
        sender
            .send(mac, "10.0.0.255".parse().unwrap(), "eno1")
            .await
            .unwrap();
        let mut buf = [0u8; 256];
        for _ in 0..3 {
            let (n, _) = tokio::time::timeout(Duration::from_secs(5), rx.recv_from(&mut buf))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(n, 102);
            assert_eq!(&buf[..6], &[0xff; 6]);
            assert_eq!(&buf[6..12], &mac);
            assert_eq!(&buf[96..102], &mac);
        }
    }

    #[test]
    fn ipv4_goes_to_port_9_and_ipv6_needs_a_known_interface() {
        let s = UdpWakeSender::default();
        assert_eq!(
            s.destination("10.0.0.255".parse().unwrap(), "eno1")
                .unwrap(),
            "10.0.0.255:9".parse().unwrap()
        );
        let err = s
            .destination("ff02::1".parse().unwrap(), "no-such-if0")
            .unwrap_err();
        assert_eq!(err, "no interface no-such-if0");
        assert_eq!(ethtool_wol_args("eno1"), ["-s", "eno1", "wol", "g"]);
    }

    #[tokio::test]
    async fn the_fakes_record_what_they_did() {
        let w = MemoryWakeSender::default();
        w.send([2, 0, 0, 0, 0, 1], "10.0.0.255".parse().unwrap(), "eno1")
            .await
            .unwrap();
        assert_eq!(
            w.sent(),
            [(
                "02:00:00:00:00:01".to_string(),
                "10.0.0.255".parse().unwrap(),
                "eno1".to_string()
            )]
        );
        let h = MemoryHostPower::default();
        h.enable_wol("eno1").await.unwrap();
        h.poweroff().await.unwrap();
        assert_eq!(h.calls(), ["wol eno1", "poweroff"]);
        *h.fail_wol.lock().unwrap() = Some("no wol".into());
        assert_eq!(h.enable_wol("eno1").await.unwrap_err(), "no wol");
    }

    /// 실패한 명령은 이름·인자·종료 상태와 stderr 앞부분
    #[tokio::test]
    async fn a_failing_command_reports_its_status() {
        let h = CommandHostPower {
            ethtool: "false".into(),
            ..CommandHostPower::default()
        };
        let err = h.enable_wol("eno1").await.unwrap_err();
        assert!(err.starts_with("false -s eno1 wol g failed"), "{err}");
    }
}
