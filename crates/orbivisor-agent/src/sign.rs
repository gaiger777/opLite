//! 도구 CD 확인(설계 §9.2): `SHA256SUMS.sig`는 `SHA256SUMS` 바이트 그대로의 Ed25519 서명(64바이트, `openssl pkeyutl -sign
//! -rawin`)이고, 에이전트는 박힌 공개 키로 확인한 뒤 새 바이너리의 체크섬을 그 목록과 맞춘다.

use std::path::Path;

use ed25519_dalek::{Signature, VerifyingKey};

use crate::policy::sha256_hex;

/// 릴리스 공개 키(32바이트 16진). 릴리스 빌드가 `ORBIVISOR_TOOLS_PUBKEY`로 박는다. 없으면 `orbivisor-update`는 거절한다
/// (키 보관은 설계 §10 물음 7).
pub const RELEASE_PUBLIC_KEY_HEX: Option<&str> = option_env!("ORBIVISOR_TOOLS_PUBKEY");

/// SHA256SUMS·서명·바이너리 크기 상한
const MAX_SUMS_BYTES: u64 = 1 << 20;
const MAX_BINARY_BYTES: u64 = 256 << 20;

/// 박힌 릴리스 키
pub fn release_key() -> Option<[u8; 32]> {
    parse_key(RELEASE_PUBLIC_KEY_HEX?)
}

/// 64글자 16진 → 공개 키 바이트
pub fn parse_key(hex: &str) -> Option<[u8; 32]> {
    let hex = hex.trim();
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// `sums`에 대한 `sig`(64바이트)가 `key`로 맞는가
pub fn verify(sums: &[u8], sig: &[u8], key: &[u8; 32]) -> Result<(), String> {
    let key =
        VerifyingKey::from_bytes(key).map_err(|_| "the release key is invalid".to_string())?;
    let sig: [u8; 64] = sig
        .try_into()
        .map_err(|_| "SHA256SUMS.sig is not a 64-byte Ed25519 signature".to_string())?;
    key.verify_strict(sums, &Signature::from_bytes(&sig))
        .map_err(|_| "SHA256SUMS.sig does not match SHA256SUMS".to_string())
}

/// `SHA256SUMS`(`<16진>  <경로>` 또는 `<16진> *<경로>`)에서 `name`의 체크섬
pub fn expected_sha256<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let (hash, rest) = line.split_once(' ')?;
        let path = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('*'))?;
        let path = path.strip_prefix("./").unwrap_or(path);
        (path == name && hash.len() == 64).then_some(hash)
    })
}

/// 확인을 마친 새 판
#[derive(Debug)]
pub struct Update {
    pub binary: Vec<u8>,
    /// CD의 `VERSION` 첫 줄(있으면)
    pub version: Option<String>,
}

/// 도구 CD 디렉터리 `dir`에서 `linux/orbivisor-agent.<arch>`를 서명·체크섬 확인해 읽는다.
pub fn check_update(dir: &Path, arch: &str, key: &[u8; 32]) -> Result<Update, String> {
    let read = |name: &str, max: u64| -> Result<Vec<u8>, String> {
        let path = dir.join(name);
        let len = std::fs::metadata(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?
            .len();
        if len > max {
            return Err(format!("{} is too large", path.display()));
        }
        std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))
    };
    let sums = read("SHA256SUMS", MAX_SUMS_BYTES)?;
    let sig = read("SHA256SUMS.sig", MAX_SUMS_BYTES)?;
    verify(&sums, &sig, key)?;
    let sums = String::from_utf8(sums).map_err(|_| "SHA256SUMS is not UTF-8".to_string())?;
    let name = format!("linux/orbivisor-agent.{arch}");
    let want = expected_sha256(&sums, &name).ok_or_else(|| format!("SHA256SUMS has no {name}"))?;
    let binary = read(&name, MAX_BINARY_BYTES)?;
    if !want.eq_ignore_ascii_case(&sha256_hex(&binary)) {
        return Err(format!("checksum mismatch for {name}"));
    }
    let version = std::fs::read_to_string(dir.join("VERSION"))
        .ok()
        .and_then(|v| v.lines().next().map(|l| crate::proto::cap(l.trim())));
    Ok(Update { binary, version })
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;

    /// 도구 CD의 `sha256sum` 꼴 한 줄
    fn sums_line(data: &[u8], name: &str) -> String {
        format!("{}  {name}\n", sha256_hex(data))
    }

    fn cd(key: &SigningKey, binary: &[u8], listed: &[u8]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("linux")).unwrap();
        std::fs::write(dir.path().join("linux/orbivisor-agent.x86_64"), binary).unwrap();
        std::fs::write(dir.path().join("VERSION"), "0.2.0\nabc123\n").unwrap();
        let sums = format!(
            "{}  README.txt\n{}",
            "0".repeat(64),
            sums_line(listed, "linux/orbivisor-agent.x86_64")
        );
        std::fs::write(dir.path().join("SHA256SUMS"), &sums).unwrap();
        let sig = key.sign(sums.as_bytes());
        std::fs::write(dir.path().join("SHA256SUMS.sig"), sig.to_bytes()).unwrap();
        dir
    }

    #[test]
    fn a_signed_cd_is_accepted() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let dir = cd(&key, b"new agent", b"new agent");
        let pk = key.verifying_key().to_bytes();
        let u = check_update(dir.path(), "x86_64", &pk).unwrap();
        assert_eq!(u.binary, b"new agent");
        assert_eq!(u.version.as_deref(), Some("0.2.0"));
        // 목록에 없는 아키텍처
        let e = check_update(dir.path(), "aarch64", &pk).unwrap_err();
        assert!(e.contains("no linux/orbivisor-agent.aarch64"), "{e}");
    }

    #[test]
    fn a_wrong_key_a_changed_list_or_a_changed_binary_is_refused() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let other = SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes();
        let dir = cd(&key, b"new agent", b"new agent");
        let e = check_update(dir.path(), "x86_64", &other).unwrap_err();
        assert!(e.contains("does not match"), "{e}");

        let pk = key.verifying_key().to_bytes();
        let sums = dir.path().join("SHA256SUMS");
        let mut text = std::fs::read_to_string(&sums).unwrap();
        text.push('\n');
        std::fs::write(&sums, text).unwrap();
        assert!(
            check_update(dir.path(), "x86_64", &pk)
                .unwrap_err()
                .contains("does not match")
        );

        let dir = cd(&key, b"tampered", b"new agent");
        let e = check_update(dir.path(), "x86_64", &pk).unwrap_err();
        assert!(e.contains("checksum mismatch"), "{e}");

        std::fs::write(dir.path().join("SHA256SUMS.sig"), b"short").unwrap();
        assert!(
            check_update(dir.path(), "x86_64", &pk)
                .unwrap_err()
                .contains("64-byte")
        );
    }

    #[test]
    fn keys_and_sum_lines_are_parsed() {
        assert_eq!(parse_key(&"ab".repeat(32)), Some([0xab; 32]));
        assert_eq!(parse_key("abc"), None);
        assert_eq!(parse_key(&"zz".repeat(32)), None);
        let h = "a".repeat(64);
        let sums = format!("{h}  linux/x\n{h} *./linux/y\nshort  linux/z\n");
        assert_eq!(expected_sha256(&sums, "linux/x"), Some(h.as_str()));
        assert_eq!(expected_sha256(&sums, "linux/y"), Some(h.as_str()));
        assert_eq!(expected_sha256(&sums, "linux/z"), None);
    }
}
