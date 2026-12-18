//! 정책 파일(설계 §5.4, `/etc/orbivisor-agent/policy.toml`, Windows `%ProgramData%\Orbivisor\policy.toml`). 게스트 주인이 정한다. 파일이 없으면 도구 ISO에 든 기본 정책과
//! 같은 값을 쓴다. 읽을 수 없는 정책이면 에이전트가 뜨지 않는다(오타 하나로 막아 둔 명령이 풀리지 않게).

use std::path::{Component, Path};

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// 기본 정책(도구 ISO의 `linux/policy.toml`과 같은 파일 — FreeBSD도 이것을 깐다)
#[cfg(unix)]
pub const DEFAULT_POLICY: &str = include_str!("../../../packaging/guest-tools/linux/policy.toml");
/// Windows 기본 정책(MSI가 없을 때만 까는 `windows/policy.toml`)
#[cfg(windows)]
pub const DEFAULT_POLICY: &str = include_str!("../../../packaging/guest-tools/windows/policy.toml");

/// 정책이 막지 않는 규약 명령(막으면 호스트가 에이전트를 찾지도 못한다)
const ALWAYS_ALLOWED: &[&str] = &[
    "guest-sync-delimited",
    "guest-sync",
    "guest-ping",
    "guest-info",
    "orbivisor-hello",
];

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    /// 거절할 명령
    #[serde(default)]
    pub deny: Vec<String>,
    /// `guest-exec`로 돌려도 되는 프로그램(절대 경로, 정확히 같아야 함). 비면 아무것도 돌리지 않는다.
    #[serde(default)]
    pub allow_exec: Vec<String>,
    /// `guest-file-open`으로 열어도 되는 경로 앞부분(경로 성분 단위). 비면 모두.
    #[serde(default)]
    pub allow_file_paths: Vec<String>,
    /// 핫플러그로 들어온 vCPU·메모리를 켠다(Linux, 계획 129 — [`crate::online`]). 없으면 켬. Windows·FreeBSD는 쓰지 않는다.
    #[serde(default = "yes")]
    pub auto_online: bool,
}

fn yes() -> bool {
    true
}

impl Policy {
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| format!("invalid policy: {e}"))
    }

    /// 정책 파일을 읽어 정책과 그 지문(내용의 SHA-256 16진)을 돌려준다. 파일이 없으면 기본 정책이다.
    pub fn load(path: &Path) -> Result<(Self, String), String> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => DEFAULT_POLICY.to_string(),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let policy = Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok((policy, sha256_hex(text.as_bytes())))
    }

    /// 정책이 이 명령을 막는가
    pub fn denies(&self, cmd: &str) -> bool {
        !ALWAYS_ALLOWED.contains(&cmd) && self.deny.iter().any(|d| d == cmd)
    }

    pub fn allows_exec(&self, path: &str) -> bool {
        self.allow_exec.iter().any(|p| p == path)
    }

    /// 절대 경로이고 `..`이 없으며 허용 앞부분 안에 있는가(목록이 비면 절대 경로면 모두)
    pub fn allows_file(&self, path: &str) -> bool {
        let p = Path::new(path);
        if !p.is_absolute() || p.components().any(|c| c == Component::ParentDir) {
            return false;
        }
        self.allow_file_paths.is_empty() || self.allow_file_paths.iter().any(|a| p.starts_with(a))
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_default_policy_opens_only_what_file_restore_uses() {
        let p = Policy::parse(DEFAULT_POLICY).unwrap();
        assert!(p.deny.is_empty());
        assert!(p.auto_online);
        assert!(p.allows_exec("/bin/mkdir") && p.allows_exec("/usr/bin/mv"));
        assert!(!p.allows_exec("/bin/sh") && !p.allows_exec("mkdir"));
        assert!(p.allows_file("/home/u/restored.txt"));
        assert!(!p.allows_file("relative/x") && !p.allows_file("/tmp/../etc/shadow"));
    }

    /// 호스트의 Windows 파일 복원은 `powershell.exe -EncodedCommand`를 보낸다(orbivisor-types `guest_mkdir_command`).
    #[cfg(windows)]
    #[test]
    fn the_windows_default_policy_opens_powershell_for_file_restore() {
        let p = Policy::parse(DEFAULT_POLICY).unwrap();
        assert!(p.deny.is_empty());
        assert!(p.allows_exec("powershell.exe"));
        assert!(!p.allows_exec("cmd.exe"));
        assert!(p.allows_file(r"C:\Users\u\restored.txt"));
        assert!(!p.allows_file(r"relative\x") && !p.allows_file(r"C:\tmp\..\Windows\x"));
        let p = Policy::parse("allow_file_paths = ['D:\\restore']").unwrap();
        assert!(p.allows_file(r"D:\restore\a\b") && !p.allows_file(r"D:\restore2\x"));
    }

    #[cfg(unix)]
    #[test]
    fn deny_and_path_prefixes() {
        let p = Policy::parse(
            r#"
deny = ["guest-set-user-password", "guest-ping"]
allow_file_paths = ["/srv/restore"]
"#,
        )
        .unwrap();
        assert!(p.denies("guest-set-user-password"));
        assert!(!p.denies("guest-ping"), "protocol commands stay open");
        assert!(!p.denies("guest-exec"));
        assert!(p.allow_exec.is_empty() && !p.allows_exec("/bin/mkdir"));
        assert!(p.auto_online, "on unless the file turns it off");
        assert!(!Policy::parse("auto_online = false").unwrap().auto_online);
        assert!(Policy::parse("auto_online = \"no\"").is_err());
        assert!(p.allows_file("/srv/restore/a/b"));
        assert!(p.allows_file("/srv/restore"));
        assert!(
            !p.allows_file("/srv/restore2/x"),
            "component prefix, not string prefix"
        );
        assert!(!p.allows_file("/srv/restore/../../etc/passwd"));
    }

    #[test]
    fn a_bad_policy_is_an_error_and_a_missing_one_is_the_default() {
        assert!(Policy::parse("deny = \"x\"").is_err());
        assert!(Policy::parse("allow_everything = true").is_err());
        let dir = tempfile::tempdir().unwrap();
        let (p, sha) = Policy::load(&dir.path().join("none.toml")).unwrap();
        assert_eq!(p, Policy::parse(DEFAULT_POLICY).unwrap());
        assert_eq!(sha, sha256_hex(DEFAULT_POLICY.as_bytes()));
        assert_eq!(sha.len(), 64);
        let path = dir.path().join("p.toml");
        std::fs::write(&path, "deny = [").unwrap();
        assert!(Policy::load(&path).unwrap_err().contains("p.toml"));
    }
}
