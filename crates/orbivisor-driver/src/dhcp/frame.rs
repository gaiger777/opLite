//! tap에서 읽고 쓰는 이더넷 프레임(이더넷 II + IPv4 + UDP) 짓기·풀기. 짓는 쪽은 IPv4 머리·UDP 체크섬을 채운다. 푸는
//! 쪽은 체크섬을 보지 않는다: 게스트 virtio-net이 체크섬을 미루면(오프로드) 호스트 쪽 tap의 UDP 체크섬이 덜 채워져 있다.

use std::net::Ipv4Addr;

use orbivisor_types::vm::MacAddr;

pub const ETHERTYPE_IPV4: u16 = 0x0800;
pub const IPPROTO_UDP: u8 = 17;
pub const DHCP_SERVER_PORT: u16 = 67;
pub const DHCP_CLIENT_PORT: u16 = 68;

const ETH_LEN: usize = 14;
const IP_LEN: usize = 20;
const UDP_LEN: usize = 8;

/// 프레임에서 꺼낸 UDP 데이터그램
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Udp<'a> {
    pub src_mac: MacAddr,
    pub dst_mac: MacAddr,
    pub src_ip: Ipv4Addr,
    pub dst_ip: Ipv4Addr,
    pub src_port: u16,
    pub dst_port: u16,
    pub payload: &'a [u8],
}

/// 이더넷 프레임에서 IPv4 UDP를 꺼낸다. VLAN 태그·조각·IPv4 아닌 것·UDP 아닌 것·길이가 맞지 않는 것은 None. 이더넷
/// 끝의 채움 바이트는 IP 전체 길이로 잘라 낸다.
pub fn parse_udp(frame: &[u8]) -> Option<Udp<'_>> {
    if frame.len() < ETH_LEN + IP_LEN + UDP_LEN {
        return None;
    }
    if u16::from_be_bytes([frame[12], frame[13]]) != ETHERTYPE_IPV4 {
        return None;
    }
    let ip = &frame[ETH_LEN..];
    if ip[0] >> 4 != 4 {
        return None;
    }
    let ihl = usize::from(ip[0] & 0x0f) * 4;
    let total = usize::from(u16::from_be_bytes([ip[2], ip[3]]));
    // 더 조각(MF)이나 조각 위치가 있으면 조각이다.
    let fragment = u16::from_be_bytes([ip[6], ip[7]]) & 0x3fff != 0;
    if ihl < IP_LEN || total < ihl + UDP_LEN || total > ip.len() || fragment || ip[9] != IPPROTO_UDP
    {
        return None;
    }
    let udp = &ip[ihl..total];
    let udp_len = usize::from(u16::from_be_bytes([udp[4], udp[5]]));
    if udp_len < UDP_LEN || udp_len > udp.len() {
        return None;
    }
    let mac = |at: usize| {
        let mut m = [0u8; 6];
        m.copy_from_slice(&frame[at..at + 6]);
        MacAddr(m)
    };
    let addr = |at: usize| Ipv4Addr::new(ip[at], ip[at + 1], ip[at + 2], ip[at + 3]);
    Some(Udp {
        dst_mac: mac(0),
        src_mac: mac(6),
        src_ip: addr(12),
        dst_ip: addr(16),
        src_port: u16::from_be_bytes([udp[0], udp[1]]),
        dst_port: u16::from_be_bytes([udp[2], udp[3]]),
        payload: &udp[UDP_LEN..udp_len],
    })
}

/// 이더넷 II + IPv4(옵션 없음, TTL 64, DF 없음) + UDP 프레임을 짓는다. IPv4 머리 체크섬과 UDP 체크섬(의사 머리 포함)을
/// 채운다.
pub fn build_udp(u: &Udp<'_>) -> Vec<u8> {
    let udp_len = UDP_LEN + u.payload.len();
    let total = IP_LEN + udp_len;
    let mut out = Vec::with_capacity(ETH_LEN + total);
    out.extend_from_slice(&u.dst_mac.0);
    out.extend_from_slice(&u.src_mac.0);
    out.extend_from_slice(&ETHERTYPE_IPV4.to_be_bytes());
    // IPv4 머리
    let ip_at = out.len();
    out.extend([0x45, 0]);
    out.extend_from_slice(&(total as u16).to_be_bytes());
    out.extend([0, 0, 0, 0, 64, IPPROTO_UDP, 0, 0]);
    out.extend_from_slice(&u.src_ip.octets());
    out.extend_from_slice(&u.dst_ip.octets());
    let sum = checksum(&[&out[ip_at..ip_at + IP_LEN]]);
    out[ip_at + 10..ip_at + 12].copy_from_slice(&sum.to_be_bytes());
    // UDP
    let udp_at = out.len();
    out.extend_from_slice(&u.src_port.to_be_bytes());
    out.extend_from_slice(&u.dst_port.to_be_bytes());
    out.extend_from_slice(&(udp_len as u16).to_be_bytes());
    out.extend([0, 0]);
    out.extend_from_slice(u.payload);
    let mut pseudo = Vec::with_capacity(12);
    pseudo.extend_from_slice(&u.src_ip.octets());
    pseudo.extend_from_slice(&u.dst_ip.octets());
    pseudo.extend([0, IPPROTO_UDP]);
    pseudo.extend_from_slice(&(udp_len as u16).to_be_bytes());
    let sum = match checksum(&[&pseudo, &out[udp_at..]]) {
        // 계산값 0은 0xffff로 보낸다(0은 "체크섬 없음" — RFC 768).
        0 => 0xffff,
        s => s,
    };
    out[udp_at + 6..udp_at + 8].copy_from_slice(&sum.to_be_bytes());
    out
}

