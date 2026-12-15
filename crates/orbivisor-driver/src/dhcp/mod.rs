//! 노드 내장 DHCP(계획 107 §5): 커널 네트워크(브리지·VXLAN) VM NIC의 tap 위에서 그 NIC의 IPAM 주소만 DHCPv4로 준다.
//! 답은 같은 tap으로만 나간다 — 브리지·바깥 LAN·다른 노드의 DHCP와 부딪히지 않는다. 코덱·답 고르기·프레임은 순수
//! 함수이고, 소켓(`AF_PACKET`)은 Linux에서만 열린다.

pub mod codec;
pub mod frame;
pub mod reply;
pub mod socket;

pub use codec::{CodecError, MessageType, Reply, Request};
pub use reply::{Lease, reply};
pub use socket::DhcpSocket;

use frame::{DHCP_CLIENT_PORT, DHCP_SERVER_PORT, Udp};

/// tap에서 읽은 프레임 하나에 대한 답 프레임. DHCP 요청이 아니거나(포트·꼴) 답하지 않을 요청이면 None.
/// DECLINE은 경고로 남긴다(주소는 IPAM이 정한 것이라 다른 주소를 줄 수 없다 — 게스트 안의 주소 충돌).
pub fn answer(frame: &[u8], lease: &Lease) -> Option<Vec<u8>> {
    let udp = frame::parse_udp(frame)?;
    if udp.dst_port != DHCP_SERVER_PORT {
        return None;
    }
    let request = match Request::parse(udp.payload) {
        Ok(r) => r,
        Err(e) => {
            tracing::debug!(error = %e, "ignoring a malformed DHCP message");
            return None;
        }
    };
    if request.kind == MessageType::Decline && request.chaddr == lease.mac {
        tracing::warn!(mac = %lease.mac, ip = %lease.ip, "the guest declined its address (address conflict inside the guest network?)");
    }
    let reply = reply(&request, lease)?;
    let (dst_mac, dst_ip) = reply::destination(&reply);
    let payload = reply.encode();
    Some(frame::build_udp(&Udp {
        src_mac: lease.server_mac,
        dst_mac,
        src_ip: lease.server_id,
        dst_ip,
        src_port: DHCP_SERVER_PORT,
        dst_port: DHCP_CLIENT_PORT,
        payload: &payload,
    }))
}

/// 소켓 `sock`에서 요청을 읽어 `lease`로 답하기를 끝없이 한다. 읽기·보내기가 실패하면(tap이 사라짐 등) 그 오류로 끝난다.
pub async fn serve(sock: &DhcpSocket, lease: &Lease) -> std::io::Result<()> {
    let mut buf = vec![0u8; 4096];
    loop {
        let n = sock.recv(&mut buf).await?;
        if let Some(out) = answer(&buf[..n], lease) {
            sock.send(&out).await?;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use orbivisor_types::vm::MacAddr;

    use super::*;

    const MAC: MacAddr = MacAddr([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);

    fn lease() -> Lease {
        Lease {
            mac: MAC,
            ip: "10.0.0.5".parse().unwrap(),
            prefix: 24,
            gateway: None,
            dns: Vec::new(),
            mtu: Some(1450),
            hostname: "vm-a1".into(),
            server_id: "10.0.0.1".parse().unwrap(),
            server_mac: MacAddr([0x02, 1, 2, 3, 4, 5]),
        }
    }

    /// 게스트가 보내는 DISCOVER 프레임(브로드캐스트, 0.0.0.0:68 → 255.255.255.255:67)
    fn discover(mac: MacAddr, flags: u16) -> Vec<u8> {
        let mut dhcp = vec![0u8; codec::FIXED_LEN];
        dhcp[..4].copy_from_slice(&[1, 1, 6, 0]);
        dhcp[4..8].copy_from_slice(&0xdead_beefu32.to_be_bytes());
        dhcp[10..12].copy_from_slice(&flags.to_be_bytes());
        dhcp[28..34].copy_from_slice(&mac.0);
        dhcp.extend_from_slice(&codec::MAGIC_COOKIE);
        dhcp.extend([53, 1, 1, 255]);
        frame::build_udp(&Udp {
            src_mac: mac,
            dst_mac: MacAddr([0xff; 6]),
            src_ip: Ipv4Addr::UNSPECIFIED,
            dst_ip: Ipv4Addr::BROADCAST,
            src_port: DHCP_CLIENT_PORT,
            dst_port: DHCP_SERVER_PORT,
            payload: &dhcp,
        })
    }

    #[test]
    fn a_discover_frame_gets_an_offer_frame() {
        let out = answer(&discover(MAC, 0), &lease()).unwrap();
        let udp = frame::parse_udp(&out).unwrap();
        assert_eq!(udp.src_mac, MacAddr([0x02, 1, 2, 3, 4, 5]));
        assert_eq!(udp.dst_mac, MAC);
        assert_eq!(udp.src_ip, "10.0.0.1".parse::<Ipv4Addr>().unwrap());
        assert_eq!(udp.dst_ip, "10.0.0.5".parse::<Ipv4Addr>().unwrap());
        assert_eq!((udp.src_port, udp.dst_port), (67, 68));
        assert_eq!(&udp.payload[16..20], &[10, 0, 0, 5]);
        let options = codec::parse_options(&udp.payload[codec::FIXED_LEN + 4..]).unwrap();
        assert_eq!(options[0], (53, vec![2]));
        assert!(options.contains(&(26, vec![0x05, 0xaa])));
        assert!(options.contains(&(12, b"vm-a1".to_vec())));
        // 브로드캐스트 비트를 켠 클라이언트에는 브로드캐스트로
        let out = answer(&discover(MAC, codec::FLAG_BROADCAST), &lease()).unwrap();
        let udp = frame::parse_udp(&out).unwrap();
        assert_eq!(udp.dst_mac, MacAddr([0xff; 6]));
        assert_eq!(udp.dst_ip, Ipv4Addr::BROADCAST);
    }

    #[test]
    fn other_frames_get_nothing() {
        assert_eq!(
            answer(&discover(MacAddr([0x52, 0x54, 0, 0, 0, 9]), 0), &lease()),
            None
        );
        let mut to_client = discover(MAC, 0);
        // UDP 목적 포트 68
        to_client[14 + 20 + 3] = 68;
        assert_eq!(answer(&to_client, &lease()), None);
        let mut broken = discover(MAC, 0);
        broken[14 + 20 + 8 + codec::FIXED_LEN] = 0;
        assert_eq!(answer(&broken, &lease()), None);
        assert_eq!(answer(&[0u8; 10], &lease()), None);
    }
}
