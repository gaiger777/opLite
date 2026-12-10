//! 파일 풀의 가져오기 폴더(계획 97 설계 §2.1): 운영자가 `<풀 루트>/import/`에 넣은 이미지 파일을 읽고 형식을 알아본다.
//! 노드의 풀 확인(blocking 작업, 시간 제한 안)이 부르고, 가져오기 Task가 원본 경로를 정할 때 [`file_path`]를 쓴다.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use orbivisor_types::node::{IMPORT_DIR, ImportFileFormat, MAX_IMPORT_FILES, PoolImportFile};

/// 형식을 알아보려고 읽는 머리 길이(ISO 9660 기술자 `CD001`이 32769에, UDF `NSR0`이 그 뒤 몇 섹터에 있다)
const HEADER_LEN: usize = 64 * 1024;
/// 파일 이름 상한(바이트)
const MAX_NAME: usize = 255;

/// 풀 루트 아래 가져오기 폴더
pub fn dir_of(root: &Path) -> PathBuf {
    root.join(IMPORT_DIR)
}

/// 가져오기 폴더에 둘 수 있는(목록에 보이는) 파일 이름인가: 비지 않음, 255바이트 이하, `/`·NUL 없음, `.`으로 시작하지 않음,
/// `.part`로 끝나지 않음(복사 중)
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.contains(['/', '\0', '\\'])
        && !name.starts_with('.')
        && !name.ends_with(".part")
}

/// 가져오기 폴더 안 파일 `name`의 경로. 이름이 맞지 않으면 None.
pub fn file_path(root: &Path, name: &str) -> Option<PathBuf> {
    valid_name(name).then(|| dir_of(root).join(name))
}

/// 머리와 이름으로 형식을 알아본다. qcow2·VMDK·ISO(ISO 9660·UDF)는 머리로, 그 밖은 확장자 `.raw`·`.img`면 raw.
pub fn detect(header: &[u8], name: &str) -> ImportFileFormat {
    if header.starts_with(b"QFI\xfb") {
        return ImportFileFormat::Qcow2;
    }
    if header.starts_with(b"KDMV") || header.starts_with(b"# Disk DescriptorFile") {
        return ImportFileFormat::Vmdk;
    }
    // 볼륨 기술자는 32 KiB부터 2 KiB 섹터마다: 식별자는 각 섹터의 1..6
    let descriptor = |id: &[u8]| {
        (16..32).any(|sector| {
            let at = sector * 2048 + 1;
            header.get(at..at + 5) == Some(id)
        })
    };
    if descriptor(b"CD001") || descriptor(b"NSR02") || descriptor(b"NSR03") {
        return ImportFileFormat::Iso;
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".raw") || lower.ends_with(".img") {
        ImportFileFormat::Raw
    } else {
        ImportFileFormat::Unknown
    }
}

/// 가져오기 폴더를 만들고(있으면 그대로, 실패는 무시 — 읽기 전용 풀) 일반 파일을 이름 순으로 최대 [`MAX_IMPORT_FILES`]개
/// 읽는다. 심볼릭 링크·폴더·숨김·복사 중(`.part`)·UTF-8이 아닌 이름은 뺀다. 이름·크기·고친 시각이 `known`과 같은 파일은
/// 머리를 다시 읽지 않는다. 폴더를 읽지 못하면 빈 목록이다.
pub fn scan(root: &Path, known: &[PoolImportFile]) -> Vec<PoolImportFile> {
    let dir = dir_of(root);
    if std::fs::symlink_metadata(&dir).is_err() {
        let _ = std::fs::create_dir(&dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750));
        }
    }
    // 폴더 자체가 링크면 따라가지 않는다(풀 밖을 가리킬 수 있다).
    if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let known: BTreeMap<&str, &PoolImportFile> =
        known.iter().map(|f| (f.name.as_str(), f)).collect();
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| valid_name(n))
        .collect();
    names.sort();
    let mut out = Vec::new();
    for name in names {
        if out.len() == MAX_IMPORT_FILES {
            break;
        }
        let path = dir.join(&name);
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        let size_bytes = meta.len();
        let format = match known.get(name.as_str()) {
            Some(k) if k.size_bytes == size_bytes && k.modified_ms == modified_ms => k.format,
            _ => match read_header(&path) {
                Some(header) => detect(&header, &name),
                None => continue,
            },
        };
        out.push(PoolImportFile {
            name,
            size_bytes,
            modified_ms,
            format,
        });
    }
    out
}

fn read_header(path: &Path) -> Option<Vec<u8>> {
    let file = open_regular(path).ok()?;
    let mut header = Vec::with_capacity(HEADER_LEN);
    file.take(HEADER_LEN as u64).read_to_end(&mut header).ok()?;
    Some(header)
}

