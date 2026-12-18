//! VM을 켜고 끌 때의 vGPU 만들기·치우기(계획 94-4, 설계 §7.2·§7.4). sysfs 뿌리를 인자로 받아 시험은 가짜 트리를 쓰고,
//! 쓴 차례([`SysWrite`])를 돌려준다. 어느 장치를 쓸지는 노드 할당기(`orbivisor-reconciler`의 `gpu_alloc`)가 정한다.
//!
//! - mdev: `…/<부모>/mdev_supported_types/<형식>/create`에 VM에서 만든 UUID(v5, [`MDEV_NAMESPACE`])를 쓰고, 끄면
//!   `/sys/bus/mdev/devices/<UUID>/remove`에 1.
//! - 벤더 VFIO: VF의 `nvidia/current_vgpu_type`에 형식 번호를 쓰고, 끄면 0.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use sha1::{Digest, Sha1};
use uuid::Uuid;

use super::SysWrite;
use super::bind::{dev, write};
use super::discover::{link_name, read};
use super::nvidia::parse_creatable;

/// mdev UUID의 이름공간(고정 — 같은 VM·같은 순번이면 어느 노드에서나 같은 UUID)
pub const MDEV_NAMESPACE: Uuid = Uuid::from_u128(0x6f0d_94a4_8c1e_4b7a_9d52_3e7b_41c0_a9f4);

/// 64비트 메모리 BAR 표시(`IORESOURCE_MEM_64`, sysfs `resource`의 셋째 칸)
const IORESOURCE_MEM_64: u64 = 0x0010_0000;

/// VM `vm`의 `index`째 vGPU의 mdev UUID(v5: 이름공간 + `"<vm>/<index>"`)
pub fn mdev_uuid(vm: Uuid, index: usize) -> Uuid {
    let mut h = Sha1::new();
    h.update(MDEV_NAMESPACE.as_bytes());
    h.update(format!("{vm}/{index}").as_bytes());
    let digest = h.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_sha1_bytes(bytes).into_uuid()
}

fn mdev_dir(uuid: Uuid) -> String {
    format!("sys/bus/mdev/devices/{uuid}")
}

/// mdev가 있다(만든 뒤 남았거나 도는 VM의 것).
pub fn mdev_exists(root: &Path, uuid: Uuid) -> bool {
    root.join(mdev_dir(uuid)).exists()
}

/// 부모 장치 `parent`의 mdev 형식 `type_id`에 더 만들 수 있는 수(`available_instances`). 못 읽으면 None.
pub fn available_instances(root: &Path, parent: &str, type_id: &str) -> Option<u32> {
    read(
        &root
            .join(dev(parent))
            .join("mdev_supported_types")
            .join(type_id)
            .join("available_instances"),
    )
    .and_then(|n| n.parse().ok())
}

/// mdev를 만든다(`create`에 UUID).
pub fn create_mdev(
    root: &Path,
    parent: &str,
    type_id: &str,
    uuid: Uuid,
) -> io::Result<Vec<SysWrite>> {
    let mut log = Vec::new();
    write(
        root,
        format!("{}/mdev_supported_types/{type_id}/create", dev(parent)),
        &uuid.to_string(),
        &mut log,
    )?;
    Ok(log)
}

/// mdev를 지운다. 이미 없으면 쓰지 않는다.
pub fn remove_mdev(root: &Path, uuid: Uuid) -> io::Result<Vec<SysWrite>> {
    let mut log = Vec::new();
    if mdev_exists(root, uuid) {
        write(root, format!("{}/remove", mdev_dir(uuid)), "1", &mut log)?;
    }
    Ok(log)
}

/// VF의 지금 vGPU 형식 번호(`nvidia/current_vgpu_type`, 0·빈 값은 None)
pub fn vf_type(root: &Path, vf: &str) -> Option<String> {
    read(&root.join(dev(vf)).join("nvidia/current_vgpu_type")).filter(|t| t != "0" && !t.is_empty())
}

/// VF가 지금 만들 수 있는 형식(번호 → 이름, `nvidia/creatable_vgpu_types`)
pub fn vf_creatable(root: &Path, vf: &str) -> BTreeMap<String, String> {
    read(&root.join(dev(vf)).join("nvidia/creatable_vgpu_types"))
        .map(|t| parse_creatable(&t).into_iter().collect())
        .unwrap_or_default()
}

/// VF에 vGPU 형식을 쓴다.
pub fn set_vf_type(root: &Path, vf: &str, type_id: &str) -> io::Result<Vec<SysWrite>> {
    let mut log = Vec::new();
    write(
        root,
        format!("{}/nvidia/current_vgpu_type", dev(vf)),
        type_id,
        &mut log,
    )?;
    Ok(log)
}

