//! 프록시 VM의 NIC에 주소를 주고 이웃에게 알린다(계획 178-2). 이미지에 `ip` 프로그램이 없으므로 rtnetlink 메시지를 직접 만든다.

use std::net::Ipv4Addr;

use crate::proxy::ProxyNic;

const RTM_NEWLINK: u16 = 16;
const RTM_NEWADDR: u16 = 20;
const RTM_NEWROUTE: u16 = 24;
const NLMSG_ERROR: u16 = 2;
const NLM_F_REQUEST: u16 = 1;
const NLM_F_ACK: u16 = 4;
const NLM_F_REPLACE: u16 = 0x100;
const NLM_F_CREATE: u16 = 0x400;
const AF_INET: u8 = 2;
const IFF_UP: u32 = 1;

fn attr(out: &mut Vec<u8>, kind: u16, value: [u8; 4]) {
    out.extend_from_slice(&8u16.to_ne_bytes());
    out.extend_from_slice(&kind.to_ne_bytes());
    out.extend_from_slice(&value);
}

fn message(kind: u16, flags: u16, body: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(16 + body.len());
    m.extend_from_slice(&(16 + body.len() as u32).to_ne_bytes());
    m.extend_from_slice(&kind.to_ne_bytes());
    m.extend_from_slice(&(flags | NLM_F_REQUEST | NLM_F_ACK).to_ne_bytes());
    m.extend_from_slice(&[0; 8]);
    m.extend_from_slice(body);
    m
}

/// NIC를 켜고 주소와 기본 경로를 주는 메시지들. 여러 번 보내도 결과가 같다.
fn messages(index: u32, nic: &ProxyNic) -> Vec<Vec<u8>> {
    let mut link = vec![0; 4];
    link.extend_from_slice(&index.to_ne_bytes());
    link.extend_from_slice(&IFF_UP.to_ne_bytes());
    link.extend_from_slice(&IFF_UP.to_ne_bytes());
    attr(&mut link, 4, nic.mtu.to_ne_bytes()); // IFLA_MTU

    let mut addr = vec![AF_INET, nic.prefix, 0, 0];
    addr.extend_from_slice(&index.to_ne_bytes());
    attr(&mut addr, 1, nic.address.octets()); // IFA_ADDRESS
    attr(&mut addr, 2, nic.address.octets()); // IFA_LOCAL

    let replace = NLM_F_CREATE | NLM_F_REPLACE;
    let mut out = vec![
        message(RTM_NEWLINK, 0, &link),
        message(RTM_NEWADDR, replace, &addr),
    ];
    if let Some(gateway) = nic.gateway {
        // main 표(254), RTPROT_STATIC(4), 범위 전체(0), RTN_UNICAST(1)
        let mut route = vec![AF_INET, 0, 0, 0, 254, 4, 0, 1, 0, 0, 0, 0];
        attr(&mut route, 5, gateway.octets()); // RTA_GATEWAY
        attr(&mut route, 4, index.to_ne_bytes()); // RTA_OIF
        out.push(message(RTM_NEWROUTE, replace, &route));
    }
    out
}

/// 커널의 답: 0이면 성공, 아니면 errno. 답의 꼴이 아니면 None.
fn answer(reply: &[u8]) -> Option<i32> {
    let kind = u16::from_ne_bytes(reply.get(4..6)?.try_into().ok()?);
    let error = i32::from_ne_bytes(reply.get(16..20)?.try_into().ok()?);
    (kind == NLMSG_ERROR).then_some(-error)
}

/// 주소로 쓸 수 있는 값인지
pub(super) fn check(nic: &ProxyNic) -> Result<(), String> {
    let usable = |a: Ipv4Addr| {
        !(a.is_unspecified() || a.is_loopback() || a.is_multicast() || a.is_broadcast())
    };
    if !(1..=32).contains(&nic.prefix) || !usable(nic.address) || !nic.gateway.is_none_or(usable) {
        return Err(format!("bad address {}/{}", nic.address, nic.prefix));
    }
    if !(576..=65535).contains(&nic.mtu) {
        return Err(format!("bad MTU {}", nic.mtu));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn apply(index: u32, nic: &ProxyNic) -> std::io::Result<()> {
    use rustix::net::{
        AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType, netlink, recv, sendto,
        socket_with,
    };
    use std::io;

    let socket = socket_with(
        AddressFamily::NETLINK,
        SocketType::RAW,
        SocketFlags::CLOEXEC,
        None, // NETLINK_ROUTE(0)
    )?;
    let kernel = netlink::SocketAddrNetlink::new(0, 0);
    for (what, m) in ["link", "address", "route"]
        .iter()
        .zip(messages(index, nic))
    {
        sendto(&socket, &m, SendFlags::empty(), &kernel)?;
        let mut reply = [0u8; 1024];
        let (_, n) = recv(&socket, &mut reply, RecvFlags::empty())?;
        match answer(&reply[..n]) {
            Some(0) => {}
            Some(e) => {
                let e = io::Error::from_raw_os_error(e);
                return Err(io::Error::other(format!("cannot set the {what}: {e}")));
            }
            None => return Err(io::Error::other(format!("cannot set the {what}"))),
        }
    }
    Ok(())
}

/// `52:54:00:12:34:56`
pub(super) fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let bytes: Option<Vec<u8>> = (text.split(':'))
        .map(|b| u8::from_str_radix(b, 16).ok())
        .collect();
    bytes?.try_into().ok()
}

/// "이 주소는 이 MAC이다"를 모두에게 알리는 이더넷 틀(gratuitous ARP 요청)
fn announcement(mac: [u8; 6], address: Ipv4Addr) -> [u8; 42] {
    let mut f = [0; 42];
    f[..6].fill(0xff);
    f[6..12].copy_from_slice(&mac);
    f[12..14].copy_from_slice(&[0x08, 0x06]);
    // 이더넷(1), IPv4(0x0800), 길이 6·4, 요청(1)
    f[14..22].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 1]);
    f[22..28].copy_from_slice(&mac);
    f[28..32].copy_from_slice(&address.octets());
    f[38..42].copy_from_slice(&address.octets());
    f
}

