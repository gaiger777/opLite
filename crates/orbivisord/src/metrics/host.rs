//! 호스트 값 읽기. 측정기가 5초마다 부르는 누적 카운터와 지금 값이다(비율은 측정기가 계산한다).
//!
//! Linux는 `/proc`·`/sys`를 읽고(파서는 글을 받는 순수 함수), macOS는 libc의 Mach·`proc_pidinfo`·
//! `getifaddrs`를 부른다. 그 밖의 OS는 모두 `None`이다.

use std::path::Path;
#[cfg(any(target_os = "linux", test))]
use std::path::PathBuf;
use std::sync::Arc;

/// CPU 누적 시간(단위는 구현마다 다르고 비율만 쓴다)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub busy: u64,
    pub total: u64,
    /// I/O를 기다린 쉼(계획 111-3 — Linux만, 그 밖은 0)
    pub iowait: u64,
    /// 하이퍼바이저가 가져간 시간(이 노드가 VM일 때 — 계획 111-3, Linux만)
    pub steal: u64,
}

/// 실제 디스크의 I/O 수와 그 I/O에 쓴 누적 시간(ms) — 디스크 지연(계획 111-3)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskIoTime {
    /// 끝난 읽기 + 쓰기 수
    pub ios: u64,
    /// 읽기 + 쓰기에 쓴 ms(I/O마다 더한 것 — 겹친 I/O는 겹쳐 센다)
    pub ms: u64,
}

/// 프로세스 하나의 누적 CPU 시간과 RSS
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcStat {
    /// 사용자 + 커널 CPU 시간(나노초)
    pub cpu_ns: u64,
    pub rss_mib: u64,
    /// 프로세스를 켠 시각(부팅 뒤 클록 틱 — 같은 pid의 다른 프로세스를 가린다, 계획 87-3 계량기). 모르면 없음.
    pub start_ticks: Option<u64>,
    /// 프로세스를 켠 벽시계 시각(유닉스 ms, 부팅 시각은 초 단위라 ±1초). 모르면 없음.
    pub started_ms: Option<u64>,
}

/// tap 하나의 호스트 쪽 누적 카운터와 장치 번호(계획 87-3 계량기). 게스트 기준으로는 rx/tx가 거꾸로다. 장치를 다시
/// 만들면(`ifindex`가 바뀜) 카운터가 0부터 다시 센다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TapCounters {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub ifindex: u32,
}

/// 인터페이스 하나의 누적 카운터(`/sys/class/net/<if>/statistics`, 계획 75)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IfaceCounters {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_errors: u64,
    pub tx_errors: u64,
    pub rx_dropped: u64,
    pub tx_dropped: u64,
}

/// 호스트 값을 읽는다. 읽지 못하면 `None`이다.
pub trait HostProbe: Send + Sync {
    /// 모든 코어를 합한 CPU 시간
    fn cpu_times(&self) -> Option<CpuTimes>;
    /// (쓰는 MiB, 전체 MiB)
    fn memory(&self) -> Option<(u64, u64)>;
    /// 실제 디스크에서 (읽은, 쓴) 누적 바이트
    fn disk_bytes(&self) -> Option<(u64, u64)>;
    /// 실제 NIC의 (받은, 보낸) 누적 바이트
    fn nic_bytes(&self) -> Option<(u64, u64)>;
    fn process(&self, pid: u32) -> Option<ProcStat>;
    /// tap 장치의 호스트 쪽 누적 바이트·패킷과 장치 번호. 게스트 기준으로는 거꾸로다.
    fn tap_counters(&self, name: &str) -> Option<TapCounters>;
    /// `path`가 있는 파일 시스템의 (쓰는 MiB, 전체 MiB)
    fn fs(&self, path: &Path) -> Option<(u64, u64)>;
    /// 인터페이스 `name`의 누적 카운터(계획 75). Linux만 읽는다(그 밖은 없음).
    fn iface_counters(&self, name: &str) -> Option<IfaceCounters> {
        let _ = name;
        None
    }
    /// 실제 디스크(`disk_bytes`와 같은 고르기)의 I/O 수와 시간(계획 111-3). Linux만.
    fn disk_io_time(&self) -> Option<DiskIoTime> {
        None
    }
    /// 프로세스 `pid`의 모든 스레드가 돌 준비가 된 채 CPU를 기다린 누적 ns(`/proc/<pid>/task/*/schedstat` 둘째 값 —
    /// VMware "CPU ready", 계획 111-3). Linux만.
    fn run_delay_ns(&self, pid: u32) -> Option<u64> {
        let _ = pid;
        None
    }
    /// VM의 cgroup에서 되찾은 메모리(계획 188). systemd 스코프로 도는 Linux만.
    fn vm_memory(&self, vm: uuid::Uuid) -> Option<VmMemory> {
        let _ = vm;
        None
    }
}

/// VM cgroup의 되찾은 메모리(바이트)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VmMemory {
    /// 압축하기 전 크기
    pub compressed: u64,
    /// 압축해 둔 것을 뺀 스왑
    pub swapped: u64,
    /// 되읽은 누적 바이트
    pub refaults: u64,
}

