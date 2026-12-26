//! 지킴이: 컨테이너 하나의 systemd 서비스(`opl-vm-<id>.service`)의 주 프로세스. 루트를 자기 마운트 이름공간에 올리고, `crun`으로 켜고,
//! 콘솔을 쥐고, 끝난 까닭을 남긴다. 안에서 재부팅하면 다시 켠다. 데몬과는 상태 디렉터리의 파일로만 말하므로 데몬이 없어도 돈다.
//!
//! `SIGTERM`(서비스 멈춤, 노드 끄기)은 안쪽 systemd에게 끄라는 신호(`SIGRTMIN+3`)로 바꿔 보낸다.

use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};
use rustix::process::{Pid, WaitOptions};
use tokio::net::UnixListener;
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::mpsc;

use super::config::{Launch, oci_config};
use super::console::{Console, Input, pump};
use super::ended::Ended;
use super::unit::{CONSOLE_SOCKET, LAUNCH_FILE, MONITOR_PID_FILE, PID_FILE, START_ERROR};
use super::{nic, rootfs};
use crate::error::DriverError;
use crate::net::{HostNet, IpRoute};
use crate::qemu::vm_log;

/// `crun` 명령 하나의 한도
const CRUN_TIMEOUT: Duration = Duration::from_secs(30);
/// 끄라는 신호를 다시 보내는 간격: 안쪽 systemd가 아직 뜨는 중이면 첫 신호를 놓친다.
const HALT_AGAIN: Duration = Duration::from_secs(5);
/// 이보다 짧게 돌고 재부팅하면 [`REBOOT_PAUSE`]만큼 쉰다: 안에서 되풀이하는 재부팅이 컨테이너의 상한 밖에서 노드의 CPU를 쓰지 않게 한다.
const SHORT_RUN: Duration = Duration::from_secs(10);
const REBOOT_PAUSE: Duration = Duration::from_secs(5);
const CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// 상태 디렉터리 `dir`의 컨테이너를 켜고 끝날 때까지 지킨다. 켜지 못하면 까닭을 [`START_ERROR`]에 적고 오류로 끝난다.
pub fn run(dir: &Path) -> Result<(), DriverError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(watch(dir));
    if let Err(e) = &result {
        let _ = std::fs::write(dir.join(START_ERROR), e.to_string());
    }
    result
}

struct Monitor {
    dir: PathBuf,
    rootfs: PathBuf,
    /// 컨테이너의 cgroup(뿌리에서)
    cgroup: String,
    console: Console,
    input: mpsc::Receiver<Input>,
    log: File,
    term: Signal,
    child: Signal,
    stopping: bool,
}

async fn watch(dir: &Path) -> Result<(), DriverError> {
    // 신호는 무엇보다 먼저 받는다: 켜는 도중에 온 멈춤도 놓치지 않게.
    let term = signal(SignalKind::terminate())?;
    let child = signal(SignalKind::child())?;
    let ready = std::env::var_os("NOTIFY_SOCKET");
    // `crun create`가 남기고 간 컨테이너의 첫 프로세스를 내 자식으로 받는다.
    rustix::process::set_child_subreaper(Some(rustix::process::getpid()))
        .map_err(io::Error::from)?;
    // 이 잠금으로 데몬이 내가 살아 있는지 안다(QEMU의 pidfile과 같다). 끝날 때까지 쥔다.
    let _alive = hold(&dir.join(MONITOR_PID_FILE))?;
    let mut launch = read_launch(dir)?;
    let rootfs = dir.join("root");
    rootfs::mount(&launch, &rootfs).await?;
    let (console, input) = Console::listen(&dir.join(CONSOLE_SOCKET))?;
    let mut monitor = Monitor {
        rootfs,
        cgroup: format!("{}/ct", own_cgroup()?),
        console,
        input,
        log: vm_log::create(&launch.log)?,
        term,
        child,
        stopping: false,
        dir: dir.into(),
    };
    let ended = loop {
        let started = tokio::time::Instant::now();
        let (init, pty) = match monitor.start(&launch).await {
            Ok(started) => started,
            Err(e) => {
                monitor.clear(&launch).await;
                return Err(e);
            }
        };
        if let Some(socket) = &ready {
            notify_ready(socket)?;
        }
        let ended = monitor.wait(init, pty).await?;
        monitor.clear(&launch).await;
        tracing::info!(?ended, "the container ended");
        if ended != Ended::Reboot || monitor.stopping {
            break if ended == Ended::Reboot {
                Ended::Halt
            } else {
                ended
            };
        }
        if started.elapsed() < SHORT_RUN {
            tokio::select! {
                () = tokio::time::sleep(REBOOT_PAUSE) => {}
                _ = monitor.term.recv() => break Ended::Halt,
            }
        }
        // 도는 동안 NIC·CPU·메모리가 바뀌었을 수 있다.
        launch = read_launch(dir)?;
    };
    ended.write(dir)?;
    Ok(())
}

