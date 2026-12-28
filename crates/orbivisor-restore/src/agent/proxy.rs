//! 부하 분산 프록시 VM(계획 178-2)의 PID 1. 커널 명령줄이 `opl.proxy=1`이면 여기로 온다. 데몬이 보낸 설정으로 HAProxy를 띄우고,
//! 죽거나 답하지 않으면 다시 띄우고, 통계를 읽어 준다([`crate::proxy`]). 설정은 메모리에만 있다: 다시 켜지면 데몬이 다시 보낸다.
//!
//! HAProxy는 master-worker로 돈다. 손님의 바이트를 읽는 작업자는 권한 없는 사용자이고 빈 폴더에 갇힌다. master의 소켓에는 root만 닿는다.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, WaitOptions, kill_process_group, wait};

use super::{netlink, short};
use crate::proto::{AgentError, ErrorCode, Frame, FrameKind, read_frame, write_frame};
use crate::proxy::{
    MAX_CERTIFICATE, MAX_CERTIFICATES, MAX_CONFIG, MAX_ROWS, ProxyNic, ProxyReply, ProxyRequest,
    ProxyRow, ProxyStatus, is_certificate_name, parse_stats,
};

const HAPROXY: &str = "/bin/haproxy";
const GLOBAL: &str = "/run/proxy/global.cfg";
const CONFIG: &str = "/run/proxy/haproxy.cfg";
const NEXT: &str = "/run/proxy/next.cfg";
/// 인증서와 개인 키. 이 VM의 파일은 모두 메모리에 있다.
const CERTIFICATES: &str = "/run/proxy/certs";
const CHECK_LOG: &str = "/run/proxy/check.log";
const MASTER: &str = "/run/proxy/master.sock";
/// 작업자가 갇히는 빈 폴더
const EMPTY: &str = "/run/proxy/empty";
/// 연결 하나의 몫(KiB): HAProxy의 버퍼 둘, 커널의 소켓 둘, TLS 32(잰 값 — 노는 연결이 평문 1, TLS 30이다)
const KIB_PER_CONNECTION: u64 = 96;
/// 설정 확인과 다시 읽기의 한도
const CONFIG_TIMEOUT: Duration = Duration::from_secs(30);
/// 답을 기다리는 한도와, 이어서 이만큼 답이 없으면 다시 띄우는 횟수(1초마다 묻는다)
const ASK_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_MISSES: u32 = 3;
/// `show stat` 답의 상한
const MAX_ANSWER: u64 = 16 << 20;

#[derive(Default)]
struct Haproxy {
    /// master. 자기 프로세스 그룹의 우두머리다.
    master: Option<Pid>,
    /// `CONFIG`에 있는 설정
    revision: Option<String>,
    restarts: u32,
    last_error: Option<String>,
    misses: u32,
}

/// master의 소켓에 묻는다. `@1`은 지금의 작업자다.
fn ask(command: &str, timeout: Duration) -> io::Result<String> {
    let mut socket = UnixStream::connect(MASTER)?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    socket.write_all(format!("{command}\n").as_bytes())?;
    // 닫지 않으면 master는 다음 물음을 기다리며 답을 끝내지 않는다.
    socket.shutdown(Shutdown::Write)?;
    let mut answer = Vec::new();
    socket.take(MAX_ANSWER).read_to_end(&mut answer)?;
    Ok(String::from_utf8_lossy(&answer).into_owned())
}

fn answers() -> bool {
    ask("@1 show info", ASK_TIMEOUT).is_ok_and(|a| a.starts_with("Name:"))
}

fn global_config() -> String {
    let kib = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|m| {
            m.lines().find_map(|l| {
                l.strip_prefix("MemTotal:")?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()
            })
        })
        .unwrap_or(128 << 10);
    let connections = (kib / KIB_PER_CONNECTION).max(256);
    format!(
        "global\n  uid 65534\n  gid 65534\n  chroot {EMPTY}\n  crt-base {CERTIFICATES}\n  maxconn {connections}\n  hard-stop-after 5m\n"
    )
}

