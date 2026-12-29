//! USB 장치(계획 187): `node usb`(노드에 꽂힌 장치)와 `vm usb list|add|remove`.

use std::io::Write;

use anyhow::{Context, bail};
use clap::Subcommand;
use orbivisor_types::usb::{UsbDevice, VmUsb, VmUsbStatus};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::cli::{items, put_spec, spec_update};
use crate::client::{Client, seg};
use crate::output::{cell, json as print_json, table};

/// `vm usb`
#[derive(Debug, Subcommand)]
pub(crate) enum VmUsbCmd {
    /// VM의 USB 장치와 연결 상태
    List { vm: String },
    /// 노드에 연결된 USB 장치를 VM에 추가한다. 실행 중인 VM에도 적용된다. VM과 다른 노드의 장치도 사용할 수 있다.
    Add {
        vm: String,
        /// 장치가 연결된 노드
        #[arg(long)]
        node: String,
        /// 장치의 포트(`orbivisorctl node usb`의 PORT, 예: 1-2)
        #[arg(long)]
        port: String,
    },
    /// VM에서 USB 장치를 삭제한다.
    Remove {
        vm: String,
        /// 장치의 번호(`orbivisorctl vm usb list`의 #, 0부터)
        index: usize,
    },
}

/// 응답의 `field`에 있는 목록. 없으면 빈 목록(옛 노드)
fn list<T: serde::de::DeserializeOwned>(v: &Value) -> anyhow::Result<Vec<T>> {
    if v.is_null() {
        return Ok(Vec::new());
    }
    serde_json::from_value(v.clone()).context("unexpected USB devices in the API reply")
}

fn name(d: &UsbDevice) -> String {
    let parts = [d.manufacturer.as_deref(), d.product.as_deref()];
    let name = parts.into_iter().flatten().collect::<Vec<_>>().join(" ");
    if name.is_empty() { "-".into() } else { name }
}

/// 글자를 화면에 그대로 내지 않는다: 장치가 준 값이라 노드가 다듬었어도 방향 바꾸기 글자 따위가 남을 수 있다.
fn shown(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' | '\'' | '\\' => out.push(c),
            c => out.extend(c.escape_debug()),
        }
    }
    out
}

/// `node usb`
pub(crate) async fn node_usb(
    client: &Client,
    node: &str,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let n = client.get(&format!("/nodes/{}", seg(node))).await?;
    let devices: Vec<UsbDevice> = list(&n["status"]["usb"])?;
    if json_out {
        print_json(out, &json!(devices))?;
        return Ok(());
    }
    let id: Uuid = serde_json::from_value(n["id"].clone()).context("the node has no id")?;
    let vms = items(&client.get("/vms").await?);
    let mut rows = Vec::new();
    for d in &devices {
        let user = vms.iter().find(|v| {
            let used: Vec<VmUsb> = list(&v["spec"]["usb"]).unwrap_or_default();
            v["spec"]["template"] != json!(true)
                && (used.iter()).any(|u| u.node == id && u.find(&devices) == Some(d))
        });
        rows.push(vec![
            d.port.clone(),
            format!("{}:{}", d.vendor_id, d.product_id),
            shown(&name(d)),
            d.serial.as_deref().map_or("-".into(), shown),
            format!("{} Mbit/s", d.speed),
            user.map_or("-".into(), |v| cell(&v["name"])),
            d.blocked.map_or("yes".into(), |why| format!("no: {why}")),
        ]);
    }
    let head = [
        "PORT",
        "ID",
        "DEVICE",
        "SERIAL",
        "SPEED",
        "VM",
        "ATTACHABLE",
    ];
    table(out, &head, &rows)?;
    Ok(())
}

/// `vm usb`
pub(crate) async fn vm_usb(
    client: &Client,
    cmd: VmUsbCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    match cmd {
        VmUsbCmd::List { vm } => {
            let v = client.get(&format!("/vms/{}", seg(&vm))).await?;
            let devices: Vec<VmUsb> = list(&v["spec"]["usb"])?;
            let status: Vec<VmUsbStatus> = list(&v["status"]["usb"])?;
            if json_out {
                print_json(out, &json!({ "devices": devices, "status": status }))?;
                return Ok(());
            }
            let nodes = match client.get("/nodes").await {
                Ok(l) if !devices.is_empty() => items(&l),
                _ => Vec::new(),
            };
            let rows: Vec<Vec<String>> = devices
                .iter()
                .enumerate()
                .map(|(i, u)| {
                    let node = nodes.iter().find(|n| n["id"] == json!(u.node));
                    let at = match (&u.serial, &u.port) {
                        (Some(s), _) => format!("serial {}", shown(s)),
                        (_, p) => format!("port {}", p.as_deref().unwrap_or("-")),
                    };
                    let state = status.get(i).map_or("-".into(), |s| {
                        let state = cell(&json!(s.state));
                        match &s.reason {
                            Some(why) => format!("{state}: {why}"),
                            None => state,
                        }
                    });
                    vec![
                        i.to_string(),
                        node.map_or(u.node.to_string(), |n| cell(&n["name"])),
                        format!("{}:{}", u.vendor_id, u.product_id),
                        at,
                        state,
                    ]
                })
                .collect();
            table(out, &["#", "NODE", "ID", "DEVICE", "STATE"], &rows)?;
        }
        VmUsbCmd::Add { vm, node, port } => {
            let n = client.get(&format!("/nodes/{}", seg(&node))).await?;
            let id: Uuid = serde_json::from_value(n["id"].clone()).context("the node has no id")?;
            let devices: Vec<UsbDevice> = list(&n["status"]["usb"])?;
            let Some(device) = devices.iter().find(|d| d.port == port) else {
                bail!(
                    "no USB device on port {port:?} of node {node}; see: orbivisorctl node usb {node}"
                );
            };
            let new = json!(VmUsb::of(id, device, &devices));
            put_spec(client, &vm, |current| {
                edit(current, |usb| {
                    usb.push(new.clone());
                    Ok(())
                })
            })
            .await?;
            writeln!(
                out,
                "USB device {}:{} added to vm {vm}",
                device.vendor_id, device.product_id
            )?;
        }
        VmUsbCmd::Remove { vm, index } => {
            // 다시 읽는 사이에 목록이 바뀌어도 처음에 본 장치만 뺀다.
            let v = client.get(&format!("/vms/{}", seg(&vm))).await?;
            let Some(gone) = v["spec"]["usb"].get(index).cloned() else {
                bail!("vm {vm} has no USB device {index}; see: orbivisorctl vm usb list {vm}");
            };
            put_spec(client, &vm, |current| {
                edit(current, |usb| {
                    let at = usb.iter().position(|u| *u == gone);
                    usb.remove(at.context("the USB device was already removed")?);
                    Ok(())
                })
            })
            .await?;
            writeln!(out, "USB device {index} removed from vm {vm}")?;
        }
    }
    Ok(())
}

