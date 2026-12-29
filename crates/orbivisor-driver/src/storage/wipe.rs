//! 지우기 전에 볼륨 내용 지우기(계획 127-5). 풀의 `wipe_on_delete`에 따라 `zero`는 내용을 0으로 덮어쓰고(파일은 쓰인
//! 부분만 — 구멍에는 지울 것이 없고 덮으면 공간만 든다), `discard`는 저장소에 블록을 돌려준다(블록 장치 `blkdiscard`, 파일
//! `fallocate(PUNCH_HOLE)`). 암호화 볼륨(계획 103)은 방법과 상관없이 LUKS 머리 구역을 먼저 0으로 덮는다 — 감싼 DEK가 볼륨
//! 기록과 함께 Raft에서 사라지면 남은 암호문은 풀 수 없다(암호 지우기).

use std::fs::File;
use std::io;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use orbivisor_types::storage::WipeMode;

use super::path_str;
use crate::error::DriverError;

/// 지우기 진행 알림(한 바이트 수, 전체 바이트 수)
pub type WipeProgress = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// 볼륨 하나를 지우는 요청([`Storage::wipe_volume`](super::Storage::wipe_volume))
#[derive(Clone)]
pub struct Wipe {
    pub mode: WipeMode,
    /// 암호화 볼륨이면 LUKS 머리 구역을 0으로 덮는다.
    pub encrypted: bool,
    pub progress: WipeProgress,
}

impl std::fmt::Debug for Wipe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wipe")
            .field("mode", &self.mode)
            .field("encrypted", &self.encrypted)
            .finish_non_exhaustive()
    }
}

impl Wipe {
    /// 진행을 알리지 않는 요청
    pub fn new(mode: WipeMode, encrypted: bool) -> Self {
        Self {
            mode,
            encrypted,
            progress: Arc::new(|_, _| {}),
        }
    }

    /// 할 일이 있는지(평문이고 `none`이면 지금까지처럼 지우기만 한다)
    pub fn needed(&self) -> bool {
        self.encrypted || !self.mode.is_none()
    }
}

/// LUKS 머리로 덮는 앞부분. QEMU가 쓰는 LUKS1 머리(키 슬롯 8개)는 2 MiB 안이고 LUKS2 기본 머리는 16 MiB다.
pub const LUKS_HEADER_BYTES: u64 = 16 << 20;
/// 0을 한 번에 쓰는 크기
const CHUNK: usize = 4 << 20;
/// qcow2 머리 확장 "전체 디스크 암호화 머리 위치"(계획 103 — qcow2 내장 LUKS 머리의 자리·길이)
const QCOW2_FDE_EXTENSION: u32 = 0x0537_be77;
/// 확장을 찾아 읽는 앞부분(머리와 확장은 첫 클러스터 안이다)
const QCOW2_HEAD_BYTES: u64 = 64 << 10;

/// qcow2 내장 LUKS 머리의 (자리, 길이). qcow2가 아니거나 확장이 없으면 None
pub(crate) fn qcow2_crypto_header(head: &[u8]) -> Option<(u64, u64)> {
    let u32_at = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?))
    };
    let u64_at = |at: usize| -> Option<u64> {
        Some(u64::from_be_bytes(head.get(at..at + 8)?.try_into().ok()?))
    };
    if head.get(..4)? != b"QFI\xfb" {
        return None;
    }
    let mut at = match u32_at(4)? {
        2 => 72,
        _ => u32_at(100)? as usize,
    };
    loop {
        let (kind, len) = (u32_at(at)?, u32_at(at + 4)? as usize);
        if kind == 0 {
            return None;
        }
        if kind == QCOW2_FDE_EXTENSION && len >= 16 {
            return Some((u64_at(at + 8)?, u64_at(at + 16)?));
        }
        at = at.checked_add(8 + len.div_ceil(8) * 8)?;
    }
}

/// 덮을 머리 구역의 끝: 앞 [`LUKS_HEADER_BYTES`]와 qcow2 내장 LUKS 머리 중 뒤의 것(길이 `len`을 넘지 않는다)
fn header_end(file: &File, len: u64) -> io::Result<u64> {
    let mut head = vec![0u8; QCOW2_HEAD_BYTES.min(len) as usize];
    let mut got = 0;
    while got < head.len() {
        match file.read_at(&mut head[got..], got as u64)? {
            0 => break,
            n => got += n,
        }
    }
    head.truncate(got);
    let qcow2 = qcow2_crypto_header(&head).map_or(0, |(at, n)| at.saturating_add(n));
    Ok(LUKS_HEADER_BYTES.max(qcow2).min(len))
}

