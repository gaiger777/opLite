//! 컨테이너의 NIC: 노드에는 VM의 tap과 같은 이름의 veth가 브리지에 붙고, 안쪽 끝이 `eth<n>`이 된다.

use uuid::Uuid;

use orbivisor_types::runtime::{NicBackend, RuntimeNic};

use crate::net::{Tap, Veth};

/// NIC `nic`의 veth. 안쪽 끝의 이름은 바깥쪽(`op…`)의 앞 글자만 바꾼 것이다.
pub(super) fn veth(id: Uuid, nic: &RuntimeNic) -> Option<Tap> {
    let NicBackend::Tap { ifname, .. } = &nic.backend else {
        return None;
    };
    let peer = format!("oc{}", ifname.get(2..)?);
    let mut tap = Tap::from_nic(id, nic)?;
    tap.veth = Some(Veth { peer, mac: nic.mac });
    Some(tap)
}

/// 만든 veth의 안쪽 끝을 첫 프로세스 `init`의 이름공간에 `eth<n>`으로 넣는다. `n`은 바깥쪽 이름 끝의 NIC 순번이다.
#[cfg(target_os = "linux")]
pub(super) fn plug(tap: &Tap, init: u32) -> std::io::Result<()> {
    use std::os::fd::AsFd;
    let Some(veth) = &tap.veth else {
        return Ok(());
    };
    let index = tap.ifname.rsplit('n').next().unwrap_or("0");
    let netns = std::fs::File::open(format!("/proc/{init}/ns/net"))?;
    super::netlink::move_link(&veth.peer, &format!("eth{index}"), netns.as_fd())
}

#[cfg(not(target_os = "linux"))]
pub(super) fn plug(_tap: &Tap, _init: u32) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}
