//! 컨테이너의 루트: ext4가 든 raw 볼륨을 idmap으로 마운트한다. 디스크에는 UID가 0부터 적혀 있고, 마운트가 그것을 이 컨테이너의 노드 UID로
//! 보인다.

use std::path::Path;

#[cfg(target_os = "linux")]
use super::config::Launch;
use super::config::file_label;
use super::ids::UID_COUNT;
use crate::error::DriverError;
use crate::selinux::Categories;

/// 다 만든 루트에 붙이는 ext4 이름표
pub(crate) const FINISHED_LABEL: &str = "opl-rootfs";

/// 볼륨 `volume`이 다 만든 루트인지. 만들다 만 볼륨과 남의 디스크에는 이름표가 없다.
pub(super) fn finished(volume: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::FileExt;
    // ext4 슈퍼블록(1024바이트부터)의 매직(0x38)과 이름표(0x78, 16바이트)
    let mut block = [0u8; 0x88];
    match std::fs::File::open(volume)?.read_exact_at(&mut block, 1024) {
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
        other => other?,
    }
    let label = block[0x78..].split(|&b| b == 0).next();
    Ok(block[0x38..0x3a] == [0x53, 0xef] && label == Some(FINISHED_LABEL.as_bytes()))
}

/// 볼륨 `volume`을 UID를 `base`만큼 밀어 `target`에 마운트하는 `mount` 인자. `categories`가 있으면 모든 파일이 그 SELinux 범주를
/// 갖는다.
pub(super) fn mount_args(
    volume: &Path,
    is_file: bool,
    base: u32,
    categories: Option<Categories>,
    target: &Path,
) -> Vec<String> {
    // 안에서 만든 장치 파일은 노드의 장치를 열지 못한다. 지운 자리는 풀에 돌려준다.
    let mut options = format!("nodev,discard,X-mount.idmap=b:0:{base}:{UID_COUNT}");
    if is_file {
        options.push_str(",loop");
    }
    if let Some(c) = categories {
        options.push_str(&format!(",context=\"{}\"", file_label(c)));
    }
    vec![
        "-t".into(),
        "ext4".into(),
        "-o".into(),
        options,
        volume.display().to_string(),
        target.display().to_string(),
    ]
}

/// `mountinfo`에서 `target`에 마운트된 장치의 `major:minor`와 경로
pub(super) fn mounted(mountinfo: &str, target: &Path) -> Option<(String, String)> {
    let target = target.to_str()?;
    mountinfo.lines().find_map(|l| {
        let (place, what) = l.split_once(" - ")?;
        let place: Vec<&str> = place.split(' ').collect();
        let source = what.split(' ').nth(1)?;
        (*place.get(4)? == target).then(|| (place[2].to_string(), source.to_string()))
    })
}

/// 장치 `source`의 파일 시스템을 장치 크기까지 늘린다(쓰는 중에도 된다). `monitor`가 있으면 그 지킴이의 마운트 이름공간에서 한다. 이미
/// 맞으면 아무것도 하지 않는다.
pub(super) async fn grow(source: &str, monitor: Option<u32>) -> Result<(), DriverError> {
    if source.starts_with("/dev/loop") {
        crate::net::run("losetup", &["--set-capacity", source]).await?;
    }
    match monitor {
        Some(pid) => {
            let ns = format!("--mount=/proc/{pid}/ns/mnt");
            crate::net::run("nsenter", &[ns.as_str(), "resize2fs", source]).await?
        }
        None => crate::net::run("resize2fs", &[source]).await?,
    };
    Ok(())
}

/// 루트를 `target`에 마운트한다. 부르는 프로세스의 마운트 이름공간에만 보여야 한다(지킴이의 서비스는 `PrivateMounts=yes`).
#[cfg(target_os = "linux")]
pub(super) async fn mount(launch: &Launch, target: &Path) -> Result<(), DriverError> {
    std::fs::create_dir_all(target)?;
    let is_file = std::fs::metadata(&launch.root)?.is_file();
    crate::net::run(
        "mount",
        &mount_args(
            &launch.root,
            is_file,
            launch.uid_base,
            launch.categories,
            target,
        ),
    )
    .await?;
    // 꺼져 있는 동안 볼륨을 늘렸을 수 있다. 못 늘려도 켜는 데는 문제없다.
    let mounts = std::fs::read_to_string("/proc/self/mountinfo")?;
    if let Some((_, source)) = mounted(&mounts, target)
        && let Err(e) = grow(&source, None).await
    {
        tracing::warn!(error = %e, "cannot grow the root file system to its volume");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_is_mounted_with_shifted_ids_and_its_own_label() {
        let label = Some(Categories(1, 2));
        let root = Path::new("/pool/root.raw");
        let args = mount_args(root, true, 1_000_000, label, "/run/ct".as_ref());
        assert_eq!(
            args[3],
            "nodev,discard,X-mount.idmap=b:0:1000000:65536,loop,context=\"system_u:object_r:container_file_t:s0:c1,c2\""
        );
        assert_eq!(args[4..], ["/pool/root.raw", "/run/ct"]);
        let args = mount_args(root, false, 1_000_000, None, "/run/ct".as_ref());
        assert_eq!(args[3], "nodev,discard,X-mount.idmap=b:0:1000000:65536");
    }
}
