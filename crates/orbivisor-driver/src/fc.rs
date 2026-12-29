//! FC HBA 포트와 그 포트가 보는 배열(계획 189). sysfs만 읽는다.
//!
//! LIP(`issue_lip`)은 보내지 않는다: 도는 VM의 입출력을 끊는다.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use orbivisor_types::node::{
    FcPort, FcPortState, FcTarget, FcTargetState, MAX_FC_PORTS, MAX_FC_TARGETS,
};
use orbivisor_types::san::wwn;

/// 이만큼 기다려도 끝나지 않는 다시 읽기는 두고 넘어간다.
const SCAN_WAIT: Duration = Duration::from_secs(20);
/// NVMe/FC 서브시스템에 붙이는 `nvme-cli`의 udev 규칙
const NVME_RULE: &str = "70-nvmf-autoconnect.rules";

fn read(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.trim().to_string())
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `host7` → `7`
fn host_number(name: &str) -> Option<u32> {
    name.strip_prefix("host")?.parse().ok()
}

/// FC 포트가 있는 SCSI 호스트(`host7`)
fn hosts(root: &Path) -> Vec<String> {
    let mut hosts = names(&root.join("sys/class/fc_host"));
    hosts.retain(|h| host_number(h).is_some());
    hosts
}

/// 원격 포트 하나. 배열(대상)이 아니면 없다.
fn target(dir: &Path) -> Option<FcTarget> {
    let roles = read(&dir.join("roles"))?;
    let state = match read(&dir.join("port_state"))?.as_str() {
        "Online" => FcTargetState::Online,
        "Blocked" => FcTargetState::Blocked,
        _ => FcTargetState::Lost,
    };
    // 오래 끊긴 대상은 커널이 역할을 지우고 번호만 지켜 둔다.
    let gone = state == FcTargetState::Lost && roles.eq_ignore_ascii_case("unknown");
    if !gone && !roles.contains("Target") && !roles.contains("NVMe Discovery") {
        return None;
    }
    Some(FcTarget {
        wwpn: wwn(&read(&dir.join("port_name"))?)?,
        state,
        nvme: roles.contains("NVMe"),
    })
}

/// 이 노드의 FC 포트(WWPN 순)
pub fn fc_ports(root: &Path) -> Vec<FcPort> {
    let remotes = root.join("sys/class/fc_remote_ports");
    let all = names(&remotes);
    let mut ports: Vec<FcPort> = hosts(root)
        .iter()
        .filter_map(|host| {
            let dir = root.join("sys/class/fc_host").join(host);
            let state = match read(&dir.join("port_state"))?.as_str() {
                "Online" => FcPortState::Online,
                "Linkdown" => FcPortState::Linkdown,
                "Offline" => FcPortState::Offline,
                _ => FcPortState::Other,
            };
            let mine = format!("rport-{}:", host_number(host)?);
            let mut targets: Vec<FcTarget> = all
                .iter()
                .filter(|r| r.starts_with(&mine))
                .filter_map(|r| target(&remotes.join(r)))
                .collect();
            targets.sort_by(|a, b| a.wwpn.cmp(&b.wwpn));
            let truncated = targets.len() > MAX_FC_TARGETS;
            targets.truncate(MAX_FC_TARGETS);
            Some(FcPort {
                wwpn: wwn(&read(&dir.join("port_name"))?)?,
                wwnn: wwn(&read(&dir.join("node_name"))?)?,
                state,
                // 링크가 없으면 `unknown`
                speed: read(&dir.join("speed")).filter(|s| {
                    s.len() <= 32 && s.starts_with(|c: char| c.is_ascii_digit()) && s.is_ascii()
                }),
                targets,
                truncated,
            })
        })
        .collect();
    ports.sort_by(|a, b| a.wwpn.cmp(&b.wwpn));
    ports.truncate(MAX_FC_PORTS);
    ports
}

/// 다시 읽는 중인 호스트의 `scan` 파일. 끝나지 않은 호스트에 또 쓰면 막힌 스레드가 쌓인다.
static SCANNING: LazyLock<Mutex<BTreeSet<PathBuf>>> = LazyLock::new(Default::default);

/// 배열에 나중에 더한 LUN이 보이게 FC 포트를 다시 읽는다. 알릴 것(답하지 않는 포트, 빠진 꾸러미)이 있으면 돌려준다.
pub async fn rescan(root: &Path) -> Option<String> {
    rescan_within(root, SCAN_WAIT).await
}