/// 이 OS의 [`HostProbe`]
pub fn native() -> Arc<dyn HostProbe> {
    #[cfg(target_os = "linux")]
    let probe = Arc::new(LinuxProbe::default());
    #[cfg(target_os = "macos")]
    let probe = Arc::new(MacProbe::default());
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let probe = Arc::new(NoProbe);
    probe
}

/// `statvfs`로 (쓰는 MiB, 전체 MiB)
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn statvfs_mib(path: &Path) -> Option<(u64, u64)> {
    let st = rustix::fs::statvfs(path).ok()?;
    let total = st.f_blocks * st.f_frsize;
    let free = st.f_bfree * st.f_frsize;
    Some((total.saturating_sub(free) >> 20, total >> 20))
}

/// `/proc/stat` 첫 줄(`cpu  user nice system idle iowait irq softirq steal …`). guest는 user에 이미
/// 들어 있어 앞의 여덟 값만 더하고, 바쁜 시간은 idle과 iowait를 뺀 것이다.
#[cfg(any(target_os = "linux", test))]
pub fn parse_proc_stat(text: &str) -> Option<CpuTimes> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let values: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    if values.len() < 5 {
        return None;
    }
    let total: u64 = values.iter().sum();
    Some(CpuTimes {
        busy: total - values[3] - values[4],
        total,
        iowait: values[4],
        steal: values.get(7).copied().unwrap_or(0),
    })
}

/// `/proc/meminfo`의 (MemTotal − MemAvailable, MemTotal) MiB
#[cfg(any(target_os = "linux", test))]
pub fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let total = kib_field(text, "MemTotal:")?;
    let available = kib_field(text, "MemAvailable:")?;
    Some((total.saturating_sub(available) >> 10, total >> 10))
}

/// `Name:   123 kB` 줄의 값(KiB)
#[cfg(any(target_os = "linux", test))]
fn kib_field(text: &str, name: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with(name))?;
    line[name.len()..].split_whitespace().next()?.parse().ok()
}

/// 디스크 I/O를 셀 때 빼는 장치. 위에 쌓인 장치(LVM·RAID·ZFS zvol 등)는 아래 디스크와 두 번 세이고,
/// loop·램 디스크·네트워크 블록 장치는 물리 디스크가 아니다.
#[cfg(any(target_os = "linux", test))]
fn is_stacked_or_virtual(name: &str) -> bool {
    ["loop", "ram", "zram", "dm-", "md", "nbd", "zd", "rbd"]
        .iter()
        .any(|p| name.starts_with(p))
}

/// `/proc/diskstats`에서 실제 디스크의 (읽은, 쓴) 바이트. `is_disk(name)`은 `/sys/block/<name>`이 있는지
/// (파티션이 아닌지)다. 섹터는 늘 512바이트다.
#[cfg(any(target_os = "linux", test))]
pub fn parse_diskstats(text: &str, is_disk: impl Fn(&str) -> bool) -> (u64, u64) {
    let mut read = 0;
    let mut written = 0;
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        // major minor name reads merged sectors_read ms writes merged sectors_written …
        if fields.len() < 10 {
            continue;
        }
        let name = fields[2];
        if is_stacked_or_virtual(name) || !is_disk(name) {
            continue;
        }
        let (Ok(r), Ok(w)) = (fields[5].parse::<u64>(), fields[9].parse::<u64>()) else {
            continue;
        };
        read += r * 512;
        written += w * 512;
    }
    (read, written)
}

/// `/proc/diskstats`에서 실제 디스크의 끝난 읽기·쓰기 수와 그에 쓴 ms(4·7·8·11번째 값 — [`parse_diskstats`]와 같은 고르기)
#[cfg(any(target_os = "linux", test))]
pub fn parse_disk_io_time(text: &str, is_disk: impl Fn(&str) -> bool) -> DiskIoTime {
    let mut out = DiskIoTime::default();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 11 {
            continue;
        }
        let name = fields[2];
        if is_stacked_or_virtual(name) || !is_disk(name) {
            continue;
        }
        let num = |i: usize| fields[i].parse::<u64>().ok();
        let (Some(reads), Some(read_ms), Some(writes), Some(write_ms)) =
            (num(3), num(6), num(7), num(10))
        else {
            continue;
        };
        out.ios += reads + writes;
        out.ms += read_ms + write_ms;
    }
    out
}

/// `/proc/<pid>/task/<tid>/schedstat`(`돈 ns 기다린 ns 횟수`)의 기다린 ns
#[cfg(any(target_os = "linux", test))]
pub fn parse_schedstat_delay(text: &str) -> Option<u64> {
    text.split_whitespace().nth(1)?.parse().ok()
}

/// `/proc/<pid>/stat`의 utime + stime(클록 틱). comm(둘째 값)에 공백·괄호가 들 수 있어 마지막 `)` 뒤를 센다.
#[cfg(any(target_os = "linux", test))]
pub fn parse_pid_stat(text: &str) -> Option<u64> {
    let rest = &text[text.rfind(')')? + 1..];
    // rest의 첫 값이 state(3번째 필드)이고 utime·stime은 14·15번째 필드다.
    let mut fields = rest.split_whitespace().skip(11);
    let utime: u64 = fields.next()?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    Some(utime + stime)
}

