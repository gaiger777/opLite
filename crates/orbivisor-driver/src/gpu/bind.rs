//! 드라이버 묶음·VF 수·남은 vGPU 치우기(설계 §7.2·§5.3·§5.4). sysfs 파일에 쓰기만 하고, 쓴 차례를 돌려준다(뿌리에서의
//! 상대 경로와 값 — 기록·시험용). 쓰는 장치(VM이 쓰는 것)인지는 부르는 쪽(노드 루프)이 먼저 본다.

use std::collections::BTreeSet;
use std::io;
use std::path::Path;

use uuid::Uuid;

use super::discover::{link_name, names, read};

/// sysfs에 쓴 것 하나(뿌리에서의 상대 경로, 값)
pub type SysWrite = (String, String);

pub(crate) fn write(
    root: &Path,
    rel: String,
    value: &str,
    log: &mut Vec<SysWrite>,
) -> io::Result<()> {
    std::fs::write(root.join(&rel), value)
        .map_err(|e| io::Error::new(e.kind(), format!("cannot write {value:?} to /{rel}: {e}")))?;
    log.push((rel, value.to_string()));
    Ok(())
}

pub(crate) fn dev(address: &str) -> String {
    format!("sys/bus/pci/devices/{address}")
}

/// 장치와 같은 slot의 함수(`functions`)를 `vfio-pci`에 묶는다: 함수마다 `driver_override`에 `vfio-pci`, 지금 드라이버에서
/// `unbind`, `drivers_probe`. 이미 `vfio-pci`인 함수는 건너뛴다.
pub fn bind_vfio(root: &Path, address: &str, functions: &[String]) -> io::Result<Vec<SysWrite>> {
    let mut log = Vec::new();
    for a in std::iter::once(address).chain(functions.iter().map(String::as_str)) {
        let driver = link_name(&root.join(dev(a)).join("driver"));
        if driver.as_deref() == Some("vfio-pci") {
            continue;
        }
        write(
            root,
            format!("{}/driver_override", dev(a)),
            "vfio-pci",
            &mut log,
        )?;
        if driver.is_some() {
            write(root, format!("{}/driver/unbind", dev(a)), a, &mut log)?;
        }
        write(root, "sys/bus/pci/drivers_probe".into(), a, &mut log)?;
    }
    Ok(log)
}

/// `vfio-pci`에 묶인 장치와 함수를 원래 드라이버로 되돌린다: `driver_override`를 비우고, `vfio-pci`에서 `unbind`,
/// `drivers_probe`(커널이 맞는 드라이버를 고름). `vfio-pci`가 아닌 함수는 건너뛴다.
pub fn restore_driver(
    root: &Path,
    address: &str,
    functions: &[String],
) -> io::Result<Vec<SysWrite>> {
    let mut log = Vec::new();
    for a in std::iter::once(address).chain(functions.iter().map(String::as_str)) {
        if link_name(&root.join(dev(a)).join("driver")).as_deref() != Some("vfio-pci") {
            continue;
        }
        write(root, format!("{}/driver_override", dev(a)), "\n", &mut log)?;
        write(root, format!("{}/driver/unbind", dev(a)), a, &mut log)?;
        write(root, "sys/bus/pci/drivers_probe".into(), a, &mut log)?;
    }
    Ok(log)
}

/// SR-IOV VF 수를 `count`로(AMD·Intel). 같으면 쓰지 않고, 다른 수에서 바꿀 때는 커널 규칙대로 0을 먼저 쓴다.
/// NVIDIA는 `sriov-manage`로 켠다(노드 루프).
pub fn set_numvfs(root: &Path, address: &str, count: u16) -> io::Result<Vec<SysWrite>> {
    let mut log = Vec::new();
    let rel = format!("{}/sriov_numvfs", dev(address));
    let now: u16 = read(&root.join(&rel))
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    if now == count {
        return Ok(log);
    }
    if now != 0 {
        write(root, rel.clone(), "0", &mut log)?;
    }
    if count != 0 {
        write(root, rel, &count.to_string(), &mut log)?;
    }
    Ok(log)
}

/// 노드가 시작할 때 남은 vGPU 치우기(`gpu-sweep`, 설계 §7.2): PF `pfs`의 mdev 가운데 `keep_mdev`에 없는 것을 `remove`하고,
/// 벤더 VFIO VF 가운데 `keep_vf`에 없고 형식이 있는 것에 0을 쓴다.
pub fn sweep(
    root: &Path,
    pfs: &[String],
    vfs: &[String],
    keep_mdev: &BTreeSet<Uuid>,
    keep_vf: &BTreeSet<String>,
) -> io::Result<Vec<SysWrite>> {
    let mut log = Vec::new();
    for pf in pfs {
        let types = root.join(dev(pf)).join("mdev_supported_types");
        for t in names(&types) {
            for id in names(&types.join(&t).join("devices")) {
                let Ok(uuid) = Uuid::parse_str(&id) else {
                    continue;
                };
                if !keep_mdev.contains(&uuid) {
                    write(
                        root,
                        format!("sys/bus/mdev/devices/{id}/remove"),
                        "1",
                        &mut log,
                    )?;
                }
            }
        }
    }
    for vf in vfs {
        let rel = format!("{}/nvidia/current_vgpu_type", dev(vf));
        let current = read(&root.join(&rel));
        if current
            .as_deref()
            .is_some_and(|c| c != "0" && !c.is_empty())
            && !keep_vf.contains(vf)
        {
            write(root, rel, "0", &mut log)?;
        }
    }
    Ok(log)
}
