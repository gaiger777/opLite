//! Windows: 판(`RtlGetVersion`·레지스트리)·호스트 이름·네트워크(`GetAdaptersAddresses`)·파일 시스템(고정 드라이브)·지표
//! (`GlobalMemoryStatusEx`·`GetSystemTimes`·Toolhelp 프로세스)·끄기(`InitiateShutdownW`)·비밀번호(`NetUserSetInfo` 1003).
//!
//! 얼리기: qemu-ga의 Windows VSS는 자체 VSS 공급자(COM+ 등록 DLL)가 `DoSnapshotSet`의 commit 단계에서 호스트의 녹이기를
//! 기다리며 쓰기를 붙잡는다. 공급자 없이 요청자만으로는 그 창을 붙잡을 수 없다(writer `Freeze`는 `DoSnapshotSet` 안에서만
//! 오고, 시스템 공급자는 게스트 안 섀도 복사본을 만든 뒤 곧 녹인다). 그래서 이 에이전트는 고정 볼륨의 캐시를 디스크로 비우기만
//! (`FlushFileBuffers`) 하고 **얼리지 못했다는 오류**로 답한다 — 드라이버는 crash-consistent 경고로 스냅숏을 이어 간다.
//! 앱 일관 스냅숏이 필요한 Windows VM은 virtio-win의 qemu-ga(VSS 공급자 포함)를 쓴다.

use std::collections::HashMap;
use std::time::Instant;

use serde_json::{Value, json};
use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_BUFFER_OVERFLOW, FILETIME, HANDLE, INVALID_HANDLE_VALUE, LUID,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
    IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::NetworkManagement::NetManagement::{
    NERR_Success, NetUserSetInfo, USER_INFO_1003,
};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, FlushFileBuffers, GetDiskFreeSpaceExW,
    GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, GetVolumeNameForVolumeMountPointW,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetPerformanceInfo, K32GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
    PROCESS_MEMORY_COUNTERS,
};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::System::Shutdown::{
    InitiateShutdownW, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OTHER, SHUTDOWN_FORCE_OTHERS,
    SHUTDOWN_FORCE_SELF, SHUTDOWN_POWEROFF, SHUTDOWN_RESTART,
};
use windows_sys::Win32::System::SystemInformation::{
    ComputerNameDnsHostname, GetComputerNameExW, GlobalMemoryStatusEx, MEMORYSTATUSEX,
    OSVERSIONINFOW,
};
use windows_sys::Win32::System::Threading::{
    ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetCurrentProcess, GetProcessTimes,
    GetSystemTimes, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

use super::Uname;
use crate::parse::{self, CpuTimes, ProcSample, WinVersion, cpu_percent};
use crate::proto::{CmdError, MAX_ADDRESSES, MAX_FILESYSTEMS, MAX_NICS, MAX_PROCESSES, cap};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;

/// NUL로 끝나는 UTF-16
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16 버퍼의 첫 NUL까지
fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// NUL로 끝나는 UTF-16 포인터
///
/// # Safety
/// `p`는 비었거나 NUL로 끝나는 UTF-16 문자열을 가리켜야 한다.
unsafe fn from_wide_ptr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0;
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

fn filetime(t: &FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

/// 닫아야 하는 핸들
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 이 핸들은 이 값만 가지고 있다.
        unsafe { CloseHandle(self.0) };
    }
}

/// `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`의 문자열 값(없으면 빈 문자열)
fn current_version(name: &str) -> String {
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let value = wide(name);
    let mut buf = [0u16; 256];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: 버퍼 크기(바이트)를 함께 넘긴다. RRF_RT_REG_SZ는 끝 NUL을 붙여 준다.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if r == 0 {
        from_wide(&buf)
    } else {
        String::new()
    }
}

fn version() -> WinVersion {
    // SAFETY: 크기 칸을 채운 OSVERSIONINFOW를 넘긴다(RtlGetVersion은 호환 모드 거짓말이 없다).
    let mut info: OSVERSIONINFOW = unsafe { std::mem::zeroed() };
    info.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
    unsafe { RtlGetVersion(&mut info) };
    WinVersion {
        major: info.dwMajorVersion,
        minor: info.dwMinorVersion,
        build: info.dwBuildNumber,
        product: current_version("ProductName"),
        display_version: current_version("DisplayVersion"),
        installation_type: current_version("InstallationType"),
    }
}

