//! `orbivisor-agent`: 게스트 안에서 서비스로 돈다(systemd `Restart=always`·OpenRC·SysV). 포트를 열어 명령을 받고, 호스트가
//! 연결을 끊거나 포트가 닫히면 다시 연다(qemu-ga와 같음).
//!
//! 인자: `--device PATH`(기본: `/dev/virtio-ports/io.orbivisor.agent.0`, 없으면 `org.qemu.guest_agent.0`),
//! `--socket PATH`(시험용 — 유닉스 소켓에 클라이언트로 연결), `--policy PATH`, `--config-dir DIR`, `--version`.

use std::fs::OpenOptions;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_agent::{Agent, Config, Policy};

const PORTS: &[&str] = &[
    "/dev/virtio-ports/io.orbivisor.agent.0",
    "/dev/virtio-ports/org.qemu.guest_agent.0",
];
const CONFIG_DIR: &str = "/etc/orbivisor-agent";
/// 포트가 닫힌 뒤 다시 열기까지(호스트 sync 제한 2초 안)
const REOPEN: Duration = Duration::from_millis(500);
/// 포트가 없을 때 다시 찾기까지
const RETRY: Duration = Duration::from_secs(2);

enum Port {
    Device(Option<PathBuf>),
    Socket(PathBuf),
}

struct Opts {
    port: Port,
    policy: Option<PathBuf>,
    config_dir: PathBuf,
}

fn usage(msg: &str) -> ! {
    eprintln!(
        "orbivisor-agent: {msg}\nusage: orbivisor-agent [--device PATH | --socket PATH] [--policy PATH] [--config-dir DIR] [--version]"
    );
    std::process::exit(2);
}

fn parse_args() -> Opts {
    let mut opts = Opts {
        port: Port::Device(None),
        policy: None,
        config_dir: PathBuf::from(CONFIG_DIR),
    };
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .map(PathBuf::from)
                .unwrap_or_else(|| usage(&format!("{} needs a value", arg.to_string_lossy())))
        };
        match arg.to_str() {
            Some("--device") => opts.port = Port::Device(Some(value())),
            Some("--socket") => opts.port = Port::Socket(value()),
            Some("--policy") => opts.policy = Some(value()),
            Some("--config-dir") => opts.config_dir = value(),
            Some("--version") => {
                println!("orbivisor-agent {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            _ => usage(&format!("unknown argument {}", arg.to_string_lossy())),
        }
    }
    opts
}

fn device_path(given: &Option<PathBuf>) -> Option<PathBuf> {
    match given {
        Some(p) => Some(p.clone()),
        None => PORTS
            .iter()
            .map(Path::new)
            .find(|p| p.exists())
            .map(Path::to_path_buf),
    }
}

fn main() {
    let opts = parse_args();
    let policy_path = opts
        .policy
        .clone()
        .unwrap_or_else(|| opts.config_dir.join("policy.toml"));
    let (policy, sha) = Policy::load(&policy_path).unwrap_or_else(|e| {
        eprintln!("orbivisor-agent: {e}");
        std::process::exit(1);
    });
    let mut agent = Agent::new(Config::new(policy, sha, opts.config_dir.clone()));
    let mut last_error = String::new();
    loop {
        let result = match &opts.port {
            Port::Socket(p) => UnixStream::connect(p)
                .map_err(|e| format!("cannot connect to {}: {e}", p.display()))
                .map(|s| (p.clone(), agent.serve(s))),
            Port::Device(given) => match device_path(given) {
                None => Err(
                    "no agent port (virtio-serial io.orbivisor.agent.0 or org.qemu.guest_agent.0)"
                        .into(),
                ),
                Some(p) => OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&p)
                    .map_err(|e| format!("cannot open {}: {e}", p.display()))
                    .map(|f| (p.clone(), agent.serve(f))),
            },
        };
        match result {
            Ok((_, Ok(()))) => {
                last_error.clear();
                std::thread::sleep(REOPEN);
            }
            Ok((p, Err(e))) => {
                let msg = format!("{}: {e}", p.display());
                if msg != last_error {
                    eprintln!("orbivisor-agent: {msg}");
                    last_error = msg;
                }
                std::thread::sleep(REOPEN);
            }
            Err(msg) => {
                // 같은 오류는 한 번만 적는다(포트가 없는 VM에서 로그가 차지 않게).
                if msg != last_error {
                    eprintln!("orbivisor-agent: {msg}");
                    last_error = msg;
                }
                std::thread::sleep(RETRY);
            }
        }
    }
}
