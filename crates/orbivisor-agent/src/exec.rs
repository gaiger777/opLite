//! 자식 프로세스: `guest-exec`로 띄운 프로그램(출력을 스레드가 모음)과 훅·건강 검사 스크립트(시간 제한). 스크립트는 유닉스면
//! 실행 가능한 파일, Windows면 `*.ps1`(PowerShell로 돎)이다.

use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::process::{CommandExt, ExitStatusExt};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// `guest-exec` 출력 하나(stdout·stderr 각각)를 모으는 상한. 둘을 base64로 담은 답이 1 MiB 안에 들게 한다.
pub const MAX_EXEC_OUTPUT: usize = 256 << 10;
/// 스크립트(훅·건강) 출력 상한
pub const MAX_SCRIPT_OUTPUT: usize = 4 << 10;
/// 끝난 스크립트의 출력이 다 읽히기를 기다리는 시간
const OUTPUT_GRACE: Duration = Duration::from_secs(1);

/// 파이프를 끝까지 읽되 `max`까지만 담는다(나머지는 버려 자식이 막히지 않게) → (내용, 잘림)
fn drain(mut r: impl Read + Send + 'static, max: usize) -> JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut truncated = false;
        let mut buf = [0u8; 8192];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = max.saturating_sub(out.len());
                    out.extend_from_slice(&buf[..n.min(room)]);
                    truncated |= n > room;
                }
            }
        }
        (out, truncated)
    })
}

/// 끝난 프로그램의 결과
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Finished {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
    pub out_truncated: bool,
    pub err_truncated: bool,
}

/// `guest-exec`로 띄운 프로그램
pub struct Job {
    child: Child,
    out: Option<JoinHandle<(Vec<u8>, bool)>>,
    err: Option<JoinHandle<(Vec<u8>, bool)>>,
}

impl Job {
    /// 셸 없이 띄운다. `env`가 있으면 환경을 그것으로 바꾼다(qemu-ga와 같음). `input`은 stdin에 쓰고 닫는다.
    pub fn spawn(
        path: &str,
        args: &[String],
        env: Option<&[String]>,
        input: Option<Vec<u8>>,
        capture: bool,
    ) -> std::io::Result<Self> {
        let mut cmd = Command::new(path);
        cmd.args(args);
        if let Some(env) = env {
            cmd.env_clear();
            for kv in env {
                if let Some((k, v)) = kv.split_once('=') {
                    cmd.env(k, v);
                }
            }
        }
        cmd.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let pipe = || {
            if capture {
                Stdio::piped()
            } else {
                Stdio::null()
            }
        };
        cmd.stdout(pipe()).stderr(pipe());
        let mut child = cmd.spawn()?;
        if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
            std::thread::spawn(move || {
                let _ = stdin.write_all(&input);
            });
        }
        let out = child.stdout.take().map(|o| drain(o, MAX_EXEC_OUTPUT));
        let err = child.stderr.take().map(|e| drain(e, MAX_EXEC_OUTPUT));
        Ok(Self { child, out, err })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// 끝났으면 결과(출력 스레드를 거둠), 아니면 None
    pub fn poll(&mut self) -> std::io::Result<Option<Finished>> {
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        let take = |h: Option<JoinHandle<(Vec<u8>, bool)>>| {
            h.and_then(|h| h.join().ok()).unwrap_or_default()
        };
        let (out, out_truncated) = take(self.out.take());
        let (err, err_truncated) = take(self.err.take());
        Ok(Some(Finished {
            code: status.code(),
            #[cfg(unix)]
            signal: status.signal(),
            #[cfg(windows)]
            signal: None,
            out,
            err,
            out_truncated,
            err_truncated,
        }))
    }
}

/// 스크립트 하나의 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptResult {
    pub name: String,
    /// 종료 0
    pub ok: bool,
    /// stdout 뒤 stderr, [`MAX_SCRIPT_OUTPUT`]로 자름(UTF-8이 아니면 바꿈)
    pub output: String,
    pub timed_out: bool,
}

