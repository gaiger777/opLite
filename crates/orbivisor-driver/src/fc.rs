//! FC HBA 포트와 그 포트가 보는 배열(계획 189). sysfs만 읽는다.
//!
//! LIP(`issue_lip`)은 보내지 않는다: 도는 VM의 입출력을 끊는다.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use orbivisor_types::node::{
    FcPath, FcPort, FcPortState, FcTarget, FcTargetState, MAX_FC_PATHS, MAX_FC_PORTS,
    MAX_FC_TARGETS, SanPathState,
};
use orbivisor_types::san::wwn;
use tokio::sync::{Semaphore, watch};

/// 이만큼 기다려도 끝나지 않는 다시 읽기는 두고 넘어간다.
const SCAN_WAIT: Duration = Duration::from_secs(20);
/// 커널은 NVMe 다시 읽기를 줄만 세우고 끝을 알리지 않는다: 이만큼 기다린 뒤에 크기를 잰다.
const NVME_SCAN: Duration = Duration::from_secs(2);
/// sysfs 읽기 하나를 기다리는 시간
pub(crate) const READ_WAIT: Duration = Duration::from_secs(10);
/// NVMe/FC 서브시스템에 붙이는 `nvme-cli`의 udev 규칙
const NVME_RULE: &str = "70-nvmf-autoconnect.rules";

/// 답하지 않는 드라이버에 막힌 작업은 멈출 수 없다. 이만큼 막히면 더 시작하지 않아, 막힌 스레드가 데몬에 쌓이지 않는다.
static WORK: Semaphore = Semaphore::const_new(4);
/// 지표는 자주 읽으므로 따로 센다: 막힌 드라이버를 되풀이해 읽어 위의 자리를 다 차지하지 않는다.
static COUNTERS: Semaphore = Semaphore::const_new(1);

/// sysfs를 읽거나 쓰는 `work`를 따로 돌리고 [`READ_WAIT`]까지 기다린다. 끝나지 않으면 없다.
pub(crate) async fn bounded<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    bounded_by(&WORK, READ_WAIT, work).await
}

/// [`fc_counters`]를 잠깐만 기다린다. 앞의 읽기가 막혀 있으면 없다.
pub(crate) async fn counters(root: PathBuf) -> Option<Vec<FcCounters>> {
    bounded_by(&COUNTERS, Duration::from_secs(3), move || {
        fc_counters(&root)
    })
    .await
}

async fn bounded_by<T: Send + 'static>(
    limit: &'static Semaphore,
    wait: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let run = async {
        let permit = limit.acquire().await.ok()?;
        let run = move || {
            let _permit = permit;
            work()
        };
        tokio::task::spawn_blocking(run).await.ok()
    };
    tokio::time::timeout(wait, run).await.ok().flatten()
}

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
    let mut ports = all_ports(root);
    for port in &mut ports {
        port.truncated = port.targets.len() > MAX_FC_TARGETS;
        port.targets.truncate(MAX_FC_TARGETS);
    }
    ports.truncate(MAX_FC_PORTS);
    ports
}

/// 자르지 않은 포트와 대상
fn all_ports(root: &Path) -> Vec<FcPort> {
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
            Some(FcPort {
                wwpn: wwn(&read(&dir.join("port_name"))?)?,
                wwnn: wwn(&read(&dir.join("node_name"))?)?,
                state,
                // 링크가 없으면 `unknown`
                speed: read(&dir.join("speed")).filter(|s| {
                    s.len() <= 32 && s.starts_with(|c: char| c.is_ascii_digit()) && s.is_ascii()
                }),
                targets,
                truncated: false,
                seen_online: false,
            })
        })
        .collect();
    ports.sort_by(|a, b| a.wwpn.cmp(&b.wwpn));
    ports
}

/// FC 포트 하나의 누적 오류(드라이버를 올린 뒤부터). 드라이버가 세지 않는 값은 없다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FcCounters {
    pub wwpn: String,
    pub online: bool,
    pub link_failures: Option<u64>,
    pub crc_errors: Option<u64>,
    pub signal_losses: Option<u64>,
}