/// 인터넷 체크섬(RFC 1071): 조각들을 이어 16비트 1의 보수 합의 보수. 홀수 길이는 끝에 0을 붙인 것으로 센다(조각 경계는
/// 짝수 길이여야 한다 — 여기서는 의사 머리 12바이트·IP 머리 20바이트).
pub fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum: u32 = 0;
    for part in parts {
        for pair in part.chunks(2) {
            let word = u16::from_be_bytes([pair[0], *pair.get(1).unwrap_or(&0)]);
            sum += u32::from(word);
        }
    }
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Udp<'static> {
        Udp {
            src_mac: MacAddr([0x02, 1, 2, 3, 4, 5]),
            dst_mac: MacAddr([0x52, 0x54, 0, 0x12, 0x34, 0x56]),
            src_ip: "10.0.0.1".parse().unwrap(),
            dst_ip: "10.0.0.5".parse().unwrap(),
            src_port: DHCP_SERVER_PORT,
            dst_port: DHCP_CLIENT_PORT,
            payload: b"hello dhcp",
        }
    }

    #[test]
    fn built_frames_carry_valid_checksums_and_parse_back() {
        let frame = build_udp(&sample());
        assert_eq!(frame.len(), 14 + 20 + 8 + 10);
        assert_eq!(&frame[12..14], &[0x08, 0x00]);
        // IP 머리를 다시 더하면(체크섬 포함) 0이다.
        assert_eq!(checksum(&[&frame[14..34]]), 0);
        // UDP도 의사 머리와 함께 0이다.
        let mut pseudo = vec![10, 0, 0, 1, 10, 0, 0, 5, 0, 17];
        pseudo.extend_from_slice(&18u16.to_be_bytes());
        assert_eq!(checksum(&[&pseudo, &frame[34..]]), 0);
        assert_eq!(parse_udp(&frame), Some(sample()));
    }

    /// 손으로 셈한 값(RFC 1071 예: 0x0001 + 0xf203 + 0xf4f5 + 0xf6f7 → 합 0x2ddf0 → 0xddf2 → 보수 0x220d)
    #[test]
    fn checksum_matches_rfc1071() {
        assert_eq!(
            checksum(&[&[0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7]]),
            0x220d
        );
        // 홀수 길이는 0을 붙인다.
        assert_eq!(checksum(&[&[0x01]]), !0x0100);
        // 고정 프레임의 바이트(IPv4 머리 체크섬 0x66c2)
        let frame = build_udp(&sample());
        assert_eq!(&frame[24..26], &[0x66, 0xc2]);
    }

    #[test]
    fn frames_that_are_not_plain_udp_are_ignored() {
        let good = build_udp(&sample());
        assert!(parse_udp(&good[..41]).is_none());
        let mut vlan = good.clone();
        vlan[12..14].copy_from_slice(&[0x81, 0x00]);
        assert!(parse_udp(&vlan).is_none());
        let mut tcp = good.clone();
        tcp[14 + 9] = 6;
        assert!(parse_udp(&tcp).is_none());
        let mut fragment = good.clone();
        fragment[14 + 6] = 0x20; // MF
        assert!(parse_udp(&fragment).is_none());
        let mut v6 = good.clone();
        v6[14] = 0x65;
        assert!(parse_udp(&v6).is_none());
        let mut long = good.clone();
        long[14 + 3] = 0xff; // 전체 길이가 프레임보다 길다
        assert!(parse_udp(&long).is_none());
        let mut udp_long = good.clone();
        udp_long[34 + 5] = 0xff;
        assert!(parse_udp(&udp_long).is_none());
        // 이더넷 채움 바이트는 잘라 낸다. DF 비트는 조각이 아니다.
        let mut padded = good.clone();
        padded[14 + 6] = 0x40;
        padded.extend([0u8; 8]);
        assert_eq!(parse_udp(&padded).unwrap().payload, b"hello dhcp");
    }
}