/// 디렉터리의 스크립트(유닉스 실행 가능한 일반 파일, Windows `*.ps1`)를 이름 차례로(`.`로 시작하거나 `~`로 끝나는 것은 뺌).
/// 디렉터리가 없으면 빈 목록.
pub fn scripts_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            !name.starts_with('.') && !name.ends_with('~')
        })
        .map(|e| e.path())
        .filter(|p| is_script(p))
        .collect();
    out.sort();
    out
}

#[cfg(unix)]
fn is_script(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(windows)]
fn is_script(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ps1"))
        && std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

/// 스크립트를 돌릴 명령: 유닉스는 그대로(새 프로세스 그룹 — 시간이 넘으면 그룹째 죽임)
#[cfg(unix)]
fn script_command(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.process_group(0);
    cmd
}

/// Windows는 `powershell -File`(실행 정책을 이 실행만 Bypass, 창 없음)
#[cfg(windows)]
fn script_command(path: &Path) -> Command {
    /// CREATE_NO_WINDOW
    const NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ])
    .arg(path)
    .creation_flags(NO_WINDOW);
    cmd
}

/// 스크립트를 `timeout` 안에 돌린다. 넘으면 그 프로세스 무리(유닉스 프로세스 그룹, Windows 프로세스 나무)를 죽인다(스크립트가
/// 띄운 자식까지).
pub fn run_script(path: &Path, args: &[&str], timeout: Duration) -> ScriptResult {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let fail = |output: String| ScriptResult {
        name: crate::proto::cap(name.clone()),
        ok: false,
        output,
        timed_out: false,
    };
    let mut child = match script_command(path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return fail(format!("cannot run: {e}")),
    };
    let out = child.stdout.take().map(|o| drain(o, MAX_SCRIPT_OUTPUT));
    let err = child.stderr.take().map(|e| drain(e, MAX_SCRIPT_OUTPUT));
    let deadline = Instant::now() + timeout;
    let (status, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(s)) => break (Some(s), false),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) | Err(_) => {
                kill_group(&child);
                break (child.wait().ok(), true);
            }
        }
    };
    // 스크립트가 남긴 자식이 파이프를 물고 있으면 읽기는 그 자식이 끝날 때까지 끝나지 않는다: 그 출력은 버리고 에이전트를 돌려준다.
    let mut output = Vec::new();
    let grace = Instant::now() + OUTPUT_GRACE;
    for h in [out, err].into_iter().flatten() {
        while !h.is_finished() && Instant::now() < grace {
            std::thread::sleep(Duration::from_millis(5));
        }
        if !h.is_finished() {
            output.extend_from_slice(b"[output still held by a child process]\n");
        } else if let Ok((data, _)) = h.join() {
            output.extend_from_slice(&data);
        }
    }
    output.truncate(MAX_SCRIPT_OUTPUT);
    let mut output = String::from_utf8_lossy(&output).into_owned();
    if timed_out {
        output.push_str(&format!("\n[killed after {}s]", timeout.as_secs()));
    }
    ScriptResult {
        name: crate::proto::cap(name),
        ok: !timed_out && status.is_some_and(|s: ExitStatus| s.success()),
        output,
        timed_out,
    }
}

