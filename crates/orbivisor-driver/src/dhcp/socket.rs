//! tap 하나의 DHCP 소켓(계획 107 §5.1). Linux: `socket(AF_PACKET, SOCK_RAW, htons(ETH_P_ALL))` → `SO_ATTACH_FILTER`(BPF:
//! 들어온 IPv4 UDP 목적 포트 67만) → `bind(sll_ifindex)` → tokio `AsyncFd`, 보내기는 같은 소켓으로. `ETH_P_IP` 소켓은 tap이
//! 브리지 포트일 때 브리지의 `rx_handler`가 프레임을 먼저 가져가 받지 못한다 — `ptype_all`(`ETH_P_ALL`)만 브리지 앞에서
//! 받는다. 그 밖의 OS는 `Unsupported`.

/// 고전 BPF 명령 하나(`struct sock_filter`와 같은 배치)
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SockFilter {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

/// `struct sock_fprog`와 같은 배치
#[repr(C)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

const fn op(code: u16, jt: u8, jf: u8, k: u32) -> SockFilter {
    SockFilter { code, jt, jf, k }
}

// 고전 BPF 명령 부호(linux/filter.h)
const LD_W_ABS: u16 = 0x20;
const LD_H_ABS: u16 = 0x28;
const LD_B_ABS: u16 = 0x30;
const LD_H_IND: u16 = 0x48;
const LDX_B_MSH: u16 = 0xb1;
const JEQ_K: u16 = 0x15;
const JSET_K: u16 = 0x45;
const RET_K: u16 = 0x06;
/// `SKF_AD_OFF + SKF_AD_PKTTYPE`(-0x1000 + 4): 패킷 종류(`sll_pkttype`)를 읽는 보조 자리
const AD_PKTTYPE: u32 = 0xffff_f004;
/// `PACKET_OUTGOING`: 이 장치로 나가는 프레임(브리지가 tap으로 보낸 다른 VM의 DHCP 등)
const PACKET_OUTGOING: u32 = 4;
/// 받아 둘 최대 바이트
const SNAP: u32 = 0x0004_0000;

/// tap에서 들어온(게스트가 보낸) IPv4 UDP 목적 포트 67 프레임만 받는 BPF 프로그램: 나가는 프레임·IPv4 아님·UDP 아님·조각은
/// 버린다. 목적 포트는 IP 머리 길이(IHL)를 보고 읽는다.
pub const BPF_PROGRAM: [SockFilter; 13] = [
    op(LD_W_ABS, 0, 0, AD_PKTTYPE),    // 0: A = pkttype
    op(JEQ_K, 10, 0, PACKET_OUTGOING), // 1: 나가는 프레임 → 12
    op(LD_H_ABS, 0, 0, 12),            // 2: A = ethertype
    op(JEQ_K, 0, 8, 0x0800),           // 3: IPv4 아님 → 12
    op(LD_B_ABS, 0, 0, 23),            // 4: A = IP 프로토콜
    op(JEQ_K, 0, 6, 17),               // 5: UDP 아님 → 12
    op(LD_H_ABS, 0, 0, 20),            // 6: A = 플래그·조각 위치
    op(JSET_K, 4, 0, 0x1fff),          // 7: 조각 → 12
    op(LDX_B_MSH, 0, 0, 14),           // 8: X = 4 * (IP[0] & 0xf)
    op(LD_H_IND, 0, 0, 16),            // 9: A = UDP 목적 포트(14 + X + 2)
    op(JEQ_K, 0, 1, 67),               // 10: 67 아님 → 12
    op(RET_K, 0, 0, SNAP),             // 11: 받음
    op(RET_K, 0, 0, 0),                // 12: 버림
];

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::CString;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    use tokio::io::Interest;
    use tokio::io::unix::AsyncFd;

    use super::{BPF_PROGRAM, SockFilter, SockFprog};

    /// tap 하나에 묶인 AF_PACKET 소켓
    #[derive(Debug)]
    pub struct DhcpSocket {
        fd: AsyncFd<OwnedFd>,
    }

    impl DhcpSocket {
        /// 장치 `ifname`에 소켓을 연다. 장치가 없으면 `NotFound`(VM이 이 노드에서 돌지 않음 — 오류가 아니다).
        pub fn open(ifname: &str) -> io::Result<Self> {
            let name =
                CString::new(ifname).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            // SAFETY: 널로 끝나는 이름을 넘긴다.
            let ifindex = unsafe { libc::if_nametoindex(name.as_ptr()) };
            if ifindex == 0 {
                let e = io::Error::last_os_error();
                return Err(match e.raw_os_error() {
                    Some(libc::ENODEV) | Some(libc::ENXIO) => {
                        io::Error::new(io::ErrorKind::NotFound, e)
                    }
                    _ => e,
                });
            }
            let protocol = (libc::ETH_P_ALL as u16).to_be();
            // SAFETY: 인자가 상수인 socket 호출. 돌려받은 fd는 곧바로 OwnedFd가 가진다.
            let raw = unsafe {
                libc::socket(
                    libc::AF_PACKET,
                    libc::SOCK_RAW | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                    i32::from(protocol),
                )
            };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: 방금 연 fd다.
            let fd = unsafe { OwnedFd::from_raw_fd(raw) };
            // 묶기 전에 거르개를 단다(묶기 전 모든 장치의 프레임이 쌓이지 않게).
            let prog = SockFprog {
                len: BPF_PROGRAM.len() as u16,
                filter: BPF_PROGRAM.as_ptr(),
            };
            // SAFETY: `prog`와 그것이 가리키는 상수 배열은 호출 동안 살아 있다. 배치는 `struct sock_fprog`와 같다.
            let rc = unsafe {
                libc::setsockopt(
                    fd.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_ATTACH_FILTER,
                    (&prog as *const SockFprog).cast(),
                    std::mem::size_of::<SockFprog>() as libc::socklen_t,
                )
            };
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: 0으로 채운 sockaddr_ll은 유효한 값이다.
            let mut addr: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
            addr.sll_family = libc::AF_PACKET as _;
            addr.sll_protocol = protocol as _;
            addr.sll_ifindex = ifindex as _;
            // SAFETY: `addr`는 sockaddr_ll이고 크기를 그대로 넘긴다.
            let rc = unsafe {
                libc::bind(
                    fd.as_raw_fd(),
                    (&addr as *const libc::sockaddr_ll).cast(),
                    std::mem::size_of::<libc::sockaddr_ll>() as libc::socklen_t,
                )
            };
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `OwnedFd`가 유효한 fd를 가지며, `AsyncFd`가 가진 동안 닫거나 바꾸지 않는다.
            let fd = unsafe { AsyncFd::register(fd) }?;
            let sock = Self { fd };
            // 거르개를 달기 전·묶기 전에 쌓인 다른 장치의 프레임을 비운다.
            let mut buf = [0u8; 2048];
            while sock.try_recv(&mut buf)?.is_some() {}
            Ok(sock)
        }

        /// 막지 않고 한 프레임을 읽는다(없으면 None).
        fn try_recv(&self, buf: &mut [u8]) -> io::Result<Option<usize>> {
            // SAFETY: `buf`는 그 길이만큼 쓸 수 있다.
            let n = unsafe {
                libc::recv(
                    self.fd.get_ref().as_raw_fd(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    libc::MSG_DONTWAIT,
                )
            };
            if n < 0 {
                let e = io::Error::last_os_error();
                return match e.kind() {
                    io::ErrorKind::WouldBlock => Ok(None),
                    _ => Err(e),
                };
            }
            Ok(Some(n as usize))
        }

        /// 프레임 하나를 기다려 읽는다(길이). 프레임이 `buf`보다 길면 잘린다.
        pub async fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
            self.fd
                .async_io(Interest::READABLE, |fd| {
                    // SAFETY: `buf`는 그 길이만큼 쓸 수 있다.
                    let n = unsafe {
                        libc::recv(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0)
                    };
                    if n < 0 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(n as usize)
                    }
                })
                .await
        }

        /// 이더넷 프레임 하나를 묶은 장치로 보낸다(게스트에게).
        pub async fn send(&self, frame: &[u8]) -> io::Result<()> {
            self.fd
                .async_io(Interest::WRITABLE, |fd| {
                    // SAFETY: `frame`은 그 길이만큼 읽을 수 있다.
                    let n = unsafe {
                        libc::send(fd.as_raw_fd(), frame.as_ptr().cast(), frame.len(), 0)
                    };
                    if n < 0 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(())
                    }
                })
                .await
        }
    }

    // `SockFilter`가 `struct sock_filter`와 같은 크기인지 컴파일 때 본다.
    const _: () =
        assert!(std::mem::size_of::<SockFilter>() == std::mem::size_of::<libc::sock_filter>());
    const _: () =
        assert!(std::mem::size_of::<SockFprog>() == std::mem::size_of::<libc::sock_fprog>());
}

