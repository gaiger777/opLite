//! 강한 격리 컨테이너(계획 176)의 시작. 커널 명령줄이 `opl.box=1`이면 에이전트는 PID 1로 모듈을 올리고 첫 디스크를 루트로 붙인 뒤 이미지의
//! `/sbin/init`으로 바꿔 탄다. 그 뒤로 Orbivisor의 프로그램은 안에 남지 않는다. 실패하면 부른 쪽이 까닭을 콘솔에 적고 전원을 끈다.

use std::fs;
use std::io;
#[cfg(target_os = "linux")]
use std::{convert::Infallible, path::Path, time::Duration};

#[cfg(target_os = "linux")]
use rustix::mount::{MountFlags, mount, mount_move};

/// 루트의 ext4 크기와 블록 크기. ext4가 아니면 None.
fn ext4_size(superblock: &[u8]) -> Option<(u64, u64)> {
    let u32_at = |at: usize| {
        Some(u32::from_le_bytes(
            superblock.get(at..at + 4)?.try_into().ok()?,
        ))
    };
    let magic = superblock.get(0x38..0x3a)?;
    let block = 1024u64 << Some(u32_at(0x18)?).filter(|log| *log <= 6)?;
    // 64비트 기능이 있을 때만 윗부분이 있다.
    let high = if u32_at(0x60)? & 0x80 != 0 {
        u32_at(0x150)?
    } else {
        0
    };
    let blocks = u64::from(high) << 32 | u64::from(u32_at(0x4)?);
    (magic == [0x53, 0xef]).then_some((blocks, block))
}

/// 장치가 파일 시스템보다 크면 늘릴 블록 수
fn grown_blocks(superblock: &[u8], device_bytes: u64) -> Option<u64> {
    let (blocks, block) = ext4_size(superblock)?;
    Some(device_bytes / block).filter(|n| *n > blocks)
}

/// 장치 앞의 슈퍼블록
fn superblock(device: &fs::File) -> io::Result<Vec<u8>> {
    use std::os::unix::fs::FileExt;
    let mut block = vec![0; 1024];
    device.read_exact_at(&mut block, 1024)?;
    Ok(block)
}

#[cfg(target_os = "linux")]
pub(super) const DISK: &str = "/dev/vda";
#[cfg(target_os = "linux")]
const ROOT: &str = "/mnt/root";

/// 돌아오면 실패다.
#[cfg(target_os = "linux")]
pub(super) fn run() -> io::Result<Infallible> {
    use std::os::unix::process::CommandExt;

    let what = |what: &'static str| move |e: io::Error| io::Error::other(format!("{what}: {e}"));
    for _ in 0..500 {
        if Path::new(DISK).exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let disk = fs::File::open(DISK).map_err(what("the root disk did not appear"))?;
    fs::create_dir_all(ROOT)?;
    mount(DISK, ROOT, "ext4", MountFlags::empty(), Some(c"discard"))
        .map_err(|e| what("cannot mount the root file system")(e.into()))?;
    if let Err(e) = grow(&disk) {
        eprintln!("orbivisor: cannot grow the root file system to its disk: {e}");
    }
    drop(disk);
    // 이 커널의 모듈은 루트에 없다. 뒤에 root가 만든 것을 올리지 못하게도 한다.
    fs::write("/proc/sys/kernel/modules_disabled", "1").map_err(what("modules_disabled"))?;

    let root = Path::new(ROOT);
    for dir in ["dev", "proc", "sys", "run"] {
        let to = root.join(dir);
        fs::create_dir_all(&to)?;
        mount_move(Path::new("/").join(dir), &to)?;
    }
    // initramfs는 메모리다. 이 프로그램은 이미 열려 있어 지워도 돈다.
    for dir in ["lib", "lib64", "bin", "etc"] {
        let _ = fs::remove_dir_all(Path::new("/").join(dir));
    }
    std::env::set_current_dir(root)?;
    mount_move(".", "/")?;
    std::os::unix::fs::chroot(".")?;
    std::env::set_current_dir("/")?;
    let e = std::process::Command::new("/sbin/init")
        .env_clear()
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .exec();
    Err(what("cannot start /sbin/init of the image")(e))
}

/// 꺼진 동안 볼륨을 늘렸으면 파일 시스템도 늘린다.
#[cfg(target_os = "linux")]
fn grow(disk: &fs::File) -> io::Result<()> {
    use rustix::ioctl::{Setter, ioctl, opcode};
    use std::io::{Seek, SeekFrom};

    let mut end = disk;
    let bytes = end.seek(SeekFrom::End(0))?;
    let Some(blocks) = grown_blocks(&superblock(disk)?, bytes) else {
        return Ok(());
    };
    let root = fs::File::open(ROOT)?;
    // SAFETY: EXT4_IOC_RESIZE_FS(`_IOW('f', 16, __u64)`)는 새 블록 수 하나를 읽는다.
    unsafe {
        ioctl(
            &root,
            Setter::<{ opcode::write::<u64>(b'f', 16) }, u64>::new(blocks),
        )?
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(blocks: u64, log_block: u32, features: u32) -> Vec<u8> {
        let mut sb = vec![0u8; 1024];
        sb[0x4..0x8].copy_from_slice(&(blocks as u32).to_le_bytes());
        sb[0x18..0x1c].copy_from_slice(&log_block.to_le_bytes());
        sb[0x38..0x3a].copy_from_slice(&[0x53, 0xef]);
        sb[0x60..0x64].copy_from_slice(&features.to_le_bytes());
        sb[0x150..0x154].copy_from_slice(&((blocks >> 32) as u32).to_le_bytes());
        sb
    }

    #[test]
    fn the_root_grows_only_when_its_disk_is_larger() {
        let gib = 1u64 << 30;
        let sb = sample(gib / 4096, 2, 0x80);
        assert_eq!(grown_blocks(&sb, 2 * gib), Some(2 * gib / 4096));
        assert_eq!(grown_blocks(&sb, gib), None);
        // 블록 하나가 안 되는 나머지
        assert_eq!(grown_blocks(&sb, gib + 4095), None);
        // 32비트를 넘는 블록 수는 64비트 기능이 있을 때만 읽는다.
        let big = sample(5 << 32, 2, 0x80);
        assert_eq!(ext4_size(&big), Some((5 << 32, 4096)));
        assert_eq!(ext4_size(&sample(5 << 32 | 7, 2, 0)), Some((7, 4096)));
    }

    #[test]
    fn other_contents_are_left_alone() {
        assert_eq!(grown_blocks(&[0; 1024], 1 << 40), None);
        assert_eq!(grown_blocks(&[], 1 << 40), None);
        assert_eq!(ext4_size(&sample(1, 63, 0)), None);
    }

    #[test]
    fn the_superblock_starts_one_kibibyte_in() {
        let file = tempfile::tempfile().unwrap();
        use std::os::unix::fs::FileExt;
        file.write_all_at(&sample(3, 0, 0), 1024).unwrap();
        assert_eq!(ext4_size(&superblock(&file).unwrap()), Some((3, 1024)));
    }
}
