//! VM에 USB 장치를 붙이는 요청의 검사(계획 187 §5). 잇는 일은 [`crate::usb_agent`]가 한다.

use axum::http::StatusCode;
use orbivisor_cluster::Cluster;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::node::{Node, NodeSpec, USB_REDIRECT};
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::usb::VmUsb;
use orbivisor_types::vm::{Vm, VmSpec};
use uuid::Uuid;

use crate::auth::Principal;
use crate::authz::AuthzObject;
use crate::cluster::require_feature;
use crate::error::ApiError;
use crate::state::AppState;

/// 뺀 노드에 꽂힌 장치를 아직 쓰는 VM의 경고. 장치는 돌아오지 않으므로 사람이 VM에서 지운다.
pub(crate) fn left_with_node(cluster: &Cluster, node: &Node) -> Result<Option<String>, ApiError> {
    let vms = cluster.list::<VmSpec>()?.1;
    let names: Vec<String> = vms
        .iter()
        .filter(|v| v.spec.usb.iter().any(|u| u.node == node.id))
        .map(|v| format!("{:?}", v.name))
        .collect();
    Ok((!names.is_empty()).then(|| {
        format!(
            "these VMs still list a USB device of node {:?}; remove it with `orbivisorctl vm usb remove`: {}",
            node.name,
            names.join(", ")
        )
    }))
}

/// 새로 더한 장치마다: VM 폴더의 `usb.use`와 장치 노드를 볼 권한, 꽂혀 있고 노드가 쓰지 않으며 다른 VM이 쓰지 않는지. 있던 장치와
/// 빼기는 보지 않는다.
pub(crate) fn check(
    state: &AppState,
    principal: &Principal,
    spec: &VmSpec,
    current: Option<&VmSpec>,
) -> Result<(), ApiError> {
    if spec.usb.is_empty() {
        return Ok(());
    }
    require_feature(&state.cluster, USB_REDIRECT)?;
    let had = current.map_or(&[][..], |c| &c.usb);
    let added: Vec<&VmUsb> = spec.usb.iter().filter(|u| !had.contains(u)).collect();
    if added.is_empty() {
        return Ok(());
    }
    let folder = AuthzTarget::Object {
        kind: VmSpec::KIND,
        id: Uuid::nil(),
        folder: spec.folder,
    };
    if !state.authz.allows(principal, Privilege::UsbUse, folder) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "permission denied: giving a VM a USB device needs usb.use on its folder",
        ));
    }
    let vms = state.cluster.list::<VmSpec>()?.1;
    for want in added {
        // 볼 수 없는 노드는 없는 노드와 같게 알린다.
        let node = state
            .cluster
            .get::<NodeSpec>(want.node)?
            .filter(|n| (state.authz).allows(principal, Privilege::SystemRead, n.authz_target()))
            .ok_or_else(|| {
                ApiError::bad_request(format!("USB device: node {} not found", want.node))
            })?;
        let device = want.find(&node.status.usb).ok_or_else(|| {
            ApiError::conflict(
                "usb_not_found",
                format!(
                    "the USB device {}:{} is not plugged in to node {:?}, or more than one device matches",
                    want.vendor_id, want.product_id, node.name
                ),
            )
        })?;
        if let Some(why) = device.blocked {
            return Err(ApiError::conflict(
                "usb_blocked",
                format!(
                    "the USB device on port {} of node {:?} cannot be given to a VM: {why}",
                    device.port, node.name
                ),
            ));
        }
        // 같은 장치를 일련번호와 포트로 달리 가리킬 수 있어 상태 머신의 검사만으로는 모자란다.
        let same = |u: &VmUsb| u.node == want.node && u.find(&node.status.usb) == Some(device);
        let twice = spec.usb.iter().filter(|u| same(u)).count() > 1;
        let user = vms
            .iter()
            .find(|v| !v.spec.template && Some(&v.spec) != current && v.spec.usb.iter().any(same));
        if twice || user.is_some() {
            return Err(ApiError::conflict(
                "usb_in_use",
                format!(
                    "the USB device on port {} of node {:?} is already given to a VM",
                    device.port, node.name
                ),
            ));
        }
        // 동시에 온 두 요청은 저장소의 독점 키만이 막는다: 한 장치는 한 꼴로만 가리키게 한다.
        if want.serial.is_none()
            && VmUsb::of(node.id, device, &node.status.usb)
                .serial
                .is_some()
        {
            return Err(ApiError::conflict(
                "usb_by_serial",
                format!(
                    "the USB device on port {} of node {:?} has a serial number; point to it by the serial number, not by the port",
                    device.port, node.name
                ),
            ));
        }
    }
    Ok(())
}

/// 다른 클러스터로는 옮기지 않는다: 장치는 이 클러스터의 노드에 꽂혀 있다.
pub(crate) fn refuse(vm: &Vm, what: &str) -> Result<(), ApiError> {
    if vm.spec.usb.is_empty() {
        return Ok(());
    }
    Err(ApiError::conflict(
        "usb_attached",
        format!(
            "VM {:?} uses USB devices of this cluster; remove them before {what}",
            vm.name
        ),
    ))
}

/// USB 장치가 바뀌었으면 감사 설명 `vm.usb <노드>/<번호>/<일련번호나 포트>,…`(비면 `vm.usb none`)
pub(crate) fn note(spec: &VmSpec, before: Option<&VmSpec>) -> Option<String> {
    if before.map_or(&[][..], |b| &b.usb) == &spec.usb[..] {
        return None;
    }
    let list: Vec<String> = (spec.usb.iter())
        .map(|u| {
            let at = u.serial.as_ref().or(u.port.as_ref());
            let at = at.map_or("", String::as_str);
            format!("{}/{}:{}/{at}", u.node, u.vendor_id, u.product_id)
        })
        .collect();
    Some(match list.is_empty() {
        true => "vm.usb none".into(),
        false => format!("vm.usb {}", list.join(",")),
    })
}