#[cfg(target_os = "linux")]
pub use linux::DhcpSocket;

/// 이 OS에는 AF_PACKET이 없다. 여는 것은 늘 `Unsupported`다.
#[cfg(not(target_os = "linux"))]
#[derive(Debug)]
pub struct DhcpSocket {
    _private: (),
}

#[cfg(not(target_os = "linux"))]
impl DhcpSocket {
    pub fn open(_ifname: &str) -> std::io::Result<Self> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "the built-in DHCP server needs Linux (AF_PACKET)",
        ))
    }

    pub async fn recv(&self, _buf: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    pub async fn send(&self, _frame: &[u8]) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BPF 프로그램 바이트(`struct sock_filter` 배열, 작은 끝). `tcpdump -dd`꼴로 적은 기대값.
    #[test]
    fn bpf_program_bytes() {
        let words: Vec<(u16, u8, u8, u32)> = BPF_PROGRAM
            .iter()
            .map(|f| (f.code, f.jt, f.jf, f.k))
            .collect();
        assert_eq!(
            words,
            [
                (0x20, 0, 0, 0xfffff004),
                (0x15, 10, 0, 0x00000004),
                (0x28, 0, 0, 0x0000000c),
                (0x15, 0, 8, 0x00000800),
                (0x30, 0, 0, 0x00000017),
                (0x15, 0, 6, 0x00000011),
                (0x28, 0, 0, 0x00000014),
                (0x45, 4, 0, 0x00001fff),
                (0xb1, 0, 0, 0x0000000e),
                (0x48, 0, 0, 0x00000010),
                (0x15, 0, 1, 0x00000043),
                (0x06, 0, 0, 0x00040000),
                (0x06, 0, 0, 0x00000000),
            ]
        );
        assert_eq!(std::mem::size_of::<SockFilter>(), 8);
        // 뛰기는 모두 프로그램 안(끝 두 개의 ret)으로 간다.
        for (pc, f) in BPF_PROGRAM.iter().enumerate() {
            if f.code & 0x07 == 0x05 {
                for off in [f.jt, f.jf] {
                    let to = pc + 1 + usize::from(off);
                    assert!(to < BPF_PROGRAM.len(), "{pc}");
                    if off != 0 {
                        assert!(to == 12 || to == 11 || to == pc + 1, "{pc} -> {to}");
                    }
                }
            }
        }
    }

    /// 프로그램을 작은 해석기로 돌려 본다(커널 고전 BPF와 같은 뜻 — 쓰는 명령만).
    fn run(frame: &[u8], pkttype: u32) -> u32 {
        let (mut a, mut x, mut pc) = (0u32, 0u32, 0usize);
        let byte = |at: usize| u32::from(*frame.get(at).unwrap_or(&0));
        let half = |at: usize| (byte(at) << 8) | byte(at + 1);
        loop {
            let f = BPF_PROGRAM[pc];
            pc += 1;
            match f.code {
                LD_W_ABS if f.k == AD_PKTTYPE => a = pkttype,
                LD_H_ABS => a = half(f.k as usize),
                LD_B_ABS => a = byte(f.k as usize),
                LD_H_IND => a = half(x as usize + f.k as usize),
                LDX_B_MSH => x = 4 * (byte(f.k as usize) & 0xf),
                JEQ_K => pc += usize::from(if a == f.k { f.jt } else { f.jf }),
                JSET_K => pc += usize::from(if a & f.k != 0 { f.jt } else { f.jf }),
                RET_K => return f.k,
                c => panic!("unexpected op {c:#x}"),
            }
        }
    }

    #[test]
    fn bpf_program_keeps_only_incoming_udp_to_67() {
        use super::super::frame::{Udp, build_udp};
        use orbivisor_types::vm::MacAddr;
        let frame = |dst_port: u16| {
            build_udp(&Udp {
                src_mac: MacAddr([0x52, 0x54, 0, 1, 2, 3]),
                dst_mac: MacAddr([0xff; 6]),
                src_ip: "0.0.0.0".parse().unwrap(),
                dst_ip: "255.255.255.255".parse().unwrap(),
                src_port: 68,
                dst_port,
                payload: &[0; 300],
            })
        };
        let dhcp = frame(67);
        assert_eq!(run(&dhcp, 0), SNAP);
        // 브로드캐스트·멀티캐스트로 들어온 것도(pkttype 1·2)
        assert_eq!(run(&dhcp, 1), SNAP);
        assert_eq!(run(&dhcp, PACKET_OUTGOING), 0);
        assert_eq!(run(&frame(68), 0), 0);
        let mut tcp = dhcp.clone();
        tcp[23] = 6;
        assert_eq!(run(&tcp, 0), 0);
        let mut arp = dhcp.clone();
        arp[12..14].copy_from_slice(&[0x08, 0x06]);
        assert_eq!(run(&arp, 0), 0);
        let mut fragment = dhcp.clone();
        fragment[21] = 0x10;
        assert_eq!(run(&fragment, 0), 0);
        // IP 옵션이 있으면(IHL 6) 목적 포트는 4바이트 뒤다.
        let mut options = dhcp[..34].to_vec();
        options[14] = 0x46;
        options.extend([1, 1, 1, 0]);
        options.extend_from_slice(&dhcp[34..]);
        assert_eq!(run(&options, 0), SNAP);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn other_systems_are_unsupported() {
        let e = DhcpSocket::open("tap0").unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::Unsupported);
    }
}
