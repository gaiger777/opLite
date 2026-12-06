//! NFLOG(nfnetlink_log) 읽기(계획 89-3 §4.1): nftables 기록 줄(`log group N snaplen 128 prefix "ov1:…"`)이 보낸 패킷 머리를
//! 받는다. 메시지 풀기([`parse_messages`])와 IP·L4 머리 풀기([`parse_headers`])는 순수 함수라 어디서나 시험하고, 소켓
//! ([`NflogSocket`])은 Linux에만 있다. 입력은 믿지 않는 자료로 다룬다(길이 검사, 모르는 속성 건너뜀 — 패닉 없음).
//! 페이로드는 머리를 푸는 데만 쓰고 버린다(설계 §13).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// netlink 머리(`nlmsghdr`) 길이
const NLMSG_HDRLEN: usize = 16;
/// `nfgenmsg` 길이
const NFGEN_LEN: usize = 4;
/// `NFNL_SUBSYS_ULOG << 8 | NFULNL_MSG_PACKET`
const MSG_PACKET: u16 = 4 << 8;
/// `NFNL_SUBSYS_ULOG << 8 | NFULNL_MSG_CONFIG`
#[cfg(target_os = "linux")]
const MSG_CONFIG: u16 = (4 << 8) | 1;
const NLMSG_ERROR: u16 = 2;

// NFULA_* 속성
const NFULA_PACKET_HDR: u16 = 1;
const NFULA_IFINDEX_INDEV: u16 = 4;
const NFULA_IFINDEX_OUTDEV: u16 = 5;
const NFULA_IFINDEX_PHYSINDEV: u16 = 6;
const NFULA_IFINDEX_PHYSOUTDEV: u16 = 7;
const NFULA_PAYLOAD: u16 = 9;
const NFULA_PREFIX: u16 = 10;
const NFULA_HWHEADER: u16 = 16;

/// NFLOG 패킷 하나(쓰는 칸만)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NflogPacket {
    /// `log prefix`(끝 NUL 뺌)
    pub prefix: String,
    /// `skb->protocol`(이더넷 형, 예: 0x0800)
    pub hw_protocol: u16,
    /// 받은·보낼 장치. 브리지 family에서 커널이 `br_netfilter`와 함께 빌드되었으면 `indev`·`outdev`는 브리지이고
    /// 포트(tap)는 `physindev`·`physoutdev`다.
    pub indev: Option<u32>,
    pub outdev: Option<u32>,
    pub physindev: Option<u32>,
    pub physoutdev: Option<u32>,
    /// 이더넷 머리(받는 MAC 6 + 보낸 MAC 6 + 형 2)
    pub hw_header: Option<[u8; 14]>,
    /// L3 머리부터(`snaplen`까지)
    pub payload: Vec<u8>,
}

impl NflogPacket {
    /// 들어온 포트(tap) — `physindev`가 없으면 `indev`
    pub fn in_port(&self) -> Option<u32> {
        self.physindev.or(self.indev)
    }

    /// 나갈 포트(tap)
    pub fn out_port(&self) -> Option<u32> {
        self.physoutdev.or(self.outdev)
    }

