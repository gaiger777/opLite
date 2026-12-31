//! `/proc/self/mountinfo` 해석. 마운트 지점을 `stat`하지 않고(멈춘 NFS에서는 끝나지 않는다)
//! 마운트됐는지 판단한다.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use orbivisor_types::storage::PoolBackend;

/// 이 프로세스의 마운트 목록 파일. Linux에만 있다.
pub const MOUNTINFO: &str = "/proc/self/mountinfo";

/// mountinfo에서 NFS(`nfs`, `nfs4`) 마운트 지점들
pub fn nfs_mount_points(mountinfo: &str) -> BTreeSet<PathBuf> {
    mount_points(mountinfo, &["nfs", "nfs4"])
}

/// mountinfo에서 CephFS(커널 클라이언트) 마운트 지점들(계획 194)
pub fn cephfs_mount_points(mountinfo: &str) -> BTreeSet<PathBuf> {
    mount_points(mountinfo, &["ceph"])
}

/// `dir`에 풀 `backend`와 같은 종류의 파일 시스템이 마운트돼 있는지. 다른 종류가 그 자리에 있으면 그 풀이 아니다.
pub fn is_pool_mounted(backend: &PoolBackend, mountinfo: &str, dir: &Path) -> bool {
    match backend {
        PoolBackend::Nfs { .. } => nfs_mount_points(mountinfo).contains(dir),
        PoolBackend::Cephfs { .. } => cephfs_mount_points(mountinfo).contains(dir),
        _ => false,
    }
}

/// `dir`에 어떤 종류든 파일 시스템이 마운트돼 있는지
pub fn is_mount_point(mountinfo: &str, dir: &Path) -> bool {
    mounts(mountinfo).any(|(point, ..)| point == dir)
}

/// 노드가 스토리지 풀을 마운트하는 종류(NFS, CephFS)의 마운트 지점들
pub fn pool_mount_points(mountinfo: &str) -> BTreeSet<PathBuf> {
    mount_points(mountinfo, &["nfs", "nfs4", "ceph"])
}

fn mount_points(mountinfo: &str, kinds: &[&str]) -> BTreeSet<PathBuf> {
    mounts(mountinfo)
        .filter(|(_, fstype, _)| kinds.contains(fstype))
        .map(|(point, ..)| point)
        .collect()
}

/// mountinfo의 줄마다 (마운트 지점, 종류, 원본)
fn mounts(mountinfo: &str) -> impl Iterator<Item = (PathBuf, &str, String)> {
    mountinfo.lines().filter_map(|line| {
        // `id parent major:minor root 마운트지점 옵션 [선택 필드...] - 종류 원본 슈퍼블록옵션`
        let (left, right) = line.split_once(" - ")?;
        let point = left.split(' ').nth(4)?;
        let mut right = right.split(' ');
        let (fstype, source) = (right.next()?, right.next()?);
        Some((PathBuf::from(unescape(point)), fstype, unescape(source)))
    })
}

/// `dir`에 마운트한 CephFS의 Ceph 클러스터 fsid. 커널이 원본을 `사용자@fsid.파일시스템=/경로`로 적는다. 옛 꼴(`mon주소:/경로`)이면
/// 없다.
pub fn cephfs_fsid(mountinfo: &str, dir: &Path) -> Option<String> {
    let (_, _, source) = mounts(mountinfo).find(|(p, kind, _)| *kind == "ceph" && p == dir)?;
    let fsid = source.split_once('@')?.1.split_once('.')?.0;
    uuid::Uuid::try_parse(fsid).ok().map(|id| id.to_string())
}

/// `dir`에 마운트한 CephFS의 Ceph 사용자(커널이 적은 원본 `사용자@fsid.파일시스템=/경로`에서). 옛 꼴이면 없다.
pub fn cephfs_user(mountinfo: &str, dir: &Path) -> Option<String> {
    let (_, _, source) = mounts(mountinfo).find(|(p, kind, _)| *kind == "ceph" && p == dir)?;
    source.split_once('@').map(|(user, _)| user.to_string())
}

/// ceph.conf의 기본 자리
const CEPH_CONF: &str = "/etc/ceph/ceph.conf";

/// 노드가 CephFS를 마운트하는 비밀 파일(키만 든 파일): conf와 같은 폴더의 `ceph.client.{user}.secret`
pub fn cephfs_secret_file(conf: Option<&str>, user: &str) -> PathBuf {
    let conf = Path::new(conf.unwrap_or(CEPH_CONF));
    conf.with_file_name(format!("ceph.client.{user}.secret"))
}

/// CephFS 마운트의 인자(계획 194). 폴더에는 이미지·백업 파일만 두므로 setuid·장치 파일·실행을 늘 막는다. 키는 명령 줄에 없다:
/// `secret`이 있으면 그 파일에서, 없으면 `mount.ceph`가 conf의 키링에서 읽는다. `recover_session=clean`은 노드가 잠깐 끊겨 MDS가
/// 세션을 버린 뒤 저절로 다시 붙게 한다(없으면 떼었다 붙일 때까지 모든 접근이 `EACCES`다). 그전에 쓰려고 연 파일은 오류가 나므로
/// 다른 노드가 이어 쓴 내용을 덮지 않는다.
pub fn cephfs_mount_args(
    fs: &str,
    path: Option<&str>,
    user: &str,
    conf: Option<&str>,
    secret: Option<&Path>,
    dir: &Path,
) -> Vec<OsString> {
    let conf = conf.unwrap_or(CEPH_CONF);
    let mut options = OsString::from(format!(
        "nosuid,nodev,noexec,recover_session=clean,conf={conf}"
    ));
    if let Some(secret) = secret {
        options.push(",secretfile=");
        options.push(secret);
    }
    vec![
        "-t".into(),
        "ceph".into(),
        "-o".into(),
        options,
        format!("{user}@.{fs}={}", path.unwrap_or("/")).into(),
        dir.as_os_str().to_owned(),
    ]
}

