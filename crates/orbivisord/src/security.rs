//! 보안 사실 수집(계획 104 §3, Linux): 보안 기준 점검이 보는데 아직 노드 상태에 없는 것을 sysfs와 명령으로 읽는다.
//! 검사 루프(`checks.rs`)가 5분마다 부르고 바뀔 때만 `NodeStatus.security`에 쓴다. 칸마다 읽지 못하면 None(모름)이다.
//!
//! 뿌리와 명령은 [`SecurityEnv`]로 바꿀 수 있다(시험은 가짜 sysfs 디렉터리와 가짜 `sshd`·`timedatectl`·`systemctl` 셸
//! 스크립트).

use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_types::node::{NodeSecurity, SelinuxMode};

use crate::lockdown::LockdownEnv;

/// 명령 하나의 시간 한도
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
/// 펌웨어 Secure Boot 변수(EFI 전역 GUID)
const SECURE_BOOT_VAR: &str =
    "firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c";

/// 수집에 쓰는 뿌리와 명령
#[derive(Debug, Clone)]
pub struct SecurityEnv {
    /// sysfs 뿌리(`/sys`, `ha-it`은 `[test] health_root` 아래 — 검사기의 `NetFs`와 같음)
    pub sys: PathBuf,
    pub sshd: PathBuf,
    pub timedatectl: PathBuf,
    pub systemctl: PathBuf,
}

impl SecurityEnv {
    /// `sshd`·`systemctl`은 잠금 모드 맞추기와 같은 것을 쓴다.
    pub fn new(sys: &Path, lockdown: &LockdownEnv) -> Self {
        Self {
            sys: sys.to_path_buf(),
            sshd: lockdown.sshd.clone(),
            timedatectl: "timedatectl".into(),
            systemctl: lockdown.systemctl.clone(),
        }
    }
}

/// 이 노드의 보안 사실을 모두 읽는다.
pub async fn collect(env: &SecurityEnv) -> NodeSecurity {
    let (ssh_root_login, ssh_password_auth) = sshd_facts(&env.sshd).await;
    NodeSecurity {
        selinux: selinux(&env.sys),
        apparmor: apparmor(&env.sys),
        secure_boot: secure_boot(&env.sys),
        ssh_root_login,
        ssh_password_auth,
        cpu_vulnerable: cpu_vulnerable(&env.sys),
        time_synced: time_synced(&env.timedatectl).await,
        host_firewall: host_firewall(&env.systemctl).await,
        // 커널 무결성 사실(계획 105 §2)은 105-2에서 읽는다.
        tpm: None,
        measured_boot: None,
        ima: None,
        kernel_lockdown: None,
        module_sig_enforce: None,
        attest_ready: None,
    }
}