/// os-release 꼴로 만든 Windows 판(`id` `mswindows` — [`parse::windows_os_release`])
pub fn os_release_text() -> Option<String> {
    Some(parse::windows_os_release(&version()))
}

/// qemu-ga와 같은 칸: `release` = 빌드 번호, `version` = `<주>.<부>`
pub fn uname() -> Uname {
    let v = version();
    Uname {
        sysname: "Windows".into(),
        release: v.build.to_string(),
        version: format!("{}.{}", v.major, v.minor),
        machine: std::env::consts::ARCH.into(),
    }
}

pub fn hostname() -> Option<String> {
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: 버퍼 길이(글자)를 함께 넘긴다.
    let ok = unsafe { GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &mut len) };
    (ok != 0).then(|| from_wide(&buf))
}

/// sockaddr → `{ip-address, ip-address-type, prefix}`
///
/// # Safety
/// `addr`는 비었거나 그 family의 sockaddr를 가리켜야 한다.
unsafe fn ip_of(addr: *const SOCKADDR, prefix: u8) -> Option<Value> {
    if addr.is_null() {
        return None;
    }
    let family = unsafe { (*addr).sa_family };
    let (ip, kind) = if family == AF_INET {
        let a = unsafe { &*addr.cast::<SOCKADDR_IN>() };
        let raw = unsafe { a.sin_addr.S_un.S_addr };
        (
            std::net::Ipv4Addr::from(u32::from_be(raw)).to_string(),
            "ipv4",
        )
    } else if family == AF_INET6 {
        let a = unsafe { &*addr.cast::<SOCKADDR_IN6>() };
        (
            std::net::Ipv6Addr::from(unsafe { a.sin6_addr.u.Byte }).to_string(),
            "ipv6",
        )
    } else {
        return None;
    };
    Some(json!({ "ip-address": ip, "ip-address-type": kind, "prefix": prefix }))
}

/// `guest-network-get-interfaces`: 어댑터마다 이름(FriendlyName — qemu-ga와 같음)·MAC·유니캐스트 주소(NIC 64·주소 32)
pub fn interfaces() -> Result<Value, std::io::Error> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 << 10;
    let mut buf: Vec<u64>;
    loop {
        // u64로 잡아 구조체 정렬을 맞춘다.
        buf = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: 버퍼 크기(바이트)를 함께 넘긴다. 모자라면 ERROR_BUFFER_OVERFLOW와 필요한 크기를 준다.
        let r = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC),
                flags,
                std::ptr::null(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match r {
            0 => break,
            ERROR_BUFFER_OVERFLOW => continue,
            e => return Err(std::io::Error::from_raw_os_error(e as i32)),
        }
    }
    let mut out = Vec::new();
    let mut cur = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !cur.is_null() && out.len() < MAX_NICS {
        // SAFETY: GetAdaptersAddresses가 버퍼 안에 Next로 이은 목록을 썼다(buf가 살아 있는 동안 읽는다).
        let a = unsafe { &*cur };
        cur = a.Next;
        let name = cap(unsafe { from_wide_ptr(a.FriendlyName) });
        let mut addrs = Vec::new();
        let mut u = a.FirstUnicastAddress;
        while !u.is_null() && addrs.len() < MAX_ADDRESSES {
            // SAFETY: 같은 버퍼 안의 유니캐스트 주소 목록이다.
            let ua = unsafe { &*u };
            u = ua.Next;
            if let Some(v) = unsafe { ip_of(ua.Address.lpSockaddr, ua.OnLinkPrefixLength) } {
                addrs.push(v);
            }
        }
        let mut nic = json!({ "name": name, "ip-addresses": addrs });
        let len = (a.PhysicalAddressLength as usize).min(a.PhysicalAddress.len());
        if len > 0 {
            let mac: Vec<String> = a.PhysicalAddress[..len]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            nic["hardware-address"] = json!(mac.join(":"));
        }
        out.push(nic);
    }
    Ok(Value::Array(out))
}