/// 이 노드 FC 포트의 상태와 누적 오류(WWPN 순)
pub fn fc_counters(root: &Path) -> Vec<FcCounters> {
    let mut ports: Vec<FcCounters> = hosts(root)
        .iter()
        .filter_map(|host| {
            let dir = root.join("sys/class/fc_host").join(host);
            let count = |name: &str| {
                let text = read(&dir.join("statistics").join(name))?;
                let value = u64::from_str_radix(text.strip_prefix("0x")?, 16).ok()?;
                // 커널은 드라이버가 세지 않는 값을 -1로 낸다.
                (value != u64::MAX).then_some(value)
            };
            Some(FcCounters {
                wwpn: wwn(&read(&dir.join("port_name"))?)?,
                online: read(&dir.join("port_state"))? == "Online",
                link_failures: count("link_failure_count"),
                crc_errors: count("invalid_crc_count"),
                signal_losses: count("loss_of_signal_count"),
            })
        })
        .collect();
    ports.sort_by(|a, b| a.wwpn.cmp(&b.wwpn));
    ports.truncate(MAX_FC_PORTS);
    ports
}

/// SCSI 디스크 `disk`(`sdb`)가 FC로 붙었으면 그 호스트와 원격 포트(`host1`, `rport-1:0-0`)
fn scsi_ends(root: &Path, disk: &str) -> Option<(String, String)> {
    let device = root.join("sys/class/block").join(disk).join("device");
    let real = std::fs::canonicalize(device).ok()?;
    let part = |wanted: fn(&str) -> bool| {
        real.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .find(|c| wanted(c))
    };
    let rport = part(|c| c.starts_with("rport-"))?;
    Some((part(|c| host_number(c).is_some())?, rport))
}

/// NVMe 컨트롤러 주소(`traddr=nn-0x…:pn-0x…,host_traddr=nn-0x…:pn-0x…`)에서 `key`의 WWPN
fn nvme_wwpn(address: &str, key: &str) -> Option<String> {
    let value = address
        .split(',')
        .find_map(|part| part.trim().strip_prefix(key)?.strip_prefix('='))?;
    wwn(value.rsplit_once("pn-")?.1)
}

/// 디스크 하나의 FC 경로(이 노드의 WWPN, 대상 WWPN, 상태). SCSI 디스크는 하나, 커널 다중 경로 NVMe는 컨트롤러마다 하나다.
fn disk_paths(root: &Path, disk: &str) -> Vec<(String, String, SanPathState)> {
    let device = root.join("sys/class/block").join(disk).join("device");
    if disk.starts_with("nvme") {
        // 다중 경로가 꺼져 있으면 `device`가 컨트롤러다.
        let mut controllers = vec![device.clone()];
        controllers.extend(names(&device).iter().map(|n| device.join(n)));
        return controllers
            .iter()
            .filter(|c| read(&c.join("transport")).as_deref() == Some("fc"))
            .filter_map(|c| {
                let address = read(&c.join("address"))?;
                let state = match read(&c.join("state"))?.as_str() {
                    "live" => SanPathState::Live,
                    "new" | "connecting" | "resetting" => SanPathState::Connecting,
                    _ => SanPathState::Down,
                };
                Some((
                    nvme_wwpn(&address, "host_traddr")?,
                    nvme_wwpn(&address, "traddr")?,
                    state,
                ))
            })
            .collect();
    }
    let path = || {
        let (host, rport) = scsi_ends(root, disk)?;
        let port = root.join("sys/class/fc_host").join(host);
        let target = root.join("sys/class/fc_remote_ports").join(rport);
        let state = match read(&device.join("state"))?.as_str() {
            "running" => SanPathState::Live,
            "blocked" => SanPathState::Connecting,
            _ => SanPathState::Down,
        };
        Some((
            wwn(&read(&port.join("port_name"))?)?,
            wwn(&read(&target.join("port_name"))?)?,
            state,
        ))
    };
    path().into_iter().collect()
}

