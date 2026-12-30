//! `orbivisor-agent`: 게스트 안에서 서비스로 돈다(systemd `Restart=always`·OpenRC·SysV·FreeBSD rc.d·Windows 서비스
//! `OrbivisorAgent`). 포트를 열어 명령을 받고, 호스트가 연결을 끊거나 포트가 닫히면 다시 연다(qemu-ga와 같음).
//!
//! 인자: `--device PATH`(기본: [`PORTS`]의 `io.orbivisor.agent.0`, 없으면 `org.qemu.guest_agent.0`),
//! `--socket PATH`(유닉스, 시험용 — 유닉스 소켓에 클라이언트로 연결), `--policy PATH`, `--config-dir DIR`, `--version`,
//! `--console`(Windows: 서비스 관리자 없이 콘솔에서 돎).
//! Linux에서 게스트 포트로 돌면 핫플러그로 들어온 vCPU·메모리를 켜는 스레드를 함께 돌린다(정책 `auto_online`, 계획 129).

use std::fs::{File, OpenOptions};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_agent::{Agent, Config, Policy};

/// 에이전트 포트(앞의 것 먼저)
#[cfg(not(any(target_os = "freebsd", windows)))]
const PORTS: &[&str] = &[
    "/dev/virtio-ports/io.orbivisor.agent.0",
    "/dev/virtio-ports/org.qemu.guest_agent.0",
];
#[cfg(target_os = "freebsd")]
const PORTS: &[&str] = &[
    "/dev/vtcon/io.orbivisor.agent.0",
    "/dev/vtcon/org.qemu.guest_agent.0",
];
/// vioser 드라이버의 이름 붙은 포트
#[cfg(windows)]
const PORTS: &[&str] = &[
    r"\\.\Global\io.orbivisor.agent.0",
    r"\\.\Global\org.qemu.guest_agent.0",
];
/// 포트가 닫힌 뒤 다시 열기까지(호스트 sync 제한 2초 안)
const REOPEN: Duration = Duration::from_millis(500);
/// 포트가 없을 때 다시 찾기까지
const RETRY: Duration = Duration::from_secs(2);

/// 정책·훅·건강 검사 디렉터리
fn default_config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
            .join("Orbivisor")
    }
    #[cfg(target_os = "freebsd")]
    {
        PathBuf::from("/usr/local/etc/orbivisor-agent")
    }
    #[cfg(not(any(target_os = "freebsd", windows)))]
    {
        PathBuf::from("/etc/orbivisor-agent")
    }
}

enum Port {
    Device(Option<PathBuf>),
    #[cfg(unix)]
    Socket(PathBuf),
}

struct Opts {
    port: Port,
    policy: Option<PathBuf>,
    config_dir: PathBuf,
    #[cfg(windows)]
    console: bool,
}

fn usage(msg: &str) -> ! {
    #[cfg(unix)]
    let ports = "--device PATH | --socket PATH";
    #[cfg(windows)]
    let ports = "--device PATH] [--console";
    eprintln!(
        "orbivisor-agent: {msg}\nusage: orbivisor-agent [{ports}] [--policy PATH] [--config-dir DIR] [--version]"
    );
    std::process::exit(2);
}

fn parse_args() -> Opts {
    let mut opts = Opts {
        port: Port::Device(None),
        policy: None,
        config_dir: default_config_dir(),
        #[cfg(windows)]
        console: false,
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
            #[cfg(unix)]
            Some("--socket") => opts.port = Port::Socket(value()),
            Some("--policy") => opts.policy = Some(value()),
            Some("--config-dir") => opts.config_dir = value(),
            #[cfg(windows)]
            Some("--console") => opts.console = true,
            Some("--version") => {
                println!("orbivisor-agent {}", orbivisor_agent::VERSION);
                std::process::exit(0);
            }
            _ => usage(&format!("unknown argument {}", arg.to_string_lossy())),
        }
    }
    opts
}

fn open_rw(p: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).open(p)
}

/// 포트를 연다. 정하지 않았으면 [`PORTS`]에서 있는 첫 것.
#[cfg(unix)]
fn open_port(given: &Option<PathBuf>) -> Result<(PathBuf, File), String> {
    let path = match given {
        Some(p) => p.clone(),
        None => PORTS
            .iter()
            .map(Path::new)
            .find(|p| p.exists())
            .map(Path::to_path_buf)
            .ok_or_else(no_port)?,
    };
    open_rw(&path)
        .map(|f| (path.clone(), f))
        .map_err(|e| format!("cannot open {}: {e}", path.display()))
}