async fn rescan_within(root: &Path, wait: Duration) -> Option<String> {
    let mut running = Vec::new();
    let mut slow = Vec::new();
    for host in hosts(root) {
        let scan = root.join("sys/class/scsi_host").join(&host).join("scan");
        if !SCANNING.lock().unwrap().insert(scan.clone()) {
            slow.push(host);
            continue;
        }
        let (done, finished) = tokio::sync::oneshot::channel();
        let name = host.clone();
        let file = scan.clone();
        // 답하지 않는 배열에서는 쓰기가 오래 막힌다: 데몬의 스레드 풀을 쓰지 않는다.
        let thread = std::thread::Builder::new()
            .name("fc-scan".into())
            .spawn(move || {
                let written = std::fs::OpenOptions::new()
                    .write(true)
                    .open(&file)
                    .and_then(|mut f| std::io::Write::write_all(&mut f, b"- - -\n"));
                if let Err(error) = written {
                    tracing::warn!(host = %name, %error, "fc rescan failed");
                }
                SCANNING.lock().unwrap().remove(&file);
                let _ = done.send(());
            });
        match thread {
            Ok(_) => running.push((host, finished)),
            Err(error) => {
                tracing::warn!(%host, %error, "cannot start an fc rescan");
                SCANNING.lock().unwrap().remove(&scan);
            }
        }
    }
    let until = tokio::time::Instant::now() + wait;
    for (host, finished) in running {
        if tokio::time::timeout_at(until, finished).await.is_err() {
            slow.push(host);
        }
    }
    let nvme = connect_nvme(root).await;
    let slow = (!slow.is_empty()).then(|| {
        format!(
            "rescanning {} takes too long; still running",
            slow.join(", ")
        )
    });
    match (slow, nvme) {
        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
        (a, b) => a.or(b),
    }
}

