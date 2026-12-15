//! 내장 DHCP의 답 고르기(계획 107 §5.2). 순수 함수 — 요청 하나와 그 tap의 임대 하나로 답(또는 답하지 않음)을 정한다.

use std::net::Ipv4Addr;

use orbivisor_types::vm::MacAddr;

use super::codec::{FLAG_BROADCAST, MessageType, Reply, Request, opt};

/// 임대 시간(옵션 51, 하루). T1·T2(58·59)는 RFC 2131 §4.4.5 기본(0.5·0.875).
pub const LEASE_SECS: u32 = 86_400;
pub const RENEWAL_SECS: u32 = LEASE_SECS / 2;
pub const REBINDING_SECS: u32 = LEASE_SECS / 8 * 7;

/// tap 하나(VM NIC 하나)에 줄 임대. 주소는 IPAM이 정해 둔 그 NIC의 IPv4 하나뿐이다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    /// NIC의 MAC. 다른 MAC의 요청에는 답하지 않는다.
    pub mac: MacAddr,
    pub ip: Ipv4Addr,
    /// 서브넷 접두사 길이(옵션 1)
    pub prefix: u8,
    /// 알리는 게이트웨이(옵션 3, 준 경우만)
    pub gateway: Option<Ipv4Addr>,
    /// 옵션 6(비면 보내지 않음)
    pub dns: Vec<Ipv4Addr>,
    /// 옵션 26(모르면 보내지 않음)
    pub mtu: Option<u16>,
    /// 옵션 12(VM 이름)
    pub hostname: String,
    /// 옵션 54: 게이트웨이, 없으면 예약된 첫 호스트 주소(설계 §5.2)
    pub server_id: Ipv4Addr,
    /// 답 프레임의 보낸 MAC(`ipam::server_mac` — 노드를 옮겨도 같다)
    pub server_mac: MacAddr,
}

/// 요청 `req`에 대한 답. 설계 §5.2 표: MAC이 임대와 다르면 없음, DISCOVER → OFFER, REQUEST → 청한 주소(옵션 50, 없으면
/// ciaddr)가 임대와 같으면 ACK·다르면 NAK(다른 서버를 고른 REQUEST — 옵션 54가 우리 것이 아님 — 에는 답하지 않음),
/// INFORM → 주소 없는 ACK, RELEASE·DECLINE과 서버 메시지는 없음.
pub fn reply(req: &Request, lease: &Lease) -> Option<Reply> {
    if req.chaddr != lease.mac {
        return None;
    }
    let base = |kind, ciaddr, yiaddr, options| Reply {
        kind,
        xid: req.xid,
        flags: req.flags,
        ciaddr,
        yiaddr,
        giaddr: req.giaddr,
        chaddr: req.chaddr,
        options,
    };
    let unspecified = Ipv4Addr::UNSPECIFIED;
    match req.kind {
        MessageType::Discover => Some(base(
            MessageType::Offer,
            unspecified,
            lease.ip,
            options(lease, true),
        )),
        MessageType::Request => {
            if req.server_id.is_some_and(|s| s != lease.server_id) {
                return None;
            }
            let wanted = req
                .requested_ip
                .or((!req.ciaddr.is_unspecified()).then_some(req.ciaddr));
            if wanted == Some(lease.ip) {
                Some(base(
                    MessageType::Ack,
                    req.ciaddr,
                    lease.ip,
                    options(lease, true),
                ))
            } else {
                Some(base(
                    MessageType::Nak,
                    unspecified,
                    unspecified,
                    vec![(opt::SERVER_ID, lease.server_id.octets().to_vec())],
                ))
            }
        }
        MessageType::Inform => Some(base(
            MessageType::Ack,
            req.ciaddr,
            unspecified,
            options(lease, false),
        )),
        MessageType::Release
        | MessageType::Decline
        | MessageType::Offer
        | MessageType::Ack
        | MessageType::Nak => None,
    }
}

/// OFFER·ACK의 옵션(옵션 53 뒤). INFORM의 ACK(`lease_time` 거짓)는 임대 시간을 싣지 않는다(RFC 2131 표 3).
fn options(lease: &Lease, lease_time: bool) -> Vec<(u8, Vec<u8>)> {
    let mut out = vec![(opt::SERVER_ID, lease.server_id.octets().to_vec())];
    if lease_time {
        out.push((opt::LEASE_TIME, LEASE_SECS.to_be_bytes().to_vec()));
        out.push((opt::RENEWAL_TIME, RENEWAL_SECS.to_be_bytes().to_vec()));
        out.push((opt::REBINDING_TIME, REBINDING_SECS.to_be_bytes().to_vec()));
    }
    out.push((opt::SUBNET_MASK, mask(lease.prefix).octets().to_vec()));
    if let Some(gateway) = lease.gateway {
        out.push((opt::ROUTER, gateway.octets().to_vec()));
    }
    if !lease.dns.is_empty() {
        out.push((
            opt::DNS,
            lease.dns.iter().flat_map(|d| d.octets()).collect(),
        ));
    }
    if !lease.hostname.is_empty() {
        out.push((opt::HOSTNAME, lease.hostname.as_bytes().to_vec()));
    }
    if let Some(mtu) = lease.mtu {
        out.push((opt::MTU, mtu.to_be_bytes().to_vec()));
    }
    out
}