impl Haproxy {
    /// 끝난 자식을 거둔다. PID 1이라 HAProxy의 옛 작업자도 여기로 온다.
    fn reap(&mut self) {
        while let Ok(Some((pid, status))) = wait(WaitOptions::NOHANG) {
            if Some(pid) == self.master {
                self.master = None;
                self.last_error = Some(match (status.exit_status(), status.terminating_signal()) {
                    (Some(code), _) => format!("HAProxy ended with exit code {code}"),
                    (_, Some(signal)) => format!("HAProxy was killed by signal {signal}"),
                    _ => "HAProxy ended".into(),
                });
            }
        }
    }

    /// 모두 끝내고 거둔다.
    fn kill(&mut self) {
        let Some(master) = self.master else { return };
        let _ = kill_process_group(master, Signal::KILL);
        while self.master.is_some() {
            std::thread::sleep(Duration::from_millis(20));
            self.reap();
        }
    }

    /// `CONFIG`로 띄우고 답할 때까지 기다린다.
    fn start(&mut self) -> Result<(), String> {
        self.misses = 0;
        let child = Command::new(HAPROXY)
            .args(["-W", "-S", &format!("{MASTER},mode,600")])
            .args(["-f", GLOBAL, "-f", CONFIG])
            .env_clear()
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("cannot start HAProxy: {e}"))?;
        self.master = Some(Pid::from_child(&child));
        let deadline = Instant::now() + CONFIG_TIMEOUT;
        while !answers() {
            self.reap();
            if self.master.is_none() {
                return Err(self.last_error.clone().unwrap_or_default());
            }
            if Instant::now() >= deadline {
                self.kill();
                return Err("HAProxy did not answer after it started".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// 1초마다: 죽었거나 답하지 않으면 다시 띄운다.
    fn tend(&mut self) {
        self.reap();
        if self.revision.is_none() {
            return;
        }
        if self.master.is_some() {
            if answers() {
                self.misses = 0;
                return;
            }
            self.misses += 1;
            if self.misses < MAX_MISSES {
                return;
            }
            self.kill();
            self.last_error = Some("HAProxy did not answer".into());
        }
        self.restarts = self.restarts.saturating_add(1);
        eprintln!(
            "orbivisor-proxy: starting HAProxy again: {}",
            self.last_error.as_deref().unwrap_or("")
        );
        if let Err(e) = self.start() {
            self.last_error = Some(e);
        }
    }

    fn apply(&mut self, revision: String, config: &str) -> Result<(), String> {
        let io = |e: io::Error| format!("cannot write the configuration: {e}");
        self.reap();
        if self.master.is_some() && self.revision.as_ref() == Some(&revision) {
            return Ok(());
        }
        fs::write(NEXT, config).map_err(io)?;
        check_config()?;
        let old = fs::read(CONFIG).ok().filter(|_| self.revision.is_some());
        fs::rename(NEXT, CONFIG).map_err(io)?;
        let done = if self.master.is_some() {
            reload()
        } else {
            self.start()
        };
        match done {
            Ok(()) => {
                self.revision = Some(revision);
                self.misses = 0;
                Ok(())
            }
            Err(e) => {
                // 다시 띄울 일이 생기면 옛 설정으로 띄운다. master는 실패한 다시 읽기 뒤에도 옛 작업자를 그대로 둔다.
                if let Some(old) = old {
                    fs::write(CONFIG, old).map_err(io)?;
                }
                Err(e)
            }
        }
    }

    fn status(&mut self, image_version: &str) -> ProxyStatus {
        self.reap();
        ProxyStatus {
            image_version: image_version.into(),
            revision: self.revision.clone(),
            running: self.master.is_some(),
            restarts: self.restarts,
            last_error: self.last_error.clone().map(short),
        }
    }
}

/// 인증서 하나를 둔다. 이름이 내용의 해시라 도는 설정이 가리키는 파일의 내용은 바뀌지 않는다.
fn store_certificate(name: &str, pem: &str) -> Result<(), String> {
    if !is_certificate_name(name) || pem.len() > MAX_CERTIFICATE {
        return Err("bad certificate name or size".into());
    }
    let io = |e: io::Error| format!("cannot write a certificate: {e}");
    let path = Path::new(CERTIFICATES).join(name);
    if !path.exists() && fs::read_dir(CERTIFICATES).map_err(io)?.count() >= MAX_CERTIFICATES {
        return Err("too many certificates".into());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(io)?;
    file.write_all(pem.as_bytes()).map_err(io)
}

/// 도는 설정이 가리키지 않는 인증서를 지운다. 거절한 설정과 함께 온 것도 남기지 않는다(다시 할 때 또 온다).
fn drop_certificates() {
    let config = fs::read_to_string(CONFIG).unwrap_or_default();
    let used: HashSet<&str> = config.split_ascii_whitespace().collect();
    for entry in fs::read_dir(CERTIFICATES).into_iter().flatten().flatten() {
        if !entry.file_name().to_str().is_some_and(|n| used.contains(n)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// `haproxy -c`. 까닭은 HAProxy가 적은 글이다.
fn check_config() -> Result<(), String> {
    let failed = |e: io::Error| format!("cannot check the configuration: {e}");
    let log = File::create(CHECK_LOG).map_err(failed)?;
    let mut child = Command::new(HAPROXY)
        .args(["-c", "-f", GLOBAL, "-f", NEXT])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .map_err(failed)?;
    let deadline = Instant::now() + CONFIG_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(failed)? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("checking the configuration took too long".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if status.success() {
        return Ok(());
    }
    Err(format!("HAProxy refused the configuration: {}", read_log()))
}

fn read_log() -> String {
    let mut text = Vec::new();
    if let Ok(f) = File::open(CHECK_LOG) {
        let _ = f.take(4096).read_to_end(&mut text);
    }
    // 버전과 실행 파일을 알리는 줄은 까닭이 아니다.
    String::from_utf8_lossy(&text)
        .lines()
        .filter(|l| !l.starts_with("[NOTICE]"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 끊지 않고 다시 읽는다. master는 새 작업자가 뜬 뒤에 `Success=1`이나 `Success=0`과 까닭을 답한다.
fn reload() -> Result<(), String> {
    let answer =
        ask("reload", CONFIG_TIMEOUT).map_err(|e| format!("HAProxy did not reload: {e}"))?;
    if answer.starts_with("Success=1") {
        return Ok(());
    }
    Err(format!("HAProxy did not reload: {}", answer.trim()))
}

/// 하나뿐인 NIC(명령줄의 `net.ifnames=0`)의 순번
fn nic_index() -> Result<u32, String> {
    fs::read_to_string("/sys/class/net/eth0/ifindex")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .ok_or_else(|| "this VM has no network interface".into())
}

fn set_network(nic: &ProxyNic) -> Result<(), String> {
    netlink::check(nic)?;
    netlink::apply(nic_index()?, nic).map_err(|e| e.to_string())
}

/// 이웃에게 주소를 알린다. 못 알려도 프록시는 돈다.
fn announce(nic: &ProxyNic) {
    let done = || -> Result<(), String> {
        let mac = fs::read_to_string("/sys/class/net/eth0/address").map_err(|e| e.to_string())?;
        let mac = netlink::parse_mac(mac.trim()).ok_or("bad MAC address")?;
        netlink::announce(nic_index()?, mac, nic.address).map_err(|e| e.to_string())
    };
    if let Err(e) = done() {
        eprintln!("orbivisor-proxy: cannot announce {}: {e}", nic.address);
    }
}

fn handle(
    haproxy: &Mutex<Haproxy>,
    image_version: &str,
    request: ProxyRequest,
) -> Result<Vec<ProxyReply>, AgentError> {
    match request {
        ProxyRequest::Certificate { name, pem } => {
            let mut haproxy = lock(haproxy);
            store_certificate(&name, &pem).map_err(|e| AgentError::new(ErrorCode::Io, short(e)))?;
            Ok(vec![ProxyReply::Status(haproxy.status(image_version))])
        }
        ProxyRequest::Apply {
            nic,
            revision,
            config,
        } => {
            if config.len() > MAX_CONFIG {
                return Err(super::bad_request("the configuration is too large"));
            }
            let mut haproxy = lock(haproxy);
            let done = set_network(&nic).and_then(|()| haproxy.apply(revision, &config));
            drop_certificates();
            done.map_err(|e| AgentError::new(ErrorCode::Io, short(e)))?;
            announce(&nic);
            Ok(vec![ProxyReply::Status(haproxy.status(image_version))])
        }
        ProxyRequest::Status => {
            let mut haproxy = lock(haproxy);
            let mut out = vec![ProxyReply::Status(haproxy.status(image_version))];
            if haproxy.master.is_some() {
                // 통계를 못 읽은 것은 실패로 알리지 않는다: 다시 띄울지는 `tend`가 정한다.
                let rows: Vec<ProxyRow> = ask("@1 show stat", ASK_TIMEOUT)
                    .ok()
                    .and_then(|text| parse_stats(&text))
                    .unwrap_or_default();
                out.extend(rows.chunks(MAX_ROWS).map(|rows| ProxyReply::Servers {
                    rows: rows.to_vec(),
                }));
            }
            Ok(out)
        }
    }
}

fn lock(haproxy: &Mutex<Haproxy>) -> MutexGuard<'_, Haproxy> {
    haproxy.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 요청 하나씩 답한다. 데몬이 끊으면(틀 경계가 아니어도) 처음부터 다시 읽는다.
fn serve(haproxy: &Mutex<Haproxy>, image_version: &str, port: &File) -> io::Result<()> {
    let (mut reader, mut writer) = (port, port);
    loop {
        let frame = match read_frame(&mut reader) {
            Ok(Some(frame)) if frame.kind == FrameKind::Req => frame,
            Ok(Some(_)) => continue,
            // 포트는 데몬이 붙어 있지 않으면 0바이트를 읽는다.
            Ok(None) => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => {
                eprintln!("orbivisor-proxy: {e}");
                let mut rest = [0; 4096];
                while reader.read(&mut rest)? > 0 {}
                continue;
            }
        };
        let answers = frame
            .parse::<ProxyRequest>()
            .map_err(|e| super::bad_request(&short(e.to_string())))
            .and_then(|request| handle(haproxy, image_version, request));
        match answers {
            Ok(replies) => {
                for r in &replies {
                    write_frame(&mut writer, &Frame::json(frame.stream, FrameKind::Resp, r))?;
                }
                write_frame(&mut writer, &Frame::end(frame.stream))?;
            }
            Err(e) => write_frame(&mut writer, &Frame::json(frame.stream, FrameKind::Err, &e))?,
        }
    }
}

/// 전원 단추(ACPI나 gpio-keys)를 누르면 끈다. 상태가 없으므로 기다릴 것이 없다.
fn watch_power_button(path: &Path) -> io::Result<()> {
    let mut events = File::open(path)?;
    // struct input_event(64비트): 시각 16바이트, 종류 u16, 부호 u16, 값 i32
    let mut event = [0u8; 24];
    loop {
        events.read_exact(&mut event)?;
        let half = |at: usize| u16::from_ne_bytes([event[at], event[at + 1]]);
        // EV_KEY, KEY_POWER, 누름
        if (half(16), half(18), half(20)) == (1, 116, 1) {
            eprintln!("orbivisor-proxy: power button");
            super::linux::power_off();
        }
    }
}

/// 돌아오면 실패다.
pub(super) fn run(image_version: &str) -> io::Result<()> {
    fs::write("/proc/sys/kernel/modules_disabled", "1")?;
    fs::create_dir_all(EMPTY)?;
    fs::create_dir_all(CERTIFICATES)?;
    fs::set_permissions(CERTIFICATES, fs::Permissions::from_mode(0o700))?;
    fs::write(GLOBAL, global_config())?;
    for entry in fs::read_dir("/dev/input").into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with("event") {
            std::thread::spawn(move || watch_power_button(&path));
        }
    }
    let port = super::linux::wait_port(crate::proxy::PORT_NAME, Duration::from_secs(30))?;
    let port = OpenOptions::new().read(true).write(true).open(port)?;
    let haproxy = Mutex::new(Haproxy::default());
    std::thread::scope(|s| {
        s.spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                lock(&haproxy).tend();
            }
        });
        serve(&haproxy, image_version, &port)
    })
}
