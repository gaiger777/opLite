//! veth의 안쪽 끝을 컨테이너의 네트워크 이름공간으로 옮긴다. `ip` 명령은 SELinux에서 `ifconfig_t`로 돌아 남의 사용자 이름공간에 닿지
//! 못하므로 커널에 직접 말한다.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};

const RTM_NEWLINK: u16 = 16;
const NLM_F_REQUEST_ACK: u16 = 0x1 | 0x4;
const IFLA_IFNAME: u16 = 3;
const IFLA_NET_NS_FD: u16 = 28;

/// 4바이트로 맞춘 속성 하나
fn attribute(out: &mut Vec<u8>, kind: u16, value: &[u8]) {
    out.extend((4 + value.len() as u16).to_ne_bytes());
    out.extend(kind.to_ne_bytes());
    out.extend(value);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// 장치 `index`를 이름공간 `netns`로 옮기고 거기서 `name`이라 부르는 요청
fn move_request(index: u32, name: &str, netns: i32) -> Vec<u8> {
    let mut body = vec![0u8; 4];
    body.extend(index.to_ne_bytes());
    body.extend([0u8; 8]);
    attribute(&mut body, IFLA_IFNAME, &[name.as_bytes(), &[0]].concat());
    attribute(&mut body, IFLA_NET_NS_FD, &netns.to_ne_bytes());
    let mut out = Vec::with_capacity(16 + body.len());
    out.extend((16 + body.len() as u32).to_ne_bytes());
    out.extend(RTM_NEWLINK.to_ne_bytes());
    out.extend(NLM_F_REQUEST_ACK.to_ne_bytes());
    out.extend(1u32.to_ne_bytes());
    out.extend(0u32.to_ne_bytes());
    out.extend(body);
    out
}

/// 노드의 장치 `ifname`을 이름공간 `netns`의 `name`으로 옮긴다.
pub(super) fn move_link(ifname: &str, name: &str, netns: BorrowedFd<'_>) -> io::Result<()> {
    let index = rustix::net::netdevice::name_to_index(netlink()?, ifname)?;
    let socket = netlink()?;
    let request = move_request(index, name, netns.as_raw_fd());
    rustix::net::send(&socket, &request, rustix::net::SendFlags::empty())?;
    let mut answer = [0u8; 512];
    let (_, n) = rustix::net::recv(&socket, &mut answer, rustix::net::RecvFlags::empty())?;
    // nlmsghdr(16) 뒤의 nlmsgerr.error: 0이면 됐다.
    let error = answer[..n]
        .get(16..20)
        .map(|b| i32::from_ne_bytes(b.try_into().expect("four bytes")))
        .ok_or_else(|| io::Error::other("short netlink answer"))?;
    if error == 0 {
        return Ok(());
    }
    Err(io::Error::from_raw_os_error(-error))
}

fn netlink() -> io::Result<OwnedFd> {
    // SAFETY: 새 소켓을 만들 뿐이고, 돌려받은 fd는 여기서만 갖는다.
    unsafe {
        let fd = libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            libc::NETLINK_ROUTE,
        );
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedFd::from_raw_fd(fd))
    }
}
