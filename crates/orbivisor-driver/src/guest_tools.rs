//! 게스트 도구 ISO에서 Linux 에이전트 파일 읽기(계획 96-8 — 꺼진 디스크에 넣기). 파일마다 ISO의 `SHA256SUMS`와 맞춰 본다.

use std::io::{Read, Seek};

use orbivisor_qemu::iso9660::read_file;
use orbivisor_restore::proto::InjectFile;
use orbivisor_types::vm::Arch;
use sha2::{Digest, Sha256};

/// `SHA256SUMS` 크기 상한
const MAX_SUMS_BYTES: u64 = 1 << 20;

/// `SHA256SUMS` 글에서 `path`의 해시(16진 소문자)
pub fn sum_of(sums: &str, path: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, rest) = line.split_once(' ')?;
        let name = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('*'))?;
        (name.strip_prefix("./").unwrap_or(name) == path).then(|| hash.to_ascii_lowercase())
    })
}

/// 도구 ISO에서 `arch` Linux에 넣을 파일들을 읽는다. 없거나 체크섬이 다르면 까닭이다.
pub fn inject_files<R: Read + Seek>(
    iso: &mut R,
    arch: Arch,
) -> Result<Vec<(InjectFile, Vec<u8>)>, String> {
    let sums = read_file(iso, "SHA256SUMS", MAX_SUMS_BYTES)
        .map_err(|e| format!("cannot read SHA256SUMS: {e}"))?;
    let sums = String::from_utf8_lossy(&sums);
    let agent = format!(
        "linux/orbivisor-agent.{}",
        crate::file_restore::arch_dir(arch)
    );
    [
        (InjectFile::Agent, agent.as_str()),
        (InjectFile::Policy, "linux/policy.toml"),
        (InjectFile::SystemdUnit, "linux/orbivisor-agent.service"),
        (InjectFile::OpenrcScript, "linux/orbivisor-agent.openrc"),
        (InjectFile::SysvScript, "linux/orbivisor-agent.sysv"),
    ]
    .into_iter()
    .map(|(file, path)| {
        let data = read_file(iso, path, file.max_bytes())
            .map_err(|e| format!("cannot read {path}: {e}"))?;
        if sum_of(&sums, path) != Some(hex::encode(Sha256::digest(&data))) {
            return Err(format!("checksum mismatch for {path}"));
        }
        Ok((file, data))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// `packaging/guest-tools/build.sh`와 같은 배치의 작은 ISO(에이전트는 머리만 있는 aarch64 ELF)
    fn iso(gz: &[u8]) -> Cursor<Vec<u8>> {
        let mut iso = Vec::new();
        flate2::read::GzDecoder::new(gz)
            .read_to_end(&mut iso)
            .unwrap();
        Cursor::new(iso)
    }

    #[test]
    fn files_must_match_the_checksums_of_the_iso() {
        let mut good = iso(include_bytes!("../tests/fixtures/guest-tools/linux.iso.gz"));
        let got = inject_files(&mut good, Arch::Aarch64).unwrap();
        assert_eq!(got.len(), 5);
        assert_eq!(got[0].0, InjectFile::Agent);
        assert!(got[0].1.starts_with(b"\x7fELF"));
        assert_eq!(got[1], (InjectFile::Policy, b"deny = []\n".to_vec()));
        let mut bad = iso(include_bytes!(
            "../tests/fixtures/guest-tools/linux-bad-sum.iso.gz"
        ));
        assert_eq!(
            inject_files(&mut bad, Arch::Aarch64).unwrap_err(),
            "checksum mismatch for linux/policy.toml"
        );
    }

    #[test]
    fn sums_are_matched_by_the_whole_path() {
        let sums = "AB  linux/a\ncd *./linux/b\n";
        assert_eq!(sum_of(sums, "linux/a").as_deref(), Some("ab"));
        assert_eq!(sum_of(sums, "linux/b").as_deref(), Some("cd"));
        assert_eq!(sum_of(sums, "a"), None);
    }
}