/// `at`부터 데이터가 있는 첫 자리와 그 뒤 첫 구멍(파일 시스템이 모르면 끝까지 데이터)
fn next_data(file: &File, at: u64, end: u64) -> io::Result<Option<(u64, u64)>> {
    use rustix::fs::{SeekFrom, seek};
    let data = match seek(file, SeekFrom::Data(at)) {
        Ok(d) => d,
        // 뒤에 데이터가 없다.
        Err(rustix::io::Errno::NXIO) => return Ok(None),
        Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOTSUP) => return Ok(Some((at, end))),
        Err(e) => return Err(e.into()),
    };
    if data >= end {
        return Ok(None);
    }
    let hole = match seek(file, SeekFrom::Hole(data)) {
        Ok(h) => h,
        Err(_) => end,
    };
    Ok(Some((data, hole.min(end))))
}

/// `[start, end)`를 0으로 덮는다. `only_data`면 쓰인 부분만(파일). 덮은 바이트 수를 알린다(`report(끝낸 자리)`).
fn zero_range(
    file: &File,
    start: u64,
    end: u64,
    only_data: bool,
    report: &dyn Fn(u64),
) -> io::Result<()> {
    let zeros = vec![0u8; CHUNK];
    let mut at = start;
    while at < end {
        let (from, to) = if only_data {
            match next_data(file, at, end)? {
                Some(r) => r,
                None => break,
            }
        } else {
            (at, end)
        };
        let mut pos = from;
        while pos < to {
            let n = (to - pos).min(CHUNK as u64) as usize;
            file.write_all_at(&zeros[..n], pos)?;
            pos += n as u64;
            report(pos);
        }
        at = to;
    }
    report(end);
    Ok(())
}

/// 파일의 `[0, len)`에 구멍을 뚫는다(크기는 그대로 — 블록을 파일 시스템에 돌려준다).
#[cfg(target_os = "linux")]
fn punch_hole(file: &File, len: u64) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    if len == 0 {
        return Ok(());
    }
    let len = libc::off_t::try_from(len).map_err(io::Error::other)?;
    // SAFETY: 열린 파일 기술자에 대한 fallocate 호출이다(메모리를 넘기지 않는다).
    let r = unsafe {
        libc::fallocate(
            file.as_raw_fd(),
            libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
            0,
            len,
        )
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn punch_hole(_file: &File, _len: u64) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "punching holes needs Linux",
    ))
}

fn wipe_error(what: &str, path: &Path, e: io::Error) -> DriverError {
    DriverError::Io(io::Error::new(
        e.kind(),
        format!("cannot {what} {}: {e}", path.display()),
    ))
}

/// 파일 볼륨(dir·NFS 풀)을 지운다: 암호화면 머리 구역, `zero`면 쓰인 부분을 0으로 덮고, `discard`면 구멍을 뚫는다. 그 뒤
/// `fsync`한다. 지운 바이트 수(파일 길이 — 머리만 덮었으면 그 구역)를 돌려준다. 크기에 비례해 걸리므로 시간 제한이 없다.
pub(crate) async fn wipe_file(path: PathBuf, wipe: &Wipe) -> Result<u64, DriverError> {
    let wipe = wipe.clone();
    tokio::task::spawn_blocking(move || -> Result<u64, DriverError> {
        // 심볼릭 링크를 따르지 않고(`O_NOFOLLOW`) 열어, 연 것이 보통 파일인지 `fstat`으로 본다 — 풀 디렉터리의 링크가 다른
        // 파일·장치를 덮게 하지 않는다.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|e| wipe_error("open", &path, e))?;
        let meta = file.metadata()?;
        if !meta.file_type().is_file() {
            return Err(DriverError::InvalidSpec(format!(
                "cannot wipe {}: not a regular file",
                path.display()
            )));
        }
        let len = meta.len();
        let progress = &wipe.progress;
        let mut bytes = 0;
        if wipe.encrypted {
            let end = header_end(&file, len).map_err(|e| wipe_error("read", &path, e))?;
            zero_range(&file, 0, end, true, &|_| {})
                .map_err(|e| wipe_error("zero the header of", &path, e))?;
            bytes = end;
        }
        match wipe.mode {
            WipeMode::None => {}
            WipeMode::Zero => {
                zero_range(&file, 0, len, true, &|done| progress(done, len))
                    .map_err(|e| wipe_error("zero", &path, e))?;
                bytes = len;
            }
            WipeMode::Discard => {
                punch_hole(&file, len).map_err(|e| wipe_error("punch holes in", &path, e))?;
                progress(len, len);
                bytes = len;
            }
        }
        file.sync_all().map_err(|e| wipe_error("sync", &path, e))?;
        Ok(bytes)
    })
    .await
    .map_err(|e| DriverError::Io(io::Error::other(e)))?
}

