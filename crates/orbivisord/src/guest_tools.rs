//! 게스트 도구 ISO 찾기(계획 96 §4.1): `[guest_tools] dir`의 `orbivisor-guest-tools-<판>.iso` 가운데 이 빌드의 판과 같은 것,
//! 없으면 가장 높은 판을 고르고 SHA-256을 셈한다. 노드 상태(`NodeStatus.guest_tools`)와 작업자(도구 CD)가 쓴다.

use std::io::Read;
use std::path::Path;

use orbivisor_reconciler::GuestToolsIso;
use orbivisor_types::guest_tools::NodeGuestTools;
use orbivisor_types::version::{BUILD, compare};
use sha2::{Digest, Sha256};

const PREFIX: &str = "orbivisor-guest-tools-";
const SUFFIX: &str = ".iso";

/// `dir`의 도구 ISO. 디렉터리나 ISO가 없거나 읽지 못하면 None(이 노드는 도구 CD를 달지 못한다).
pub fn find(dir: &Path) -> Option<GuestToolsIso> {
    let mut found: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let version = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?.to_string();
            (!version.is_empty() && e.path().is_file()).then(|| (version, e.path()))
        })
        .collect();
    found.sort_by(|(a, _), (b, _)| compare(a, b).then_with(|| a.cmp(b)));
    let (version, path) = match found.iter().position(|(v, _)| v == BUILD) {
        Some(i) => found.swap_remove(i),
        None => found.pop()?,
    };
    let sha256 = match sha256_file(&path) {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "cannot read the guest tools ISO");
            return None;
        }
    };
    Some(GuestToolsIso {
        path,
        info: NodeGuestTools { version, sha256 },
    })
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_this_builds_version_then_the_highest() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find(dir.path()), None);
        assert_eq!(find(&dir.path().join("missing")), None);
        std::fs::write(dir.path().join("orbivisor-guest-tools-0.0.9.iso"), b"old").unwrap();
        std::fs::write(dir.path().join("orbivisor-guest-tools-0.0.10.iso"), b"new").unwrap();
        std::fs::write(dir.path().join("other.iso"), b"x").unwrap();
        let got = find(dir.path()).unwrap();
        assert_eq!(got.info.version, "0.0.10");
        assert_eq!(
            got.info.sha256,
            "11507a0e2f5e69d5dfa40a62a1bd7b6ee57e6bcd85c67c9b8431b36fff21c437"
        );
        let own = format!("orbivisor-guest-tools-{BUILD}.iso");
        std::fs::write(dir.path().join(&own), b"mine").unwrap();
        let got = find(dir.path()).unwrap();
        assert_eq!(got.info.version, BUILD);
        assert_eq!(got.path, dir.path().join(own));
    }
}
