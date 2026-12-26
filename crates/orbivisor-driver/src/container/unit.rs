//! 컨테이너마다 하나인 systemd 서비스(`opl-vm-<id>.service`). 스코프가 아닌 까닭: 스코프를 멈추면 systemd가 컨테이너 안의 모든
//! 프로세스에 `SIGTERM`을 보내고, 안쪽 systemd는 그것을 "다시 실행"으로 읽어 꺼지지 않는다. `KillMode=mixed`면 지킴이만 받는다.

use std::path::Path;
use std::process::Stdio;

use uuid::Uuid;

use super::ended::Ended;
use crate::error::DriverError;

/// 데몬이 쓰고 지킴이가 읽는 설정([`super::Launch`])
pub(crate) const LAUNCH_FILE: &str = "container.json";
/// 컨테이너 첫 프로세스의 노드 pid
pub(crate) const PID_FILE: &str = "pid";
/// 지킴이가 잠그고 있는 파일
pub(crate) const MONITOR_PID_FILE: &str = "monitor.pid";
/// 글자 콘솔
pub(crate) const CONSOLE_SOCKET: &str = "console.sock";
/// 지킴이가 켜지 못한 까닭
pub(crate) const START_ERROR: &str = "start-error";
/// 지킴이의 하위 명령(`orbivisord container-monitor <디렉터리>`)
pub const CONTAINER_MONITOR_COMMAND: &str = "container-monitor";
/// 멈출 때 기다리는 시간. 넘으면 systemd가 cgroup째 죽인다.
const STOP_TIMEOUT_S: u32 = 90;

pub fn unit_name(id: Uuid) -> String {
    format!("opl-vm-{id}.service")
}

/// `systemd-run`의 인자(`--` 앞). 순서(`Before`·`After`)는 VM의 스코프와 같다: 노드를 끌 때 데몬이 먼저 끝나고, 망과 원격 파일
/// 시스템보다 먼저 멈춘다.
fn service_args(id: Uuid) -> Vec<String> {
    [
        "--quiet".into(),
        "--collect".into(),
        format!("--unit={}", unit_name(id)),
        "--service-type=notify".into(),
        "--property=Delegate=yes".into(),
        "--property=KillMode=mixed".into(),
        "--property=PrivateMounts=yes".into(),
        // 메모리를 넘긴 프로세스만 죽고 컨테이너는 산다.
        "--property=OOMPolicy=continue".into(),
        "--property=TasksMax=infinity".into(),
        "--property=TimeoutStartSec=120".into(),
        format!("--property=TimeoutStopSec={STOP_TIMEOUT_S}"),
        "--property=Before=orbivisord.service".into(),
        "--property=After=network-online.target remote-fs.target".into(),
    ]
    .into()
}

/// 상태 디렉터리 `dir`([`LAUNCH_FILE`]이 있다)의 컨테이너를 켜고, 안쪽 첫 프로세스가 뜰 때까지 기다린다. `exe`는 `orbivisord`다.
pub async fn start(exe: &Path, dir: &Path, id: Uuid) -> Result<(), DriverError> {
    Ended::clear(dir)?;
    let _ = std::fs::remove_file(dir.join(START_ERROR));
    crate::qemu::clear_stale_scope(&unit_name(id)).await;
    let out = tokio::process::Command::new("systemd-run")
        .args(service_args(id))
        .arg("--")
        .arg(exe)
        .arg(CONTAINER_MONITOR_COMMAND)
        .arg(dir)
        .stdin(Stdio::null())
        .output()
        .await?;
    if out.status.success() {
        return Ok(());
    }
    // 지킴이가 남긴 까닭이 systemd의 것보다 자세하다.
    let reason = std::fs::read_to_string(dir.join(START_ERROR))
        .unwrap_or_else(|_| crate::net::failure_text(&out.stderr, out.status));
    Err(DriverError::StartFailed(reason))
}

/// 서비스의 프로세스에 신호를 보낸다: `all`이면 컨테이너 안까지 모두, 아니면 지킴이에게만.
pub(crate) async fn signal(id: Uuid, signal: &str, all: bool) -> Result<(), DriverError> {
    let whom = if all { "all" } else { "main" };
    let args = [
        "kill".to_string(),
        format!("--kill-whom={whom}"),
        format!("--signal={signal}"),
        unit_name(id),
    ];
    crate::net::run("systemctl", &args).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_service_stops_only_the_monitor_and_keeps_its_mounts_private() {
        let id = Uuid::now_v7();
        let args = service_args(id);
        for want in [
            &format!("--unit=opl-vm-{id}.service"),
            "--property=KillMode=mixed",
            "--property=Delegate=yes",
            "--property=PrivateMounts=yes",
            "--property=Before=orbivisord.service",
        ] {
            assert!(args.iter().any(|a| a == want), "{want}");
        }
        assert!(!args.iter().any(|a| a == "--scope"));
    }
}
