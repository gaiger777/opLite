//! FreeBSD: 파일 시스템 목록(getmntinfo)·지표(sysctl)·끄기(`shutdown`)·비밀번호(`pw usermod -h 0`·`-H 0`). 얼리기는 커널에
//! fsfreeze가 없어 "unsupported"다 — 드라이버가 crash-consistent 경고로 넘어간다(설계 §5.2).

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;

use serde_json::{Value, json};

use crate::parse::{self, CpuTimes, ProcSample, cpu_percent};
use crate::proto::{CmdError, MAX_FILESYSTEMS, MAX_PROCESSES, cap};

/// os-release 내용(`/etc/os-release` — FreeBSD 13부터 rc가 `/var/run/os-release`로 만든다). 없으면 `freebsd-version`으로 만든다.
pub fn os_release_text() -> Option<String> {
    std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/var/run/os-release"))
        .ok()
        .or_else(|| {
            let out = Command::new("/bin/freebsd-version")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (out.status.success() && !v.is_empty()).then(|| parse::freebsd_os_release(&v))
        })
}

fn c_str(f: &[libc::c_char]) -> String {
    // SAFETY: 커널이 채운 고정 길이 C 문자열이다. 끝 NUL이 없을 때를 막으려 길이 안에서 찾는다.
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(f.as_ptr().cast(), f.len()) };
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// getifaddrs의 AF_LINK 항목에서 그 이름의 MAC
pub fn hardware_address(name: &str) -> Option<String> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: 성공하면 head가 목록을 가리키고 freeifaddrs로 돌려준다.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return None;
    }
    let mut mac = None;
    let mut cur = head;
    while !cur.is_null() && mac.is_none() {
        // SAFETY: getifaddrs가 준 목록을 freeifaddrs 전에 읽는다.
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;
        if ifa.ifa_name.is_null() || ifa.ifa_addr.is_null() {
            continue;
        }
        // SAFETY: 이름은 NUL로 끝나고, 주소는 family가 AF_LINK면 sockaddr_dl이다.
        let same = unsafe { CStr::from_ptr(ifa.ifa_name) }.to_bytes() == name.as_bytes();
        if !same || i32::from(unsafe { (*ifa.ifa_addr).sa_family }) != libc::AF_LINK {
            continue;
        }
        let dl = unsafe { &*ifa.ifa_addr.cast::<libc::sockaddr_dl>() };
        let (start, len) = (usize::from(dl.sdl_nlen), usize::from(dl.sdl_alen));
        if len == 6 && start + len <= dl.sdl_data.len() {
            let b = &dl.sdl_data[start..start + len];
            mac = Some(
                b.iter()
                    .map(|x| format!("{:02x}", *x as u8))
                    .collect::<Vec<_>>()
                    .join(":"),
            );
        }
    }
    // SAFETY: getifaddrs가 준 목록을 한 번 돌려준다.
    unsafe { libc::freeifaddrs(head) };
    mac
}

/// 마운트 하나
struct Mount {
    source: String,
    mountpoint: String,
    fstype: String,
    /// (쓴 바이트, 전체 바이트 — root 몫 뺌)
    usage: (u64, u64),
}