/// `/proc/<pid>/stat`의 starttime(22번째 필드, 부팅 뒤 클록 틱)
#[cfg(any(target_os = "linux", test))]
pub fn parse_pid_start(text: &str) -> Option<u64> {
    let rest = &text[text.rfind(')')? + 1..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// `/proc/stat`의 `btime`(부팅 시각, 유닉스 초)
#[cfg(any(target_os = "linux", test))]
pub fn parse_btime(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()
}

/// `/proc/net/dev`: 인터페이스 이름 → (받은 바이트, 받은 패킷, 보낸 바이트, 보낸 패킷)
#[cfg(any(target_os = "linux", test))]
pub fn parse_net_dev(text: &str) -> std::collections::HashMap<String, [u64; 4]> {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let v: Vec<u64> = rest
                .split_whitespace()
                .map(str::parse)
                .collect::<Result<_, _>>()
                .ok()?;
            (v.len() >= 10).then(|| (name.trim().to_string(), [v[0], v[1], v[8], v[9]]))
        })
        .collect()
}

/// `/proc/net/dev`를 한 번 읽어 둔 것을 이만큼 쓴다 — 표본기 한 번의 VM 읽기가 tap마다 파일을 넷씩 읽지 않게(계획 87-3)
#[cfg(any(target_os = "linux", test))]
const NET_DEV_TTL: std::time::Duration = std::time::Duration::from_millis(100);

#[cfg(any(target_os = "linux", test))]
type NetDev = std::sync::Arc<std::collections::HashMap<String, [u64; 4]>>;

/// `/proc/<pid>/status`의 `VmRSS`(MiB)
#[cfg(any(target_os = "linux", test))]
pub fn parse_status_rss(text: &str) -> Option<u64> {
    kib_field(text, "VmRSS:").map(|kib| kib >> 10)
}

/// Linux: `/proc`·`/sys`를 읽는다. 시험은 `root`에 가짜 트리를 둔다.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone)]
pub struct LinuxProbe {
    root: PathBuf,
    clock_ticks: u64,
    /// 부팅 시각(유닉스 초) — 처음 한 번 읽는다(NTP가 시계를 고쳐도 같은 값이라 프로세스 시작 시각이 흔들리지 않는다).
    btime: std::sync::OnceLock<Option<u64>>,
    /// 마지막으로 읽은 `/proc/net/dev`(읽은 시각)
    net_dev: std::sync::Arc<std::sync::Mutex<Option<(std::time::Instant, NetDev)>>>,
}

#[cfg(any(target_os = "linux", test))]
impl Default for LinuxProbe {
    fn default() -> Self {
        Self::with_root("/")
    }
}

#[cfg(any(target_os = "linux", test))]
impl LinuxProbe {
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        // SAFETY: sysconf는 인자만 읽는다.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        Self {
            root: root.into(),
            clock_ticks: u64::try_from(ticks).ok().filter(|&t| t > 0).unwrap_or(100),
            btime: std::sync::OnceLock::new(),
            net_dev: Default::default(),
        }
    }

    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(path)).ok()
    }

    /// `/sys/class/net/<name>/statistics`의 (rx_bytes, tx_bytes)
    fn net_counters(&self, name: &str) -> Option<(u64, u64)> {
        let counter = |c: &str| -> Option<u64> {
            self.read(&format!("sys/class/net/{name}/statistics/{c}"))?
                .trim()
                .parse()
                .ok()
        };
        Some((counter("rx_bytes")?, counter("tx_bytes")?))
    }

    /// `/proc/net/dev`([`NET_DEV_TTL`] 동안 다시 쓴다)
    fn net_dev(&self) -> Option<NetDev> {
        let mut cached = self.net_dev.lock().unwrap();
        if let Some((at, table)) = cached.as_ref()
            && at.elapsed() < NET_DEV_TTL
        {
            return Some(table.clone());
        }
        let table = std::sync::Arc::new(parse_net_dev(&self.read("proc/net/dev")?));
        *cached = Some((std::time::Instant::now(), table.clone()));
        Some(table)
    }

    /// 다음 `tap_counters`가 `/proc/net/dev`를 다시 읽게 한다(시험).
    #[cfg(test)]
    pub fn forget_net_dev(&self) {
        *self.net_dev.lock().unwrap() = None;
    }

    fn btime(&self) -> Option<u64> {
        *self
            .btime
            .get_or_init(|| parse_btime(&self.read("proc/stat")?))
    }
}

#[cfg(any(target_os = "linux", test))]
impl HostProbe for LinuxProbe {
    fn cpu_times(&self) -> Option<CpuTimes> {
        parse_proc_stat(&self.read("proc/stat")?)
    }

    fn memory(&self) -> Option<(u64, u64)> {
        let (used, total) = parse_meminfo(&self.read("proc/meminfo")?)?;
        // VM의 보장에 묶인 파일 캐시도 쓰는 메모리다(회수기와 같은 셈).
        let locked = crate::reclaim::locked_cache(&self.root.join("sys/fs/cgroup/system.slice"));
        Some(((used + (locked >> 20)).min(total), total))
    }

    fn disk_bytes(&self) -> Option<(u64, u64)> {
        let text = self.read("proc/diskstats")?;
        let sys_block = self.root.join("sys/block");
        // `/sys/block`에서는 이름의 `/`가 `!`다(예: cciss!c0d0).
        Some(parse_diskstats(&text, |name| {
            sys_block.join(name.replace('/', "!")).exists()
        }))
    }