/// 파일 글(앞뒤 공백 없이). 없으면 `Ok(None)`, 그 밖에 읽지 못하면 Err.
fn read_text(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text.trim().to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// `/sys/fs/selinux/enforce`: 없으면 커널에 SELinux가 없거나 꺼진 것이다.
fn selinux(sys: &Path) -> Option<SelinuxMode> {
    match read_text(&sys.join("fs/selinux/enforce")).ok()?.as_deref() {
        None => Some(SelinuxMode::Disabled),
        Some("1") => Some(SelinuxMode::Enforcing),
        Some("0") => Some(SelinuxMode::Permissive),
        Some(_) => None,
    }
}

/// `/sys/module/apparmor/parameters/enabled`(`Y`·`N`): 없으면 AppArmor가 없다.
fn apparmor(sys: &Path) -> Option<bool> {
    match read_text(&sys.join("module/apparmor/parameters/enabled"))
        .ok()?
        .as_deref()
    {
        None | Some("N") => Some(false),
        Some("Y") => Some(true),
        Some(_) => None,
    }
}

/// EFI 변수 `SecureBoot`의 마지막 바이트(앞 4바이트는 속성). EFI로 부팅하지 않았거나 변수가 없으면 거짓.
fn secure_boot(sys: &Path) -> Option<bool> {
    if !sys.join("firmware/efi").is_dir() {
        return Some(false);
    }
    match std::fs::read(sys.join(SECURE_BOOT_VAR)) {
        Ok(bytes) => bytes.last().map(|b| *b == 1),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

/// `/sys/devices/system/cpu/vulnerabilities/*` 가운데 `Vulnerable`로 시작하는 것(이름 순). 디렉터리가 없으면(옛 커널)
/// 모른다.
fn cpu_vulnerable(sys: &Path) -> Option<Vec<String>> {
    let dir = std::fs::read_dir(sys.join("devices/system/cpu/vulnerabilities")).ok()?;
    let mut names: Vec<String> = dir
        .filter_map(Result::ok)
        .filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t.starts_with("Vulnerable")))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    Some(names)
}

/// 명령의 표준 출력(끝난 상태와 상관없이 — `systemctl is-active`는 꺼진 유닛에 0이 아닌 값으로 끝난다). 부르지 못했거나
/// 시간 안에 끝나지 않았으면 None.
async fn output(bin: &Path, args: &[&str]) -> Option<String> {
    let child = tokio::process::Command::new(bin)
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(COMMAND_TIMEOUT, child).await {
        Ok(Ok(out)) => Some(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(Err(e)) => {
            tracing::debug!(error = %e, bin = %bin.display(), "cannot run");
            None
        }
        Err(_) => None,
    }
}

/// 실행 파일이 있는지: 경로면 그 파일, 이름이면 `PATH`에서 찾는다.
fn installed(bin: &Path) -> bool {
    if bin.components().count() > 1 {
        return bin.is_file();
    }
    bin.to_str()
        .and_then(orbivisor_driver::find_in_path)
        .is_some()
}

/// `sshd -T`의 (root 로그인, 비밀번호 로그인). sshd가 설치되지 않았으면 부르지 않고 둘 다 거짓(원격 로그인이 없다).
async fn sshd_facts(sshd: &Path) -> (Option<bool>, Option<bool>) {
    if !installed(sshd) {
        return (Some(false), Some(false));
    }
    let Some(effective) = output(sshd, &["-T"]).await else {
        return (None, None);
    };
    let mut root = None;
    let mut password = None;
    for line in effective.lines() {
        let mut words = line.split_whitespace();
        match (words.next(), words.next()) {
            (Some("permitrootlogin"), Some(v)) => root = Some(v != "no"),
            (Some("passwordauthentication"), Some(v)) => password = Some(v == "yes"),
            _ => {}
        }
    }
    (root, password)
}

/// `timedatectl show -p NTPSynchronized --value`(`yes`·`no`)
async fn time_synced(timedatectl: &Path) -> Option<bool> {
    let out = output(timedatectl, &["show", "-p", "NTPSynchronized", "--value"]).await?;
    match out.trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

/// `systemctl is-active firewalld nftables`: 하나라도 `active`면 참. 줄이 없으면(부르지 못함) 모른다.
async fn host_firewall(systemctl: &Path) -> Option<bool> {
    let out = output(systemctl, &["is-active", "firewalld", "nftables"]).await?;
    let states: Vec<&str> = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if states.is_empty() {
        return None;
    }
    Some(states.contains(&"active"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Fake {
        _tmp: tempfile::TempDir,
        dir: PathBuf,
        env: SecurityEnv,
    }

    impl Fake {
        /// 빈 sysfs와, 아무것도 없는 명령 자리(설치되지 않음)
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().to_path_buf();
            let sys = dir.join("sys");
            std::fs::create_dir_all(&sys).unwrap();
            let env = SecurityEnv {
                sys,
                sshd: dir.join("bin/sshd"),
                timedatectl: dir.join("bin/timedatectl"),
                systemctl: dir.join("bin/systemctl"),
            };
            Self {
                _tmp: tmp,
                dir,
                env,
            }
        }

        fn sys(&self, path: &str, bytes: &[u8]) {
            let path = self.env.sys.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        /// 가짜 명령: 부른 인자를 `{dir}/log`에 적고 `out`을 찍은 뒤 `code`로 끝난다.
        fn script(&self, path: &Path, out: &str, code: u8) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let log = self.dir.join("log");
            std::fs::write(
                path,
                format!(
                    "#!/bin/sh\necho \"$0 $*\" >> '{}'\nprintf '%s' '{out}'\nexit {code}\n",
                    log.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn log(&self) -> String {
            std::fs::read_to_string(self.dir.join("log")).unwrap_or_default()
        }
    }

    /// Rocky 꼴: SELinux enforcing, Secure Boot, 취약점 하나, sshd(root 로그인 허용·비밀번호 끔), NTP 맞춤, firewalld
    #[tokio::test]
    async fn a_rocky_node_reports_every_fact() {
        let f = Fake::new();
        f.sys("fs/selinux/enforce", b"1");
        f.sys(SECURE_BOOT_VAR, &[0x06, 0, 0, 0, 1]);
        let vulns = "devices/system/cpu/vulnerabilities";
        f.sys(&format!("{vulns}/meltdown"), b"Not affected\n");
        f.sys(&format!("{vulns}/spectre_v2"), b"Mitigation: Retpolines\n");
        f.sys(
            &format!("{vulns}/mds"),
            b"Vulnerable: Clear CPU buffers attempted, no microcode\n",
        );
        f.sys(&format!("{vulns}/l1tf"), b"Vulnerable\n");
        f.script(
            &f.env.sshd,
            "port 22\npermitrootlogin prohibit-password\npasswordauthentication no\n",
            0,
        );
        f.script(&f.env.timedatectl, "yes\n", 0);
        f.script(&f.env.systemctl, "active\ninactive\n", 0);
        let got = collect(&f.env).await;
        assert_eq!(
            got,
            NodeSecurity {
                selinux: Some(SelinuxMode::Enforcing),
                apparmor: Some(false),
                secure_boot: Some(true),
                ssh_root_login: Some(true),
                ssh_password_auth: Some(false),
                cpu_vulnerable: Some(vec!["l1tf".into(), "mds".into()]),
                time_synced: Some(true),
                host_firewall: Some(true),
                tpm: None,
                measured_boot: None,
                ima: None,
                kernel_lockdown: None,
                module_sig_enforce: None,
                attest_ready: None,
            }
        );
        let log = f.log();
        assert!(log.contains("sshd -T"), "{log}");
        assert!(
            log.contains("timedatectl show -p NTPSynchronized --value"),
            "{log}"
        );
        assert!(
            log.contains("systemctl is-active firewalld nftables"),
            "{log}"
        );
    }

    /// Debian 꼴: SELinux 없음·AppArmor 켜짐, EFI 아님, sshd 없음(부르지 않음), NTP 안 맞음, 방화벽 꺼짐(0이 아닌 끝)
    #[tokio::test]
    async fn a_node_without_sshd_does_not_run_it() {
        let f = Fake::new();
        f.sys("module/apparmor/parameters/enabled", b"Y\n");
        f.sys(
            "devices/system/cpu/vulnerabilities/meltdown",
            b"Not affected\n",
        );
        f.script(&f.env.timedatectl, "no\n", 0);
        f.script(&f.env.systemctl, "inactive\ninactive\n", 3);
        let got = collect(&f.env).await;
        assert_eq!(
            got,
            NodeSecurity {
                selinux: Some(SelinuxMode::Disabled),
                apparmor: Some(true),
                secure_boot: Some(false),
                ssh_root_login: Some(false),
                ssh_password_auth: Some(false),
                cpu_vulnerable: Some(vec![]),
                time_synced: Some(false),
                host_firewall: Some(false),
                tpm: None,
                measured_boot: None,
                ima: None,
                kernel_lockdown: None,
                module_sig_enforce: None,
                attest_ready: None,
            }
        );
        assert!(!f.log().contains("sshd"), "{}", f.log());
    }

    /// 읽지 못한 것은 모름: 이상한 값, 실패한 `sshd -T`, 없는 `timedatectl`·`systemctl`, 옛 커널(취약점 디렉터리 없음)
    #[tokio::test]
    async fn unreadable_facts_are_unknown() {
        let f = Fake::new();
        f.sys("fs/selinux/enforce", b"x");
        f.sys("module/apparmor/parameters/enabled", b"?");
        f.sys(SECURE_BOOT_VAR, b"");
        f.script(&f.env.sshd, "", 255);
        let got = collect(&f.env).await;
        assert_eq!(got, NodeSecurity::default());
        // Secure Boot 변수 0, SELinux permissive
        f.sys(SECURE_BOOT_VAR, &[0x06, 0, 0, 0, 0]);
        f.sys("fs/selinux/enforce", b"0\n");
        let got = collect(&f.env).await;
        assert_eq!(got.secure_boot, Some(false));
        assert_eq!(got.selinux, Some(SelinuxMode::Permissive));
    }
}