/// getmntinfo로 디스크 위 파일 시스템(원천이 `/dev/`이거나 ZFS 데이터셋)
fn mounts() -> Result<Vec<Mount>, CmdError> {
    let mut buf: *mut libc::statfs = std::ptr::null_mut();
    // SAFETY: getmntinfo는 libc 안 버퍼를 가리키게 하고 개수를 돌려준다(돌려줄 필요 없음). MNT_NOWAIT는 막히지 않는다.
    let n = unsafe { libc::getmntinfo(&mut buf, libc::MNT_NOWAIT) };
    if n <= 0 || buf.is_null() {
        return Err(CmdError::generic(format!(
            "getmntinfo failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: 성공한 getmntinfo는 statfs n개를 준다.
    let list = unsafe { std::slice::from_raw_parts(buf, n as usize) };
    Ok(list
        .iter()
        .map(|s| {
            let bsize = s.f_bsize;
            let used = s.f_blocks.saturating_sub(s.f_bfree);
            let avail = u64::try_from(s.f_bavail).unwrap_or(0);
            Mount {
                source: c_str(&s.f_mntfromname),
                mountpoint: c_str(&s.f_mntonname),
                fstype: c_str(&s.f_fstypename),
                usage: (
                    used.saturating_mul(bsize),
                    (used + avail).saturating_mul(bsize),
                ),
            }
        })
        .filter(|m| m.source.starts_with("/dev/") || m.fstype == "zfs")
        .take(MAX_FILESYSTEMS)
        .collect())
}

/// `guest-get-fsinfo`: `{name, mountpoint, type, used-bytes, total-bytes, disk}`
pub fn fsinfo() -> Result<Value, CmdError> {
    Ok(Value::Array(
        mounts()?
            .into_iter()
            .map(|m| {
                let name = m.source.strip_prefix("/dev/").unwrap_or(&m.source);
                json!({
                    "name": cap(name),
                    "mountpoint": cap(m.mountpoint),
                    "type": cap(m.fstype),
                    "used-bytes": m.usage.0,
                    "total-bytes": m.usage.1,
                    "disk": [],
                })
            })
            .collect(),
    ))
}

/// FreeBSD에는 fsfreeze가 없다(UFS 스냅숏·ZFS 스냅숏은 게스트 안 일이다).
pub fn freeze() -> Result<u64, CmdError> {
    Err(CmdError::unsupported("guest-fsfreeze-freeze"))
}

/// 얼린 것이 없으니 녹인 수는 0이다(녹이기는 늘 성공).
pub fn thaw() -> u64 {
    0
}

/// sysctl 값 하나를 `T`로(크기가 맞아야 함)
fn sysctl<T: Copy + Default>(name: &str) -> Option<T> {
    let c = CString::new(name).ok()?;
    let mut v = T::default();
    let mut len = std::mem::size_of::<T>();
    // SAFETY: v의 크기를 함께 넘기고, 커널이 그만큼까지 쓴다.
    let r = unsafe {
        libc::sysctlbyname(
            c.as_ptr(),
            (&mut v as *mut T).cast(),
            &mut len,
            std::ptr::null(),
            0,
        )
    };
    (r == 0 && len == std::mem::size_of::<T>()).then_some(v)
}

/// `kern.cp_time`(user nice sys intr idle 틱)
fn cpu_times() -> Option<CpuTimes> {
    let t: [libc::c_long; 5] = sysctl("kern.cp_time")?;
    let t = t.map(|x| u64::try_from(x).unwrap_or(0));
    Some(CpuTimes {
        total: t.iter().sum(),
        idle: t[4],
    })
}

/// `kern.proc.proc`(kinfo_proc 목록) → 프로세스 표본(누적 CPU는 마이크로초). libc의 구조체 크기와 커널의 것이 다르면 비운다.
fn processes() -> Vec<ProcSample> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PROC, 0];
    let size = std::mem::size_of::<libc::kinfo_proc>();
    let mut len = 0usize;
    // SAFETY: 버퍼 없이 필요한 크기만 묻는다.
    let r = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null(),
            0,
        )
    };
    if r != 0 || len == 0 {
        return Vec::new();
    }
    // 그 사이 늘어난 프로세스를 위해 넉넉히
    let mut buf: Vec<libc::kinfo_proc> = Vec::with_capacity(len / size + 16);
    let mut len = buf.capacity() * size;
    // SAFETY: 버퍼 크기를 함께 넘기고, 커널이 쓴 바이트 수를 len에 돌려준다.
    let r = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null(),
            0,
        )
    };
    if r != 0 {
        return Vec::new();
    }
    // SAFETY: 커널이 len바이트(kinfo_proc len/size개)를 썼다.
    unsafe { buf.set_len(len / size) };
    if buf
        .first()
        .is_some_and(|k| usize::try_from(k.ki_structsize).ok() != Some(size))
    {
        return Vec::new();
    }
    // SAFETY: getpagesize는 메모리를 건드리지 않는다.
    let page = u64::try_from(unsafe { libc::getpagesize() }).unwrap_or(4096);
    buf.iter()
        .map(|k| ProcSample {
            pid: u32::try_from(k.ki_pid).unwrap_or(0),
            name: c_str(&k.ki_comm),
            cpu: k.ki_runtime,
            rss: u64::try_from(k.ki_rssize).unwrap_or(0).saturating_mul(page),
        })
        .collect()
}

/// 지표의 앞 표본
#[derive(Debug, Default)]
pub struct MetricsState {
    prev: Option<Sample>,
}

#[derive(Debug)]
struct Sample {
    at: Instant,
    cpu: Option<CpuTimes>,
    procs: HashMap<u32, u64>,
}