/// LUN(WWID)마다 FC로 붙은 SCSI 디스크들
fn fc_luns(root: &Path) -> BTreeMap<String, Vec<String>> {
    let block = root.join("sys/class/block");
    let mut luns: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for disk in names(&block) {
        if disk.starts_with("sd")
            && scsi_ends(root, &disk).is_some()
            && let Some(wwid) = read(&block.join(&disk).join("device/wwid"))
        {
            luns.entry(wwid).or_default().push(disk);
        }
    }
    luns
}

/// 디스크 `disks`로 가는 FC 경로(포트·대상 순). 같은 LUN으로 가지만 `disks`에 없는 경로는 묶이지 않아 쓰지 못하므로 `down`이다.
///
/// `before`에 있다가 사라진 경로도 `down`으로 남긴다: 커널은 오래 끊긴 경로의 장치를, NVMe면 대상까지, 고장 난 HBA면 포트까지 지우므로
/// 남은 것만 세면 온전해 보인다. 새 경로가 생겨도 그 자리를 채운 것인지 더한 것인지 알 수 없으므로 관리자가 받아들일 때까지 둔다. LUN만 거둔
/// 대상(보이는데 LUN이 없음)은 남기지 않는다. 받아들인 경로는 커널에서 사라지면 잊고, 남아 있으면 살아날 때까지 그렇게 적는다. LUN 하나라도
/// 그 경로를 쓰고 있으면 받아들이지 않는다: 그것까지 끊겨도 모르게 된다.
pub fn fc_paths(root: &Path, disks: &[String], before: &[FcPath]) -> Vec<FcPath> {
    let mut paths: BTreeMap<(String, String), SanPathState> = BTreeMap::new();
    let mut used = BTreeSet::new();
    for (port, target, state) in disks.iter().flat_map(|d| disk_paths(root, d)) {
        if state == SanPathState::Live {
            used.insert((port.clone(), target.clone()));
        }
        let worst = paths.entry((port, target)).or_insert(state);
        *worst = state.max(*worst);
    }
    let loose = fc_luns(root)
        .into_values()
        .filter(|lun| lun.iter().any(|d| disks.contains(d)))
        .flatten()
        .filter(|d| !disks.contains(d));
    for (port, target, _) in loose.flat_map(|d| disk_paths(root, &d)) {
        // 같은 포트와 대상으로 다른 LUN은 온전할 수 있다.
        paths.insert((port, target), SanPathState::Down);
    }
    let ports = all_ports(root);
    let withdrawn = |gone: &FcPath| {
        let there = |t: &FcTarget| t.wwpn == gone.target && t.state == FcTargetState::Online;
        ports.iter().any(|p| {
            p.wwpn == gone.port && p.state == FcPortState::Online && p.targets.iter().any(there)
        })
    };
    for gone in before.iter().filter(|p| !p.accepted && !withdrawn(p)) {
        // 대상 이름을 바꿔 가며 보이는 배열이 노드 상태를 끝없이 키우지 못한다.
        if paths.len() >= MAX_FC_PATHS {
            break;
        }
        let key = (gone.port.clone(), gone.target.clone());
        paths.entry(key).or_insert(SanPathState::Down);
    }
    let accepted = |path: &(String, String)| {
        let mut before = before.iter();
        !used.contains(path) && before.any(|b| b.accepted && b.port == path.0 && b.target == path.1)
    };
    paths
        .into_iter()
        .take(MAX_FC_PATHS)
        .map(|(path, state)| FcPath {
            accepted: accepted(&path),
            port: path.0,
            target: path.1,
            state,
        })
        .collect()
}

/// 디스크 `disks`의 LUN 가운데 FC 경로가 둘 이상인데 multipath 장치로 묶이지 않은 것이 있는지
pub fn unbundled(root: &Path, disks: &[String]) -> bool {
    let block = root.join("sys/class/block");
    let bundled = |disk: &String| {
        names(&block.join(disk).join("holders")).iter().any(|h| {
            read(&block.join(h).join("dm/uuid")).is_some_and(|uuid| uuid.starts_with("mpath-"))
        })
    };
    fc_luns(root).values().any(|lun| {
        lun.len() > 1 && lun.iter().any(|d| disks.contains(d)) && !lun.iter().any(bundled)
    })
}