/// `mount -t ceph`의 오류를 사람이 알아볼 까닭으로 바꾼다.
pub fn cephfs_mount_error(error: String) -> String {
    // 커널이 키 종류를 모르면 `ERR_PTR(-ENOTSUPP)`(524)가 그대로 나온다.
    if error.contains("error 524") {
        return format!(
            "this node's kernel does not know the Ceph key type aes256k; update the kernel ({error})"
        );
    }
    // `mount.ceph`는 권한이 없을 때도 이렇게만 말한다.
    if error.contains("no mds") {
        return "no Ceph metadata server (MDS) answered; check that an MDS is active and that the \
                Ceph user may use this file system"
            .into();
    }
    error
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
        // 종류를 가리지 않고 그 자리에 마운트가 있는지
        assert!(is_mount_point(info, Path::new("/mnt/tmp")));
        assert!(!is_mount_point(info, Path::new("/mnt")));
    }

    /// 계획 194: 진짜 커널이 적은 줄에서 CephFS 마운트와 그 Ceph의 fsid를 읽는다.
    #[test]
    fn finds_cephfs_mounts_and_their_cluster() {
        let info = "\
40 22 0:45 / /pools/a rw,relatime shared:20 - nfs4 nas:/srv/vm rw,vers=4.2
385 585 0:160 / /pools/b rw,nosuid,nodev,noexec,relatime - ceph \
orbivisor-fs@7520fa29-b99f-4352-9ff2-954c06eb4e20.files=/ rw,name=orbivisor-fs,secret=<hidden>
386 585 0:161 / /pools/c rw,relatime - ceph 10.0.0.1:6789:/ rw,name=admin
";
        let (a, b, c) = (
            PathBuf::from("/pools/a"),
            PathBuf::from("/pools/b"),
            PathBuf::from("/pools/c"),
        );
        assert_eq!(
            cephfs_mount_points(info),
            BTreeSet::from([b.clone(), c.clone()])
        );
        assert_eq!(nfs_mount_points(info), BTreeSet::from([a.clone()]));
        assert_eq!(
            cephfs_fsid(info, &b).as_deref(),
            Some("7520fa29-b99f-4352-9ff2-954c06eb4e20")
        );
        assert_eq!(cephfs_fsid(info, &c), None);
        assert_eq!(cephfs_fsid(info, &a), None);
        // 풀의 종류와 다른 파일 시스템이 그 자리에 있으면 그 풀의 마운트가 아니다.
        let nfs = PoolBackend::Nfs {
            server: "nas".into(),
            export: "/srv/vm".into(),
            options: None,
        };
        let ceph = PoolBackend::Cephfs {
            fs: "files".into(),
            path: None,
            user: None,
            conf: None,
        };
        assert!(is_pool_mounted(&nfs, info, &a) && !is_pool_mounted(&nfs, info, &b));
        assert!(is_pool_mounted(&ceph, info, &b) && !is_pool_mounted(&ceph, info, &a));
        assert_eq!(pool_mount_points(info), BTreeSet::from([a, b, c]));
    }

    #[test]
    fn builds_cephfs_mount_arguments_without_the_key() {
        let dir = Path::new("/var/lib/orbivisor/pools/p1");
        let conf = Some("/etc/orbivisor/ceph/ceph.conf");
        let secret = cephfs_secret_file(conf, "orbivisor-fs");
        assert_eq!(
            secret,
            Path::new("/etc/orbivisor/ceph/ceph.client.orbivisor-fs.secret")
        );
        assert_eq!(
            cephfs_mount_args("files", None, "orbivisor-fs", conf, Some(&secret), dir),
            [
                "-t",
                "ceph",
                "-o",
                "nosuid,nodev,noexec,recover_session=clean,conf=/etc/orbivisor/ceph/ceph.conf,\
                 secretfile=/etc/orbivisor/ceph/ceph.client.orbivisor-fs.secret",
                "orbivisor-fs@.files=/",
                "/var/lib/orbivisor/pools/p1"
            ]
        );
        let other = cephfs_mount_args("cold", Some("/vm"), "admin", None, None, dir);
        assert_eq!(
            other[3],
            "nosuid,nodev,noexec,recover_session=clean,conf=/etc/ceph/ceph.conf"
        );
        assert_eq!(other[4], "admin@.cold=/vm");
    }

    #[test]
    fn explains_cephfs_mount_errors() {
        let old = cephfs_mount_error("mount error 524 = Unknown error 524".into());
        assert!(
            old.starts_with(
                "this node's kernel does not know the Ceph key type aes256k; update the kernel"
            ),
            "{old}"
        );
        let mds = "mount error: no mds (Metadata Server) is up. The cluster might be laggy, or you may not be authorized";
        assert!(
            cephfs_mount_error(mds.into()).starts_with("no Ceph metadata server (MDS) answered")
        );
        let path = "mount error 2 = No such file or directory";
        assert_eq!(cephfs_mount_error(path.into()), path);
    }
}
