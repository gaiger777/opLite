//! 운영체제에 닿는 부분. uname·호스트 이름·네트워크 주소·statvfs는 유닉스 공통(macOS에서도 시험됨), 파일 시스템 목록·얼리기·
//! 지표·끄기·비밀번호는 Linux만([`linux`]) — 다른 곳에서는 "unsupported" 오류다([`other`]).

use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::net::{Ipv4Addr, Ipv6Addr};

use serde_json::{Value, json};

use crate::proto::{MAX_ADDRESSES, MAX_NICS, cap};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(not(target_os = "linux"))]
mod other;
#[cfg(not(target_os = "linux"))]
pub use other::*;

/// uname 칸
#[derive(Debug, Clone, Default)]
pub struct Uname {
    pub sysname: String,
    pub release: String,
    pub version: String,
    pub machine: String,
}

pub fn uname() -> Uname {
    // SAFETY: utsname은 C 문자열 배열 묶음이라 0으로 채워도 올바르고, uname이 끝에 NUL을 넣어 채운다.
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut u) } != 0 {
        return Uname::default();
    }
    // SAFETY: 성공한 uname은 칸마다 NUL로 끝나는 문자열을 쓴다.
    let s = |f: &[libc::c_char]| {
        unsafe { CStr::from_ptr(f.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    };
    Uname {
        sysname: s(&u.sysname),
        release: s(&u.release),
        version: s(&u.version),
        machine: s(&u.machine),
    }
}

pub fn hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: 버퍼 길이를 함께 넘긴다.
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return None;
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(&buf[..end]).into_owned())
}

/// 경로가 든 파일 시스템의 (쓴 바이트, 전체 바이트 — root 몫 뺌), qemu-ga `used-bytes`·`total-bytes`와 같은 셈
pub fn statvfs(path: &str) -> Option<(u64, u64)> {
    let c = CString::new(path).ok()?;
    // SAFETY: statvfs는 평범한 숫자 묶음이고 libc가 채운다.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    #[allow(clippy::useless_conversion)] // 플랫폼마다 칸 타입이 다르다(u32·u64).
    let (frsize, blocks, bfree, bavail) = (
        u64::from(s.f_frsize),
        u64::from(s.f_blocks),
        u64::from(s.f_bfree),
        u64::from(s.f_bavail),
    );
    let used = blocks.saturating_sub(bfree);
    Some((
        used.saturating_mul(frsize),
        (used + bavail).saturating_mul(frsize),
    ))
}

/// `guest-network-get-interfaces`: getifaddrs로 이름마다 주소를 모은다(NIC 64·주소 32).
pub fn interfaces() -> Result<Value, std::io::Error> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: 성공하면 head가 목록을 가리키고 freeifaddrs로 돌려준다.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut order: Vec<String> = Vec::new();
    let mut addrs: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut cur = head;
    while !cur.is_null() {
        // SAFETY: getifaddrs가 준 목록을 ifa_next를 따라 읽는다(freeifaddrs 전).
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;
        if ifa.ifa_name.is_null() {
            continue;
        }
        // SAFETY: ifa_name은 NUL로 끝나는 이름이다.
        let name = cap(unsafe { CStr::from_ptr(ifa.ifa_name) }.to_string_lossy());
        if !addrs.contains_key(&name) {
            if order.len() >= MAX_NICS {
                continue;
            }
            order.push(name.clone());
            addrs.insert(name.clone(), Vec::new());
        }
        // SAFETY: 주소·넷마스크 포인터는 비었거나 그 family의 sockaddr를 가리킨다.
        if let Some(addr) = unsafe { ip_of(ifa.ifa_addr, ifa.ifa_netmask) }
            && let Some(list) = addrs.get_mut(&name)
            && list.len() < MAX_ADDRESSES
        {
            list.push(addr);
        }
    }
    // SAFETY: getifaddrs가 준 목록을 한 번 돌려준다.
    unsafe { libc::freeifaddrs(head) };
    Ok(Value::Array(
        order
            .into_iter()
            .map(|name| {
                let mut nic = json!({ "name": name, "ip-addresses": addrs.remove(&name).unwrap_or_default() });
                if let Some(mac) = hardware_address(&name) {
                    nic["hardware-address"] = json!(mac);
                }
                nic
            })
            .collect(),
    ))
}

/// sockaddr → `{ip-address, ip-address-type, prefix}`
///
/// # Safety
/// `addr`·`mask`는 비었거나 올바른 sockaddr를 가리켜야 한다.
unsafe fn ip_of(addr: *const libc::sockaddr, mask: *const libc::sockaddr) -> Option<Value> {
    if addr.is_null() {
        return None;
    }
    let family = i32::from(unsafe { (*addr).sa_family });
    let (ip, kind, prefix) = if family == libc::AF_INET {
        let a = unsafe { &*addr.cast::<libc::sockaddr_in>() };
        let prefix = if mask.is_null() {
            32
        } else {
            unsafe { &*mask.cast::<libc::sockaddr_in>() }
                .sin_addr
                .s_addr
                .count_ones()
        };
        (
            Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)).to_string(),
            "ipv4",
            prefix,
        )
    } else if family == libc::AF_INET6 {
        let a = unsafe { &*addr.cast::<libc::sockaddr_in6>() };
        let prefix = if mask.is_null() {
            128
        } else {
            unsafe { &*mask.cast::<libc::sockaddr_in6>() }
                .sin6_addr
                .s6_addr
                .iter()
                .map(|b| b.count_ones())
                .sum()
        };
        (
            Ipv6Addr::from(a.sin6_addr.s6_addr).to_string(),
            "ipv6",
            prefix,
        )
    } else {
        return None;
    };
    Some(json!({ "ip-address": ip, "ip-address-type": kind, "prefix": prefix }))
}
