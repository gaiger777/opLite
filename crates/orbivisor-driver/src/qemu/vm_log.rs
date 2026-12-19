//! VM 로그 파일(계획 138-2): VM 상태 디렉터리(`{state_dir}/vm/{id}/` — QEMU가 끝나도 남는다)의 `qemu.log`(QEMU 오류 출력)와
//! `serial.log`(virt PL011 직렬 콘솔 기록), 그 지난 실행 `.1`. 켤 때 돌리고, 직렬 기록은 주기적으로 끝만 남기고, 끝을 읽는다.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use orbivisor_types::vm_log::{MAX_TAIL_BYTES, VmLogKind, VmLogTail};

/// 직렬 기록이 이보다 크면 줄인다.
pub(crate) const SERIAL_MAX: u64 = 4 << 20;
/// 줄일 때 남기는 끝 크기
pub(crate) const SERIAL_KEEP: u64 = 2 << 20;
/// 직렬 기록 크기를 보는 간격
pub(crate) const TRIM_EVERY: Duration = Duration::from_secs(30);

/// `dir/name`이 있으면 `dir/name.1`로 옮긴다(앞 `.1`은 덮인다). 없으면 아무것도 하지 않는다.
pub(crate) fn rotate(dir: &Path, name: &str) -> std::io::Result<()> {
    match std::fs::rename(dir.join(name), dir.join(format!("{name}.1"))) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// 새 로그 파일을 0600·덧붙여 쓰기로 만든다(있으면 비운다). fd는 `O_CLOEXEC`(std 기본)라 넘길 자식에서만 푼다.
pub(crate) fn create(path: &Path) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    file.set_len(0)?;
    // 앞에서 다른 권한으로 만들어진 파일이었을 수 있다.
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(file)
}

/// `path`가 `max`보다 크면 끝 `keep` 바이트만 남긴다(끝을 읽고 → 비우고 → 덧붙여 씀). QEMU는 덧붙여 쓰므로 그 뒤의 글은
/// 새 끝에 붙는다. 읽기와 비우기 사이에 쓴 몇 바이트는 잃을 수 있다. 줄였으면 true.
pub(crate) fn trim(path: &Path, max: u64, keep: u64) -> std::io::Result<bool> {
    let mut file = match OpenOptions::new().read(true).append(true).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let len = file.metadata()?.len();
    if len <= max {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(len - keep))?;
    let mut tail = Vec::with_capacity(keep as usize);
    (&mut file).take(keep).read_to_end(&mut tail)?;
    file.set_len(0)?;
    file.write_all(&tail)?;
    Ok(true)
}

/// `state_dir/vm/*/serial.log`마다 [`trim`]한다. 실패는 기록만 한다.
pub(crate) fn trim_all(vm_state: &Path) {
    let Ok(entries) = std::fs::read_dir(vm_state) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path().join(VmLogKind::Serial.file_name());
        if let Err(e) = trim(&path, SERIAL_MAX, SERIAL_KEEP) {
            tracing::warn!(path = %path.display(), error = %e, "cannot trim the serial console log");
        }
    }
}

/// `path`의 끝 `tail_bytes`(많아야 [`MAX_TAIL_BYTES`])를 읽는다. 앞을 잘랐으면 첫 줄 조각은 뺀다. 없으면 `exists: false`.
pub(crate) fn read_tail(path: &Path, tail_bytes: u64) -> std::io::Result<VmLogTail> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(VmLogTail::default()),
        Err(e) => return Err(e),
    };
    let size = file.metadata()?.len();
    let want = tail_bytes.min(MAX_TAIL_BYTES);
    let truncated = size > want;
    if truncated {
        file.seek(SeekFrom::Start(size - want))?;
    }
    let mut buf = Vec::with_capacity(want.min(size) as usize);
    file.take(want).read_to_end(&mut buf)?;
    if truncated {
        let cut = buf
            .iter()
            .position(|b| *b == b'\n')
            .map_or(buf.len(), |i| i + 1);
        buf.drain(..cut);
    }
    Ok(VmLogTail {
        exists: true,
        text: String::from_utf8_lossy(&buf).into_owned(),
        size,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn rotate_keeps_one_previous_run() {
        let dir = tempfile::tempdir().unwrap();
        // 없으면 아무것도 하지 않는다.
        rotate(dir.path(), "qemu.log").unwrap();
        assert!(!dir.path().join("qemu.log.1").exists());
        std::fs::write(dir.path().join("qemu.log"), "first").unwrap();
        rotate(dir.path(), "qemu.log").unwrap();
        std::fs::write(dir.path().join("qemu.log"), "second").unwrap();
        rotate(dir.path(), "qemu.log").unwrap();
        assert!(!dir.path().join("qemu.log").exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("qemu.log.1")).unwrap(),
            "second"
        );
    }

    #[test]
    fn create_makes_an_empty_private_append_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("serial.log");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut f = create(&path).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        f.write_all(b"a").unwrap();
        // 다른 쪽이 비워도 덧붙여 쓰기는 끝에 쓴다(구멍 없음).
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(0)
            .unwrap();
        f.write_all(b"b").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"b");
    }

    #[test]
    fn trim_keeps_the_tail_only_above_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("serial.log");
        assert!(!trim(&path, 10, 4).unwrap());
        std::fs::write(&path, b"0123456789").unwrap();
        assert!(!trim(&path, 10, 4).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"0123456789");
        let mut writer = create(&path).unwrap();
        writer.write_all(b"0123456789ab").unwrap();
        assert!(trim(&path, 10, 4).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"89ab");
        // QEMU(덧붙여 쓰는 fd)는 새 끝에 이어 쓴다.
        writer.write_all(b"cd").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"89abcd");
    }

    #[test]
    fn trim_all_walks_vm_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let vm = dir.path().join("0193a6f2-7c4e-7d1a-9b3e-2f4c5d6e7f80");
        std::fs::create_dir(&vm).unwrap();
        let big = vec![b'x'; (SERIAL_MAX + 1) as usize];
        std::fs::write(vm.join("serial.log"), &big).unwrap();
        std::fs::write(vm.join("qemu.log"), &big).unwrap();
        trim_all(dir.path());
        assert_eq!(
            std::fs::metadata(vm.join("serial.log")).unwrap().len(),
            SERIAL_KEEP
        );
        // QEMU 로그는 켤 때마다 새로 쓰므로 줄이지 않는다.
        assert_eq!(
            std::fs::metadata(vm.join("qemu.log")).unwrap().len(),
            SERIAL_MAX + 1
        );
    }

    #[test]
    fn read_tail_drops_the_partial_first_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("qemu.log");
        assert_eq!(read_tail(&path, 10).unwrap(), VmLogTail::default());
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        let all = read_tail(&path, 100).unwrap();
        assert_eq!(
            all,
            VmLogTail {
                exists: true,
                text: "one\ntwo\nthree\n".into(),
                size: 14,
                truncated: false
            }
        );
        let tail = read_tail(&path, 8).unwrap();
        assert_eq!(tail.text, "three\n");
        assert!(tail.truncated);
        assert_eq!(tail.size, 14);
        // UTF-8이 아닌 바이트도 읽는다.
        std::fs::write(&path, b"a\xffb\n").unwrap();
        assert_eq!(read_tail(&path, 100).unwrap().text, "a\u{fffd}b\n");
    }
}
