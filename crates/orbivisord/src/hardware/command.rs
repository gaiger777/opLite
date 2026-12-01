//! 하드웨어 수집기의 바깥 명령(`smartctl`·`ipmitool`): 찾은 절대 경로로, 시한 안에, 표준 출력 1 MiB까지만 받는다.
//! 명령이 없으면 [`CommandError::NotFound`] — 수집기는 그 원천을 "없음"으로 두고 로그를 남기지 않는다.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;

/// 표준 출력을 받는 최대 크기
pub const OUTPUT_LIMIT: u64 = 1 << 20;

/// `PATH` 다음에 찾는 디렉터리(systemd 서비스의 `PATH`에 sbin이 없을 수 있다)
const SBIN: &[&str] = &["/usr/sbin", "/sbin", "/usr/local/sbin", "/usr/bin", "/bin"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// 명령이 없다(설치하지 않음).
    NotFound,
    /// 돌리지 못했거나 시한을 넘겼다(일반 이유).
    Failed(String),
}

/// 명령의 결과. 종료 상태가 0이 아니어도 돌려준다(`smartctl`은 비트로 상태를 알린다).
#[derive(Debug, Clone)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
}

/// `name`을 `first`(시험의 `[test] hardware_path`), `PATH`, sbin 디렉터리 순으로 찾는다.
pub fn find(name: &str, first: &[PathBuf]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    first
        .iter()
        .cloned()
        .chain(std::env::split_paths(&path))
        .chain(SBIN.iter().map(PathBuf::from))
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

/// 시한을 넘긴 명령에 SIGTERM을 보낸 뒤 SIGKILL까지 기다리는 시간(`ipmitool`이 BMC 세션을 닫을 틈)
pub const TERM_GRACE: Duration = Duration::from_secs(2);

/// `bin args…`를 `limit` 안에 돌린다. 넘기면 SIGTERM을 보내고 [`TERM_GRACE`] 안에 끝나지 않으면 SIGKILL이다(작업이
/// 취소돼도 `kill_on_drop`으로 끝난다). `env`는 비밀번호(`IPMI_PASSWORD`)를 인자 대신 넘기는 데 쓴다 — 오류 글에 넣지
/// 않는다.
pub async fn run(
    bin: &Path,
    args: &[String],
    env: &[(&str, &str)],
    limit: Duration,
) -> Result<Output, CommandError> {
    let name = bin
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut child = tokio::process::Command::new(bin)
        .args(args)
        .env("LC_ALL", "C")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => CommandError::NotFound,
            _ => CommandError::Failed(format!("cannot run {name}: {}", e.kind())),
        })?;
    let pid = child.id();
    let pipe = child.stdout.take();
    let read = async {
        let mut stdout = Vec::new();
        if let Some(pipe) = pipe {
            // 상한 뒤는 읽지 않는다(파이프를 닫으면 명령은 SIGPIPE로 끝난다).
            let _ = pipe.take(OUTPUT_LIMIT).read_to_end(&mut stdout).await;
        }
        stdout
    };
    let call = async {
        let stdout = read.await;
        let status = child
            .wait()
            .await
            .map_err(|e| CommandError::Failed(format!("cannot run {name}: {}", e.kind())))?;
        Ok(Output {
            code: status.code(),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
        })
    };
    let result = tokio::time::timeout(limit, call).await;
    match result {
        Ok(result) => result,
        Err(_) => {
            terminate(&mut child, pid).await;
            Err(CommandError::Failed(format!(
                "{name} timed out after {limit:?}"
            )))
        }
    }
}

/// SIGTERM을 보내고 [`TERM_GRACE`]를 기다린 뒤 아직 돌면 SIGKILL.
async fn terminate(child: &mut tokio::process::Child, pid: Option<u32>) {
    if let Some(pid) = pid.and_then(|p| rustix::process::Pid::from_raw(p as i32)) {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        if tokio::time::timeout(TERM_GRACE, child.wait()).await.is_ok() {
            return;
        }
    }
    let _ = child.kill().await;
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[tokio::test]
    async fn runs_with_a_limit_and_keeps_non_zero_output() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(
            dir.path(),
            "tool",
            "#!/bin/sh\necho \"$1 $IPMI_PASSWORD\"\nexit 4\n",
        );
        let out = run(
            &bin,
            &["a".into()],
            &[("IPMI_PASSWORD", "pw")],
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(out.code, Some(4));
        assert_eq!(out.stdout, "a pw\n");

        let slow = script(dir.path(), "slow", "#!/bin/sh\nsleep 5\n");
        let err = run(&slow, &[], &[], Duration::from_millis(200))
            .await
            .unwrap_err();
        assert_eq!(
            err,
            CommandError::Failed("slow timed out after 200ms".into())
        );

        // 시한을 넘기면 SIGTERM 먼저(명령이 정리할 틈 — 받으면 적고 끝난다)
        let mark = dir.path().join("termed");
        let polite = script(
            dir.path(),
            "polite",
            &format!(
                "#!/bin/sh\ntrap 'echo term > {}; exit 0' TERM\nsleep 5 &\nwait\n",
                mark.display()
            ),
        );
        let started = std::time::Instant::now();
        // 셸이 trap을 걸 틈(병렬 부하에서 300ms로는 trap 전에 TERM이 가 표시가 남지 않았다)
        let err = run(&polite, &[], &[], Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(matches!(err, CommandError::Failed(_)));
        assert!(started.elapsed() < Duration::from_secs(2) + TERM_GRACE);
        assert_eq!(std::fs::read_to_string(&mark).unwrap(), "term\n");

        let missing = dir.path().join("missing");
        assert_eq!(
            run(&missing, &[], &[], Duration::from_secs(1))
                .await
                .unwrap_err(),
            CommandError::NotFound
        );
    }

    #[tokio::test]
    async fn output_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(dir.path(), "loud", "#!/bin/sh\nyes x | head -c 3000000\n");
        let out = run(&bin, &[], &[], Duration::from_secs(10)).await.unwrap();
        assert_eq!(out.stdout.len() as u64, OUTPUT_LIMIT);
    }

    #[test]
    fn finds_in_the_test_path_first() {
        let dir = tempfile::tempdir().unwrap();
        let bin = script(dir.path(), "smartctl-fake-for-test", "#!/bin/sh\n");
        assert_eq!(
            find("smartctl-fake-for-test", &[dir.path().to_path_buf()]),
            Some(bin)
        );
        assert_eq!(find("no-such-tool-orbivisor", &[]), None);
    }
}