    /// `device` 링크가 있는 장치(실제·가상 하드웨어 NIC)만 더한다. 브리지·tap·VXLAN·본드·VLAN은 없다.
    fn nic_bytes(&self) -> Option<(u64, u64)> {
        let dir = std::fs::read_dir(self.root.join("sys/class/net")).ok()?;
        let mut total = (0, 0);
        for entry in dir.flatten() {
            if !entry.path().join("device").exists() {
                continue;
            }
            let Some((rx, tx)) = self.net_counters(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            total.0 += rx;
            total.1 += tx;
        }
        Some(total)
    }

    fn process(&self, pid: u32) -> Option<ProcStat> {
        let stat = self.read(&format!("proc/{pid}/stat"))?;
        let ticks = parse_pid_stat(&stat)?;
        let rss_mib = parse_status_rss(&self.read(&format!("proc/{pid}/status"))?)?;
        let start_ticks = parse_pid_start(&stat);
        Some(ProcStat {
            // tick × 10⁹은 u64를 넘을 수 있다(16 vCPU가 꽉 차면 약 133일).
            cpu_ns: (u128::from(ticks) * 1_000_000_000 / u128::from(self.clock_ticks)) as u64,
            rss_mib,
            start_ticks,
            started_ms: start_ticks
                .zip(self.btime())
                .map(|(t, boot)| boot * 1000 + t * 1000 / self.clock_ticks),
        })
    }

    fn tap_counters(&self, name: &str) -> Option<TapCounters> {
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return None;
        }
        // 바이트·패킷은 모든 장치를 한 번에(`/proc/net/dev` — 표본기 한 번에 한 번), 장치 번호만 tap마다 읽는다.
        let [rx_bytes, rx_packets, tx_bytes, tx_packets] = *self.net_dev()?.get(name)?;
        let ifindex = self
            .read(&format!("sys/class/net/{name}/ifindex"))?
            .trim()
            .parse()
            .ok()?;
        Some(TapCounters {
            rx_bytes,
            tx_bytes,
            rx_packets,
            tx_packets,
            ifindex,
        })
    }

    fn fs(&self, path: &Path) -> Option<(u64, u64)> {
        statvfs_mib(path)
    }

    fn disk_io_time(&self) -> Option<DiskIoTime> {
        let text = self.read("proc/diskstats")?;
        let sys_block = self.root.join("sys/block");
        Some(parse_disk_io_time(&text, |name| {
            sys_block.join(name.replace('/', "!")).exists()
        }))
    }

    fn vm_memory(&self, vm: uuid::Uuid) -> Option<VmMemory> {
        let dir = format!("sys/fs/cgroup/system.slice/opl-vm-{vm}.scope");
        let stat = self.read(&format!("{dir}/memory.stat"))?;
        let field = |name: &str| {
            stat.lines()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.trim().parse().ok())
                .unwrap_or(0u64)
        };
        // 스왑 자리는 압축해 둔 페이지도 센다.
        let swap: u64 = self
            .read(&format!("{dir}/memory.swap.current"))
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        let compressed = field("zswapped");
        Some(VmMemory {
            compressed,
            swapped: swap.saturating_sub(compressed),
            refaults: field("workingset_refault_anon") * rustix::param::page_size() as u64,
        })
    }

    fn run_delay_ns(&self, pid: u32) -> Option<u64> {
        let dir = std::fs::read_dir(self.root.join(format!("proc/{pid}/task"))).ok()?;
        let mut total = 0;
        let mut any = false;
        for entry in dir.flatten() {
            let tid = entry.file_name();
            let Some(text) = self.read(&format!(
                "proc/{pid}/task/{}/schedstat",
                tid.to_string_lossy()
            )) else {
                continue;
            };
            if let Some(ns) = parse_schedstat_delay(&text) {
                total += ns;
                any = true;
            }
        }
        // schedstat이 없는 커널(CONFIG_SCHED_INFO 없음)은 모름
        any.then_some(total)
    }

    fn iface_counters(&self, name: &str) -> Option<IfaceCounters> {
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return None;
        }
        let counter = |c: &str| -> Option<u64> {
            self.read(&format!("sys/class/net/{name}/statistics/{c}"))?
                .trim()
                .parse()
                .ok()
        };
        Some(IfaceCounters {
            rx_bytes: counter("rx_bytes")?,
            tx_bytes: counter("tx_bytes")?,
            rx_errors: counter("rx_errors")?,
            tx_errors: counter("tx_errors")?,
            rx_dropped: counter("rx_dropped")?,
            tx_dropped: counter("tx_dropped")?,
        })
    }
}

/// macOS: Mach 호스트 통계, `proc_pidinfo`, `getifaddrs`. 디스크 I/O와 tap은 없다.
#[cfg(target_os = "macos")]
#[derive(Debug)]
pub struct MacProbe {
    /// `mach_host_self()`는 부를 때마다 포트 참조를 하나 늘리므로 한 번만 얻는다.
    host: libc::mach_port_t,
    /// `proc_pidinfo`의 CPU 시간(Mach 시간 단위) → 나노초
    timebase: (u64, u64),
    /// `hw.memsize`(MiB). 알 수 없으면 0이다.
    memory_total_mib: u64,
}

