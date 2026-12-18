//! Linux: 파일 시스템 목록·얼리기(FIFREEZE/FITHAW)·지표(/proc, 켜진 vCPU·메모리는 sysfs)·끄기·비밀번호(chpasswd).

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use super::statvfs;
use crate::parse::{self, CpuTimes, Mount, cpu_percent, round2};
use crate::proto::{CmdError, MAX_FILESYSTEMS, MAX_PROCESSES, cap};

/// `_IOWR('X', 119, int)`·`_IOWR('X', 120, int)` — x86_64·aarch64 같음
const FIFREEZE: u32 = 0xC004_5877;
const FITHAW: u32 = 0xC004_5878;

/// os-release 내용(`/etc/os-release`, 없으면 `/usr/lib/os-release`)
pub fn os_release_text() -> Option<String> {
    std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .ok()
}

pub fn hardware_address(name: &str) -> Option<String> {
    let mac = std::fs::read_to_string(format!("/sys/class/net/{name}/address")).ok()?;
    let mac = mac.trim();
    (!mac.is_empty()).then(|| cap(mac))
}

fn mounts() -> Result<Vec<Mount>, CmdError> {
    std::fs::read_to_string("/proc/self/mountinfo")
        .map(|t| parse::mountinfo(&t))
        .map_err(|e| CmdError::generic(format!("cannot read /proc/self/mountinfo: {e}")))
}

/// 장치 이름(`/sys/dev/block/<major>:<minor>`가 가리키는 이름, 없으면 원천의 끝 이름) — qemu-ga `name`과 같음
fn device_name(m: &Mount) -> String {
    std::fs::read_link(format!("/sys/dev/block/{}:{}", m.major, m.minor))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .or_else(|| m.source.rsplit('/').next().map(str::to_string))
        .unwrap_or_default()
}

/// `guest-get-fsinfo`: 디스크 위 마운트마다 `{name, mountpoint, type, used-bytes, total-bytes, disk}`(64개까지)
pub fn fsinfo() -> Result<Value, CmdError> {
    Ok(Value::Array(
        mounts()?
            .iter()
            .filter(|m| m.is_disk())
            .take(MAX_FILESYSTEMS)
            .map(|m| {
                let mut fs = json!({
                    "name": cap(device_name(m)),
                    "mountpoint": cap(m.mountpoint.clone()),
                    "type": cap(m.fstype.clone()),
                    "disk": [],
                });
                if let Some((used, total)) = statvfs(&m.mountpoint) {
                    fs["used-bytes"] = json!(used);
                    fs["total-bytes"] = json!(total);
                }
                fs
            })
            .collect(),
    ))
}

fn ioctl_on(path: &str, request: u32) -> std::io::Result<()> {
    let f = File::open(path)?;
    // SAFETY: FIFREEZE·FITHAW는 인자를 읽지 않는다(0). 파일은 이 호출 동안 열려 있다.
    let r = unsafe { libc::ioctl(f.as_raw_fd(), request as libc::Ioctl, 0) };
    if r < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// 디스크 파일 시스템을 마운트 차례 거꾸로 얼린다(읽기 전용·네트워크·가상 fs 건너뜀) → 얼린 수. 이미 얼었거나(EBUSY — 같은
/// 장치의 두 번째 마운트) 얼리기를 모르는 fs(EOPNOTSUPP)는 건너뛴다. 다른 실패면 모두 녹이고 오류다.
pub fn freeze() -> Result<u64, CmdError> {
    let mut n = 0;
    for m in mounts()?.iter().rev().filter(|m| m.freezable()) {
        match ioctl_on(&m.mountpoint, FIFREEZE) {
            Ok(()) => n += 1,
            Err(e) if matches!(e.raw_os_error(), Some(libc::EBUSY | libc::EOPNOTSUPP)) => {}
            Err(e) => {
                thaw();
                return Err(CmdError::generic(format!(
                    "failed to freeze {}: {e}",
                    m.mountpoint
                )));
            }
        }
    }
    Ok(n)
}

/// 얼릴 대상 fs를 모두 녹인다 → 녹인 수. 얼지 않은 fs(EINVAL)와 다른 실패는 건너뛴다(qemu-ga처럼 늘 성공).
pub fn thaw() -> u64 {
    let Ok(list) = mounts() else {
        return 0;
    };
    list.iter()
        .filter(|m| m.freezable())
        .filter(|m| ioctl_on(&m.mountpoint, FITHAW).is_ok())
        .count() as u64
}

/// 지표의 앞 표본(CPU 사용률은 두 표본 사이)
#[derive(Debug, Default)]
pub struct MetricsState {
    prev: Option<Sample>,
}

#[derive(Debug)]
struct Sample {
    cpu: CpuTimes,
    procs: HashMap<u32, u64>,
}

impl MetricsState {
    /// 에이전트가 뜰 때 첫 표본을 잡아 둔다(첫 `orbivisor-metrics`도 사용률을 낸다).
    pub fn new() -> Self {
        let prev = read_stat().ok().map(|(cpu, _)| Sample {
            cpu,
            procs: processes()
                .into_iter()
                .map(|(pid, p)| (pid, p.ticks))
                .collect(),
        });
        Self { prev }
    }
}

fn read_stat() -> Result<(CpuTimes, usize), CmdError> {
    let text = std::fs::read_to_string("/proc/stat")
        .map_err(|e| CmdError::generic(format!("cannot read /proc/stat: {e}")))?;
    parse::proc_stat(&text).ok_or_else(|| CmdError::generic("cannot parse /proc/stat"))
}

fn processes() -> Vec<(u32, parse::ProcStat)> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.filter_map(Result::ok)
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            Some((pid, parse::pid_stat(&text)?))
        })
        .collect()
}

