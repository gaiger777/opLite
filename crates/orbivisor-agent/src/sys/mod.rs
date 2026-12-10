//! 운영체제에 닿는 부분. 유닉스는 uname·호스트 이름·네트워크 주소·statvfs가 공통이고([`unix`] — macOS에서도 시험됨), 파일
//! 시스템 목록·얼리기·지표·끄기·비밀번호는 운영체제마다다([`linux`]·[`freebsd`]·[`windows`]). 그 밖(개발 중인 macOS)에서는
//! "unsupported" 오류다([`other`]).

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(target_os = "freebsd")]
mod freebsd;
#[cfg(target_os = "freebsd")]
pub use freebsd::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(not(any(target_os = "linux", target_os = "freebsd", windows)))]
mod other;
#[cfg(not(any(target_os = "linux", target_os = "freebsd", windows)))]
pub use other::*;

/// uname 칸(Windows는 `release` = 빌드 번호, `version` = `<주>.<부>` — qemu-ga `kernel-release`·`kernel-version`과 같음)
#[derive(Debug, Clone, Default)]
pub struct Uname {
    pub sysname: String,
    pub release: String,
    pub version: String,
    pub machine: String,
}
