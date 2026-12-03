//! `/proc/self/mountinfo` 해석. 마운트 지점을 `stat`하지 않고(멈춘 NFS에서는 끝나지 않는다)
//! 마운트됐는지 판단한다.

use std::collections::BTreeSet;
use std::path::PathBuf;

/// 이 프로세스의 마운트 목록 파일. Linux에만 있다.
pub const MOUNTINFO: &str = "/proc/self/mountinfo";

/// mountinfo에서 NFS(`nfs`, `nfs4`) 마운트 지점들
pub fn nfs_mount_points(mountinfo: &str) -> BTreeSet<PathBuf> {
    mountinfo
        .lines()
        .filter_map(|line| {
            // `id parent major:minor root 마운트지점 옵션 [선택 필드...] - 종류 원본 슈퍼블록옵션`
            let (left, right) = line.split_once(" - ")?;
            let point = left.split(' ').nth(4)?;
            let fstype = right.split(' ').next()?;
            matches!(fstype, "nfs" | "nfs4").then(|| PathBuf::from(unescape(point)))
        })
        .collect()
}

/// `stat`의 장치 번호(`st_dev`, Linux glibc 인코딩)를 `(major, minor)`로
pub fn split_dev(dev: u64) -> (u32, u32) {
    let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & 0xffff_f000);
    let minor = (dev & 0xff) | ((dev >> 12) & 0xffff_ff00);
    (major as u32, minor as u32)
}

/// mountinfo에서 장치 번호 `major:minor`로 마운트된 파일시스템의 원본(`/dev/mapper/rl-root`). 원본이 장치 경로가
/// 아니면(`tmpfs`·`none`) 없다 — 부르는 쪽은 번호로 이름 붙인다.
pub fn mount_source(mountinfo: &str, major: u32, minor: u32) -> Option<String> {
    let want = format!("{major}:{minor}");
    mountinfo.lines().find_map(|line| {
        let (left, right) = line.split_once(" - ")?;
        if left.split(' ').nth(2)? != want {
            return None;
        }
        let source = unescape(right.split(' ').nth(1)?);
        source.starts_with('/').then_some(source)
    })
}

/// mountinfo가 `\040`처럼 8진수로 적은 공백·탭·줄바꿈·역슬래시를 되돌린다.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        let code = rest.get(i + 1..i + 4);
        match code.and_then(|c| u8::from_str_radix(c, 8).ok()) {
            Some(b) => {
                out.push(b as char);
                rest = &rest[i + 4..];
            }
            None => {
                out.push('\\');
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_device_by_its_mount_source() {
        let info = "\
22 1 253:0 / / rw,relatime shared:1 - xfs /dev/mapper/rl-root rw
23 22 0:45 / /run rw - tmpfs tmpfs rw
24 22 0:46 / /home rw - btrfs /dev/sdb1 rw
25 22 0:46 /sub /srv rw - btrfs /dev/sdb1 rw
";
        assert_eq!(
            mount_source(info, 253, 0).as_deref(),
            Some("/dev/mapper/rl-root")
        );
        assert_eq!(mount_source(info, 0, 46).as_deref(), Some("/dev/sdb1"));
        assert_eq!(mount_source(info, 0, 45), None);
        assert_eq!(mount_source(info, 8, 1), None);
        // 실험실 svc01의 루트(`dev:64768` = 253:0)
        assert_eq!(split_dev(64768), (253, 0));
        assert_eq!(split_dev(46), (0, 46));
        assert_eq!(split_dev((259 << 8) | 2), (259, 2));
    }

    #[test]
    fn finds_nfs_mount_points_in_mountinfo() {
        let info = "\
22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
40 22 0:45 / /var/lib/orbivisor/pools/a rw,relatime shared:20 - nfs4 nas:/srv/vm rw,vers=4.2
41 22 0:46 / /var/lib/orbivisor/pools/b rw,relatime - nfs [fd00::5]:/srv/vm rw,vers=3
42 22 0:47 / /mnt/with\\040space rw - nfs4 nas:/x rw
43 22 0:48 / /mnt/tmp rw - tmpfs tmpfs rw
";
        let points = nfs_mount_points(info);
        assert_eq!(
            points,
            BTreeSet::from([
                PathBuf::from("/var/lib/orbivisor/pools/a"),
                PathBuf::from("/var/lib/orbivisor/pools/b"),
                PathBuf::from("/mnt/with space"),
            ])
        );
        assert_eq!(unescape("a\\134b\\011c\\x"), "a\\b\tc\\x");
    }
}