/// `orbivisor-metrics`
pub fn metrics(state: &mut MetricsState) -> Result<Value, CmdError> {
    let (cpu, cpus) = read_stat()?;
    let procs = processes();
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let mem = parse::meminfo(&read("/proc/meminfo"));
    let load = parse::loadavg(&read("/proc/loadavg")).unwrap_or_default();
    // SAFETY: sysconf는 메모리를 건드리지 않는다.
    let page = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096);

    let prev = state.prev.take();
    let elapsed = prev
        .as_ref()
        .map(|p| cpu.total.saturating_sub(p.cpu.total))
        .unwrap_or(0);
    // 프로세스 사용률은 코어 하나 기준(top과 같음): 틱 / (전체 틱 / 코어 수)
    let per_core = elapsed as f64 / cpus as f64;
    let mut top: Vec<(f64, u64, u32, &str)> = procs
        .iter()
        .map(|(pid, p)| {
            let pct = match &prev {
                Some(s) if per_core > 0.0 => {
                    let before = s.procs.get(pid).copied().unwrap_or(0);
                    round2(100.0 * p.ticks.saturating_sub(before) as f64 / per_core)
                }
                _ => 0.0,
            };
            (pct, p.rss_pages.saturating_mul(page), *pid, p.name.as_str())
        })
        .collect();
    top.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    let top: Vec<Value> = top
        .iter()
        .take(MAX_PROCESSES)
        .map(|(pct, rss, pid, name)| json!({ "name": cap(*name), "pid": pid, "cpu_percent": pct, "rss": rss }))
        .collect();
    let cpu_pct = prev
        .as_ref()
        .map(|p| cpu_percent(p.cpu, cpu))
        .unwrap_or(0.0);

    let filesystems: Vec<Value> = mounts()?
        .iter()
        .filter(|m| m.is_disk())
        .take(crate::proto::MAX_FILESYSTEMS)
        .filter_map(|m| {
            let (used, total) = statvfs(&m.mountpoint)?;
            Some(json!({ "mountpoint": cap(m.mountpoint.clone()), "used": used, "total": total }))
        })
        .collect();

    state.prev = Some(Sample {
        cpu,
        procs: procs.iter().map(|(pid, p)| (*pid, p.ticks)).collect(),
    });
    Ok(json!({
        "cpu_percent": cpu_pct,
        "cpus": cpus,
        "mem": {
            "total": mem.total,
            "available": mem.available,
            "cached": mem.cached,
            "swap_total": mem.swap_total,
            "swap_free": mem.swap_free,
        },
        "load": load,
        "filesystems": filesystems,
        "top": top,
        "hotplug": crate::online::summary(Path::new(crate::online::SYSFS)),
    }))
}

/// 게스트를 끈다(`powerdown`·`reboot`·`halt`). `/sbin/shutdown`이 없으면(busybox) `/sbin/poweroff` 따위.
pub fn shutdown(mode: &str) -> Result<(), CmdError> {
    let (flag, alt) = match mode {
        "powerdown" => ("-P", "/sbin/poweroff"),
        "reboot" => ("-r", "/sbin/reboot"),
        _ => ("-H", "/sbin/halt"),
    };
    let mut cmd = if Path::new("/sbin/shutdown").exists() {
        let mut c = Command::new("/sbin/shutdown");
        c.args([flag, "+0", "hypervisor initiated shutdown"]);
        c
    } else {
        Command::new(alt)
    };
    let status = cmd
        .stdin(Stdio::null())
        .status()
        .map_err(|e| CmdError::generic(format!("cannot run shutdown: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(CmdError::generic(format!("shutdown failed: {status}")))
    }
}

/// `chpasswd`(해시면 `-e`)로 비밀번호를 바꾼다. 비밀번호는 오류에 넣지 않는다.
pub fn set_password(user: &str, password: &str, crypted: bool) -> Result<(), CmdError> {
    let mut cmd = Command::new("chpasswd");
    if crypted {
        cmd.arg("-e");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| CmdError::generic(format!("cannot run chpasswd: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(format!("{user}:{password}\n").as_bytes());
    }
    let status = child
        .wait()
        .map_err(|e| CmdError::generic(format!("chpasswd: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(CmdError::generic(format!("chpasswd failed: {status}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FIFREEZE는 root가 필요하다(나중에 `linux-kvm` 탐침에서 루프 장치로).
    #[test]
    #[ignore = "needs root"]
    fn freeze_and_thaw_as_root() {
        let n = freeze().unwrap();
        assert!(n > 0);
        assert!(thaw() >= n);
    }

    #[test]
    fn metrics_read_this_machine() {
        let mut s = MetricsState::new();
        let m = metrics(&mut s).unwrap();
        assert!(m["cpus"].as_u64().unwrap() >= 1);
        assert!(m["mem"]["total"].as_u64().unwrap() > 0);
        assert!(m["top"].as_array().unwrap().len() <= MAX_PROCESSES);
        assert_eq!(m["load"].as_array().unwrap().len(), 3);
        // /proc/stat의 CPU는 켜진 CPU다(sysfs와 같은 수)
        assert_eq!(m["hotplug"]["cpus_online"], m["cpus"]);
        assert!(fsinfo().unwrap().is_array());
    }
}