/// 고정 드라이브의 루트(`C:\` 따위)
fn fixed_drives() -> Vec<String> {
    // SAFETY: 인자 없는 호출이다.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:\\", char::from(b'A' + i)))
        .filter(|root| {
            let w = wide(root);
            // SAFETY: NUL로 끝나는 경로다.
            unsafe { GetDriveTypeW(w.as_ptr()) == DRIVE_FIXED }
        })
        .take(MAX_FILESYSTEMS)
        .collect()
}

/// 드라이브의 (쓴 바이트, 전체 바이트)
fn usage(root: &str) -> Option<(u64, u64)> {
    let w = wide(root);
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: NUL로 끝나는 경로와 세 칸을 넘긴다.
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) };
    (ok != 0).then(|| (total.saturating_sub(free), total))
}

/// `guest-get-fsinfo`: 고정 드라이브마다 `{name(볼륨 GUID 경로), mountpoint, type, used-bytes, total-bytes, disk}`
pub fn fsinfo() -> Result<Value, CmdError> {
    Ok(Value::Array(
        fixed_drives()
            .into_iter()
            .map(|root| {
                let w = wide(&root);
                let mut volume = [0u16; 64];
                let mut fstype = [0u16; 32];
                // SAFETY: 버퍼 길이(글자)를 함께 넘긴다.
                let name = if unsafe {
                    GetVolumeNameForVolumeMountPointW(
                        w.as_ptr(),
                        volume.as_mut_ptr(),
                        volume.len() as u32,
                    )
                } != 0
                {
                    from_wide(&volume)
                } else {
                    String::new()
                };
                // SAFETY: 쓰지 않는 칸은 null, 파일 시스템 이름 버퍼는 길이와 함께 넘긴다.
                let ok = unsafe {
                    GetVolumeInformationW(
                        w.as_ptr(),
                        std::ptr::null_mut(),
                        0,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        fstype.as_mut_ptr(),
                        fstype.len() as u32,
                    ) != 0
                };
                let mut fs = json!({
                    "name": cap(name),
                    "mountpoint": cap(root.clone()),
                    "type": cap(if ok { from_wide(&fstype) } else { String::new() }),
                    "disk": [],
                });
                if let Some((used, total)) = usage(&root) {
                    fs["used-bytes"] = json!(used);
                    fs["total-bytes"] = json!(total);
                }
                fs
            })
            .collect(),
    ))
}

/// 고정 볼륨(`\\.\C:`)의 캐시를 디스크로 비운다 → 비운 수
fn flush_volumes() -> u64 {
    fixed_drives()
        .iter()
        .filter(|root| {
            let w = wide(&format!(r"\\.\{}", root.trim_end_matches('\\')));
            // SAFETY: NUL로 끝나는 장치 경로, 보안 속성·틀 없음.
            let h = unsafe {
                CreateFileW(
                    w.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                )
            };
            if h == INVALID_HANDLE_VALUE {
                return false;
            }
            let h = Handle(h);
            // SAFETY: 열린 볼륨 핸들이다.
            unsafe { FlushFileBuffers(h.0) != 0 }
        })
        .count() as u64
}

/// 얼리지 못한다(모듈 설명). 볼륨 캐시만 비우고 오류로 답해 드라이버가 crash-consistent로 넘어가게 한다.
pub fn freeze() -> Result<u64, CmdError> {
    let n = flush_volumes();
    Err(CmdError::generic(format!(
        "orbivisor-agent cannot hold a VSS freeze on Windows (that needs a VSS provider; use qemu-ga for \
         application-consistent snapshots); flushed {n} volume(s) instead"
    )))
}

/// 얼린 것이 없으니 녹인 수는 0이다(녹이기는 늘 성공).
pub fn thaw() -> u64 {
    0
}

/// `GetSystemTimes`(100ns): 커널 시간에 idle이 들어 있다.
fn cpu_times() -> Option<CpuTimes> {
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: 세 칸을 넘긴다.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    Some(CpuTimes {
        total: filetime(&kernel) + filetime(&user),
        idle: filetime(&idle),
    })
}