/// 새 주소를 이웃에게 알린다. 지운 프록시의 IP를 다른 MAC으로 다시 쓰면, 알리지 않을 때 멤버는 옛 MAC으로 답하다가 몇 초
/// 뒤에야 고친다(OVN이 ARP에 대신 답해 우리의 ARP 요청은 멤버에게 닿지 않는다).
#[cfg(target_os = "linux")]
pub(super) fn announce(index: u32, mac: [u8; 6], address: Ipv4Addr) -> std::io::Result<()> {
    use rustix::net::addr::{SocketAddrArg, SocketAddrLen, SocketAddrOpaque};
    use rustix::net::{AddressFamily, SendFlags, SocketFlags, SocketType, sendto, socket_with};

    /// C의 `struct sockaddr_ll`
    #[repr(C)]
    struct Link {
        family: u16,
        protocol: u16,
        index: i32,
        hatype: u16,
        pkttype: u8,
        halen: u8,
        addr: [u8; 8],
    }
    // SAFETY: `self`는 부르는 동안 살아 있고, 커널이 AF_PACKET 주소로 읽는 `struct sockaddr_ll`과 배치·길이(20)가 같다.
    unsafe impl SocketAddrArg for Link {
        unsafe fn with_sockaddr<R>(
            &self,
            f: impl FnOnce(*const SocketAddrOpaque, SocketAddrLen) -> R,
        ) -> R {
            f(
                std::ptr::from_ref(self).cast(),
                size_of::<Self>() as SocketAddrLen,
            )
        }
    }
    let socket = socket_with(
        AddressFamily::PACKET,
        SocketType::RAW,
        SocketFlags::CLOEXEC,
        None, // 받지 않는다
    )?;
    let to = Link {
        family: AddressFamily::PACKET.as_raw(),
        protocol: 0x0806u16.to_be(),
        index: index as i32,
        hatype: 0,
        pkttype: 0,
        halen: 6,
        addr: [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0, 0],
    };
    sendto(
        &socket,
        &announcement(mac, address),
        SendFlags::empty(),
        &to,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_announcement_names_the_address_twice_and_the_mac_as_its_owner() {
        let mac = [0x52, 0x54, 0, 1, 2, 3];
        let f = announcement(mac, Ipv4Addr::new(10, 1, 2, 3));
        assert_eq!(parse_mac("52:54:00:01:02:03"), Some(mac));
        assert_eq!(parse_mac("52:54:00:01:02"), None);
        assert_eq!(f[..6], [0xff; 6]);
        assert_eq!(f[6..14], [0x52, 0x54, 0, 1, 2, 3, 8, 6]);
        assert_eq!(f[14..22], [0, 1, 8, 0, 6, 4, 0, 1]);
        assert_eq!(f[22..32], [0x52, 0x54, 0, 1, 2, 3, 10, 1, 2, 3]);
        assert_eq!(f[32..], [0, 0, 0, 0, 0, 0, 10, 1, 2, 3]);
    }

    fn nic(gateway: Option<Ipv4Addr>) -> ProxyNic {
        ProxyNic {
            address: Ipv4Addr::new(10, 1, 2, 3),
            prefix: 24,
            gateway,
            mtu: 1442,
        }
    }

    #[test]
    fn every_message_states_its_own_length() {
        let all = messages(2, &nic(Some(Ipv4Addr::new(10, 1, 2, 1))));
        assert_eq!(all.len(), 3);
        for m in &all {
            assert_eq!(
                u32::from_ne_bytes(m[..4].try_into().unwrap()) as usize,
                m.len()
            );
        }
        assert_eq!(all[1][16..20], [2, 24, 0, 0]);
        assert!(all[1].ends_with(&[10, 1, 2, 3]));
        assert_eq!(messages(2, &nic(None)).len(), 2);
    }

    #[test]
    fn the_kernel_answer_carries_a_negative_errno() {
        let mut reply = vec![0u8; 36];
        reply[4..6].copy_from_slice(&NLMSG_ERROR.to_ne_bytes());
        assert_eq!(answer(&reply), Some(0));
        reply[16..20].copy_from_slice(&(-17i32).to_ne_bytes());
        assert_eq!(answer(&reply), Some(17));
        assert_eq!(answer(&reply[..18]), None);
        assert_eq!(answer(&[0; 36]), None);
    }

    #[test]
    fn addresses_no_host_can_have_are_refused() {
        assert!(check(&nic(None)).is_ok());
        for bad in [
            ProxyNic {
                prefix: 0,
                ..nic(None)
            },
            ProxyNic {
                prefix: 33,
                ..nic(None)
            },
            ProxyNic {
                mtu: 100,
                ..nic(None)
            },
            ProxyNic {
                address: Ipv4Addr::LOCALHOST,
                ..nic(None)
            },
            nic(Some(Ipv4Addr::UNSPECIFIED)),
        ] {
            assert!(check(&bad).is_err(), "{bad:?}");
        }
    }
}