#[cfg(target_os = "macos")]
impl Default for MacProbe {
    #[allow(deprecated)] // libc는 mach2 크레이트를 권하지만 새 의존성을 더하지 않는다.
    fn default() -> Self {
        let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: 두 함수는 인자만 읽고 `info`에 쓴다.
        let (host, ok) = unsafe { (libc::mach_host_self(), libc::mach_timebase_info(&mut info)) };
        let timebase = if ok == 0 && info.numer > 0 && info.denom > 0 {
            (u64::from(info.numer), u64::from(info.denom))
        } else {
            (1, 1)
        };
        let mut bytes: u64 = 0;
        let mut len = std::mem::size_of::<u64>();
        // SAFETY: hw.memsize는 u64 하나이고 `len`이 그 크기다.
        let ret = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                &mut bytes as *mut u64 as *mut libc::c_void,
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        Self {
            host,
            timebase,
            memory_total_mib: if ret == 0 { bytes >> 20 } else { 0 },
        }
    }
}

#[cfg(target_os = "macos")]
impl HostProbe for MacProbe {
    fn cpu_times(&self) -> Option<CpuTimes> {
        let mut cpus: libc::natural_t = 0;
        let mut info: libc::processor_info_array_t = std::ptr::null_mut();
        let mut count: libc::mach_msg_type_number_t = 0;
        // SAFETY: 성공하면 커널이 코어마다 CPU_STATE_MAX개의 틱을 담은 배열을 우리 주소 공간에 만들어 준다.
        let ret = unsafe {
            libc::host_processor_info(
                self.host,
                libc::PROCESSOR_CPU_LOAD_INFO,
                &mut cpus,
                &mut info,
                &mut count,
            )
        };
        if ret != libc::KERN_SUCCESS || info.is_null() {
            return None;
        }
        // SAFETY: `info`는 `count`개의 integer_t다.
        let ticks = unsafe { std::slice::from_raw_parts(info, count as usize) };
        let states = libc::CPU_STATE_MAX as usize;
        let mut times = CpuTimes::default();
        for cpu in ticks.chunks_exact(states) {
            let tick = |s: libc::c_int| u64::from(cpu[s as usize] as u32);
            let busy = tick(libc::CPU_STATE_USER)
                + tick(libc::CPU_STATE_SYSTEM)
                + tick(libc::CPU_STATE_NICE);
            times.busy += busy;
            times.total += busy + tick(libc::CPU_STATE_IDLE);
        }
        // SAFETY: 커널이 준 배열을 돌려준다.
        #[allow(deprecated)]
        unsafe {
            libc::vm_deallocate(
                libc::mach_task_self(),
                info as libc::vm_address_t,
                count as libc::vm_size_t * std::mem::size_of::<libc::integer_t>(),
            );
        }
        Some(times)
    }

    /// 쓰는 메모리는 active + wired + 압축 페이지다(활동 모니터의 "사용된 메모리"에 가깝다).
    fn memory(&self) -> Option<(u64, u64)> {
        // SAFETY: vm_statistics64는 정수만 든 C 구조체다.
        let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: `count`는 `stats`의 크기(integer_t 개수)이고 커널은 그만큼까지만 쓴다.
        let ret = unsafe {
            libc::host_statistics64(
                self.host,
                libc::HOST_VM_INFO64,
                &mut stats as *mut _ as libc::host_info64_t,
                &mut count,
            )
        };
        if ret != libc::KERN_SUCCESS {
            return None;
        }
        // SAFETY: sysconf는 인자만 읽는다.
        let page = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
        let pages = u64::from(stats.active_count)
            + u64::from(stats.wire_count)
            + u64::from(stats.compressor_page_count);
        let total = self.memory_total_mib;
        (total > 0).then(|| ((pages * page) >> 20, total))
    }

    fn disk_bytes(&self) -> Option<(u64, u64)> {
        None
    }

    /// 이름이 `en`으로 시작하는 링크 계층 장치의 `if_data` 카운터. 32비트라 4 GiB마다 돌아간다(측정기가
    /// 줄어든 카운터를 기준으로 다시 잡는다).
    fn nic_bytes(&self) -> Option<(u64, u64)> {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: 성공하면 목록을 만들어 `head`에 둔다. 끝에서 freeifaddrs로 돌려준다.
        if unsafe { libc::getifaddrs(&mut head) } != 0 {
            return None;
        }
        let mut total = (0, 0);
        let mut cur = head;
        while !cur.is_null() {
            // SAFETY: 목록의 항목은 freeifaddrs 전까지 유효하다.
            let ifa = unsafe { &*cur };
            cur = ifa.ifa_next;
            if ifa.ifa_addr.is_null() || ifa.ifa_data.is_null() || ifa.ifa_name.is_null() {
                continue;
            }
            // SAFETY: 위에서 null이 아님을 보았다. AF_LINK 항목의 ifa_data는 if_data다.
            let (family, name) = unsafe {
                (
                    i32::from((*ifa.ifa_addr).sa_family),
                    std::ffi::CStr::from_ptr(ifa.ifa_name),
                )
            };
            if family != libc::AF_LINK || !name.to_bytes().starts_with(b"en") {
                continue;
            }
            // SAFETY: 같은 이유
            let data = unsafe { &*(ifa.ifa_data as *const libc::if_data) };
            total.0 += u64::from(data.ifi_ibytes);
            total.1 += u64::from(data.ifi_obytes);
        }
        // SAFETY: getifaddrs가 준 목록을 한 번 돌려준다.
        unsafe { libc::freeifaddrs(head) };
        Some(total)
    }