impl Sample {
    fn take(procs: &[ProcSample]) -> Self {
        Self {
            at: Instant::now(),
            cpu: cpu_times(),
            procs: procs.iter().map(|p| (p.pid, p.cpu)).collect(),
        }
    }
}

impl MetricsState {
    /// 에이전트가 뜰 때 첫 표본을 잡아 둔다(첫 `orbivisor-metrics`도 사용률을 낸다).
    pub fn new() -> Self {
        Self {
            prev: Some(Sample::take(&processes())),
        }
    }
}

/// `orbivisor-metrics`. 메모리 available은 free + inactive, cached는 inactive(top의 Inact)다. 스왑은 libkvm 없이 읽지 않아 0.
pub fn metrics(state: &mut MetricsState) -> Result<Value, CmdError> {
    let procs = processes();
    let now = Sample::take(&procs);
    let prev = state.prev.take();
    let cpus = sysctl::<libc::c_int>("hw.ncpu")
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(1)
        .max(1);
    let cpu_pct = match (prev.as_ref().and_then(|p| p.cpu), now.cpu) {
        (Some(a), Some(b)) => cpu_percent(a, b),
        _ => 0.0,
    };
    let elapsed = prev
        .as_ref()
        .map(|p| u64::try_from(now.at.duration_since(p.at).as_micros()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    let top = parse::top_processes(
        prev.as_ref().map(|p| &p.procs),
        &procs,
        elapsed,
        MAX_PROCESSES,
    );

    let page = sysctl::<libc::c_uint>("hw.pagesize")
        .map(u64::from)
        .unwrap_or(4096);
    let pages = |name: &str| {
        sysctl::<libc::c_uint>(name)
            .map(u64::from)
            .unwrap_or(0)
            .saturating_mul(page)
    };
    // hw.physmem은 unsigned long이다(FreeBSD 64비트 = u64).
    let total: u64 = sysctl::<u64>("hw.physmem").unwrap_or(0);
    let free = pages("vm.stats.vm.v_free_count");
    let inactive = pages("vm.stats.vm.v_inactive_count");
    let mut load = [0f64; 3];
    // SAFETY: 3칸 배열을 넘긴다.
    let load_ok = unsafe { libc::getloadavg(load.as_mut_ptr(), 3) } == 3;

    let filesystems: Vec<Value> = mounts()?
        .into_iter()
        .map(|m| json!({ "mountpoint": cap(m.mountpoint), "used": m.usage.0, "total": m.usage.1 }))
        .collect();
    state.prev = Some(now);
    let mut v = json!({
        "cpu_percent": cpu_pct,
        "cpus": cpus,
        "mem": {
            "total": total,
            "available": free.saturating_add(inactive),
            "cached": inactive,
            "swap_total": 0,
            "swap_free": 0,
        },
        "filesystems": filesystems,
        "top": top,
    });
    if load_ok {
        v["load"] = json!(load.map(parse::round2));
    }
    Ok(v)
}

/// 게스트를 끈다(`shutdown -p`·`-r`·`-h now`).
pub fn shutdown(mode: &str) -> Result<(), CmdError> {
    let flag = match mode {
        "powerdown" => "-p",
        "reboot" => "-r",
        _ => "-h",
    };
    let status = Command::new("/sbin/shutdown")
        .args([flag, "now", "hypervisor initiated shutdown"])
        .stdin(Stdio::null())
        .status()
        .map_err(|e| CmdError::generic(format!("cannot run shutdown: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(CmdError::generic(format!("shutdown failed: {status}")))
    }
}

/// `pw usermod -n USER -h 0`(해시면 `-H 0`)로 비밀번호를 바꾼다 — 이름은 `-n` 뒤라 선택지로 읽히지 않고, 비밀번호는 표준
/// 입력으로 넘기며 오류에 넣지 않는다.
pub fn set_password(user: &str, password: &str, crypted: bool) -> Result<(), CmdError> {
    let mut child = Command::new("/usr/sbin/pw")
        .args([
            "usermod",
            "-n",
            user,
            if crypted { "-H" } else { "-h" },
            "0",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| CmdError::generic(format!("cannot run pw: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(format!("{password}\n").as_bytes());
    }
    let status = child
        .wait()
        .map_err(|e| CmdError::generic(format!("pw: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(CmdError::generic(format!("pw usermod failed: {status}")))
    }
}