/// 디스크 `disks`의 볼륨 그룹을 이미 쓰고 있는지(켜진 LV가 쥐었다). multipath 장치는 그 위를 본다.
pub fn held(root: &Path, disks: &[String]) -> bool {
    let block = root.join("sys/class/block");
    let holders = |d: &str| names(&block.join(d).join("holders"));
    let mpath = |h: &str| {
        read(&block.join(h).join("dm/uuid")).is_some_and(|uuid| uuid.starts_with("mpath-"))
    };
    let used = |h: &String| !mpath(h) || !holders(h).is_empty();
    disks.iter().any(|d| holders(d).iter().any(used))
}

pub(crate) const NO_ANSWER: &str = "the FC adapters do not answer";

/// 다시 읽게 할 sysfs 파일과 쓸 값
type Pokes = Vec<(PathBuf, &'static str)>;

/// 호스트(`host1`)·NVMe 컨트롤러마다 다시 읽게 할 것: FC 포트는 새 LUN, 이미 보이는 SAN 디스크는 크기
fn pokes(root: &Path) -> BTreeMap<String, Pokes> {
    let mut all: BTreeMap<String, Pokes> = BTreeMap::new();
    for host in hosts(root) {
        let scan = root.join("sys/class/scsi_host").join(&host).join("scan");
        all.entry(host).or_default().push((scan, "- - -\n"));
    }
    let block = root.join("sys/class/block");
    for disk in names(&block) {
        if crate::luns::san_wwid(root, &disk).is_none() {
            continue;
        }
        let device = block.join(&disk).join("device");
        if disk.starts_with("nvme") {
            // 다중 경로면 `device`가 서브시스템이고 컨트롤러는 그 아래에 있다.
            let mut controllers = vec![device.clone()];
            controllers.extend(names(&device).iter().map(|n| device.join(n)));
            for at in controllers {
                let file = at.join("rescan_controller");
                let real = std::fs::canonicalize(&at).unwrap_or(at);
                if let Some(name) = real.file_name().filter(|_| file.exists()) {
                    all.entry(name.to_string_lossy().into_owned())
                        .or_insert_with(|| vec![(file, "1\n")]);
                }
            }
        } else if let Ok(real) = std::fs::canonicalize(&device) {
            let host = real
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .find(|c| host_number(c).is_some());
            if let Some(host) = host {
                let rescan = (device.join("rescan"), "1\n");
                all.entry(host).or_default().push(rescan);
            }
        }
    }
    all
}

/// 다시 읽는 중인 호스트와 그 끝(보내는 쪽이 사라진다). 끝나지 않은 호스트에 또 쓰면 막힌 스레드가 쌓인다.
static SCANNING: LazyLock<Mutex<BTreeMap<PathBuf, watch::Receiver<()>>>> =
    LazyLock::new(Default::default);

/// 배열에 나중에 더한 LUN과 키운 크기가 보이게 FC 포트와 SAN 디스크를 다시 읽는다. 알릴 것(답하지 않는 포트, 빠진 꾸러미)이 있으면 돌려준다.
pub async fn rescan(root: &Path) -> Option<String> {
    rescan_within(root, SCAN_WAIT).await
}

async fn rescan_within(root: &Path, wait: Duration) -> Option<String> {
    let at = root.to_path_buf();
    let Some(pokes) = bounded(move || pokes(&at)).await else {
        return Some(NO_ANSWER.into());
    };
    let has_nvme = pokes.keys().any(|name| name.starts_with("nvme"));
    let mut running = Vec::new();
    let mut slow = Vec::new();
    for (host, files) in pokes {
        let key = root.join(&host);
        let (done, finished) = watch::channel(());
        {
            let mut scanning = SCANNING.lock().unwrap();
            // 다른 훑어보기가 이미 시켰으면 그 끝을 함께 기다린다.
            if let Some(finished) = scanning.get(&key) {
                running.push((host, finished.clone()));
                continue;
            }
            scanning.insert(key.clone(), finished.clone());
        }
        let name = host.clone();
        let busy = key.clone();
        // 답하지 않는 배열에서는 쓰기가 오래 막힌다: 데몬의 스레드 풀을 쓰지 않는다.
        let thread = std::thread::Builder::new()
            .name("san-scan".into())
            .spawn(move || {
                for (file, text) in files {
                    let written = std::fs::OpenOptions::new()
                        .write(true)
                        .open(&file)
                        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
                    if let Err(error) = written {
                        tracing::warn!(host = %name, file = %file.display(), %error, "san rescan failed");
                    }
                }
                SCANNING.lock().unwrap().remove(&busy);
                drop(done);
            });
        match thread {
            Ok(_) => running.push((host, finished)),
            Err(error) => {
                tracing::warn!(%host, %error, "cannot start a san rescan");
                SCANNING.lock().unwrap().remove(&key);
            }
        }
    }
    let until = tokio::time::Instant::now() + wait;
    for (host, mut finished) in running {
        let end = async { while finished.changed().await.is_ok() {} };
        if tokio::time::timeout_at(until, end).await.is_err() {
            slow.push(host);
        }
    }
    if has_nvme {
        tokio::time::sleep(wait.min(NVME_SCAN)).await;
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
    let at = root.to_path_buf();
    let Some(ports) = bounded(move || all_ports(&at)).await else {
        return Some(NO_ANSWER.into());
    };
    let has_nvme = ports
        .iter()
        .flat_map(|p| &p.targets)
        .any(|t| t.nvme && t.state == FcTargetState::Online);
    if !has_nvme || !discovery.exists() {
        return None;
    }
    // 규칙이 부르는 `nvme`는 이름 파일이 없으면 붙을 때마다 새 이름을 지어, 배열이 경로마다 다른 호스트로 본다.
    let names = crate::nvme::NvmeFs {
        sys: root.join("sys"),
        etc: root.join("etc/nvme"),
        fabrics: root.join("dev/nvme-fabrics"),
    };
    match bounded(move || names.host_identity()).await {
        Some(Ok(_)) => {}
        Some(Err(e)) => return Some(e),
        None => return Some(NO_ANSWER.into()),
    }
    let rule = |dir: &str| root.join(dir).join(NVME_RULE).exists();
    if !rule("usr/lib/udev/rules.d") && !rule("etc/udev/rules.d") {
        return Some(
            "the array offers NVMe over FC; install the package nvme-cli to connect to it".into(),
        );
    }
    match bounded(move || std::fs::write(discovery, "add\n")).await {
        Some(Ok(())) => {
            // 규칙은 systemd 유닛으로 붙이고 끝을 알리지 않는다.
            tokio::time::sleep(Duration::from_secs(3)).await;
            let sys = root.join("sys");
            bounded(move || crate::nvme::hide_secrets(&sys)).await;
            None
        }
        Some(Err(e)) => Some(format!("cannot look for NVMe over FC: {e}")),
        None => Some(NO_ANSWER.into()),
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

    /// FC로 붙은 SCSI 디스크
    fn disk(root: &Path, name: &str, host: u32, rport: &str, wwid: &str, state: &str) {
        let at = format!("sys/devices/pci0/host{host}/{rport}/target{host}:0:0/{name}");
        write(root, &format!("{at}/wwid"), &format!("{wwid}\n"));
        write(root, &format!("{at}/state"), &format!("{state}\n"));
        let block = root.join("sys/class/block").join(name);
        std::fs::create_dir_all(&block).unwrap();
        std::os::unix::fs::symlink(root.join(at), block.join("device")).unwrap();
    }

    fn two_paths(root: &Path) {
        host(root, 1, "0x500143800000000a", "Online", "32 Gbit");
        host(root, 2, "0x500143800000000b", "Online", "32 Gbit");
        for n in [1, 2] {
            let wwpn = format!("0x500600000000000{n}");
            remote(
                root,
                &format!("rport-{n}:0-0"),
                &wwpn,
                "Online",
                "FCP Target",
            );
            let name = ["sdb", "sdc"][n - 1];
            disk(
                root,
                name,
                n as u32,
                &format!("rport-{n}:0-0"),
                "naa.aa",
                "running",
            );
        }
    }

    fn states(paths: &[FcPath]) -> Vec<(&str, &str, SanPathState)> {
        paths
            .iter()
            .map(|p| (&p.port[21..], &p.target[21..], p.state))
            .collect()
    }

    #[test]
    fn counters_the_driver_does_not_keep_are_absent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(fc_counters(root), []);
        host(root, 1, "0x500143800000000a", "Linkdown", "unknown");
        let at = "sys/class/fc_host/host1/statistics";
        write(root, &format!("{at}/link_failure_count"), "0x1f\n");
        let unknown = "0xffffffffffffffff\n";
        write(root, &format!("{at}/invalid_crc_count"), unknown);
        assert_eq!(
            fc_counters(root),
            [FcCounters {
                wwpn: "50:01:43:80:00:00:00:0a".into(),
                online: false,
                link_failures: Some(31),
                crc_errors: None,
                signal_losses: None,
            }]
        );
    }

    #[test]
    fn a_path_that_vanished_with_its_port_stays_down() {
        use SanPathState::*;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        two_paths(root);
        // 로컬 디스크는 경로가 아니다.
        write(root, "sys/class/block/sda/device/state", "running\n");
        let disks = ["sda", "sdb", "sdc"].map(String::from);
        let whole = fc_paths(root, &disks, &[]);
        assert_eq!(states(&whole), [("0a", "01", Live), ("0b", "02", Live)]);
        // 막 끊김 → 커널이 장치를 지움
        disk(root, "sdd", 2, "rport-2:0-0", "naa.bb", "blocked");
        let more = ["sdb", "sdc", "sdd"].map(String::from);
        let worst = fc_paths(root, &more, &whole);
        assert_eq!(
            states(&worst),
            [("0a", "01", Live), ("0b", "02", Connecting)]
        );
        let port = "sys/class/fc_host/host2/port_state";
        write(root, port, "Linkdown\n");
        std::fs::remove_dir_all(root.join("sys/class/block/sdc")).unwrap();
        let left = ["sdb".to_string()];
        let cut = fc_paths(root, &left, &whole);
        assert_eq!(states(&cut), [("0a", "01", Live), ("0b", "02", Down)]);
        // 포트는 돌아왔으나 대상이 없음
        write(root, port, "Online\n");
        let target = "sys/class/fc_remote_ports/rport-2:0-0/port_state";
        write(root, target, "Not Present\n");
        assert_eq!(fc_paths(root, &left, &cut), cut);
        // NVMe면 커널이 대상까지 지운다. 노드를 다시 시작해도 그렇다.
        let remote_port = root.join("sys/class/fc_remote_ports/rport-2:0-0");
        std::fs::remove_dir_all(&remote_port).unwrap();
        assert_eq!(fc_paths(root, &left, &cut), cut);
        remote(
            root,
            "rport-2:0-0",
            "0x5006000000000002",
            "Not Present",
            "FCP Target",
        );
        // 받아들인 경로는 커널에 남아 있는 동안만 적고, 살아나면 다시 센다.
        let mut accepted = cut.clone();
        accepted[1].accepted = true;
        assert_eq!(
            states(&fc_paths(root, &left, &accepted)),
            [("0a", "01", Live)]
        );
        let dead = fc_paths(root, &["sdb".into(), "sdd".into()], &accepted);
        assert_eq!(
            states(&dead),
            [("0a", "01", Live), ("0b", "02", Connecting)]
        );
        assert!(dead[1].accepted && !dead[1].is_missing());
        write(root, "sys/class/block/sdd/device/state", "running\n");
        let back = fc_paths(root, &["sdb".into(), "sdd".into()], &dead);
        assert_eq!(back, whole);
        // 같은 포트에 새 경로가 생겨도 끊긴 경로를 대신하지 않는다: 받아들여야 잊는다.
        remote(
            root,
            "rport-2:0-1",
            "0x5006000000000003",
            "Online",
            "FCP Target",
        );
        disk(root, "sde", 2, "rport-2:0-1", "naa.aa", "running");
        let moved = ["sdb", "sde"].map(String::from);
        let now = [("0a", "01", Live), ("0b", "02", Down), ("0b", "03", Live)];
        assert_eq!(states(&fc_paths(root, &moved, &cut)), now);
        assert_eq!(states(&fc_paths(root, &moved, &accepted)), [now[0], now[2]]);
        std::fs::remove_dir_all(root.join("sys/class/block/sde")).unwrap();
        // 대상은 보이나 LUN을 거뒀다.
        write(root, target, "Online\n");
        assert_eq!(states(&fc_paths(root, &left, &cut)), [("0a", "01", Live)]);
        // HBA가 통째로 사라졌다.
        std::fs::remove_dir_all(root.join("sys/class/fc_host/host2")).unwrap();
        assert_eq!(fc_paths(root, &left, &cut), cut);
    }

    /// LUN 하나만 잃은 경로를 받아들이면 나머지가 끊겨도 모른다.
    #[test]
    fn a_path_another_lun_uses_is_not_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        two_paths(root);
        disk(root, "sdd", 2, "rport-2:0-0", "naa.bb", "offline");
        let disks = ["sdb", "sdc", "sdd"].map(String::from);
        let mut seen = fc_paths(root, &disks, &[]);
        assert_eq!(states(&seen)[1], ("0b", "02", SanPathState::Down));
        seen[1].accepted = true;
        assert!(fc_paths(root, &disks, &seen)[1].is_missing());
        write(root, "sys/class/block/sdc/device/state", "offline\n");
        assert!(!fc_paths(root, &disks, &seen)[1].is_missing());
    }

    #[test]
    fn remembered_paths_are_capped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        two_paths(root);
        let gone = |i: usize| FcPath {
            port: "00:00:00:00:00:00:00:0a".into(),
            target: format!("{i:04}"),
            state: SanPathState::Down,
            accepted: false,
        };
        let before: Vec<_> = (0..MAX_FC_PATHS + 9).map(gone).collect();
        let now = fc_paths(root, &["sdb".into(), "sdc".into()], &before);
        assert_eq!(now.len(), MAX_FC_PATHS);
        // 커널에 보이는 경로가 먼저다.
        let live = now.iter().filter(|p| p.state == SanPathState::Live);
        assert_eq!(live.count(), 2);
    }

    /// 묶이지 않은 경로는 보여도 쓰지 못한다: 쓰는 경로가 끊기면 풀이 멈춘다.
    #[test]
    fn a_loose_path_does_not_count() {
        use SanPathState::*;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        two_paths(root);
        let seen = fc_paths(root, &["sdb".into()], &[]);
        assert_eq!(states(&seen), [("0a", "01", Live), ("0b", "02", Down)]);
        let both = fc_paths(root, &["sdb".into(), "sdc".into()], &seen);
        assert_eq!(states(&both), [("0a", "01", Live), ("0b", "02", Live)]);
    }

    #[test]
    fn nvme_controllers_are_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = "sys/class/block/nvme0n1/device";
        write(root, &format!("{at}/subsysnqn"), "nqn.x\n");
        for (name, transport, state, address) in [
            (
                "nvme0",
                "fc",
                "live",
                "traddr=nn-0x2000000000000001:pn-0x5006000000000001,host_traddr=nn-0x2000000000000002:pn-0x500143800000000a",
            ),
            (
                "nvme1",
                "fc",
                "connecting",
                "traddr=nn-0x2000000000000001:pn-0x5006000000000002,host_traddr=nn-0x2000000000000002:pn-0x500143800000000b",
            ),
            ("nvme2", "tcp", "live", "traddr=10.0.0.1,trsvcid=4420"),
            ("nvme3", "fc", "live", "traddr=<b>"),
        ] {
            write(root, &format!("{at}/{name}/transport"), transport);
            write(root, &format!("{at}/{name}/state"), state);
            write(root, &format!("{at}/{name}/address"), address);
        }
        assert_eq!(
            states(&fc_paths(root, &["nvme0n1".into()], &[])),
            [
                ("0a", "01", SanPathState::Live),
                ("0b", "02", SanPathState::Connecting)
            ]
        );
    }

    #[test]
    fn only_a_lun_with_loose_paths_is_unbundled() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mine = ["sdb".to_string()];
        let unbundled = |root: &Path| unbundled(root, &mine);
        assert!(!unbundled(root));
        two_paths(root);
        assert!(unbundled(root));
        // 이 풀의 것이 아닌 LUN
        assert!(!super::unbundled(root, &["sdx".into()]));
        // LVM이 바로 쓰는 것은 묶인 것이 아니다.
        write(root, "sys/class/block/sdb/holders/dm-0", "");
        write(root, "sys/class/block/dm-0/dm/uuid", "LVM-x\n");
        assert!(unbundled(root));
        write(root, "sys/class/block/dm-0/dm/uuid", "mpath-3600\n");
        assert!(!unbundled(root));
        // 경로가 하나인 LUN
        disk(root, "sdd", 1, "rport-1:0-0", "naa.bb", "running");
        assert!(!unbundled(root));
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

    #[tokio::test]
    async fn san_disks_read_their_size_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        disk(root, "sdb", 3, "session1", "naa.aa", "running");
        disk(root, "sda", 0, "ata1", "naa.local", "running");
        for name in ["sda", "sdb"] {
            write(root, &format!("sys/class/block/{name}/device/rescan"), "");
        }
        for (name, transport) in [("nvme0", "pcie"), ("nvme1", "tcp")] {
            let at = format!("sys/class/block/{name}n1");
            write(root, &format!("{at}/wwid"), "uuid.cc\n");
            write(root, &format!("{at}/device/{name}/transport"), transport);
            let file = format!("{at}/device/{name}/rescan_controller");
            write(root, &file, "");
        }
        assert_eq!(rescan(root).await, None);
        let text =
            |path: &str| std::fs::read_to_string(root.join("sys/class/block").join(path)).unwrap();
        assert_eq!(text("sdb/device/rescan"), "1\n");
        assert_eq!(text("nvme1n1/device/nvme1/rescan_controller"), "1\n");
        // 로컬 디스크는 건드리지 않는다.
        assert_eq!(text("sda/device/rescan"), "");
        assert_eq!(text("nvme0n1/device/nvme0/rescan_controller"), "");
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
        // 막힌 쓰기는 하나뿐이고, 함께 기다리던 훑어보기는 그것이 끝나면 끝난다.
        let read = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let read = move || std::fs::read_to_string(scan).unwrap();
            tokio::task::spawn_blocking(read).await.unwrap()
        };
        let (said, read) = tokio::join!(rescan_within(root, SCAN_WAIT), read);
        assert_eq!(read, "- - -\n");
        assert_eq!(said, None);
    }

    #[tokio::test]
    async fn stuck_reads_do_not_pile_up() {
        static LIMIT: Semaphore = Semaphore::const_new(2);
        let started = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Arc::new(Mutex::new(wait));
        let short = Duration::from_millis(50);
        for _ in 0..5 {
            let (started, wait) = (started.clone(), wait.clone());
            let stuck = move || {
                started.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = wait.lock().unwrap().recv();
            };
            assert_eq!(bounded_by(&LIMIT, short, stuck).await, None);
        }
        assert_eq!(started.load(std::sync::atomic::Ordering::SeqCst), 2);
        // 풀리면 다시 읽는다.
        drop(release);
        assert_eq!(bounded_by(&LIMIT, READ_WAIT, || 7).await, Some(7));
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
        let names = root.join("etc/nvme");
        assert!(!names.exists());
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
        // 배열에 등록할 이름은 `nvme-cli`를 깔기 전에 정해 두고 바꾸지 않는다.
        let nqn = || std::fs::read_to_string(names.join("hostnqn")).unwrap();
        let first = nqn();
        assert!(first.starts_with("nqn.2014-08.org.nvmexpress:uuid:"));
        write(root, &format!("usr/lib/udev/rules.d/{NVME_RULE}"), "");
        // 규칙이 붙인 연결의 키를 커널은 누구나 읽게 둔다.
        let key = "sys/class/nvme/nvme0/dhchap_secret";
        write(root, key, "DHHC-1:00:x:");
        assert_eq!(rescan(root).await, None);
        assert_eq!(text(), "add\n");
        assert_eq!(nqn(), first);
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(root.join(key)).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
    }
}