    fn process(&self, pid: u32) -> Option<ProcStat> {
        // SAFETY: proc_taskinfo는 정수만 든 C 구조체다.
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        // SAFETY: 커널은 `size`바이트까지만 쓴다.
        let got = unsafe {
            libc::proc_pidinfo(
                libc::c_int::try_from(pid).ok()?,
                libc::PROC_PIDTASKINFO,
                0,
                &mut info as *mut _ as *mut libc::c_void,
                size,
            )
        };
        if got != size {
            return None;
        }
        // Apple Silicon에서 이 값은 나노초가 아니라 Mach 시간 단위다.
        let ticks = u128::from(info.pti_total_user + info.pti_total_system);
        let (numer, denom) = self.timebase;
        Some(ProcStat {
            cpu_ns: (ticks * u128::from(numer) / u128::from(denom)) as u64,
            rss_mib: info.pti_resident_size >> 20,
            start_ticks: None,
            started_ms: None,
        })
    }

    fn tap_counters(&self, _name: &str) -> Option<TapCounters> {
        None
    }

    fn fs(&self, path: &Path) -> Option<(u64, u64)> {
        statvfs_mib(path)
    }
}

/// 그 밖의 OS: 아무것도 읽지 않는다.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[derive(Debug)]
pub struct NoProbe;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
impl HostProbe for NoProbe {
    fn cpu_times(&self) -> Option<CpuTimes> {
        None
    }
    fn memory(&self) -> Option<(u64, u64)> {
        None
    }
    fn disk_bytes(&self) -> Option<(u64, u64)> {
        None
    }
    fn nic_bytes(&self) -> Option<(u64, u64)> {
        None
    }
    fn process(&self, _pid: u32) -> Option<ProcStat> {
        None
    }
    fn tap_counters(&self, _name: &str) -> Option<TapCounters> {
        None
    }
    fn fs(&self, _path: &Path) -> Option<(u64, u64)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const PROC_STAT: &str = "\
cpu  100 20 30 400 50 6 7 8 90 0
cpu0 50 10 15 200 25 3 3 4 45 0
intr 12345
";

    #[test]
    fn proc_stat_counts_busy_without_idle_and_iowait() {
        // guest(90)는 user에 이미 들어 있어 더하지 않는다.
        assert_eq!(
            parse_proc_stat(PROC_STAT),
            Some(CpuTimes {
                busy: 100 + 20 + 30 + 6 + 7 + 8,
                total: 621,
                iowait: 50,
                steal: 8,
            })
        );
        // 옛 커널(steal 없음 — 값 다섯)
        assert_eq!(
            parse_proc_stat("cpu  1 2 3 4 5\n").map(|c| (c.iowait, c.steal)),
            Some((5, 0))
        );
        assert_eq!(parse_proc_stat("intr 1\n"), None);
        assert_eq!(parse_proc_stat("cpu  1 x 3 4 5\n"), None);
    }

    #[test]
    fn meminfo_uses_available_memory() {
        let text = "MemTotal:       16384000 kB\nMemFree:          100000 kB\n\
                    MemAvailable:    8192000 kB\nBuffers:            1000 kB\n";
        assert_eq!(parse_meminfo(text), Some((8000, 16000)));
        assert_eq!(parse_meminfo("MemTotal: 1024 kB\n"), None);
    }

    #[test]
    fn diskstats_counts_only_real_disks() {
        let text = "\
   8       0 sda 100 0 1000 0 50 0 2000 0 0 0 0
   8       1 sda1 90 0 900 0 40 0 1800 0 0 0 0
 259       0 nvme0n1 10 0 10 0 5 0 20 0 0 0 0 0 0 0 0 0 0
 253       0 dm-0 70 0 700 0 30 0 1500 0 0 0 0
   7       0 loop0 5 0 50 0 0 0 0 0 0 0 0
   9       0 md0 1 0 100 0 1 0 100 0 0 0 0
 230       0 zd0 1 0 100 0 1 0 100 0 0 0 0
 252       0 rbd0 1 0 100 0 1 0 100 0 0 0 0
  43       0 nbd0 1 0 100 0 1 0 100 0 0 0 0
   1       0 ram0 1 0 100 0 1 0 100 0 0 0 0
 254       0 zram0 1 0 100 0 1 0 100 0 0 0 0
";
        // `/sys/block`에 있는 것: 디스크와 쌓인 장치(파티션 sda1은 없다)
        let in_sys_block = [
            "sda", "nvme0n1", "dm-0", "loop0", "md0", "zd0", "rbd0", "nbd0", "ram0", "zram0",
        ];
        let (read, written) = parse_diskstats(text, |n| in_sys_block.contains(&n));
        assert_eq!(read, (1000 + 10) * 512);
        assert_eq!(written, (2000 + 20) * 512);
        assert_eq!(parse_diskstats("garbage\n", |_| true), (0, 0));
    }

