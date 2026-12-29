//! 보안 사실 수집(계획 104 §3, Linux): 보안 기준 점검이 보는데 아직 노드 상태에 없는 것을 sysfs와 명령으로 읽는다.
//! 검사 루프(`checks.rs`)가 5분마다 부르고 바뀔 때만 `NodeStatus.security`에 쓴다. 칸마다 읽지 못하면 None(모름)이다.
//!
//! 뿌리와 명령은 [`SecurityEnv`]로 바꿀 수 있다(시험은 가짜 sysfs·procfs 디렉터리와 가짜 `sshd`·`timedatectl`·`systemctl`
//! 셸 스크립트). 커널 무결성 사실(TPM·측정 부팅·IMA·lockdown·모듈 서명, 계획 105 §2)도 여기서 읽는다.

use std::path::{Path, PathBuf};
use std::time::Duration;

use orbivisor_driver::NetFs;
use orbivisor_types::node::{ImaMode, KernelLockdown, NodeSecurity, SelinuxMode, TpmInfo};

use crate::attest::AttestEnv;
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
    /// procfs 뿌리(`cmdline` — IMA 커널 인자)
    pub proc: PathBuf,
    pub sshd: PathBuf,
    pub timedatectl: PathBuf,
    pub systemctl: PathBuf,
    /// TPM quote 만들기(계획 105 §3.2). 있으면 `attest_ready`를 TPM 장치와 tpm2-tools가 있는지로 적는다(AK를 만들어 본
    /// 결과는 검사 루프의 attest 감시가 덮어쓴다). None이면 모른다.
    pub attest: Option<AttestEnv>,
}

impl SecurityEnv {
    /// `sshd`·`systemctl`은 잠금 모드 맞추기와 같은 것을 쓴다.
    pub fn new(net: &NetFs, lockdown: &LockdownEnv, attest: Option<AttestEnv>) -> Self {
        Self {
            sys: net.sys.clone(),
            proc: net.proc.clone(),
            sshd: lockdown.sshd.clone(),
            timedatectl: "timedatectl".into(),
            systemctl: lockdown.systemctl.clone(),
            attest,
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
        tpm: match &env.attest {
            Some(a) if crate::attest::tcp_tpm(a) => Some(TpmInfo {
                present: true,
                version: Some("2.0".to_string()),
            }),
            _ => tpm(&env.sys),
        },
        measured_boot: measured_boot(&env.sys),
        ima: ima(&env.sys, &env.proc),
        kernel_lockdown: kernel_lockdown(&env.sys),
        module_sig_enforce: module_sig_enforce(&env.sys),
        attest_ready: env.attest.as_ref().map(crate::attest::available),
        swap_plaintext: swap_plaintext(&env.sys, &env.proc),
    }
}

/// `/proc/swaps`에 평문으로 디스크에 쓰는 스왑이 하나라도 있는지. 확실한 평문이 없고 모르는 것(스왑 파일)이 있으면 모른다.
fn swap_plaintext(sys: &Path, proc: &Path) -> Option<bool> {
    let text = std::fs::read_to_string(proc.join("swaps")).ok()?;
    let each: Vec<Option<bool>> = text
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let path = Path::new(words.next()?);
            Some(match words.next()? {
                "partition" => {
                    // `/dev/mapper/…`로 적힐 수도 있다.
                    let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
                    let dev = sys.join("class/block").join(real.file_name()?);
                    dev.exists().then(|| !swap_protected(&dev))
                }
                _ => None,
            })
        })
        .collect();
    if each.contains(&Some(true)) {
        Some(true)
    } else if each.contains(&None) {
        None
    } else {
        Some(false)
    }
}

