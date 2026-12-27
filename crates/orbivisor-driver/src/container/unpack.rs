//! 이미지 묶음(tar)을 새 루트에 푼다(고치기는 [`orbivisor_restore::personalise`]). 권한 없는 이름공간 안에서 그 루트로 `chroot`한 도우미가 부른다
//! ([`super::build`]). 여기의 검사는 그 안쪽의 한 겹이다.

use std::io::{self, Read};
use std::path::{Component, Path};

use tar::EntryType;

/// 묶음 하나의 파일 수 상한
pub(super) const MAX_FILES: u64 = 2_000_000;

/// `archive`를 `root` 아래에 푼다. `own`이면 주인과 확장 속성도 되살린다.
pub(super) fn unpack(archive: impl Read, root: &Path, limit: u64, own: bool) -> io::Result<()> {
    let mut archive = tar::Archive::new(archive);
    archive.set_preserve_permissions(true);
    archive.set_preserve_ownerships(own);
    archive.set_unpack_xattrs(own);
    for (n, entry) in archive.entries()?.enumerate() {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let bad = |why: &str| Err(refused(format!("{why}: {:?}", path.display().to_string())));
        if n as u64 >= limit {
            return bad("the image has too many files");
        }
        if !stays_inside(&path) {
            return bad("the image has a file outside its root");
        }
        // 컨테이너는 자기 `/dev`를 따로 받는다.
        let mut parts = path.components().filter(|c| *c != Component::CurDir);
        if parts.next() == Some(Component::Normal("dev".as_ref())) && parts.next().is_some() {
            continue;
        }
        match entry.header().entry_type() {
            EntryType::Regular
            | EntryType::Continuous
            | EntryType::GNUSparse
            | EntryType::Directory
            | EntryType::Symlink => {}
            EntryType::Link => {
                if !entry.link_name()?.is_some_and(|l| stays_inside(&l)) {
                    return bad("the image links to a file outside its root");
                }
            }
            _ => return bad("the image has a device or another special file"),
        }
        if !entry.unpack_in(root)? {
            return bad("the image has a file outside its root");
        }
    }
    Ok(())
}

fn stays_inside(path: &Path) -> bool {
    path.components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn refused(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.into())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::MetadataExt;

    use tar::{Builder, Header};

    use super::*;

    /// (이름, 종류, 내용이나 링크 대상)
    fn archive(entries: &[Item]) -> Vec<u8> {
        let mut tar = Builder::new(Vec::new());
        for (name, kind, text) in entries {
            let mut h = Header::new_gnu();
            h.set_entry_type(*kind);
            h.set_mode(0o755);
            // 라이브러리가 막는 이름도 그대로 적는다.
            h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            let link = matches!(kind, EntryType::Symlink | EntryType::Link);
            if link {
                h.as_old_mut().linkname[..text.len()].copy_from_slice(text.as_bytes());
            }
            let body = if link { "" } else { text };
            h.set_size(body.len() as u64);
            h.set_cksum();
            tar.append(&h, body.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap()
    }

    type Item<'a> = (&'a str, EntryType, &'a str);

    const FILE: EntryType = EntryType::Regular;
    const LINK: EntryType = EntryType::Symlink;

    fn try_unpack(root: &Path, entries: &[Item], limit: u64) -> io::Result<()> {
        unpack(archive(entries).as_slice(), root, limit, false)
    }

    #[test]
    fn bad_archives_are_refused_and_write_nothing_outside() {
        let hard = EntryType::Link;
        let cases: &[(&str, &[Item])] = &[
            ("up", &[("../out", FILE, "x")]),
            ("up inside", &[("a/../../out", FILE, "x")]),
            ("absolute", &[("/out", FILE, "x")]),
            (
                "through a link",
                &[("d", LINK, "OUTSIDE"), ("d/out", FILE, "x")],
            ),
            (
                "through a relative link",
                &[("d", LINK, ".."), ("d/out", FILE, "x")],
            ),
            ("hard link", &[("h", hard, "../secret"), ("h", FILE, "x")]),
            ("absolute hard link", &[("h", hard, "/etc/passwd")]),
            ("char device", &[("etc/mem", EntryType::Char, "")]),
            ("block device", &[("disk", EntryType::Block, "")]),
            ("fifo", &[("pipe", EntryType::Fifo, "")]),
        ];
        for (what, entries) in cases {
            let dir = tempfile::tempdir().unwrap();
            let outside = dir.path().canonicalize().unwrap();
            let root = outside.join("root");
            fs::create_dir(&root).unwrap();
            fs::write(outside.join("secret"), "keep").unwrap();
            let entries: Vec<_> = entries
                .iter()
                .map(|&(n, k, t)| (n, k, t.replace("OUTSIDE", outside.to_str().unwrap())))
                .collect();
            let entries: Vec<_> = entries
                .iter()
                .map(|(n, k, t)| (*n, *k, t.as_str()))
                .collect();
            let result = try_unpack(&root, &entries, 100);
            assert!(result.is_err(), "{what} was accepted");
            let mut left: Vec<_> = fs::read_dir(&outside)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            left.sort();
            assert_eq!(left, ["root", "secret"], "{what}");
            assert_eq!(fs::read_to_string(outside.join("secret")).unwrap(), "keep");
        }
    }

    #[test]
    fn too_many_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let files = [("a", FILE, ""), ("b", FILE, ""), ("c", FILE, "")];
        assert!(try_unpack(dir.path(), &files, 3).is_ok());
        let e = try_unpack(dir.path(), &files, 2).unwrap_err();
        assert!(e.to_string().contains("too many files"), "{e}");
    }

    /// 배포판의 묶음에는 `/dev`의 장치 파일이 들어 있다. 컨테이너는 자기 `/dev`를 따로 받는다.
    #[test]
    fn a_system_archive_is_unpacked_without_its_devices() {
        let dir = tempfile::tempdir().unwrap();
        let entries = [
            ("./", EntryType::Directory, ""),
            ("dev/", EntryType::Directory, ""),
            ("dev/null", EntryType::Char, ""),
            ("usr/bin/", EntryType::Directory, ""),
            ("bin", LINK, "usr/bin"),
            ("usr/bin/sh", FILE, "shell"),
            ("usr/bin/bash", EntryType::Link, "usr/bin/sh"),
            ("etc/localtime", LINK, "/usr/share/zoneinfo/UTC"),
        ];
        try_unpack(dir.path(), &entries, 100).unwrap();
        assert!(dir.path().join("dev").is_dir() && !dir.path().join("dev/null").exists());
        assert_eq!(
            fs::read_to_string(dir.path().join("bin/bash")).unwrap(),
            "shell"
        );
        assert_eq!(
            fs::metadata(dir.path().join("bin/sh")).unwrap().mode() & 0o777,
            0o755
        );
        let time = fs::read_link(dir.path().join("etc/localtime")).unwrap();
        assert_eq!(time, Path::new("/usr/share/zoneinfo/UTC"));
    }
}
