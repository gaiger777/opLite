//! USB 장치 붙이기(계획 187 §4): 자리마다 `usb-redir` 장치 하나. QEMU 쪽 연결은 여기서 만든 socketpair의 한쪽이고, 다른 쪽을
//! 부른 쪽이 중계(`usb_relay`)에 넘긴다. QEMU는 노드의 USB를 열지 않는다.

use std::time::Duration;

use orbivisor_qemu::{QmpClient, QmpError};
use serde_json::json;
use uuid::Uuid;

use super::{QemuHypervisor, qmp_call, unplug};
use crate::{DriverError, UsbEnds};

/// 자리 0의 컨트롤러 포트. 켤 때 다는 장치(태블릿·키보드·Windows on Arm의 CD)가 1부터 차지하므로 끝에서부터 쓴다.
/// 마이그레이션의 두 쪽이 같아야 해 못박는다.
const LAST_PORT: u8 = 4;

fn device(slot: u8) -> String {
    format!("usbr{slot}")
}

fn chardev(slot: u8) -> String {
    format!("usbr{slot}c")
}

impl QemuHypervisor {
    pub(super) async fn usb_attach(&self, id: Uuid, slot: u8) -> Result<UsbEnds, DriverError> {
        let handle = self.running_handle(id)?;
        let qmp = &handle.qmp;
        if !remove(qmp, slot, Duration::from_secs(5)).await? {
            return Err(DriverError::InvalidSpec(format!(
                "the guest still holds the previous device in USB slot {slot}"
            )));
        }
        let label = self.running_process_label(&handle);
        let (near, far) = crate::selinux::with_socket_label(
            label.as_deref(),
            std::os::unix::net::UnixStream::pair,
        )?;
        let qemu = near.try_clone()?.into();
        let (dev, back) = (device(slot), chardev(slot));
        qmp_call(qmp.getfd(&back, near.into()), "QMP getfd").await?;
        let backend = json!({ "type": "socket", "data": {
            "addr": { "type": "fd", "data": { "str": back } }, "server": false } });
        if let Err(e) = ask(
            qmp,
            "chardev-add",
            json!({ "id": back, "backend": backend }),
        )
        .await
        {
            let _ = qmp.closefd(&back).await;
            return Err(e);
        }
        let args = json!({
            "driver": "usb-redir", "id": dev, "bus": "usb.0", "chardev": back,
            "port": (LAST_PORT - slot).to_string(),
        });
        if let Err(e) = ask(qmp, "device_add", args).await {
            let _ = ask(qmp, "chardev-remove", json!({ "id": back })).await;
            return Err(unsupported(e));
        }
        let relay = far.into();
        Ok(UsbEnds { relay, qemu })
    }

    pub(super) async fn usb_detach(&self, id: Uuid, slot: u8) -> Result<bool, DriverError> {
        let handle = self.running_handle(id)?;
        remove(&handle.qmp, slot, Duration::from_secs(5)).await
    }

    pub(super) async fn usb_present(&self, id: Uuid) -> Result<Vec<u8>, DriverError> {
        let handle = self.running_handle(id)?;
        let ids = qmp_call(handle.qmp.peripheral_ids(), "QMP qom-list").await?;
        Ok((0..orbivisor_types::usb::MAX_PER_VM as u8)
            .filter(|s| ids.contains(&device(*s)))
            .collect())
    }
}

/// 모듈이 없는 QEMU의 답을 알아볼 수 있는 까닭으로 바꾼다.
fn unsupported(e: DriverError) -> DriverError {
    match e {
        DriverError::Qmp(QmpError::Command { desc, .. })
            if desc.contains("is not a valid device model name") =>
        {
            DriverError::UsbUnsupported
        }
        e => e,
    }
}

/// 장치와 그 연결을 지운다. 없으면 그대로다.
async fn remove(qmp: &QmpClient, slot: u8, timeout: Duration) -> Result<bool, DriverError> {
    let ids = qmp_call(qmp.peripheral_ids(), "QMP qom-list").await?;
    if ids.contains(&device(slot)) && !unplug(qmp, &device(slot), timeout).await? {
        return Ok(false);
    }
    match ask(qmp, "chardev-remove", json!({ "id": chardev(slot) })).await {
        Ok(()) => Ok(true),
        // 없다(처음 붙이거나 앞서 지웠다).
        Err(DriverError::Qmp(QmpError::Command { desc, .. })) if desc.contains("not found") => {
            Ok(true)
        }
        Err(e) => Err(e),
    }
}

async fn ask(
    qmp: &QmpClient,
    cmd: &'static str,
    args: serde_json::Value,
) -> Result<(), DriverError> {
    qmp_call(qmp.execute(cmd, Some(args)), cmd).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(desc: &str) -> DriverError {
        unsupported(DriverError::Qmp(QmpError::Command {
            class: "GenericError".into(),
            desc: desc.into(),
        }))
    }

    #[test]
    fn qemu_without_the_usb_redir_module_is_a_clear_reason() {
        let e = refused("'usb-redir' is not a valid device model name");
        assert_eq!(
            e.to_string(),
            "the QEMU of the node cannot connect USB devices"
        );
        assert!(
            refused("Bus 'usb.0' not found")
                .to_string()
                .contains("usb.0")
        );
    }
}