/// 읽은 VM의 USB 목록을 바꾼 수정 본문
fn edit(
    current: &Value,
    change: impl FnOnce(&mut Vec<Value>) -> anyhow::Result<()>,
) -> anyhow::Result<Value> {
    let mut usb = current["spec"]["usb"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    change(&mut usb)?;
    Ok(spec_update(current, "usb", json!(usb)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_api::{SeenLog, fake_api};

    const NODE: &str = "00000000-0000-0000-0000-000000000005";

    async fn api() -> (Client, SeenLog) {
        let device = |port: &str, serial: Value, blocked: Value| {
            json!({ "port": port, "vendor_id": "0529", "product_id": "0001", "product": "HASP\u{202e}x",
                    "serial": serial, "speed": "12", "class": "other", "blocked": blocked })
        };
        let node = json!({ "id": NODE, "name": "svc02", "status": { "usb": [
            device("1-1", json!("A1"), Value::Null),
            device("1-2", Value::Null, json!("console")),
        ] } });
        let vm = json!({ "name": "web", "revision": 3,
            "spec": { "memory_mib": 256, "usb": [
                { "node": NODE, "vendor_id": "0529", "product_id": "0001", "serial": "A1" }] },
            "status": { "usb": [{ "state": "missing", "reason": "it is not plugged in" }] } });
        fake_api(move |_, path| {
            let body = match path.trim_start_matches("/api/v1") {
                "/nodes" => json!({ "items": [node] }),
                "/nodes/svc02" => node.clone(),
                "/vms" => json!({ "items": [vm] }),
                _ => vm.clone(),
            };
            (200, body)
        })
        .await
    }

    #[tokio::test]
    async fn lists_devices_with_their_vm_and_state() {
        let (client, _) = api().await;
        let mut out = Vec::new();
        node_usb(&client, "svc02", false, &mut out).await.unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(
            lines[1].contains("web") && lines[1].ends_with("yes"),
            "{text}"
        );
        assert!(lines[2].ends_with("no: it is the keyboard or mouse of the node"));
        // 장치가 준 글자의 방향 바꾸기를 그대로 내지 않는다.
        assert!(!text.contains('\u{202e}'), "{text}");
        let mut out = Vec::new();
        let cmd = VmUsbCmd::List { vm: "web".into() };
        vm_usb(&client, cmd, false, &mut out).await.unwrap();
        let text = String::from_utf8(out).unwrap();
        let row = text.lines().nth(1).unwrap();
        for want in [
            "svc02",
            "0529:0001",
            "serial A1",
            "missing: it is not plugged in",
        ] {
            assert!(row.contains(want), "{text}");
        }
    }

    #[tokio::test]
    async fn adds_by_serial_or_port_and_removes_the_one_it_read() {
        let (client, seen) = api().await;
        let add = |port: &str| VmUsbCmd::Add {
            vm: "web".into(),
            node: "svc02".into(),
            port: port.into(),
        };
        let mut out = Vec::new();
        vm_usb(&client, add("1-1"), false, &mut out).await.unwrap();
        vm_usb(&client, add("1-2"), false, &mut out).await.unwrap();
        assert!(vm_usb(&client, add("1-9"), false, &mut out).await.is_err());
        let remove = |index| VmUsbCmd::Remove {
            vm: "web".into(),
            index,
        };
        vm_usb(&client, remove(0), false, &mut out).await.unwrap();
        assert!(vm_usb(&client, remove(1), false, &mut out).await.is_err());
        let seen = seen.lock().unwrap();
        let puts: Vec<_> = seen.iter().filter(|s| s.line.starts_with("PUT")).collect();
        assert_eq!(puts.len(), 3);
        assert_eq!(puts[0].if_match.as_deref(), Some("3"));
        assert_eq!(puts[0].body["spec"]["usb"][1]["serial"], "A1");
        assert_eq!(puts[1].body["spec"]["usb"][1]["port"], "1-2");
        assert_eq!(
            puts[2].body["spec"],
            json!({ "memory_mib": 256, "usb": [] })
        );
    }
}