    /// 이더넷 머리의 받는 MAC과 보낸 MAC
    pub fn macs(&self) -> Option<([u8; 6], [u8; 6])> {
        let h = self.hw_header?;
        let mut dst = [0; 6];
        let mut src = [0; 6];
        dst.copy_from_slice(&h[..6]);
        src.copy_from_slice(&h[6..12]);
        Some((dst, src))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NflogError {
    #[error("truncated netlink message")]
    Truncated,
    #[error("netlink error {0}")]
    Netlink(i32),
    #[error("NFLOG packet without a prefix or payload")]
    Incomplete,
    #[error("not an IPv4 or IPv6 header")]
    NotIp,
}

/// 받은 데이터그램 하나(netlink 메시지 여럿)를 푼다. NFLOG 패킷 메시지만 내고, 설정 응답(오류 0)·끝 표시는 건너뛴다.
/// 깨진 메시지는 그 자리에 오류를 내고, 길이가 틀려 다음 메시지를 찾을 수 없으면 거기서 멈춘다.
pub fn parse_messages(buf: &[u8]) -> Vec<Result<NflogPacket, NflogError>> {
    let mut out = Vec::new();
    let mut off = 0;
    while buf.len().saturating_sub(off) >= NLMSG_HDRLEN {
        let len = u32::from_ne_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
        let kind = u16::from_ne_bytes(buf[off + 4..off + 6].try_into().unwrap());
        if len < NLMSG_HDRLEN || len > buf.len() - off {
            out.push(Err(NflogError::Truncated));
            break;
        }
        let body = &buf[off + NLMSG_HDRLEN..off + len];
        match kind {
            MSG_PACKET => out.push(parse_packet(body)),
            NLMSG_ERROR => {
                let code = body
                    .get(..4)
                    .map(|b| i32::from_ne_bytes(b.try_into().unwrap()))
                    .unwrap_or(0);
                if code != 0 {
                    out.push(Err(NflogError::Netlink(code)));
                }
            }
            _ => {}
        }
        off += align4(len);
    }
    out
}

fn align4(n: usize) -> usize {
    (n + 3) & !3
}

/// `nfgenmsg` 뒤 속성들
fn parse_packet(body: &[u8]) -> Result<NflogPacket, NflogError> {
    let mut attrs = body.get(NFGEN_LEN..).ok_or(NflogError::Truncated)?;
    let mut p = NflogPacket::default();
    let mut have_prefix = false;
    let mut have_payload = false;
    while attrs.len() >= 4 {
        let len = u16::from_ne_bytes([attrs[0], attrs[1]]) as usize;
        // NLA_F_NESTED·NLA_F_NET_BYTEORDER 비트를 뗀다.
        let kind = u16::from_ne_bytes([attrs[2], attrs[3]]) & 0x3fff;
        if len < 4 || len > attrs.len() {
            return Err(NflogError::Truncated);
        }
        let data = &attrs[4..len];
        let be32 = || {
            data.get(..4)
                .map(|b| u32::from_be_bytes(b.try_into().unwrap()))
        };
        match kind {
            NFULA_PACKET_HDR => {
                if let Some(b) = data.get(..2) {
                    p.hw_protocol = u16::from_be_bytes([b[0], b[1]]);
                }
            }
            NFULA_IFINDEX_INDEV => p.indev = be32(),
            NFULA_IFINDEX_OUTDEV => p.outdev = be32(),
            NFULA_IFINDEX_PHYSINDEV => p.physindev = be32(),
            NFULA_IFINDEX_PHYSOUTDEV => p.physoutdev = be32(),
            NFULA_HWHEADER => p.hw_header = data.get(..14).map(|h| h.try_into().unwrap()),
            NFULA_PAYLOAD => {
                p.payload = data.to_vec();
                have_payload = true;
            }
            NFULA_PREFIX => {
                let text = data.split(|c| *c == 0).next().unwrap_or_default();
                p.prefix = String::from_utf8_lossy(text).into_owned();
                have_prefix = true;
            }
            _ => {}
        }
        attrs = &attrs[align4(len).min(attrs.len())..];
    }
    if !have_prefix || !have_payload {
        return Err(NflogError::Incomplete);
    }
    Ok(p)
}

/// IP·L4 머리에서 꺼낸 것
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Headers {
    pub src: IpAddr,
    pub dst: IpAddr,
    /// IP 프로토콜 번호(IPv6 확장 머리 뒤의 것)
    pub proto: u8,
    /// tcp·udp·sctp·udplite의 보낸·받는 포트, icmp·icmpv6은 `dport`에 형. 머리가 잘렸거나 뒤 조각이면 0.
    pub sport: u16,
    pub dport: u16,
}

/// L3 머리(IPv4·IPv6 — 판은 첫 4비트로 본다, VLAN 꼬리표가 있어도 같다)를 푼다.
pub fn parse_headers(payload: &[u8]) -> Result<Headers, NflogError> {
    match payload.first().map(|b| b >> 4) {
        Some(4) => {
            let ihl = usize::from(payload[0] & 0x0f) * 4;
            if ihl < 20 || payload.len() < 20 {
                return Err(NflogError::NotIp);
            }
            let src = Ipv4Addr::from(<[u8; 4]>::try_from(&payload[12..16]).unwrap());
            let dst = Ipv4Addr::from(<[u8; 4]>::try_from(&payload[16..20]).unwrap());
            let proto = payload[9];
            let frag_offset = u16::from_be_bytes([payload[6], payload[7]]) & 0x1fff;
            let l4 = if frag_offset == 0 {
                payload.get(ihl..)
            } else {
                None
            };
            Ok(with_ports(src.into(), dst.into(), proto, l4))
        }
        Some(6) => {
            if payload.len() < 40 {
                return Err(NflogError::NotIp);
            }
            let src = Ipv6Addr::from(<[u8; 16]>::try_from(&payload[8..24]).unwrap());
            let dst = Ipv6Addr::from(<[u8; 16]>::try_from(&payload[24..40]).unwrap());
            let mut next = payload[6];
            let mut at = 40;
            let mut l4 = None;
            // 확장 머리 따라가기(8개까지 — 잘렸으면 포트 없이)
            for _ in 0..8 {
                match next {
                    // 홉마다·경로·목적지 옵션
                    0 | 43 | 60 => {
                        let Some(h) = payload.get(at..at + 2) else {
                            break;
                        };
                        next = h[0];
                        at += (usize::from(h[1]) + 1) * 8;
                    }
                    // 조각: 첫 조각만 포트가 있다
                    44 => {
                        let Some(h) = payload.get(at..at + 8) else {
                            break;
                        };
                        next = h[0];
                        let offset = u16::from_be_bytes([h[2], h[3]]) >> 3;
                        at += 8;
                        if offset != 0 {
                            return Ok(with_ports(src.into(), dst.into(), next, None));
                        }
                    }
                    _ => {
                        l4 = payload.get(at..);
                        break;
                    }
                }
            }
            Ok(with_ports(src.into(), dst.into(), next, l4))
        }
        _ => Err(NflogError::NotIp),
    }
}

fn with_ports(src: IpAddr, dst: IpAddr, proto: u8, l4: Option<&[u8]>) -> Headers {
    let (mut sport, mut dport) = (0, 0);
    if let Some(l4) = l4 {
        match proto {
            // tcp·udp·dccp·sctp·udplite: 보낸·받는 포트가 맨 앞
            6 | 17 | 33 | 132 | 136 if l4.len() >= 4 => {
                sport = u16::from_be_bytes([l4[0], l4[1]]);
                dport = u16::from_be_bytes([l4[2], l4[3]]);
            }
            // icmp·icmpv6: 형
            1 | 58 if !l4.is_empty() => dport = u16::from(l4[0]),
            _ => {}
        }
    }
    Headers {
        src,
        dst,
        proto,
        sport,
        dport,
    }
}

/// NFLOG 그룹에 붙은 netlink 소켓(Linux). 받기는 막히는 `recv`(제한 시간 1초)라 따로 된 스레드에서 부른다.
#[cfg(target_os = "linux")]
#[derive(Debug)]
pub struct NflogSocket {
    fd: std::os::fd::OwnedFd,
}

#[cfg(target_os = "linux")]
impl NflogSocket {
    /// 그룹 `group`에 붙고 패킷의 앞 `copy`바이트를 받는다. 받기 버퍼를 넉넉히(4 MiB) 잡는다 — 넘치면 `recv`가
    /// `ENOBUFS`(놓친 기록은 카운터가 센다).
    pub fn bind(group: u16, copy: u32) -> std::io::Result<Self> {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        // SAFETY: 인자가 상수인 socket 호출. 돌려받은 fd는 곧바로 OwnedFd가 가진다.
        let raw = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::NETLINK_NETFILTER,
            )
        };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: 방금 만든 열린 fd이고 다른 곳에서 갖지 않는다.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let sock = Self { fd };
        let fd = sock.fd.as_raw_fd();
        // SAFETY: sockaddr_nl을 0으로 채워 family만 둔다(포트는 커널이 고름).
        let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        // SAFETY: addr는 sockaddr_nl 크기만큼 산 값이다.
        let rc = unsafe {
            libc::bind(
                fd,
                (&addr as *const libc::sockaddr_nl).cast(),
                std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            )
        };
        if rc < 0 {
            return Err(std::io::Error::last_os_error());
        }
        sock.set_int(libc::SOL_SOCKET, libc::SO_RCVBUF, 4 << 20)?;
        let timeout = libc::timeval {
            tv_sec: 1,
            tv_usec: 0,
        };
        // SAFETY: timeval 크기만큼 산 값
        let rc = unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                (&timeout as *const libc::timeval).cast(),
                std::mem::size_of::<libc::timeval>() as libc::socklen_t,
            )
        };
        if rc < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // NFULNL_CFG_CMD_BIND, 그다음 NFULNL_COPY_PACKET + 복사 길이
        sock.config(group, 1, &[1, 0, 0, 0])?;
        let mut mode = copy.to_be_bytes().to_vec();
        mode.extend([2, 0, 0, 0]);
        sock.config(group, 2, &mode)?;
        Ok(sock)
    }

    fn set_int(&self, level: i32, name: i32, value: i32) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        // SAFETY: i32 크기만큼 산 값
        let rc = unsafe {
            libc::setsockopt(
                self.fd.as_raw_fd(),
                level,
                name,
                (&value as *const i32).cast(),
                std::mem::size_of::<i32>() as libc::socklen_t,
            )
        };
        if rc < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// 설정 메시지 하나(속성 `attr` 하나)를 보내고 응답(ACK)을 본다.
    fn config(&self, group: u16, attr: u16, data: &[u8]) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        let attr_len = 4 + data.len();
        let len = NLMSG_HDRLEN + NFGEN_LEN + align4(attr_len);
        let mut msg = Vec::with_capacity(len);
        msg.extend((len as u32).to_ne_bytes());
        msg.extend(MSG_CONFIG.to_ne_bytes());
        // NLM_F_REQUEST | NLM_F_ACK
        msg.extend((1u16 | 4).to_ne_bytes());
        msg.extend(1u32.to_ne_bytes());
        msg.extend(0u32.to_ne_bytes());
        msg.extend([libc::AF_UNSPEC as u8, 0]);
        msg.extend(group.to_be_bytes());
        msg.extend((attr_len as u16).to_ne_bytes());
        msg.extend(attr.to_ne_bytes());
        msg.extend(data);
        msg.resize(len, 0);
        // SAFETY: msg는 len 바이트 산 버퍼
        let rc = unsafe { libc::send(self.fd.as_raw_fd(), msg.as_ptr().cast(), msg.len(), 0) };
        if rc < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut buf = [0u8; 256];
        let n = self.recv(&mut buf)?;
        for r in parse_messages(&buf[..n]) {
            if let Err(NflogError::Netlink(code)) = r {
                return Err(std::io::Error::from_raw_os_error(-code));
            }
        }
        Ok(())
    }

    /// 데이터그램 하나를 받는다. 1초 동안 없으면 `WouldBlock`/`TimedOut`, 받기 버퍼가 넘쳤으면 `ENOBUFS`.
    pub fn recv(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::os::fd::AsRawFd;
        // SAFETY: buf는 len 바이트 산 버퍼
        let n = unsafe { libc::recv(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(n as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 속성 하나
    fn attr(kind: u16, data: &[u8]) -> Vec<u8> {
        let mut out = ((4 + data.len()) as u16).to_ne_bytes().to_vec();
        out.extend(kind.to_ne_bytes());
        out.extend(data);
        out.resize(align4(out.len()), 0);
        out
    }

    /// NFLOG 패킷 메시지 하나(nlmsghdr + nfgenmsg + 속성)
    fn message(kind: u16, attrs: &[Vec<u8>]) -> Vec<u8> {
        let mut body = vec![7, 0, 0x10, 0x73]; // AF_BRIDGE, 판 0, 그룹 4211
        for a in attrs {
            body.extend(a);
        }
        raw(kind, body)
    }

    /// 몸이 그대로인 netlink 메시지(오류 응답 — 몸 앞 4바이트가 오류 번호)
    fn raw(kind: u16, body: Vec<u8>) -> Vec<u8> {
        let len = NLMSG_HDRLEN + body.len();
        let mut out = (len as u32).to_ne_bytes().to_vec();
        out.extend(kind.to_ne_bytes());
        out.extend([0u8; 10]);
        out.extend(body);
        out
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// 실제 커널(Rocky 10, 6.12 — br_netfilter와 함께 빌드)이 브리지 family `log group … snaplen 128`로 보낸 메시지의 꼴:
    /// 포트는 PHYSINDEV·PHYSOUTDEV(3·4), INDEV·OUTDEV는 브리지(2), HWHEADER는 받는·보낸 MAC과 형.
    fn bridged(prefix: &str, payload: &[u8]) -> Vec<u8> {
        let mut p = prefix.as_bytes().to_vec();
        p.push(0);
        message(
            MSG_PACKET,
            &[
                attr(NFULA_PACKET_HDR, &[0x08, 0x00, 2, 0]),
                attr(NFULA_PREFIX, &p),
                attr(NFULA_IFINDEX_PHYSINDEV, &3u32.to_be_bytes()),
                attr(NFULA_IFINDEX_INDEV, &2u32.to_be_bytes()),
                attr(NFULA_IFINDEX_PHYSOUTDEV, &4u32.to_be_bytes()),
                attr(NFULA_IFINDEX_OUTDEV, &2u32.to_be_bytes()),
                attr(8, &hex("000600000e085a95f6b00000")),
                attr(15, &[0, 1]),
                attr(17, &[0, 0x0e]),
                attr(NFULA_HWHEADER, &hex("e698228b3bb10e085a95f6b00800")),
                attr(3, &[0; 16]),
                attr(NFULA_PAYLOAD, payload),
            ],
        )
    }

    const PING: &str = "4500005409e840004001fd6cc0a85901c0a8590208006a64";
    const TCP: &str = "4500003c9135400040067632c0a85901c0a85902c9861538";
    const UDP: &str = "4500001d7878400040118f03c0a85901c0a85902de5a03e8";
    const UDP6: &str =
        "600337d500091140fd890000000000000000000000000001fd890000000000000000000000000002d2a10035";

    #[test]
    fn bridged_packets_are_parsed() {
        let mut buf = bridged("ov1:o:observe out", &hex(PING));
        buf.extend(bridged("ov1:a:3f2a9c01b2d4.0 in", &hex(TCP)));
        // 설정 ACK(오류 0)와 끝 표시는 건너뛴다.
        buf.extend(raw(NLMSG_ERROR, vec![0; 20]));
        buf.extend(message(3, &[]));
        let got = parse_messages(&buf);
        assert_eq!(got.len(), 2, "{got:?}");
        let ping = got[0].as_ref().unwrap();
        assert_eq!(ping.prefix, "ov1:o:observe out");
        assert_eq!(ping.hw_protocol, 0x0800);
        assert_eq!((ping.in_port(), ping.out_port()), (Some(3), Some(4)));
        let (dst, src) = ping.macs().unwrap();
        assert_eq!(dst, [0xe6, 0x98, 0x22, 0x8b, 0x3b, 0xb1]);
        assert_eq!(src, [0x0e, 0x08, 0x5a, 0x95, 0xf6, 0xb0]);
        let h = parse_headers(&ping.payload).unwrap();
        assert_eq!(
            h,
            Headers {
                src: "192.168.89.1".parse().unwrap(),
                dst: "192.168.89.2".parse().unwrap(),
                proto: 1,
                sport: 0,
                dport: 8,
            }
        );
        let tcp = parse_headers(&got[1].as_ref().unwrap().payload).unwrap();
        assert_eq!((tcp.proto, tcp.dport), (6, 5432));
        // 브리지 없는 커널(INDEV가 곧 포트)
        let plain = message(
            MSG_PACKET,
            &[
                attr(NFULA_PREFIX, b"ov1:d:default-in in\0"),
                attr(NFULA_IFINDEX_OUTDEV, &9u32.to_be_bytes()),
                attr(NFULA_PAYLOAD, &hex(UDP)),
            ],
        );
        let p = parse_messages(&plain).remove(0).unwrap();
        assert_eq!((p.in_port(), p.out_port(), p.macs()), (None, Some(9), None));
        let udp = parse_headers(&p.payload).unwrap();
        assert_eq!((udp.proto, udp.sport, udp.dport), (17, 56922, 1000));
    }

    #[test]
    fn ipv6_headers_follow_extension_headers() {
        let h = parse_headers(&hex(UDP6)).unwrap();
        assert_eq!(h.src, "fd89::1".parse::<IpAddr>().unwrap());
        assert_eq!(h.dst, "fd89::2".parse::<IpAddr>().unwrap());
        assert_eq!((h.proto, h.sport, h.dport), (17, 53921, 53));
        // 홉마다 옵션(8바이트) 뒤 TCP 443
        let mut v6 = hex(UDP6)[..40].to_vec();
        v6[6] = 0;
        v6.extend([6, 0, 0, 0, 0, 0, 0, 0]);
        v6.extend([0x30, 0x39, 0x01, 0xbb]);
        let h = parse_headers(&v6).unwrap();
        assert_eq!((h.proto, h.sport, h.dport), (6, 12345, 443));
        // 첫 조각이 아니면 포트 없음
        let mut frag = hex(UDP6)[..40].to_vec();
        frag[6] = 44;
        frag.extend([17, 0, 0, 0x08, 0, 0, 0, 1]);
        let h = parse_headers(&frag).unwrap();
        assert_eq!((h.proto, h.dport), (17, 0));
        // ICMPv6 echo
        let mut icmp = hex(UDP6)[..40].to_vec();
        icmp[6] = 58;
        icmp.extend([128, 0]);
        assert_eq!(parse_headers(&icmp).unwrap().dport, 128);
        // 뒤 IPv4 조각도 포트 없음
        let mut v4 = hex(TCP);
        v4[6] = 0x00;
        v4[7] = 0x10;
        assert_eq!(parse_headers(&v4).unwrap().dport, 0);
    }

    #[test]
    fn broken_input_is_refused() {
        assert_eq!(parse_headers(&[]), Err(NflogError::NotIp));
        assert_eq!(parse_headers(&[0x45; 10]), Err(NflogError::NotIp));
        assert_eq!(parse_headers(&[0x60; 30]), Err(NflogError::NotIp));
        assert_eq!(parse_headers(&[0x41; 40]), Err(NflogError::NotIp));
        // 잘린 TCP 머리: 포트 없이
        let tcp = hex(TCP);
        assert_eq!(parse_headers(&tcp[..22]).unwrap().dport, 0);
        // 길이가 버퍼보다 긴 메시지
        let mut m = bridged("ov1:o:observe in", &hex(PING));
        m[0] = 0xff;
        assert_eq!(parse_messages(&m), vec![Err(NflogError::Truncated)]);
        // 접두사 없는 패킷
        let m = message(MSG_PACKET, &[attr(NFULA_PAYLOAD, &hex(PING))]);
        assert_eq!(parse_messages(&m), vec![Err(NflogError::Incomplete)]);
        // netlink 오류
        let m = raw(NLMSG_ERROR, (-1i32).to_ne_bytes().to_vec());
        assert_eq!(parse_messages(&m), vec![Err(NflogError::Netlink(-1))]);
    }

    proptest::proptest! {
        /// 무작위 바이트와 몇 바이트를 바꾸고 자른 실제 메시지에 패닉하지 않는다(설계 §13 — 수집기 입력은 믿지 않는다).
        #[test]
        fn random_bytes_never_panic(
            noise in proptest::collection::vec(proptest::num::u8::ANY, 0..300),
            edits in proptest::collection::vec((proptest::num::usize::ANY, proptest::num::u8::ANY), 1..5),
            cut in proptest::num::usize::ANY,
        ) {
            let mut real = bridged("ov1:a:3f2a9c01b2d4.0 in", &hex(TCP));
            for (i, b) in edits {
                let n = real.len();
                real[i % n] = b;
            }
            real.truncate(cut % (real.len() + 1));
            for buf in [noise, real] {
                for p in parse_messages(&buf).into_iter().flatten() {
                    let _ = parse_headers(&p.payload);
                }
                let _ = parse_headers(&buf);
            }
        }
    }
}