/// 접두사 길이 → 서브넷 마스크
pub fn mask(prefix: u8) -> Ipv4Addr {
    let prefix = u32::from(prefix.min(32));
    Ipv4Addr::from(u32::MAX.checked_shl(32 - prefix).unwrap_or(0))
}

/// 답을 보낼 곳(RFC 2131 §4.1): NAK와 브로드캐스트 비트를 켠 요청은 브로드캐스트(MAC·IP 모두), ciaddr가 있으면 그 주소,
/// 아니면 yiaddr로. 프레임은 그 tap(게스트 하나) 밖으로 나가지 않으므로 유니캐스트 MAC은 늘 클라이언트 MAC이다(ARP 없음).
pub fn destination(reply: &Reply) -> (MacAddr, Ipv4Addr) {
    const BROADCAST_MAC: MacAddr = MacAddr([0xff; 6]);
    if reply.kind == MessageType::Nak || reply.flags & FLAG_BROADCAST != 0 {
        return (BROADCAST_MAC, Ipv4Addr::BROADCAST);
    }
    if !reply.ciaddr.is_unspecified() {
        return (reply.chaddr, reply.ciaddr);
    }
    (reply.chaddr, reply.yiaddr)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: MacAddr = MacAddr([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    fn lease() -> Lease {
        Lease {
            mac: MAC,
            ip: ip("10.0.0.5"),
            prefix: 24,
            gateway: Some(ip("10.0.0.254")),
            dns: vec![ip("10.0.0.53"), ip("1.1.1.1")],
            mtu: Some(1450),
            hostname: "web-1".into(),
            server_id: ip("10.0.0.254"),
            server_mac: MacAddr([0x02, 1, 2, 3, 4, 5]),
        }
    }

    fn request(kind: MessageType) -> Request {
        Request {
            kind,
            xid: 0x1234_5678,
            flags: 0,
            ciaddr: Ipv4Addr::UNSPECIFIED,
            giaddr: Ipv4Addr::UNSPECIFIED,
            chaddr: MAC,
            requested_ip: None,
            server_id: None,
            client_id: None,
            parameters: Vec::new(),
        }
    }

    fn full_options() -> Vec<(u8, Vec<u8>)> {
        vec![
            (opt::SERVER_ID, vec![10, 0, 0, 254]),
            (opt::LEASE_TIME, 86_400u32.to_be_bytes().to_vec()),
            (opt::RENEWAL_TIME, 43_200u32.to_be_bytes().to_vec()),
            (opt::REBINDING_TIME, 75_600u32.to_be_bytes().to_vec()),
            (opt::SUBNET_MASK, vec![255, 255, 255, 0]),
            (opt::ROUTER, vec![10, 0, 0, 254]),
            (opt::DNS, vec![10, 0, 0, 53, 1, 1, 1, 1]),
            (opt::HOSTNAME, b"web-1".to_vec()),
            (opt::MTU, vec![0x05, 0xaa]),
        ]
    }

    #[test]
    fn discover_gets_an_offer_of_the_lease() {
        let r = reply(&request(MessageType::Discover), &lease()).unwrap();
        assert_eq!(r.kind, MessageType::Offer);
        assert_eq!((r.xid, r.flags), (0x1234_5678, 0));
        assert_eq!(r.ciaddr, Ipv4Addr::UNSPECIFIED);
        assert_eq!(r.yiaddr, ip("10.0.0.5"));
        assert_eq!(r.chaddr, MAC);
        assert_eq!(r.options, full_options());
        // 클라이언트가 다른 주소를 청해도 OFFER는 임대 주소다.
        let mut req = request(MessageType::Discover);
        req.requested_ip = Some(ip("10.0.0.99"));
        assert_eq!(reply(&req, &lease()).unwrap().yiaddr, ip("10.0.0.5"));
    }

    #[test]
    fn another_mac_gets_nothing() {
        for kind in [
            MessageType::Discover,
            MessageType::Request,
            MessageType::Inform,
        ] {
            let mut req = request(kind);
            req.chaddr = MacAddr([0x52, 0x54, 0, 0, 0, 1]);
            req.requested_ip = Some(ip("10.0.0.5"));
            assert_eq!(reply(&req, &lease()), None, "{kind:?}");
        }
    }

    #[test]
    fn request_for_the_lease_is_acked_and_others_are_naked() {
        // SELECTING·INIT-REBOOT: 옵션 50
        let mut req = request(MessageType::Request);
        req.requested_ip = Some(ip("10.0.0.5"));
        req.server_id = Some(ip("10.0.0.254"));
        let r = reply(&req, &lease()).unwrap();
        assert_eq!(
            (r.kind, r.yiaddr, r.ciaddr),
            (MessageType::Ack, ip("10.0.0.5"), Ipv4Addr::UNSPECIFIED)
        );
        assert_eq!(r.options, full_options());
        // RENEWING·REBINDING: ciaddr
        let mut req = request(MessageType::Request);
        req.ciaddr = ip("10.0.0.5");
        let r = reply(&req, &lease()).unwrap();
        assert_eq!(
            (r.kind, r.yiaddr, r.ciaddr),
            (MessageType::Ack, ip("10.0.0.5"), ip("10.0.0.5"))
        );
        // 다른 주소(옮긴 뒤 옛 임대·바깥 DHCP에서 받은 주소)는 NAK — 클라이언트가 DISCOVER부터 다시 한다.
        for (requested, ciaddr) in [
            (Some("10.0.0.9"), None),
            (None, Some("10.0.0.9")),
            (Some("192.168.1.20"), Some("10.0.0.5")),
            (None, None),
        ] {
            let mut req = request(MessageType::Request);
            req.requested_ip = requested.map(ip);
            req.ciaddr = ciaddr.map_or(Ipv4Addr::UNSPECIFIED, ip);
            let r = reply(&req, &lease()).unwrap();
            assert_eq!(r.kind, MessageType::Nak, "{requested:?} {ciaddr:?}");
            assert_eq!(
                (r.yiaddr, r.ciaddr),
                (Ipv4Addr::UNSPECIFIED, Ipv4Addr::UNSPECIFIED)
            );
            assert_eq!(r.options, vec![(opt::SERVER_ID, vec![10, 0, 0, 254])]);
        }
        // 다른 서버를 고른 REQUEST에는 답하지 않는다(RFC 2131 §4.3.2).
        let mut req = request(MessageType::Request);
        req.requested_ip = Some(ip("10.0.0.5"));
        req.server_id = Some(ip("192.168.1.1"));
        assert_eq!(reply(&req, &lease()), None);
    }

    #[test]
    fn inform_gets_options_without_an_address() {
        let mut req = request(MessageType::Inform);
        req.ciaddr = ip("10.0.0.5");
        let r = reply(&req, &lease()).unwrap();
        assert_eq!(r.kind, MessageType::Ack);
        assert_eq!(
            (r.yiaddr, r.ciaddr),
            (Ipv4Addr::UNSPECIFIED, ip("10.0.0.5"))
        );
        let want: Vec<_> = full_options()
            .into_iter()
            .filter(|(c, _)| ![opt::LEASE_TIME, opt::RENEWAL_TIME, opt::REBINDING_TIME].contains(c))
            .collect();
        assert_eq!(r.options, want);
    }

    #[test]
    fn release_decline_and_server_messages_get_nothing() {
        for kind in [
            MessageType::Release,
            MessageType::Decline,
            MessageType::Offer,
            MessageType::Ack,
            MessageType::Nak,
        ] {
            let mut req = request(kind);
            req.ciaddr = ip("10.0.0.5");
            req.requested_ip = Some(ip("10.0.0.5"));
            assert_eq!(reply(&req, &lease()), None, "{kind:?}");
        }
    }

    /// 게이트웨이·DNS·MTU·호스트 이름이 없으면 그 옵션을 보내지 않는다(격리된 망에 없는 기본 경로를 주지 않음).
    #[test]
    fn missing_values_leave_their_options_out() {
        let bare = Lease {
            gateway: None,
            dns: Vec::new(),
            mtu: None,
            hostname: String::new(),
            server_id: ip("10.0.0.1"),
            ..lease()
        };
        let r = reply(&request(MessageType::Discover), &bare).unwrap();
        let codes: Vec<u8> = r.options.iter().map(|(c, _)| *c).collect();
        assert_eq!(codes, [54, 51, 58, 59, 1]);
        assert_eq!(r.options[0].1, [10, 0, 0, 1]);
    }

    #[test]
    fn masks_and_destinations() {
        assert_eq!(mask(24), ip("255.255.255.0"));
        assert_eq!(mask(8), ip("255.0.0.0"));
        assert_eq!(mask(29), ip("255.255.255.248"));
        assert_eq!(mask(32), ip("255.255.255.255"));
        assert_eq!(mask(0), ip("0.0.0.0"));
        let broadcast = (MacAddr([0xff; 6]), Ipv4Addr::BROADCAST);
        let offer = reply(&request(MessageType::Discover), &lease()).unwrap();
        assert_eq!(destination(&offer), (MAC, ip("10.0.0.5")));
        let mut req = request(MessageType::Discover);
        req.flags = FLAG_BROADCAST;
        assert_eq!(destination(&reply(&req, &lease()).unwrap()), broadcast);
        let mut req = request(MessageType::Request);
        req.ciaddr = ip("10.0.0.5");
        assert_eq!(
            destination(&reply(&req, &lease()).unwrap()),
            (MAC, ip("10.0.0.5"))
        );
        req.ciaddr = ip("10.0.0.9");
        assert_eq!(destination(&reply(&req, &lease()).unwrap()), broadcast);
    }
}