    /// 계획 111-3: 디스크 지연은 실제 디스크의 (읽기 + 쓰기 수, 그 ms)
    #[test]
    fn diskstats_io_time_counts_only_real_disks() {
        let text = "\
   8       0 sda 100 0 1000 400 50 0 2000 600 0 0 0
   8       1 sda1 90 0 900 300 40 0 1800 500 0 0 0
 253       0 dm-0 70 0 700 900 30 0 1500 900 0 0 0
 259       0 nvme0n1 10 0 10 20 5 0 20 30 0 0 0 0 0 0 0 0 0
";
        let disks = ["sda", "dm-0", "nvme0n1"];
        assert_eq!(
            parse_disk_io_time(text, |n| disks.contains(&n)),
            DiskIoTime {
                ios: 100 + 50 + 10 + 5,
                ms: 400 + 600 + 20 + 30
            }
        );
        assert_eq!(parse_disk_io_time("x\n", |_| true), DiskIoTime::default());
        assert_eq!(parse_schedstat_delay("123 456 7\n"), Some(456));
        assert_eq!(parse_schedstat_delay("123\n"), None);
    }

    #[test]
    fn pid_stat_skips_a_comm_with_spaces_and_parens() {
        let text = "4242 (qemu (vm) x) S 1 4242 4242 0 -1 4194560 100 0 0 0 \
                    700 300 0 0 20 0 5 0 1000 2000000 3000 18446744073709551615\n";
        assert_eq!(parse_pid_stat(text), Some(1000));
        assert_eq!(parse_pid_stat("4242 (qemu) S 1"), None);
        assert_eq!(parse_pid_start(text), Some(1000));
        assert_eq!(parse_pid_start("4242 (qemu) S 1"), None);
        assert_eq!(
            parse_btime("cpu 1 2\nbtime 1700000000\n"),
            Some(1_700_000_000)
        );
        assert_eq!(parse_btime("cpu 1 2\n"), None);
    }

