//! 컨테이너의 루트: ext4가 든 raw 볼륨을 idmap으로 마운트한다. 디스크에는 UID가 0부터 적혀 있고, 마운트가 그것을 이 컨테이너의 노드 UID로
//! 보인다.

use std::path::Path;

use super::config::{Launch, file_label};
use super::ids::UID_COUNT;

/// `launch`의 루트 볼륨을 `target`에 마운트하는 `mount` 인자
fn mount_args(launch: &Launch, is_file: bool, target: &Path) -> Vec<String> {
    let base = launch.uid_base;
    // 안에서 만든 장치 파일은 노드의 장치를 열지 못한다. 지운 자리는 풀에 돌려준다.
    let mut options = format!("nodev,discard,X-mount.idmap=b:0:{base}:{UID_COUNT}");
    if is_file {
        options.push_str(",loop");
    }
    if let Some(c) = launch.categories {
        options.push_str(&format!(",context=\"{}\"", file_label(c)));
    }
    vec![
        "-t".into(),
        "ext4".into(),
        "-o".into(),
        options,
        launch.root.display().to_string(),
        target.display().to_string(),
    ]
}

/// 루트를 `target`에 마운트한다. 부르는 프로세스의 마운트 이름공간에만 보여야 한다(지킴이의 서비스는 `PrivateMounts=yes`).
#[cfg(target_os = "linux")]
pub(super) async fn mount(launch: &Launch, target: &Path) -> Result<(), crate::error::DriverError> {
    std::fs::create_dir_all(target)?;
    let is_file = std::fs::metadata(&launch.root)?.is_file();
    crate::net::run("mount", &mount_args(launch, is_file, target)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selinux::Categories;

    #[test]
    fn the_root_is_mounted_with_shifted_ids_and_its_own_label() {
        let spec = serde_json::json!({
            "id": "0192d2a0-0000-7000-8000-000000000001", "name": "c", "cpu": { "cores": 1 },
            "memory_mib": 256, "firmware": "uefi", "machine": "virt", "disks": [], "nics": [],
        });
        let mut launch = Launch {
            spec: serde_json::from_value(spec).unwrap(),
            uid_base: 1_000_000,
            categories: Some(Categories(1, 2)),
            cpus: None,
            root: "/pool/root.raw".into(),
            cluster_tag: None,
            crun: "crun".into(),
            lxcfs: None,
        };
        let args = mount_args(&launch, true, "/run/ct".as_ref());
        assert_eq!(
            args[3],
            "nodev,discard,X-mount.idmap=b:0:1000000:65536,loop,context=\"system_u:object_r:container_file_t:s0:c1,c2\""
        );
        assert_eq!(args[4..], ["/pool/root.raw", "/run/ct"]);
        launch.categories = None;
        let args = mount_args(&launch, false, "/run/ct".as_ref());
        assert_eq!(args[3], "nodev,discard,X-mount.idmap=b:0:1000000:65536");
    }
}