/// NVMe를 말하는 대상이 있으면 커널에 알려 `nvme-cli`의 udev 규칙이 붙이게 한다.
async fn connect_nvme(root: &Path) -> Option<String> {
    let discovery = root.join("sys/class/fc/fc_udev_device/nvme_discovery");
    let has_nvme = fc_ports(root)
        .iter()
        .flat_map(|p| &p.targets)
        .any(|t| t.nvme && t.state == FcTargetState::Online);
    if !has_nvme || !discovery.exists() {
        return None;
    }
    let rule = |dir: &str| root.join(dir).join(NVME_RULE).exists();
    if !rule("usr/lib/udev/rules.d") && !rule("etc/udev/rules.d") {
        return Some(
            "the array offers NVMe over FC; install the package nvme-cli to connect to it".into(),
        );
    }
    let written = tokio::task::spawn_blocking(move || std::fs::write(discovery, "add\n")).await;
    match written {
        Ok(Ok(())) => {
            // 규칙은 systemd 유닛으로 붙이고 끝을 알리지 않는다.
            tokio::time::sleep(Duration::from_secs(3)).await;
            None
        }
        Ok(Err(e)) => Some(format!("cannot look for NVMe over FC: {e}")),
        Err(e) => Some(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn host(root: &Path, n: u32, wwpn: &str, state: &str, speed: &str) {
        let at = format!("sys/class/fc_host/host{n}");
        write(root, &format!("{at}/port_name"), &format!("{wwpn}\n"));
        write(root, &format!("{at}/node_name"), "0x20000025b5000001\n");
        write(root, &format!("{at}/port_state"), &format!("{state}\n"));
        write(root, &format!("{at}/speed"), &format!("{speed}\n"));
        write(root, &format!("sys/class/scsi_host/host{n}/scan"), "");
    }

    fn remote(root: &Path, name: &str, wwpn: &str, state: &str, roles: &str) {
        let at = format!("sys/class/fc_remote_ports/{name}");
        write(root, &format!("{at}/port_name"), &format!("{wwpn}\n"));
        write(root, &format!("{at}/port_state"), &format!("{state}\n"));
        write(root, &format!("{at}/roles"), &format!("{roles}\n"));
    }

    #[test]
    fn ports_and_their_targets_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(fc_ports(root), []);
        host(root, 11, "0x500143800000000b", "Linkdown", "unknown");
        host(root, 1, "0x500143800000000a", "Online", "32 Gbit");
        // 모양이 다른 이름은 버린다.
        host(root, 2, "0x5001<b>", "Online", "32 Gbit");
        remote(
            root,
            "rport-1:0-2",
            "0x5006000000000002",
            "Online",
            "FCP Target, NVMe Target",
        );
        remote(
            root,
            "rport-1:0-1",
            "0x5006000000000001",
            "Blocked",
            "FCP Target",
        );
        remote(
            root,
            "rport-1:0-3",
            "0x5006000000000003",
            "Not Present",
            "unknown",
        );
        // 다른 서버의 HBA와 스위치
        remote(
            root,
            "rport-1:0-4",
            "0x5006000000000004",
            "Online",
            "FCP Initiator",
        );
        remote(
            root,
            "rport-1:0-5",
            "0x5006000000000005",
            "Online",
            "unknown",
        );
        // `host1`이 아니라 `host11`의 것
        remote(
            root,
            "rport-11:0-0",
            "0x5006000000000009",
            "Online",
            "FCP Target",
        );
        let ports = fc_ports(root);
        assert_eq!(ports.len(), 2);
        assert_eq!(ports[0].wwpn, "50:01:43:80:00:00:00:0a");
        assert_eq!(ports[0].wwnn, "20:00:00:25:b5:00:00:01");
        assert_eq!(ports[0].state, FcPortState::Online);
        assert_eq!(ports[0].speed.as_deref(), Some("32 Gbit"));
        let seen: Vec<_> = ports[0]
            .targets
            .iter()
            .map(|t| (&t.wwpn[21..], t.state, t.nvme))
            .collect();
        assert_eq!(
            seen,
            [
                ("01", FcTargetState::Blocked, false),
                ("02", FcTargetState::Online, true),
                ("03", FcTargetState::Lost, false),
            ]
        );
        assert_eq!(ports[1].state, FcPortState::Linkdown);
        assert_eq!(ports[1].speed, None);
        assert_eq!(ports[1].targets.len(), 1);
    }

    #[test]
    fn too_many_targets_are_cut_and_said_so() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        host(root, 1, "0x500143800000000a", "Online", "32 Gbit");
        for i in 0..=MAX_FC_TARGETS {
            let wwpn = format!("0x50060000000000{i:02x}");
            remote(
                root,
                &format!("rport-1:0-{i}"),
                &wwpn,
                "Online",
                "FCP Target",
            );
        }
        let ports = fc_ports(root);
        assert_eq!(ports[0].targets.len(), MAX_FC_TARGETS);
        assert!(ports[0].truncated);
    }

    #[tokio::test]
    async fn only_fc_hosts_are_rescanned() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        host(root, 1, "0x500143800000000a", "Online", "32 Gbit");
        write(root, "sys/class/scsi_host/host0/scan", "");
        assert_eq!(rescan(root).await, None);
        let scan = |n: u32| {
            std::fs::read_to_string(root.join(format!("sys/class/scsi_host/host{n}/scan"))).unwrap()
        };
        assert_eq!(scan(1), "- - -\n");
        assert_eq!(scan(0), "");
    }

    /// 읽는 쪽이 없는 FIFO를 열면 막힌다: 답하지 않는 배열처럼.
    #[tokio::test]
    async fn a_stuck_host_is_left_and_not_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        host(root, 1, "0x500143800000000a", "Online", "32 Gbit");
        let scan = root.join("sys/class/scsi_host/host1/scan");
        std::fs::remove_file(&scan).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&scan).status();
        assert!(made.unwrap().success());
        let short = Duration::from_millis(100);
        let said = rescan_within(root, short).await.unwrap();
        assert!(said.contains("host1"), "{said}");
        let said = rescan_within(root, short).await.unwrap();
        assert!(said.contains("host1"), "{said}");
        // 막힌 쓰기는 하나뿐이다.
        let read = tokio::task::spawn_blocking(move || std::fs::read_to_string(scan).unwrap());
        assert_eq!(read.await.unwrap(), "- - -\n");
    }

    #[tokio::test]
    async fn nvme_targets_need_nvme_cli() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        host(root, 1, "0x500143800000000a", "Online", "32 Gbit");
        let discovery = "sys/class/fc/fc_udev_device/nvme_discovery";
        write(root, discovery, "");
        remote(
            root,
            "rport-1:0-1",
            "0x5006000000000001",
            "Online",
            "FCP Target",
        );
        assert_eq!(rescan(root).await, None);
        remote(
            root,
            "rport-1:0-2",
            "0x5006000000000002",
            "Online",
            "NVMe Target",
        );
        let said = rescan(root).await.unwrap();
        assert!(said.contains("nvme-cli"), "{said}");
        let text = || std::fs::read_to_string(root.join(discovery)).unwrap();
        assert_eq!(text(), "");
        write(root, &format!("usr/lib/udev/rules.d/{NVME_RULE}"), "");
        assert_eq!(rescan(root).await, None);
        assert_eq!(text(), "add\n");
    }
}