    #[test]
    fn status_rss_is_in_mib() {
        let text = "Name:\tqemu-system-x86\nVmPeak:\t 9000000 kB\nVmRSS:\t  2097152 kB\n";
        assert_eq!(parse_status_rss(text), Some(2048));
        assert_eq!(parse_status_rss("Name:\tkthreadd\n"), None);
    }

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// 가짜 `/proc`·`/sys` 트리로 LinuxProbe가 파일을 맞게 고르는지 본다.
    #[test]
    fn linux_probe_reads_a_proc_and_sys_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, "proc/stat", &format!("{PROC_STAT}btime 1700000000\n"));
        write(
            root,
            "proc/meminfo",
            "MemTotal: 2048 kB\nMemAvailable: 1024 kB\n",
        );
        write(
            root,
            "proc/diskstats",
            "8 0 sda 1 0 2 0 1 0 4 0 0 0 0\n8 1 sda1 1 0 2 0 1 0 4 0 0 0 0\n",
        );
        std::fs::create_dir_all(root.join("sys/block/sda")).unwrap();
        let stat = "7 (qemu) S 1 7 7 0 -1 0 0 0 0 0 250 50 0 0 20 0 1 0 1 1 1\n";
        write(root, "proc/7/stat", stat);
        write(root, "proc/7/status", "VmRSS:\t 3072 kB\n");
        // 오래 돈 큰 VM: tick × 10⁹이 u64를 넘는다.
        let stat = "9 (qemu) S 1 9 9 0 -1 0 0 0 0 0 60000000000 40000000000 0 0 20 0 1 0 1 1 1\n";
        write(root, "proc/9/stat", stat);
        write(root, "proc/9/status", "VmRSS:\t 1024 kB\n");
        // eth0은 실제 NIC, br0은 브리지(device 없음), opabcn0은 tap
        write(
            root,
            "proc/net/dev",
            "Inter-|   Receive                                                |  Transmit\n \
             face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n\
             opabcn0: 30 3 0 0 0 0 0 0 40 4 0 0 0 0 0 0\n\
             br0: 5 1 0 0 0 0 0 0 5 1 0 0 0 0 0 0\n",
        );
        write(root, "sys/class/net/opabcn0/ifindex", "17\n");
        for (name, rx, tx, device) in [
            ("eth0", 1000, 2000, true),
            ("br0", 5, 5, false),
            ("opabcn0", 30, 40, false),
        ] {
            write(
                root,
                &format!("sys/class/net/{name}/statistics/rx_bytes"),
                &format!("{rx}\n"),
            );
            write(
                root,
                &format!("sys/class/net/{name}/statistics/tx_bytes"),
                &format!("{tx}\n"),
            );
            if device {
                std::fs::create_dir_all(root.join(format!("sys/class/net/{name}/device"))).unwrap();
            }
        }
        write(root, "proc/7/task/7/schedstat", "100 2000 3\n");
        write(root, "proc/7/task/8/schedstat", "100 500 3\n");
        let probe = LinuxProbe::with_root(root);
        assert_eq!(probe.cpu_times().unwrap().total, 621);
        assert_eq!(probe.run_delay_ns(7), Some(2500));
        assert_eq!(probe.run_delay_ns(9), None);
        // 계획 188: 스왑 자리에서 압축해 둔 것을 뺀 것이 디스크로 내려간 것이다.
        let vm = uuid::Uuid::from_u128(1);
        assert_eq!(probe.vm_memory(vm), None);
        let dir = format!("sys/fs/cgroup/system.slice/opl-vm-{vm}.scope");
        let stat = "anon 9\nzswap 100\nzswapped 300\nworkingset_refault_anon 2\n";
        write(root, &format!("{dir}/memory.stat"), stat);
        write(root, &format!("{dir}/memory.swap.current"), "1000\n");
        assert_eq!(
            probe.vm_memory(vm),
            Some(VmMemory {
                compressed: 300,
                swapped: 700,
                refaults: 2 * rustix::param::page_size() as u64,
            })
        );
        assert_eq!(probe.disk_io_time(), Some(DiskIoTime { ios: 2, ms: 0 }));
        assert_eq!(probe.memory(), Some((1, 2)));
        assert_eq!(probe.disk_bytes(), Some((2 * 512, 4 * 512)));
        assert_eq!(probe.nic_bytes(), Some((1000, 2000)));
        assert_eq!(
            probe.process(7),
            Some(ProcStat {
                cpu_ns: 300 * 1_000_000_000 / probe.clock_ticks,
                rss_mib: 3,
                start_ticks: Some(1),
                started_ms: Some(1_700_000_000_000 + 1000 / probe.clock_ticks),
            })
        );
        assert_eq!(
            probe.process(9).unwrap().cpu_ns,
            (100_000_000_000u128 * 1_000_000_000 / u128::from(probe.clock_ticks)) as u64
        );
        assert_eq!(probe.process(8), None);
        assert_eq!(
            probe.tap_counters("opabcn0"),
            Some(TapCounters {
                rx_bytes: 30,
                tx_bytes: 40,
                rx_packets: 3,
                tx_packets: 4,
                ifindex: 17,
            })
        );
        assert_eq!(probe.tap_counters("../../proc"), None);
        assert_eq!(probe.tap_counters("nope"), None);
        // 패킷 카운터가 없는 장치(br0)는 없음
        assert_eq!(probe.tap_counters("br0"), None);
        // 계획 75: 인터페이스 카운터 여섯(하나라도 없으면 없음)
        assert_eq!(probe.iface_counters("eth0"), None);
        for (c, v) in [
            ("rx_errors", 1),
            ("tx_errors", 2),
            ("rx_dropped", 3),
            ("tx_dropped", 4),
        ] {
            write(
                root,
                &format!("sys/class/net/eth0/statistics/{c}"),
                &format!("{v}\n"),
            );
        }
        assert_eq!(
            probe.iface_counters("eth0"),
            Some(IfaceCounters {
                rx_bytes: 1000,
                tx_bytes: 2000,
                rx_errors: 1,
                tx_errors: 2,
                rx_dropped: 3,
                tx_dropped: 4,
            })
        );
        assert_eq!(probe.iface_counters("../eth0"), None);
        let (used, total) = probe.fs(root).unwrap();
        assert!(total > 0 && used <= total);
    }

    /// 이 Mac에서 실제 값을 읽는다(값의 범위만 본다).
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_probe_reads_this_host() {
        let probe = MacProbe::default();
        let cpu = probe.cpu_times().unwrap();
        assert!(cpu.total > 0 && cpu.busy <= cpu.total);
        let (used, total) = probe.memory().unwrap();
        assert_eq!(total, crate::host::memory_mib());
        assert!(used > 0 && used <= total);
        assert!(probe.nic_bytes().is_some());
        // 이 시험 프로세스: CPU를 조금 쓰고 RSS가 있다.
        let me = probe.process(std::process::id()).unwrap();
        assert!(me.cpu_ns > 0);
        assert!(me.rss_mib > 0 && me.rss_mib < total);
        assert_eq!(probe.process(u32::MAX), None);
        assert_eq!(probe.disk_bytes(), None);
        assert_eq!(probe.tap_counters("en0"), None);
        let (used, total) = probe.fs(Path::new("/")).unwrap();
        assert!(total > 0 && used <= total);
    }

    /// Linux(CI)에서 실제 `/proc`·`/sys`를 읽는다(값의 범위만 본다).
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_probe_reads_this_host() {
        let probe = LinuxProbe::default();
        let cpu = probe.cpu_times().unwrap();
        assert!(cpu.total > 0 && cpu.busy <= cpu.total);
        let (used, total) = probe.memory().unwrap();
        assert_eq!(total, crate::host::memory_mib());
        assert!(used <= total);
        assert!(probe.disk_bytes().is_some());
        assert!(probe.nic_bytes().is_some());
        let me = probe.process(std::process::id()).unwrap();
        assert!(me.rss_mib > 0 && me.rss_mib < total);
        // 이 시험 프로세스는 방금 켜졌다(부팅 시각은 초 단위).
        let started = me.started_ms.unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        assert!(
            started <= now + 1000 && started + 3_600_000 > now,
            "{started} {now}"
        );
        let (used, total) = probe.fs(Path::new("/")).unwrap();
        assert!(total > 0 && used <= total);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn native_probe_reads_memory_here() {
        assert!(native().memory().is_some());
    }
}