/// `path`를 만들고 잠근다. 이미 다른 지킴이가 쥐고 있으면 오류다.
fn hold(path: &Path) -> io::Result<File> {
    let file = File::create(path)?;
    rustix::fs::fcntl_lock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    Ok(file)
}

fn read_launch(dir: &Path) -> Result<Launch, DriverError> {
    let bytes = std::fs::read(dir.join(LAUNCH_FILE))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| DriverError::StartFailed(format!("cannot read the container's settings: {e}")))
}

/// 이 서비스의 cgroup. 나는 그 아래 `mon`으로 비킨다: cgroup v2는 프로세스가 든 cgroup 아래를 나누지 못한다.
fn own_cgroup() -> Result<String, DriverError> {
    let text = std::fs::read_to_string("/proc/self/cgroup")?;
    let own = text
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .ok_or_else(|| DriverError::StartFailed("this node does not use cgroup v2".into()))?;
    let mon = format!("{CGROUP_ROOT}{own}/mon");
    std::fs::create_dir_all(&mon)?;
    std::fs::write(format!("{mon}/cgroup.procs"), "0")?;
    Ok(own.to_string())
}

/// systemd에 다 켰다고 알린다(`Type=notify`).
fn notify_ready(socket: &std::ffi::OsStr) -> io::Result<()> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::{SocketAddr, UnixDatagram};
    let addr = match socket.as_bytes() {
        [b'@', name @ ..] => SocketAddr::from_abstract_name(name)?,
        _ => SocketAddr::from_pathname(socket)?,
    };
    UnixDatagram::unbound()?.send_to_addr(b"READY=1", &addr)?;
    Ok(())
}

impl Monitor {
    async fn crun(&self, launch: &Launch, args: &[&str]) -> Result<(), DriverError> {
        let mut command = tokio::process::Command::new(&launch.crun);
        command
            .arg("--root")
            .arg(self.dir.join("crun"))
            .arg("--cgroup-manager=cgroupfs")
            .args(args)
            .env_remove("NOTIFY_SOCKET")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let out = tokio::time::timeout(CRUN_TIMEOUT, command.output())
            .await
            .map_err(|_| DriverError::Timeout("crun"))??;
        if !out.status.success() {
            return Err(DriverError::ToolFailed {
                tool: "crun",
                stderr: crate::net::failure_text(&out.stderr, out.status),
            });
        }
        Ok(())
    }

