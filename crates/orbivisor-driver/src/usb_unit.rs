//! 장치마다 하나인 중계 유닛(계획 187 §5) `opl-usb-<포트>.service`. 노드의 USB를 여는 것은 이 유닛뿐이고, 장치 하나만 열 수 있다.

use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use orbivisor_types::usb::VmUsb;
use tokio::process::Command;

use crate::usb::{self, UsbNode};
use crate::usb_relay;

/// `usbredirect`가 듣는 주소. 유닛마다 비공개 네트워크 이름공간이라 겹치지 않고, 노드의 다른 프로세스가 붙을 수 없다.
pub const ADDRESS: &str = "127.0.0.1:14187";
/// 장치를 여는 프로그램(Rocky `usbredir-tools`, Debian `usbredirect`)
pub const USBREDIRECT: &str = "/usr/bin/usbredirect";

fn name(port: &str) -> String {
    format!("opl-usb-{port}")
}

/// 이 포트의 중계에 말하는 소켓
pub fn control(port: &str) -> PathBuf {
    Path::new("/run").join(name(port)).join("ctl")
}

/// 유닛 안에서 도는 `orbivisord usb-relay <버스-번호> <소켓>`
pub fn relay(device: &str, control: PathBuf) -> usb_relay::Relay {
    usb_relay::Relay {
        device: device.into(),
        command: [USBREDIRECT, "--device", device, "--as", ADDRESS]
            .map(String::from)
            .into(),
        address: ADDRESS.parse().expect("a constant address"),
        control,
    }
}

/// `want`가 가리키는 장치의 중계를 켠다(돌고 있으면 그대로). 켜기 직전에 노드가 쓰는 장치인지 다시 본다. 꽂힌 포트를 준다.
pub async fn start(daemon: &Path, want: &VmUsb) -> Result<String, String> {
    let want = want.clone();
    let found = tokio::task::spawn_blocking(move || {
        let root = Path::new("/");
        let list = usb::discover(root);
        let device = want.find(&list).ok_or("the USB device is not plugged in")?;
        if let Some(b) = device.blocked {
            return Err(b.to_string());
        }
        let node = usb::node(root, &device.port).ok_or("the USB device is not plugged in")?;
        let twins = usb::twins(root, &device.port);
        Ok((device.port.clone(), node, twins))
    });
    let (port, node, twins) = found.await.map_err(|e| e.to_string())??;
    let control = control(&port);
    match usb_relay::ask(&control, usb_relay::Request::Status, None).await {
        Ok(r) if r.device == node.address() => return Ok(port),
        // 뽑았다 다시 꽂았다: 앞 번호는 다른 장치의 것이 될 수 있다.
        Ok(_) => stop(&port).await,
        Err(_) => {}
    }
    let out = Command::new("systemd-run")
        .args(service_args(&port, &node, &twins))
        .arg(daemon)
        .args(["usb-relay", &node.address()])
        .arg(&control)
        .stdin(Stdio::null())
        .output()
        .await;
    checked("systemd-run", out)?;
    // 유닛이 소켓을 만들 때까지
    for _ in 0..100 {
        if control.exists() {
            return Ok(port);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    stop(&port).await;
    Err("the USB relay did not start".into())
}

/// 중계가 있는 포트
pub fn list() -> Vec<String> {
    let dirs = std::fs::read_dir("/run").into_iter().flatten().flatten();
    let port = |d: std::fs::DirEntry| {
        let port = d.file_name().to_str()?.strip_prefix("opl-usb-")?.to_owned();
        orbivisor_types::usb::is_port(&port).then_some(port)
    };
    dirs.filter_map(port).collect()
}

/// 중계를 멈춘다. `usbredirect`가 장치를 노드의 드라이버에 돌려준다.
pub async fn stop(port: &str) {
    let _ = Command::new("systemctl")
        .args(["stop", "--quiet", &format!("{}.service", name(port))])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
}

fn checked(what: &str, out: std::io::Result<Output>) -> Result<(), String> {
    let out = out.map_err(|e| format!("cannot run {what}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "{what}: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

fn service_args(port: &str, node: &UsbNode, twins: &[PathBuf]) -> Vec<String> {
    let name = name(port);
    let path = node.path().display().to_string();
    let mut args = vec![
        "--quiet".into(),
        "--collect".into(),
        format!("--unit={name}"),
    ];
    args.extend(
        [
            // 유닛마다 다른 일회용 사용자: 한 중계를 빼앗아도 다른 중계의 소켓·프로세스·장치에 닿지 못한다.
            "DynamicUser=yes",
            &format!("RuntimeDirectory={name}"),
            "RuntimeDirectoryMode=0700",
            "DevicePolicy=closed",
            &format!("DeviceAllow={path} rw"),
            // 이 사용자는 뜨기 전에는 번호를 모른다: 그 사용자의 것인 실행 디렉터리를 본뜬다.
            &format!("ExecStartPre=+/usr/bin/chown --reference=/run/{name} {path}"),
            &format!("ExecStopPost=-+/usr/bin/chown 0:0 {path}"),
            "PrivateNetwork=yes",
            "RestrictAddressFamilies=AF_UNIX AF_INET AF_NETLINK",
            "CapabilityBoundingSet=",
            "NoNewPrivileges=yes",
            "ProtectSystem=strict",
            "ProtectHome=yes",
            "ProtectProc=invisible",
            "ProtectControlGroups=yes",
            "ProtectKernelLogs=yes",
            "ProtectKernelModules=yes",
            "PrivateTmp=yes",
            "RestrictNamespaces=yes",
            "RestrictSUIDSGID=yes",
            "LockPersonality=yes",
            "MemoryDenyWriteExecute=yes",
            "SystemCallFilter=@system-service",
            "SystemCallErrorNumber=EPERM",
            "MemoryMax=256M",
            "TasksMax=64",
        ]
        .map(|p| format!("--property={p}")),
    );
    // 같은 모델의 다른 장치를 숨긴다([`usb::twins`]). `-`: 그사이 뽑혔으면 넘어간다.
    args.extend(
        twins
            .iter()
            .map(|t| format!("--property=InaccessiblePaths=-{}", t.display())),
    );
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_reaches_one_device_only() {
        let node = UsbNode { bus: 1, device: 23 };
        let args = service_args("1-2.3", &node, &["/sys/devices/usb1/1-1".into()]);
        for want in [
            "--unit=opl-usb-1-2.3",
            "--property=DevicePolicy=closed",
            "--property=DeviceAllow=/dev/bus/usb/001/023 rw",
            "--property=PrivateNetwork=yes",
            "--property=CapabilityBoundingSet=",
            "--property=DynamicUser=yes",
            "--property=InaccessiblePaths=-/sys/devices/usb1/1-1",
            "--property=ExecStartPre=+/usr/bin/chown --reference=/run/opl-usb-1-2.3 /dev/bus/usb/001/023",
        ] {
            assert!(args.iter().any(|a| a == want), "{want}");
        }
        assert_eq!(args.iter().filter(|a| a.contains("DeviceAllow")).count(), 1);
        assert_eq!(control("1-2.3"), Path::new("/run/opl-usb-1-2.3/ctl"));
        assert_eq!(
            relay(&node.address(), "/c".into()).command.join(" "),
            "/usr/bin/usbredirect --device 1-23 --as 127.0.0.1:14187"
        );
    }
}