/// VF의 vGPU를 지운다(형식 0). 형식이 없으면 쓰지 않는다.
pub fn clear_vf(root: &Path, vf: &str) -> io::Result<Vec<SysWrite>> {
    let mut log = Vec::new();
    if vf_type(root, vf).is_some() {
        write(
            root,
            format!("{}/nvidia/current_vgpu_type", dev(vf)),
            "0",
            &mut log,
        )?;
    }
    Ok(log)
}

/// SR-IOV PF의 VF 주소(`virtfn0`, `virtfn1` … 차례 — 계획 126). 없으면 빈 목록.
pub fn virtfns(root: &Path, pf: &str) -> Vec<String> {
    let dir = root.join(dev(pf));
    let mut out: Vec<(u32, String)> = super::discover::names(&dir)
        .into_iter()
        .filter_map(|n| {
            let i = n.strip_prefix("virtfn")?.parse().ok()?;
            Some((i, link_name(&dir.join(&n))?))
        })
        .collect();
    out.sort();
    out.into_iter().map(|(_, a)| a).collect()
}

/// PF의 켜진 VF 수(`sriov_numvfs`, 못 읽으면 0)
pub fn numvfs(root: &Path, pf: &str) -> u16 {
    read(&root.join(dev(pf)).join("sriov_numvfs"))
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

/// AMD·Intel SR-IOV vGPU(계획 126): PF의 VF 수를 `count`로. 새 VF를 호스트 드라이버(xe·amdgpu)가 잡지 않게
/// `sriov_drivers_autoprobe`에 0을 먼저 쓰고(이미 0이면 쓰지 않음), `sriov_numvfs`는 0을 거쳐 바꾼다([`super::set_numvfs`]).
/// 드라이버(xe·i915 backports)가 새 VF에 메모리·문맥·시간 조각을 똑같이 나눠 준다(자동 배정). 쓰는 VF가 없는지는 부르는 쪽이 본다.
pub fn set_share_vfs(root: &Path, pf: &str, count: u16) -> io::Result<Vec<SysWrite>> {
    let mut log = Vec::new();
    let autoprobe = format!("{}/sriov_drivers_autoprobe", dev(pf));
    if read(&root.join(&autoprobe)).is_some_and(|v| v != "0") {
        write(root, autoprobe, "0", &mut log)?;
    }
    log.extend(super::set_numvfs(root, pf, count)?);
    Ok(log)
}

/// VF를 vfio 드라이버에 묶는다. `vfio-pci`나 그 변형(`amd-vfio-pci` 따위)이면 그대로 둔다.
pub fn bind_vf(root: &Path, vf: &str) -> io::Result<Vec<SysWrite>> {
    if link_name(&root.join(dev(vf)).join("driver")).is_some_and(|d| d.ends_with("vfio-pci")) {
        return Ok(Vec::new());
    }
    super::bind_vfio(root, vf, &[])
}

/// 장치에 IOMMU 그룹이 있다(`iommu_group` 링크).
pub fn has_iommu_group(root: &Path, address: &str) -> bool {
    link_name(&root.join(dev(address)).join("iommu_group")).is_some()
}

/// 장치가 `vfio-pci`에 묶였다.
pub fn on_vfio(root: &Path, address: &str) -> bool {
    link_name(&root.join(dev(address)).join("driver")).as_deref() == Some("vfio-pci")
}

/// 장치의 64비트 메모리 BAR 합(바이트, sysfs `resource`: 줄마다 `시작 끝 표시`). 못 읽으면 0.
pub fn bar_bytes(root: &Path, address: &str) -> u64 {
    let Some(text) = read(&root.join(dev(address)).join("resource")) else {
        return 0;
    };
    let hex = |s: &str| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok();
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (start, end, flags) = (hex(it.next()?)?, hex(it.next()?)?, hex(it.next()?)?);
            (end > start && flags & IORESOURCE_MEM_64 != 0).then(|| end - start + 1)
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mdev_uuids_are_stable_v5() {
        let vm = Uuid::parse_str("0190f5d2-7c1a-7b3e-9a4c-2f61d5e8b0a1").unwrap();
        let a = mdev_uuid(vm, 0);
        assert_eq!(a.get_version_num(), 5);
        assert_eq!(a, mdev_uuid(vm, 0));
        assert_ne!(a, mdev_uuid(vm, 1));
        assert_ne!(a, mdev_uuid(Uuid::nil(), 0));
    }

    #[test]
    fn bar_bytes_sums_the_64bit_memory_bars() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("sys/bus/pci/devices/0000:41:00.0");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("resource"),
            "0x00000000f0000000 0x00000000f0ffffff 0x0000000000040200\n\
             0x0000038000000000 0x00000387ffffffff 0x000000000014220c\n\
             0x0000038800000000 0x0000038801ffffff 0x000000000014220c\n\
             0x0000000000000000 0x0000000000000000 0x0000000000000000\n",
        )
        .unwrap();
        assert_eq!(
            bar_bytes(dir.path(), "0000:41:00.0"),
            (32 << 30) + (32 << 20)
        );
        assert_eq!(bar_bytes(dir.path(), "0000:42:00.0"), 0);
    }
}