/// `blkdiscard`의 인자: `device`의 `[offset, offset+len)`을 저장소에 돌려준다(`BLKDISCARD`). 쓰고 있다는 경고를 묻지
/// 않는다(`-f` — 지울 볼륨이다).
pub(crate) fn blkdiscard_args(device: &str, offset: u64, len: u64) -> Vec<String> {
    vec![
        "-f".into(),
        "-o".into(),
        offset.to_string(),
        "-l".into(),
        len.to_string(),
        device.into(),
    ]
}

async fn blkdiscard(device: &Path, offset: u64, len: u64) -> Result<(), DriverError> {
    let args = blkdiscard_args(path_str(device)?, offset, len);
    let out = tokio::process::Command::new("blkdiscard")
        .args(&args)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    if !out.status.success() {
        return Err(DriverError::ToolFailed {
            tool: "blkdiscard",
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(())
}

/// 블록 장치 볼륨(LV·zvol)을 지운다: 암호화면 앞 [`LUKS_HEADER_BYTES`](qcow2면 내장 LUKS 머리까지), `zero`면 `size` 바이트 전체를 0으로 덮고
/// `fsync`한다. `discard`면 `blkdiscard`로 돌려준다(장치가 discard를 모르면 실패한다). 지운 바이트 수를 돌려준다.
pub(crate) async fn wipe_device(
    device: PathBuf,
    size: u64,
    wipe: &Wipe,
) -> Result<u64, DriverError> {
    let owned = wipe.clone();
    let path = device.clone();
    let mut bytes = tokio::task::spawn_blocking(move || -> Result<u64, DriverError> {
        let wipe = owned;
        if !wipe.encrypted && wipe.mode != WipeMode::Zero {
            return Ok(0);
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| wipe_error("open", &path, e))?;
        let mut bytes = 0;
        if wipe.encrypted {
            // 공유 LVM의 LV 위 qcow2(계획 91)는 내장 LUKS 머리가 qcow2 안에 있다.
            let end = header_end(&file, size).map_err(|e| wipe_error("read", &path, e))?;
            zero_range(&file, 0, end, false, &|_| {})
                .map_err(|e| wipe_error("zero the header of", &path, e))?;
            bytes = end;
        }
        if wipe.mode == WipeMode::Zero {
            let progress = &wipe.progress;
            zero_range(&file, 0, size, false, &|done| progress(done, size))
                .map_err(|e| wipe_error("zero", &path, e))?;
            bytes = size;
        }
        file.sync_all().map_err(|e| wipe_error("sync", &path, e))?;
        Ok(bytes)
    })
    .await
    .map_err(|e| DriverError::Io(io::Error::other(e)))??;
    if wipe.mode == WipeMode::Discard {
        blkdiscard(&device, 0, size).await?;
        (wipe.progress)(size, size);
        bytes = size;
    }
    Ok(bytes)
}

/// 블록 장치의 `[from, to)`를 `wipe`의 방법으로 지운다(LV를 줄이기 전에 돌려줄 부분 — 계획 190). 머리 구역은 건드리지 않는다.
/// 진행은 이 부분의 크기에 대해 알린다.
pub(crate) async fn wipe_tail(
    device: PathBuf,
    from: u64,
    to: u64,
    wipe: &Wipe,
) -> Result<(), DriverError> {
    let len = to - from;
    match wipe.mode {
        WipeMode::None => return Ok(()),
        WipeMode::Discard => blkdiscard(&device, from, len).await?,
        WipeMode::Zero => {
            let progress = wipe.progress.clone();
            tokio::task::spawn_blocking(move || -> Result<(), DriverError> {
                let file = std::fs::OpenOptions::new()
                    .write(true)
                    .open(&device)
                    .map_err(|e| wipe_error("open", &device, e))?;
                zero_range(&file, from, to, false, &|done| progress(done - from, len))
                    .map_err(|e| wipe_error("zero", &device, e))?;
                file.sync_all().map_err(|e| wipe_error("sync", &device, e))
            })
            .await
            .map_err(|e| DriverError::Io(io::Error::other(e)))??;
        }
    }
    (wipe.progress)(len, len);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// 알린 (한 바이트, 전체 바이트)
    type Seen = Arc<Mutex<Vec<(u64, u64)>>>;

    fn recorded() -> (Seen, WipeProgress) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        (seen, Arc::new(move |d, t| s.lock().unwrap().push((d, t))))
    }

    /// `zero`: 쓰인 부분이 0이 되고 길이는 그대로이며 진행이 끝(길이)까지 오른다. 구멍은 덮지 않는다(파일이 커지지 않음).
    #[tokio::test]
    async fn zero_overwrites_a_file_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.raw");
        let len = 9 << 20;
        {
            let f = File::create(&path).unwrap();
            f.set_len(len).unwrap();
            f.write_all_at(&[0xab; 4096], 0).unwrap();
            f.write_all_at(&[0xcd; 4096], (6 << 20) + 17).unwrap();
        }
        let (seen, progress) = recorded();
        let wipe = Wipe {
            mode: WipeMode::Zero,
            encrypted: false,
            progress,
        };
        assert_eq!(wipe_file(path.clone(), &wipe).await.unwrap(), len);
        let data = std::fs::read(&path).unwrap();
        assert_eq!(data.len() as u64, len);
        assert!(data.iter().all(|b| *b == 0));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.last(), Some(&(len, len)));
        assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0), "{seen:?}");
    }

    /// 볼륨 경로가 심볼릭 링크이거나 보통 파일이 아니면 지우지 않는다(링크가 가리키는 파일은 그대로).
    #[tokio::test]
    async fn links_and_non_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("other");
        std::fs::write(&target, [0xab; 4096]).unwrap();
        let link = dir.path().join("v.raw");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let wipe = Wipe::new(WipeMode::Zero, true);
        assert!(wipe_file(link, &wipe).await.is_err());
        assert_eq!(std::fs::read(&target).unwrap(), vec![0xab; 4096]);
        let sub = dir.path().join("d");
        std::fs::create_dir(&sub).unwrap();
        assert!(wipe_file(sub, &wipe).await.is_err());
    }

    /// 암호화 볼륨은 `none`이어도 머리 구역(앞 16 MiB)을 덮고 그 뒤는 두며, 파일이 더 짧으면 그 길이까지다.
    #[tokio::test]
    async fn encrypted_volumes_lose_their_header_whatever_the_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.raw");
        let len = LUKS_HEADER_BYTES + 4096;
        std::fs::write(&path, vec![0x5a; len as usize]).unwrap();
        let wipe = Wipe::new(WipeMode::None, true);
        assert_eq!(
            wipe_file(path.clone(), &wipe).await.unwrap(),
            LUKS_HEADER_BYTES
        );
        let data = std::fs::read(&path).unwrap();
        assert!(data[..LUKS_HEADER_BYTES as usize].iter().all(|b| *b == 0));
        assert!(
            data[LUKS_HEADER_BYTES as usize..]
                .iter()
                .all(|b| *b == 0x5a)
        );

        let short = dir.path().join("short.raw");
        std::fs::write(&short, vec![0x5a; 8192]).unwrap();
        assert_eq!(wipe_file(short.clone(), &wipe).await.unwrap(), 8192);
        assert_eq!(std::fs::read(&short).unwrap(), vec![0; 8192]);
    }

    /// `discard`: 구멍을 뚫어 0으로 읽히고 길이는 그대로다(Linux — 다른 곳은 지원하지 않아 실패한다).
    #[tokio::test]
    async fn discard_punches_holes_in_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.qcow2");
        std::fs::write(&path, vec![0x77; 1 << 20]).unwrap();
        let wipe = Wipe::new(WipeMode::Discard, false);
        let got = wipe_file(path.clone(), &wipe).await;
        if cfg!(target_os = "linux") {
            assert_eq!(got.unwrap(), 1 << 20);
            let data = std::fs::read(&path).unwrap();
            assert_eq!(data.len(), 1 << 20);
            assert!(data.iter().all(|b| *b == 0));
        } else {
            assert!(got.unwrap_err().to_string().contains("punch"));
        }
    }

    /// 블록 장치: `zero`는 주어진 크기 전체를 덮는다(시험은 보통 파일로), 암호화 `none`은 앞 머리만.
    #[tokio::test]
    async fn zero_overwrites_a_device() {
        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path().join("opl-x");
        std::fs::write(&dev, vec![0x11; 3 << 20]).unwrap();
        let (seen, progress) = recorded();
        let wipe = Wipe {
            mode: WipeMode::Zero,
            encrypted: false,
            progress,
        };
        assert_eq!(
            wipe_device(dev.clone(), 3 << 20, &wipe).await.unwrap(),
            3 << 20
        );
        assert!(std::fs::read(&dev).unwrap().iter().all(|b| *b == 0));
        assert_eq!(seen.lock().unwrap().last(), Some(&(3 << 20, 3 << 20)));

        std::fs::write(&dev, vec![0x11; (LUKS_HEADER_BYTES + 512) as usize]).unwrap();
        let wipe = Wipe::new(WipeMode::None, true);
        let size = LUKS_HEADER_BYTES + 512;
        assert_eq!(
            wipe_device(dev.clone(), size, &wipe).await.unwrap(),
            LUKS_HEADER_BYTES
        );
        let data = std::fs::read(&dev).unwrap();
        assert!(data[..LUKS_HEADER_BYTES as usize].iter().all(|b| *b == 0));
        assert!(
            data[LUKS_HEADER_BYTES as usize..]
                .iter()
                .all(|b| *b == 0x11)
        );

        // 평문 `none`은 장치를 열지도 않는다.
        let none = Wipe::new(WipeMode::None, false);
        assert!(!none.needed());
        assert_eq!(
            wipe_device(dir.path().join("missing"), 1, &none)
                .await
                .unwrap(),
            0
        );
    }

    /// 계획 190: 뒷부분만 0으로 덮고 앞은 그대로다. `none`은 장치를 열지도 않는다.
    #[tokio::test]
    async fn wipe_tail_leaves_the_front_alone() {
        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path().join("dev");
        std::fs::write(&dev, vec![0x11; 6 << 20]).unwrap();
        let (seen, progress) = recorded();
        let wipe = Wipe {
            mode: WipeMode::Zero,
            encrypted: true,
            progress,
        };
        wipe_tail(dev.clone(), 1 << 20, 6 << 20, &wipe)
            .await
            .unwrap();
        let data = std::fs::read(&dev).unwrap();
        assert!(data[..1 << 20].iter().all(|b| *b == 0x11));
        assert!(data[1 << 20..].iter().all(|b| *b == 0));
        assert_eq!(seen.lock().unwrap().first(), Some(&(4 << 20, 5 << 20)));
        assert_eq!(seen.lock().unwrap().last(), Some(&(5 << 20, 5 << 20)));
        let none = Wipe::new(WipeMode::None, true);
        wipe_tail(dir.path().join("missing"), 0, 1, &none)
            .await
            .unwrap();
    }

    #[test]
    fn blkdiscard_arguments() {
        assert_eq!(
            blkdiscard_args("/dev/vg0/opl-x", 0, 1 << 30),
            ["-f", "-o", "0", "-l", "1073741824", "/dev/vg0/opl-x"]
        );
    }

    /// qcow2 v3 머리의 FDE 확장에서 LUKS 머리 자리를 읽는다. 다른 확장은 건너뛰고, 없거나 qcow2가 아니면 None
    #[test]
    fn qcow2_crypto_header_is_found_after_other_extensions() {
        let mut head = vec![0u8; 4096];
        head[..4].copy_from_slice(b"QFI\xfb");
        head[4..8].copy_from_slice(&3u32.to_be_bytes());
        head[100..104].copy_from_slice(&112u32.to_be_bytes());
        // 다른 확장(길이 5 → 8로 채움)
        head[112..116].copy_from_slice(&0x6803_f857u32.to_be_bytes());
        head[116..120].copy_from_slice(&5u32.to_be_bytes());
        let fde = 112 + 8 + 8;
        head[fde..fde + 4].copy_from_slice(&QCOW2_FDE_EXTENSION.to_be_bytes());
        head[fde + 4..fde + 8].copy_from_slice(&16u32.to_be_bytes());
        head[fde + 8..fde + 16].copy_from_slice(&0x30000u64.to_be_bytes());
        head[fde + 16..fde + 24].copy_from_slice(&0x1f_e000u64.to_be_bytes());
        assert_eq!(qcow2_crypto_header(&head), Some((0x30000, 0x1f_e000)));

        head[fde..fde + 4].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!(qcow2_crypto_header(&head), None);
        assert_eq!(qcow2_crypto_header(b"LUKS\xba\xbe"), None);
        // 잘린 머리는 None(넘어 읽지 않는다)
        assert_eq!(qcow2_crypto_header(&head[..110]), None);
    }
}