    /// 켜고 첫 프로세스와 콘솔 pty를 돌려준다.
    async fn start(&self, launch: &Launch) -> Result<(Pid, OwnedFd), DriverError> {
        let id = launch.spec.id.to_string();
        // 앞 실행이 남긴 것(지킴이가 죽었을 때)
        let _ = self.crun(launch, &["delete", "--force", &id]).await;
        let config = oci_config(launch, &self.rootfs, &self.cgroup);
        std::fs::write(
            self.dir.join("config.json"),
            serde_json::to_vec(&config).expect("config serializes"),
        )?;
        let socket = self.dir.join("pty.sock");
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket)?;
        let pid_file = self.dir.join(PID_FILE);
        self.crun(
            launch,
            &[
                "create",
                "--bundle",
                &self.dir.to_string_lossy(),
                "--console-socket",
                &socket.to_string_lossy(),
                "--pid-file",
                &pid_file.to_string_lossy(),
                &id,
            ],
        )
        .await?;
        // `create`가 끝났으면 pty는 이미 소켓에 있다.
        let (stream, _) = tokio::time::timeout(CRUN_TIMEOUT, listener.accept())
            .await
            .map_err(|_| DriverError::Timeout("the container console"))??;
        stream.readable().await?;
        let pty = receive_fd(&stream)?;
        let init = std::fs::read_to_string(&pid_file)?
            .trim()
            .parse()
            .ok()
            .and_then(Pid::from_raw)
            .ok_or_else(|| DriverError::StartFailed("crun gave no process id".into()))?;
        self.connect(launch, init).await?;
        self.crun(launch, &["start", &id]).await?;
        Ok((init, pty))
    }

    /// NIC마다 veth를 만들어 브리지에 붙이고 안쪽 끝을 컨테이너에 넣는다.
    async fn connect(&self, launch: &Launch, init: Pid) -> Result<(), DriverError> {
        let net = host_net(launch);
        for tap in launch
            .spec
            .nics
            .iter()
            .filter_map(|n| nic::veth(launch.spec.id, n))
        {
            net.create_tap(&tap).await?;
            nic::plug(&tap, init.as_raw_nonzero().get() as u32)?;
        }
        Ok(())
    }

    /// 첫 프로세스가 끝날 때까지 콘솔을 잇고, 멈춤을 전한다.
    async fn wait(&mut self, init: Pid, pty: OwnedFd) -> Result<Ended, DriverError> {
        let pumping = pump(pty, &self.console, &mut self.input, &mut self.log);
        tokio::pin!(pumping);
        let mut pumped = false;
        let mut again = tokio::time::interval(HALT_AGAIN);
        loop {
            // 컨테이너에서 넘어온 다른 프로세스도 함께 거둔다. 이때 도는 `crun`은 없다.
            loop {
                match rustix::process::wait(WaitOptions::NOHANG) {
                    Ok(Some((pid, status))) if pid == init => {
                        return Ok(Ended::of(status.terminating_signal(), status.exit_status()));
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(e) => return Err(io::Error::from(e).into()),
                }
            }
            tokio::select! {
                _ = self.child.recv() => {}
                _ = self.term.recv() => {
                    self.stopping = true;
                    again.reset_immediately();
                }
                _ = again.tick(), if self.stopping => halt(init),
                result = &mut pumping, if !pumped => {
                    pumped = true;
                    tracing::warn!(?result, "the console stopped");
                }
            }
        }
    }

    /// 끝난 컨테이너의 cgroup과 NIC를 치운다. 실패는 기록만 한다.
    async fn clear(&self, launch: &Launch) {
        let id = launch.spec.id.to_string();
        if let Err(e) = self.crun(launch, &["delete", "--force", &id]).await {
            tracing::debug!(error = %e, "cannot delete the ended container");
        }
        if let Err(e) = host_net(launch).delete_vm_taps(launch.spec.id).await {
            tracing::warn!(error = %e, "cannot delete the network devices of the container");
        }
    }
}

fn host_net(launch: &Launch) -> IpRoute {
    match &launch.cluster_tag {
        Some(tag) => IpRoute::default().with_cluster_tag(tag),
        None => IpRoute::default(),
    }
}

/// 안쪽 systemd에게 끄라고 알린다(`halt.target`).
fn halt(init: Pid) {
    // SAFETY: 아직 거두지 않은 내 자식에게 신호 하나를 보낸다(pid가 다시 쓰이지 않는다).
    unsafe {
        libc::kill(init.as_raw_nonzero().get(), libc::SIGRTMIN() + 3);
    }
}

/// `crun`이 콘솔 소켓으로 보낸 pty
fn receive_fd(stream: &tokio::net::UnixStream) -> Result<OwnedFd, DriverError> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let mut name = [0u8; 4096];
    rustix::net::recvmsg(
        stream.as_fd(),
        &mut [io::IoSliceMut::new(&mut name)],
        &mut control,
        RecvFlags::CMSG_CLOEXEC,
    )
    .map_err(io::Error::from)?;
    control
        .drain()
        .find_map(|m| match m {
            RecvAncillaryMessage::ScmRights(mut fds) => fds.next(),
            _ => None,
        })
        .ok_or_else(|| DriverError::StartFailed("crun sent no console".into()))
}