/// 링크를 따라가지 않고 연다(일반 파일만). 가져오기 Task도 원본을 이것으로 확인한다.
pub fn open_regular(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iso_header(id: &[u8; 5], sector: usize) -> Vec<u8> {
        let mut h = vec![0u8; HEADER_LEN];
        h[sector * 2048 + 1..sector * 2048 + 6].copy_from_slice(id);
        h
    }

    #[test]
    fn formats_are_detected_from_the_header_then_the_name() {
        assert_eq!(detect(b"QFI\xfb\0\0\0\x03", "a"), ImportFileFormat::Qcow2);
        assert_eq!(detect(b"KDMV\x01", "a.vmdk"), ImportFileFormat::Vmdk);
        assert_eq!(
            detect(b"# Disk DescriptorFile\nversion=1", "d.vmdk"),
            ImportFileFormat::Vmdk
        );
        assert_eq!(
            detect(&iso_header(b"CD001", 16), "x"),
            ImportFileFormat::Iso
        );
        assert_eq!(
            detect(&iso_header(b"NSR02", 18), "x"),
            ImportFileFormat::Iso
        );
        assert_eq!(detect(&[0; 512], "disk.IMG"), ImportFileFormat::Raw);
        assert_eq!(detect(&[0; 512], "disk.raw"), ImportFileFormat::Raw);
        assert_eq!(detect(&[0; 512], "disk.bin"), ImportFileFormat::Unknown);
        // 짧은 파일도 넘치지 않는다
        assert_eq!(detect(b"", "x.iso"), ImportFileFormat::Unknown);
    }

    #[test]
    fn names_are_checked() {
        assert!(valid_name("ubuntu-24.04.qcow2"));
        assert!(valid_name("한글 이미지.iso"));
        for bad in [
            "",
            ".hidden",
            "a/b",
            "a\\b",
            "x.qcow2.part",
            &"n".repeat(256),
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
        assert_eq!(
            file_path(Path::new("/p"), "a.iso"),
            Some(PathBuf::from("/p/import/a.iso"))
        );
        assert_eq!(file_path(Path::new("/p"), "../x"), None);
    }

    #[test]
    fn the_folder_is_made_and_only_regular_files_are_listed() {
        let root = tempfile::tempdir().unwrap();
        assert!(scan(root.path(), &[]).is_empty());
        let dir = dir_of(root.path());
        assert!(dir.is_dir());
        std::fs::write(dir.join("b.qcow2"), b"QFI\xfb rest").unwrap();
        std::fs::write(dir.join("a.img"), vec![0u8; 4096]).unwrap();
        std::fs::write(dir.join("c.qcow2.part"), b"QFI\xfb").unwrap();
        std::fs::write(dir.join(".hidden"), b"x").unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hostname", dir.join("link.raw")).unwrap();
        let files = scan(root.path(), &[]);
        let names: Vec<(&str, ImportFileFormat, u64)> = files
            .iter()
            .map(|f| (f.name.as_str(), f.format, f.size_bytes))
            .collect();
        assert_eq!(
            names,
            [
                ("a.img", ImportFileFormat::Raw, 4096),
                ("b.qcow2", ImportFileFormat::Qcow2, 9)
            ]
        );
        assert!(files.iter().all(|f| f.modified_ms > 0));
        // 이름·크기·시각이 같으면 머리를 다시 읽지 않는다(아는 형식을 쓴다)
        let mut known = files.clone();
        known[1].format = ImportFileFormat::Vmdk;
        assert_eq!(scan(root.path(), &known)[1].format, ImportFileFormat::Vmdk);
        // 링크는 열지 않는다
        #[cfg(unix)]
        assert!(open_regular(&dir.join("link.raw")).is_err());
        assert!(open_regular(&dir.join("b.qcow2")).is_ok());
    }

    #[test]
    fn at_most_the_cap_is_listed() {
        let root = tempfile::tempdir().unwrap();
        let dir = dir_of(root.path());
        std::fs::create_dir(&dir).unwrap();
        for i in 0..MAX_IMPORT_FILES + 5 {
            std::fs::write(dir.join(format!("f{i:04}.img")), b"").unwrap();
        }
        let files = scan(root.path(), &[]);
        assert_eq!(files.len(), MAX_IMPORT_FILES);
        assert_eq!(files[0].name, "f0000.img");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_folder_is_not_followed() {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(elsewhere.path().join("x.img"), b"").unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), dir_of(root.path())).unwrap();
        assert!(scan(root.path(), &[]).is_empty());
    }
}