/// Windows의 `\\.\Global\…`은 있는지 묻기(GetFileAttributes)가 믿을 만하지 않아 차례로 열어 본다 — 없음(NotFound)이면 다음.
#[cfg(windows)]
fn open_port(given: &Option<PathBuf>) -> Result<(PathBuf, File), String> {
    let candidates: Vec<PathBuf> = match given {
        Some(p) => vec![p.clone()],
        None => PORTS.iter().map(PathBuf::from).collect(),
    };
    for path in candidates {
        match open_rw(&path) {
            Ok(f) => return Ok((path, f)),
            Err(e) if given.is_none() && e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot open {}: {e}", path.display())),
        }
    }
    Err(no_port())
}

fn no_port() -> String {
    "no agent port (virtio-serial io.orbivisor.agent.0 or org.qemu.guest_agent.0)".into()
}

/// 포트를 열고 돌기를 끝없이 되풀이한다.
fn run(opts: Opts) -> ! {
    let policy_path = opts
        .policy
        .clone()
        .unwrap_or_else(|| opts.config_dir.join("policy.toml"));
    let (policy, sha) = Policy::load(&policy_path).unwrap_or_else(|e| {
        eprintln!("orbivisor-agent: {e}");
        std::process::exit(1);
    });
    // 핫플러그로 들어온 vCPU·메모리 켜기(계획 129) — 게스트 포트로 돌 때만(시험용 `--socket`은 그 기계의 sysfs를 건드리지 않음)
    #[cfg(target_os = "linux")]
    if policy.auto_online && matches!(opts.port, Port::Device(_)) {
        std::thread::spawn(|| {
            let mut watcher = orbivisor_agent::online::Watcher::new(orbivisor_agent::online::SYSFS);
            loop {
                for done in watcher.tick() {
                    eprintln!(
                        "orbivisor-agent: {}",
                        orbivisor_agent::online::describe(&done)
                    );
                }
                std::thread::sleep(orbivisor_agent::online::INTERVAL);
            }
        });
    }
    let mut agent = Agent::new(Config::new(policy, sha, opts.config_dir.clone()));
    #[cfg(unix)]
    agent.resume_patch();
    let mut last_error = String::new();
    loop {
        let result = match &opts.port {
            #[cfg(unix)]
            Port::Socket(p) => UnixStream::connect(p)
                .map_err(|e| format!("cannot connect to {}: {e}", p.display()))
                .map(|s| (p.clone(), agent.serve(s))),
            Port::Device(given) => open_port(given).map(|(p, f)| (p, agent.serve(f))),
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

fn main() {
    let opts = parse_args();
    #[cfg(windows)]
    if !opts.console {
        // 서비스 관리자가 띄운 것이 아니면(콘솔에서 그냥 돌림) 여기서 실패한다.
        if let Err(e) = service::start() {
            eprintln!(
                "orbivisor-agent: cannot start as the {} service ({e}); run with --console outside the service manager",
                service::NAME
            );
            std::process::exit(1);
        }
        return;
    }
    run(opts)
}

/// Windows 서비스(SCM). 멈춤·끄기 요청이 오면 Stopped를 알리고 돌아간다(포트를 읽는 스레드는 프로세스와 함께 끝난다).
/// 실패 시 다시 시작은 MSI가 서비스 복구 설정으로 건다.
#[cfg(windows)]
mod service {
    use std::ffi::OsString;
    use std::sync::mpsc;
    use std::time::Duration;

    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    pub const NAME: &str = "OrbivisorAgent";

    define_windows_service!(ffi_service_main, service_main);

    pub fn start() -> windows_service::Result<()> {
        service_dispatcher::start(NAME, ffi_service_main)
    }

    fn status(state: ServiceState, accept: ServiceControlAccept) -> ServiceStatus {
        ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: accept,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        }
    }

    fn service_main(_args: Vec<OsString>) {
        let (stop_tx, stop_rx) = mpsc::channel();
        let handler = move |control| match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                let _ = stop_tx.send(());
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        };
        let Ok(handle) = service_control_handler::register(NAME, handler) else {
            return;
        };
        let _ = handle.set_service_status(status(
            ServiceState::Running,
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        ));
        // 인자는 서비스 ImagePath의 것(main이 이미 한 번 읽어 틀리면 끝났다)
        let opts = super::parse_args();
        std::thread::spawn(move || super::run(opts));
        let _ = stop_rx.recv();
        let _ =
            handle.set_service_status(status(ServiceState::Stopped, ServiceControlAccept::empty()));
    }
}