/// Toolhelp로 프로세스 목록 → 표본(누적 CPU 100ns, RSS = 워킹 셋). 열 수 없는 프로세스(보호된 것)는 0으로 둔다.
fn processes() -> Vec<ProcSample> {
    // SAFETY: 스냅숏 핸들은 Handle이 닫는다.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let snap = Handle(snap);
    // SAFETY: 크기 칸을 채운 PROCESSENTRY32W를 넘긴다.
    let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut out = Vec::new();
    let mut more = unsafe { Process32FirstW(snap.0, &mut e) } != 0;
    while more {
        let (cpu, rss) = process_usage(e.th32ProcessID);
        out.push(ProcSample {
            pid: e.th32ProcessID,
            name: from_wide(&e.szExeFile),
            cpu,
            rss,
        });
        // SAFETY: 같은 스냅숏과 항목이다.
        more = unsafe { Process32NextW(snap.0, &mut e) } != 0;
    }
    out
}

fn process_usage(pid: u32) -> (u64, u64) {
    if pid == 0 {
        return (0, 0);
    }
    // SAFETY: 핸들은 Handle이 닫는다.
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return (0, 0);
    }
    let h = Handle(h);
    let mut t = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut t;
    // SAFETY: 열린 프로세스 핸들과 네 칸을 넘긴다.
    let cpu = if unsafe { GetProcessTimes(h.0, created, exited, kernel, user) } != 0 {
        filetime(kernel) + filetime(user)
    } else {
        0
    };
    // SAFETY: 크기 칸을 함께 넘긴다.
    let mut m: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    m.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let rss = if unsafe { K32GetProcessMemoryInfo(h.0, &mut m, m.cb) } != 0 {
        m.WorkingSetSize as u64
    } else {
        0
    };
    (cpu, rss)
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