#[cfg(unix)]
pub(crate) fn kill_group(child: &Child) {
    if let Ok(pid) = i32::try_from(child.id()) {
        // SAFETY: kill은 메모리를 건드리지 않는다. 음수 pid = 그 프로세스 그룹(process_group(0)으로 스크립트가 만든 그룹).
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
}

/// `taskkill /T /F`로 프로세스 나무째 죽인다.
#[cfg(windows)]
fn kill_group(child: &Child) {
    let _ = Command::new("taskkill.exe")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn powershell_scripts_are_listed_and_run() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("20-bad.ps1"), "Write-Output bad; exit 3").unwrap();
        std::fs::write(
            dir.path().join("10-good.PS1"),
            "Write-Output \"good $($args[0])\"",
        )
        .unwrap();
        std::fs::write(dir.path().join("30-not-ps.cmd"), "exit 0").unwrap();
        std::fs::write(dir.path().join(".hidden.ps1"), "exit 0").unwrap();
        let list = scripts_in(dir.path());
        let names: Vec<_> = list
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, ["10-good.PS1", "20-bad.ps1"]);
        let good = run_script(&list[0], &["freeze"], Duration::from_secs(60));
        assert!(good.ok && !good.timed_out, "{good:?}");
        assert_eq!(good.output.trim_end(), "good freeze");
        let bad = run_script(&list[1], &[], Duration::from_secs(60));
        assert!(!bad.ok);
        assert_eq!(bad.output.trim_end(), "bad");
    }

    #[test]
    fn a_slow_script_is_killed() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("slow.ps1");
        std::fs::write(&p, "Write-Output start; Start-Sleep -Seconds 60").unwrap();
        let t = Instant::now();
        let r = run_script(&p, &[], Duration::from_secs(5));
        assert!(t.elapsed() < Duration::from_secs(30));
        assert!(r.timed_out && !r.ok, "{r:?}");
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn scripts_are_listed_in_order_and_run() {
        let dir = tempfile::tempdir().unwrap();
        script(dir.path(), "20-bad", "echo bad; echo oops >&2; exit 3");
        script(dir.path(), "10-good", "echo \"good $1\"");
        script(dir.path(), ".hidden", "exit 0");
        script(dir.path(), "x~", "exit 0");
        std::fs::write(dir.path().join("30-not-exec"), "exit 0").unwrap();
        let list = scripts_in(dir.path());
        let names: Vec<_> = list
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, ["10-good", "20-bad"]);
        let good = run_script(&list[0], &["freeze"], Duration::from_secs(10));
        assert!(good.ok && !good.timed_out);
        assert_eq!(good.output, "good freeze\n");
        let bad = run_script(&list[1], &[], Duration::from_secs(10));
        assert!(!bad.ok);
        assert_eq!(bad.output, "bad\noops\n");
        assert!(scripts_in(&dir.path().join("missing")).is_empty());
    }

    #[test]
    fn a_slow_script_and_its_children_are_killed() {
        let dir = tempfile::tempdir().unwrap();
        // 자식(sleep)이 파이프를 물고 있어도 그룹째 죽어 바로 끝난다.
        let p = script(dir.path(), "slow", "echo start; sleep 30 & sleep 30");
        let t = Instant::now();
        let r = run_script(&p, &[], Duration::from_millis(300));
        assert!(t.elapsed() < Duration::from_secs(10));
        assert!(r.timed_out && !r.ok);
        assert!(r.output.starts_with("start\n"), "{}", r.output);
    }

    /// 끝난 스크립트가 남긴 자식이 출력을 물고 있어도 기다리지 않는다(계획 158 검토 1).
    #[test]
    fn a_child_left_behind_does_not_hold_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let p = script(dir.path(), "leaves", "sleep 8 & exit 0");
        let t = Instant::now();
        let r = run_script(&p, &[], Duration::from_secs(30));
        assert!(t.elapsed() < Duration::from_secs(6));
        assert!(r.ok && !r.timed_out, "{r:?}");
    }

    #[test]
    fn long_output_is_cut() {
        let dir = tempfile::tempdir().unwrap();
        let p = script(
            dir.path(),
            "loud",
            "i=0; while [ $i -lt 2000 ]; do echo 0123456789; i=$((i+1)); done",
        );
        let r = run_script(&p, &[], Duration::from_secs(10));
        assert!(r.ok);
        assert_eq!(r.output.len(), MAX_SCRIPT_OUTPUT);
    }

    #[test]
    fn a_job_collects_output_and_status() {
        let mut job = Job::spawn(
            "/bin/sh",
            &["-c".into(), "cat; echo err >&2; exit 4".into()],
            Some(&["A=1".into()]),
            Some(b"input".to_vec()),
            true,
        )
        .unwrap();
        assert!(job.pid() > 0);
        let deadline = Instant::now() + Duration::from_secs(10);
        let done = loop {
            if let Some(f) = job.poll().unwrap() {
                break f;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(done.code, Some(4));
        assert_eq!(done.out, b"input");
        assert_eq!(done.err, b"err\n");
    }
}