/// 블록 장치(`/sys/class/block/<이름>`)에 쓴 것이 평문으로 디스크에 남지 않는지: zram(내보내는 디스크가 있으면 그것을 본다)이거나 dm-crypt이거나, 아래 장치가 모두 그런 것
fn swap_protected(dev: &Path) -> bool {
    let zram = dev
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with("zram"));
    let crypt = std::fs::read_to_string(dev.join("dm/uuid")).is_ok_and(|u| u.starts_with("CRYPT-"));
    if zram {
        let back = std::fs::read_to_string(dev.join("backing_dev")).unwrap_or_default();
        let back = back.trim();
        return back.is_empty()
            || back == "none"
            || Path::new(back)
                .file_name()
                .is_some_and(|n| swap_protected(&dev.with_file_name(n)));
    }
    if crypt {
        return true;
    }
    let below: Vec<PathBuf> = std::fs::read_dir(dev.join("slaves"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    !below.is_empty() && below.iter().all(|d| swap_protected(d))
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

/// `/sys/class/tpm/tpm0`(없으면 TPM 없음)과 `tpm_version_major`(`2` → 2.0, `1` → 1.2). sysfs 뿌리가 없으면 모른다.
fn tpm(sys: &Path) -> Option<TpmInfo> {
    if !sys.is_dir() {
        return None;
    }
    let dev = sys.join("class/tpm/tpm0");
    if !dev.exists() {
        return Some(TpmInfo {
            present: false,
            version: None,
        });
    }
    let version = match read_text(&dev.join("tpm_version_major"))
        .ok()
        .flatten()
        .as_deref()
    {
        Some("2") => Some("2.0".to_string()),
        Some("1") => Some("1.2".to_string()),
        _ => None,
    };
    Some(TpmInfo {
        present: true,
        version,
    })
}

/// securityfs(`/sys/kernel/security`)가 붙어 있으면 그 경로. 없으면 아래 사실은 모른다.
fn securityfs(sys: &Path) -> Option<PathBuf> {
    let dir = sys.join("kernel/security");
    dir.is_dir().then_some(dir)
}

/// 측정 부팅 이벤트 로그(`tpm0/binary_bios_measurements`)가 비지 않았는지. securityfs 파일은 크기가 0으로 보이므로 한
/// 바이트를 읽어 본다.
fn measured_boot(sys: &Path) -> Option<bool> {
    use std::io::Read;
    let path = securityfs(sys)?.join("tpm0/binary_bios_measurements");
    match std::fs::File::open(path) {
        Ok(mut f) => {
            let mut byte = [0u8; 1];
            f.read(&mut byte).ok().map(|n| n > 0)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

/// IMA 모드(설계 §2): 커널 인자 `ima_appraise=enforce|log|fix|off`가 평가 모드다. 인자가 없으면 평가 정책
/// (`ima_policy=…appraise_tcb…` 또는 읽을 수 있는 `ima/policy`의 `appraise` 줄)이 있을 때 enforce(커널 기본)다. 평가가
/// 없으면 `ima/ascii_runtime_measurements`가 있을 때 측정만이다. `cmdline`을 못 읽으면 모른다.
fn ima(sys: &Path, proc: &Path) -> Option<ImaMode> {
    let dir = securityfs(sys)?.join("ima");
    if !dir.is_dir() {
        return Some(ImaMode::Off);
    }
    let cmdline = read_text(&proc.join("cmdline")).ok()??;
    let arg = |key: &str| {
        cmdline
            .split_whitespace()
            .filter_map(|w| w.strip_prefix(key))
            .next_back()
    };
    let policy = arg("ima_policy=").is_some_and(|p| p.split('|').any(|p| p == "appraise_tcb"))
        || std::fs::read_to_string(dir.join("policy"))
            .is_ok_and(|p| p.lines().any(|l| l.trim_start().starts_with("appraise")));
    let appraise = match arg("ima_appraise=") {
        Some("enforce") => Some(ImaMode::AppraiseEnforce),
        Some("log" | "fix") => Some(ImaMode::AppraiseLog),
        Some(_) => None,
        None => policy.then_some(ImaMode::AppraiseEnforce),
    };
    if appraise.is_some() {
        return appraise;
    }
    Some(if dir.join("ascii_runtime_measurements").exists() {
        ImaMode::Measure
    } else {
        ImaMode::Off
    })
}

/// `/sys/kernel/security/lockdown`(`none [integrity] confidentiality`)의 괄호 값. 파일이 없으면 lockdown LSM이 없다.
fn kernel_lockdown(sys: &Path) -> Option<KernelLockdown> {
    let Some(text) = read_text(&securityfs(sys)?.join("lockdown")).ok()? else {
        return Some(KernelLockdown::None);
    };
    let chosen = text
        .split_whitespace()
        .find_map(|w| w.strip_prefix('[')?.strip_suffix(']'))?;
    match chosen {
        "none" => Some(KernelLockdown::None),
        "integrity" => Some(KernelLockdown::Integrity),
        "confidentiality" => Some(KernelLockdown::Confidentiality),
        _ => None,
    }
}

/// `/sys/module/module/parameters/sig_enforce`가 `Y`. 없으면(모듈 서명이 없는 커널) 강제하지 않는다.
fn module_sig_enforce(sys: &Path) -> Option<bool> {
    if !sys.is_dir() {
        return None;
    }
    match read_text(&sys.join("module/module/parameters/sig_enforce"))
        .ok()?
        .as_deref()
    {
        None | Some("N") => Some(false),
        Some("Y") => Some(true),
        Some(_) => None,
    }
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
pub(crate) fn installed(bin: &Path) -> bool {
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
            let proc = dir.join("proc");
            std::fs::create_dir_all(&proc).unwrap();
            let env = SecurityEnv {
                sys,
                proc,
                sshd: dir.join("bin/sshd"),
                timedatectl: dir.join("bin/timedatectl"),
                systemctl: dir.join("bin/systemctl"),
                attest: None,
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

        fn cmdline(&self, line: &str) {
            std::fs::write(self.env.proc.join("cmdline"), format!("{line}\n")).unwrap();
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
        // 커널 무결성(계획 105): TPM 2.0, 측정 부팅 로그, IMA 측정만, lockdown integrity, 모듈 서명 강제
        f.sys("class/tpm/tpm0/tpm_version_major", b"2\n");
        f.sys(
            "kernel/security/tpm0/binary_bios_measurements",
            &[3, 0, 0, 0],
        );
        f.sys(
            "kernel/security/ima/ascii_runtime_measurements",
            b"10 ...\n",
        );
        f.sys(
            "kernel/security/lockdown",
            b"none [integrity] confidentiality\n",
        );
        f.sys("module/module/parameters/sig_enforce", b"Y\n");
        f.cmdline("BOOT_IMAGE=/vmlinuz root=/dev/mapper/rl-root ro");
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
                tpm: Some(TpmInfo {
                    present: true,
                    version: Some("2.0".into()),
                }),
                measured_boot: Some(true),
                ima: Some(ImaMode::Measure),
                kernel_lockdown: Some(KernelLockdown::Integrity),
                module_sig_enforce: Some(true),
                attest_ready: None,
                swap_plaintext: None,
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
                // TPM·모듈 서명 없음, securityfs가 붙지 않아 나머지는 모름
                tpm: Some(TpmInfo {
                    present: false,
                    version: None,
                }),
                measured_boot: None,
                ima: None,
                kernel_lockdown: None,
                module_sig_enforce: Some(false),
                attest_ready: None,
                swap_plaintext: None,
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
        f.sys("module/module/parameters/sig_enforce", b"?");
        f.sys("class/tpm/tpm0/tpm_version_major", b"3");
        f.sys("kernel/security/lockdown", b"none integrity");
        f.sys("kernel/security/ima/policy", b"");
        // `cmdline`이 없음 → IMA 모름
        let got = collect(&f.env).await;
        assert_eq!(
            got,
            NodeSecurity {
                tpm: Some(TpmInfo {
                    present: true,
                    version: None,
                }),
                measured_boot: Some(false),
                ..NodeSecurity::default()
            }
        );
        // sysfs 뿌리가 없으면 커널 사실은 모두 모른다.
        let mut env = f.env.clone();
        env.sys = f.dir.join("none");
        let got = collect(&env).await;
        assert_eq!((got.tpm, got.module_sig_enforce), (None, None));
        // Secure Boot 변수 0, SELinux permissive
        f.sys(SECURE_BOOT_VAR, &[0x06, 0, 0, 0, 0]);
        f.sys("fs/selinux/enforce", b"0\n");
        let got = collect(&f.env).await;
        assert_eq!(got.secure_boot, Some(false));
        assert_eq!(got.selinux, Some(SelinuxMode::Permissive));
    }

    /// 스왑(계획 188 §6): 없음·zram·dm-crypt(위에 LVM이 있어도)는 괜찮고, 보통 디스크는 평문, 스왑 파일은 모름
    #[test]
    fn plaintext_swap_is_found() {
        let f = Fake::new();
        let swaps = |lines: &str| {
            let head = "Filename\tType\tSize\tUsed\tPriority\n";
            std::fs::write(f.env.proc.join("swaps"), format!("{head}{lines}")).unwrap();
            swap_plaintext(&f.env.sys, &f.env.proc)
        };
        f.sys("class/block/zram0/size", b"1");
        f.sys("class/block/dm-90/dm/uuid", b"CRYPT-LUKS2-aa-x\n");
        f.sys("class/block/dm-91/dm/uuid", b"LVM-bb\n");
        f.sys(
            "class/block/dm-91/slaves/dm-90/dm/uuid",
            b"CRYPT-LUKS2-aa-x\n",
        );
        f.sys("class/block/dm-92/dm/uuid", b"LVM-cc\n");
        f.sys("class/block/dm-92/slaves/sda3/size", b"1");
        assert_eq!(swaps(""), Some(false));
        assert_eq!(swaps("/dev/zram0 partition 9 0 100\n"), Some(false));
        // 내보내는 디스크가 있는 zram은 그 디스크를 본다.
        f.sys("class/block/zram1/backing_dev", b"/dev/dm-90\n");
        assert_eq!(swaps("/dev/zram1 partition 9 0 100\n"), Some(false));
        f.sys("class/block/zram1/backing_dev", b"/dev/dm-92\n");
        assert_eq!(swaps("/dev/zram1 partition 9 0 100\n"), Some(true));
        assert_eq!(swaps("/dev/dm-90 partition 9 0 -2\n"), Some(false));
        assert_eq!(swaps("/dev/dm-91 partition 9 0 -2\n"), Some(false));
        assert_eq!(swaps("/dev/dm-92 partition 9 0 -2\n"), Some(true));
        assert_eq!(swaps("/swapfile file 9 0 -2\n"), None);
        assert_eq!(
            swaps("/swapfile file 9 0 -2\n/dev/dm-92 partition 9 0 -3\n"),
            Some(true)
        );
    }

    /// IMA 모드 표(설계 §2): `ima_appraise` 인자가 앞서고, 없으면 평가 정책이 있을 때 enforce, 없으면 측정 목록이 있을 때
    /// 측정만. IMA 디렉터리가 없으면 off, securityfs가 없으면 모름.
    #[test]
    fn ima_modes() {
        let f = Fake::new();
        let ima = || ima(&f.env.sys, &f.env.proc);
        assert_eq!(ima(), None);
        f.sys(
            "kernel/security/lockdown",
            b"[none] integrity confidentiality",
        );
        assert_eq!(kernel_lockdown(&f.env.sys), Some(KernelLockdown::None));
        assert_eq!(ima(), Some(ImaMode::Off));
        f.sys("kernel/security/ima/policy", b"");
        assert_eq!(ima(), None, "no cmdline");
        for (line, want) in [
            ("ro quiet", ImaMode::Off),
            ("ro ima_appraise=enforce", ImaMode::AppraiseEnforce),
            ("ro ima_appraise=log", ImaMode::AppraiseLog),
            ("ro ima_appraise=fix", ImaMode::AppraiseLog),
            ("ro ima_appraise=off ima_policy=appraise_tcb", ImaMode::Off),
            ("ro ima_policy=tcb|appraise_tcb", ImaMode::AppraiseEnforce),
            ("ro ima_policy=tcb", ImaMode::Off),
        ] {
            f.cmdline(line);
            assert_eq!(ima(), Some(want), "{line}");
        }
        f.sys("kernel/security/ima/ascii_runtime_measurements", b"10 ...");
        f.cmdline("ro ima_policy=tcb");
        assert_eq!(ima(), Some(ImaMode::Measure));
        f.sys(
            "kernel/security/ima/policy",
            b"measure func=BPRM_CHECK\nappraise func=MODULE_CHECK appraise_type=imasig\n",
        );
        assert_eq!(ima(), Some(ImaMode::AppraiseEnforce));
        f.cmdline("ro ima_appraise=log");
        assert_eq!(ima(), Some(ImaMode::AppraiseLog));
    }

    /// TPM 판(1 → 1.2), 빈 측정 부팅 로그, lockdown confidentiality
    #[test]
    fn tpm_and_boot_facts() {
        let f = Fake::new();
        f.sys("class/tpm/tpm0/tpm_version_major", b"1");
        assert_eq!(tpm(&f.env.sys).unwrap().version.as_deref(), Some("1.2"));
        f.sys("kernel/security/tpm0/binary_bios_measurements", b"");
        assert_eq!(measured_boot(&f.env.sys), Some(false));
        f.sys(
            "kernel/security/lockdown",
            b"none integrity [confidentiality]\n",
        );
        assert_eq!(
            kernel_lockdown(&f.env.sys),
            Some(KernelLockdown::Confidentiality)
        );
        f.sys("module/module/parameters/sig_enforce", b"N");
        assert_eq!(module_sig_enforce(&f.env.sys), Some(false));
    }

    /// `attest_ready`: attest 길이 있으면 장치 TCTI의 장치와 tpm2-tools가 있는지
    #[tokio::test]
    async fn attest_ready_follows_the_device_and_tools() {
        let f = Fake::new();
        let mut env = f.env.clone();
        env.attest = Some(AttestEnv {
            tcti: format!("device:{}", f.dir.join("tpmrm0").display()),
            tools: Some(f.dir.join("tools")),
            work: f.dir.join("work"),
        });
        assert_eq!(collect(&env).await.attest_ready, Some(false));
        std::fs::write(f.dir.join("tpmrm0"), "").unwrap();
        for tool in [
            "tpm2_readpublic",
            "tpm2_createek",
            "tpm2_createak",
            "tpm2_evictcontrol",
            "tpm2_quote",
            "tpm2_flushcontext",
            "tpm2_nvread",
            "tpm2_startauthsession",
            "tpm2_policysecret",
            "tpm2_activatecredential",
        ] {
            f.script(&f.dir.join("tools").join(tool), "", 0);
        }
        assert_eq!(collect(&env).await.attest_ready, Some(true));
    }

    /// 장치가 아닌 TCTI(`swtpm:`)는 sysfs에 보이지 않는 TPM 2.0이다 — 실험실 swtpm 노드가 `unavailable`이 되지 않게
    #[tokio::test]
    async fn a_tcp_tpm_counts_as_tpm2() {
        let f = Fake::new();
        let mut env = f.env.clone();
        assert_eq!(collect(&env).await.tpm.map(|t| t.present), Some(false));
        env.attest = Some(AttestEnv {
            tcti: "swtpm:host=127.0.0.1,port=2321".into(),
            tools: Some(f.dir.join("tools")),
            work: f.dir.join("work"),
        });
        assert_eq!(
            collect(&env).await.tpm,
            Some(TpmInfo {
                present: true,
                version: Some("2.0".into())
            })
        );
    }
}