/// `orbivisor-metrics`. cached는 시스템 캐시(`GetPerformanceInfo`), 스왑은 커밋 한도 − 물리 메모리(페이지 파일)이고, 부하
/// 평균은 Windows에 없어 뺀다.
pub fn metrics(state: &mut MetricsState) -> Result<Value, CmdError> {
    let procs = processes();
    let now = Sample::take(&procs);
    let prev = state.prev.take();
    let cpu_pct = match (prev.as_ref().and_then(|p| p.cpu), now.cpu) {
        (Some(a), Some(b)) => cpu_percent(a, b),
        _ => 0.0,
    };
    let elapsed = prev
        .as_ref()
        .map(|p| u64::try_from(now.at.duration_since(p.at).as_nanos() / 100).unwrap_or(u64::MAX))
        .unwrap_or(0);
    let top = parse::top_processes(
        prev.as_ref().map(|p| &p.procs),
        &procs,
        elapsed,
        MAX_PROCESSES,
    );
    // 켜진 논리 프로세서(모든 그룹 — 핫플러그로 더한 것도 곧바로 셈, 계획 129). 프로세스 친화도는 뜰 때 정해져 늘지 않는다.
    // SAFETY: 인자만 받는다.
    let cpus = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }.max(1);

    // SAFETY: 크기 칸을 채운 구조체를 넘긴다.
    let mut mem: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    mem.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut mem) } == 0 {
        return Err(CmdError::generic(format!(
            "GlobalMemoryStatusEx failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let mut perf: PERFORMANCE_INFORMATION = unsafe { std::mem::zeroed() };
    perf.cb = std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32;
    let cached = if unsafe { K32GetPerformanceInfo(&mut perf, perf.cb) } != 0 {
        (perf.SystemCache as u64).saturating_mul(perf.PageSize as u64)
    } else {
        0
    };
    let filesystems: Vec<Value> = fixed_drives()
        .into_iter()
        .filter_map(|root| {
            let (used, total) = usage(&root)?;
            Some(json!({ "mountpoint": cap(root), "used": used, "total": total }))
        })
        .collect();
    state.prev = Some(now);
    Ok(json!({
        "cpu_percent": cpu_pct,
        "cpus": cpus,
        "mem": {
            "total": mem.ullTotalPhys,
            "available": mem.ullAvailPhys,
            "cached": cached,
            "swap_total": mem.ullTotalPageFile.saturating_sub(mem.ullTotalPhys),
            "swap_free": mem.ullAvailPageFile.saturating_sub(mem.ullAvailPhys),
        },
        "filesystems": filesystems,
        "top": top,
    }))
}

/// 이 프로세스 토큰의 SeShutdownPrivilege를 켠다(LocalSystem도 꺼진 채로 받는다).
fn enable_shutdown_privilege() -> Result<(), CmdError> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: 이 프로세스 의사 핸들, 토큰은 Handle이 닫는다.
    if unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    } == 0
    {
        return Err(CmdError::generic(format!(
            "cannot open the process token: {}",
            std::io::Error::last_os_error()
        )));
    }
    let token = Handle(token);
    let mut luid = LUID::default();
    // SAFETY: 이름은 상수 넓은 문자열이다.
    if unsafe { LookupPrivilegeValueW(std::ptr::null(), SE_SHUTDOWN_NAME, &mut luid) } == 0 {
        return Err(CmdError::generic("cannot look up SeShutdownPrivilege"));
    }
    let tp = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: 앞 상태는 받지 않는다. 성공이어도 GetLastError가 ERROR_NOT_ALL_ASSIGNED일 수 있다(그러면 InitiateShutdownW가 알린다).
    if unsafe {
        AdjustTokenPrivileges(
            token.0,
            0,
            &tp,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(CmdError::generic(format!(
            "cannot enable SeShutdownPrivilege: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

/// 게스트를 끈다(`powerdown` 끄고 전원 내림, `reboot` 다시 시작, `halt` 끄기만). qemu-ga처럼 열린 앱을 기다리지 않는다.
pub fn shutdown(mode: &str) -> Result<(), CmdError> {
    enable_shutdown_privilege()?;
    let flags = SHUTDOWN_FORCE_OTHERS
        | SHUTDOWN_FORCE_SELF
        | match mode {
            "powerdown" => SHUTDOWN_POWEROFF,
            "reboot" => SHUTDOWN_RESTART,
            _ => 0,
        };
    let msg = wide("hypervisor initiated shutdown");
    // SAFETY: 이 컴퓨터(null), NUL로 끝나는 메시지.
    let r = unsafe {
        InitiateShutdownW(
            std::ptr::null(),
            msg.as_ptr(),
            0,
            flags,
            SHTDN_REASON_FLAG_PLANNED | SHTDN_REASON_MAJOR_OTHER,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(CmdError::generic(format!(
            "InitiateShutdownW failed: {}",
            std::io::Error::from_raw_os_error(r as i32)
        )))
    }
}

/// `NetUserSetInfo` level 1003으로 로컬 계정 비밀번호를 바꾼다. 해시(crypted)는 Windows에 넣을 길이 없어 거절한다(qemu-ga와
/// 같음). 비밀번호는 오류에 넣지 않고, 넓은 문자열 사본은 쓴 뒤 지운다.
pub fn set_password(user: &str, password: &str, crypted: bool) -> Result<(), CmdError> {
    if crypted {
        return Err(CmdError::generic(
            "crypted passwords are not supported on Windows",
        ));
    }
    let user_w = wide(user);
    let mut pw = wide(password);
    let info = USER_INFO_1003 {
        usri1003_password: pw.as_mut_ptr(),
    };
    // SAFETY: 이 컴퓨터(null), NUL로 끝나는 이름, level 1003 구조체(pw가 사는 동안).
    let r = unsafe {
        NetUserSetInfo(
            std::ptr::null(),
            user_w.as_ptr(),
            1003,
            (&info as *const USER_INFO_1003).cast(),
            std::ptr::null_mut(),
        )
    };
    pw.iter_mut().for_each(|c| *c = 0);
    std::hint::black_box(&pw);
    if r == NERR_Success {
        Ok(())
    } else {
        Err(CmdError::generic(format!(
            "NetUserSetInfo failed for '{}' (error {r})",
            cap(user)
        )))
    }
}
