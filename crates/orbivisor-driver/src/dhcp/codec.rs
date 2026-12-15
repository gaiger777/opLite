//! DHCPv4 메시지(RFC 2131 BOOTP 고정부 + RFC 2132 옵션)의 해독·부호화. 새 의존성 없이 내장 DHCP(계획 107 §5.2)가 쓰는
//! 만큼만: 고정부 236바이트, 매직 쿠키, 옵션 TLV. `sname`·`file` 칸은 보지 않는다(옵션 52 오버로드는 무시 — 그 칸에 든
//! 옵션은 읽지 않는다).

use std::net::Ipv4Addr;

use orbivisor_types::vm::MacAddr;
use thiserror::Error;

/// BOOTP 고정부 길이(op부터 file까지)
pub const FIXED_LEN: usize = 236;
/// 옵션 앞의 매직 쿠키(RFC 2131 §3)
pub const MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];
/// 보내는 메시지의 최소 길이(BOOTP 300바이트 — 옛 클라이언트가 짧은 메시지를 버리지 않게 0으로 채운다)
pub const MIN_REPLY_LEN: usize = 300;

/// BOOTP op
pub const BOOTREQUEST: u8 = 1;
pub const BOOTREPLY: u8 = 2;
/// htype 이더넷
pub const HTYPE_ETHERNET: u8 = 1;
/// flags의 브로드캐스트 비트(RFC 2131 §2)
pub const FLAG_BROADCAST: u16 = 0x8000;

/// 옵션 번호(RFC 2132)
pub mod opt {
    pub const PAD: u8 = 0;
    pub const SUBNET_MASK: u8 = 1;
    pub const ROUTER: u8 = 3;
    pub const DNS: u8 = 6;
    pub const HOSTNAME: u8 = 12;
    pub const MTU: u8 = 26;
    pub const REQUESTED_IP: u8 = 50;
    pub const LEASE_TIME: u8 = 51;
    pub const MESSAGE_TYPE: u8 = 53;
    pub const SERVER_ID: u8 = 54;
    pub const PARAMETER_LIST: u8 = 55;
    pub const RENEWAL_TIME: u8 = 58;
    pub const REBINDING_TIME: u8 = 59;
    pub const CLIENT_ID: u8 = 61;
    pub const END: u8 = 255;
}

/// DHCP 메시지 종류(옵션 53)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageType {
    Discover,
    Offer,
    Request,
    Decline,
    Ack,
    Nak,
    Release,
    Inform,
}

impl MessageType {
    pub fn code(self) -> u8 {
        match self {
            Self::Discover => 1,
            Self::Offer => 2,
            Self::Request => 3,
            Self::Decline => 4,
            Self::Ack => 5,
            Self::Nak => 6,
            Self::Release => 7,
            Self::Inform => 8,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::Discover,
            2 => Self::Offer,
            3 => Self::Request,
            4 => Self::Decline,
            5 => Self::Ack,
            6 => Self::Nak,
            7 => Self::Release,
            8 => Self::Inform,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CodecError {
    #[error("the message is {0} bytes, shorter than a BOOTP message with the magic cookie")]
    TooShort(usize),
    #[error("not a BOOTREQUEST (op {0})")]
    NotRequest(u8),
    #[error("not an Ethernet client (htype {0}, hlen {1})")]
    NotEthernet(u8, u8),
    #[error("no DHCP magic cookie")]
    NoCookie,
    #[error("option {0} runs past the end of the message")]
    Truncated(u8),
    #[error("option {0} has a bad length {1}")]
    BadLength(u8, usize),
    #[error("no DHCP message type (option 53)")]
    NoMessageType,
    #[error("unknown DHCP message type {0}")]
    UnknownType(u8),
}

/// 클라이언트가 보낸 DHCP 메시지에서 답을 고르는 데 쓰는 칸
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub kind: MessageType,
    pub xid: u32,
    pub flags: u16,
    pub ciaddr: Ipv4Addr,
    pub giaddr: Ipv4Addr,
    pub chaddr: MacAddr,
    /// 옵션 50
    pub requested_ip: Option<Ipv4Addr>,
    /// 옵션 54
    pub server_id: Option<Ipv4Addr>,
    /// 옵션 61(있는 그대로)
    pub client_id: Option<Vec<u8>>,
    /// 옵션 55
    pub parameters: Vec<u8>,
}

impl Request {
    /// UDP 페이로드 `bytes`를 푼다. 이더넷(htype 1, hlen 6) BOOTREQUEST만 받는다.
    pub fn parse(bytes: &[u8]) -> Result<Self, CodecError> {
        if bytes.len() < FIXED_LEN + MAGIC_COOKIE.len() {
            return Err(CodecError::TooShort(bytes.len()));
        }
        if bytes[0] != BOOTREQUEST {
            return Err(CodecError::NotRequest(bytes[0]));
        }
        if bytes[1] != HTYPE_ETHERNET || bytes[2] != 6 {
            return Err(CodecError::NotEthernet(bytes[1], bytes[2]));
        }
        if bytes[FIXED_LEN..FIXED_LEN + 4] != MAGIC_COOKIE {
            return Err(CodecError::NoCookie);
        }
        let options = parse_options(&bytes[FIXED_LEN + 4..])?;
        let find = |code: u8| options.iter().find(|(c, _)| *c == code).map(|(_, v)| v);
        let addr = |code: u8| -> Result<Option<Ipv4Addr>, CodecError> {
            match find(code) {
                None => Ok(None),
                Some(v) if v.len() == 4 => Ok(Some(Ipv4Addr::new(v[0], v[1], v[2], v[3]))),
                Some(v) => Err(CodecError::BadLength(code, v.len())),
            }
        };
        let kind = match find(opt::MESSAGE_TYPE) {
            None => return Err(CodecError::NoMessageType),
            Some(v) if v.len() != 1 => {
                return Err(CodecError::BadLength(opt::MESSAGE_TYPE, v.len()));
            }
            Some(v) => MessageType::from_code(v[0]).ok_or(CodecError::UnknownType(v[0]))?,
        };
        let ip_at =
            |at: usize| Ipv4Addr::new(bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]);
        let mut chaddr = [0u8; 6];
        chaddr.copy_from_slice(&bytes[28..34]);
        Ok(Self {
            kind,
            xid: u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            flags: u16::from_be_bytes([bytes[10], bytes[11]]),
            ciaddr: ip_at(12),
            giaddr: ip_at(24),
            chaddr: MacAddr(chaddr),
            requested_ip: addr(opt::REQUESTED_IP)?,
            server_id: addr(opt::SERVER_ID)?,
            client_id: find(opt::CLIENT_ID).cloned(),
            parameters: find(opt::PARAMETER_LIST).cloned().unwrap_or_default(),
        })
    }
}

/// 옵션 칸(쿠키 뒤)을 `(번호, 값)` 목록으로 푼다. PAD는 건너뛰고 END에서 멈춘다(END가 없으면 끝까지). 같은 번호가 여러
/// 번 나오면 RFC 3396처럼 값을 잇는다.
pub fn parse_options(mut rest: &[u8]) -> Result<Vec<(u8, Vec<u8>)>, CodecError> {
    let mut out: Vec<(u8, Vec<u8>)> = Vec::new();
    while let Some((&code, tail)) = rest.split_first() {
        match code {
            opt::PAD => {
                rest = tail;
                continue;
            }
            opt::END => break,
            _ => {}
        }
        let Some((&len, tail)) = tail.split_first() else {
            return Err(CodecError::Truncated(code));
        };
        let len = len as usize;
        if tail.len() < len {
            return Err(CodecError::Truncated(code));
        }
        let (value, tail) = tail.split_at(len);
        match out.iter_mut().find(|(c, _)| *c == code) {
            Some((_, v)) => v.extend_from_slice(value),
            None => out.push((code, value.to_vec())),
        }
        rest = tail;
    }
    Ok(out)
}

/// 서버가 보내는 DHCP 메시지(OFFER·ACK·NAK)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub kind: MessageType,
    pub xid: u32,
    pub flags: u16,
    pub ciaddr: Ipv4Addr,
    pub yiaddr: Ipv4Addr,
    pub giaddr: Ipv4Addr,
    pub chaddr: MacAddr,
    /// 옵션 53 뒤에 이 순서로 적는다(옵션 53은 `kind`로 맨 앞에 둔다).
    pub options: Vec<(u8, Vec<u8>)>,
}

impl Reply {
    /// UDP 페이로드로 부호화한다(BOOTREPLY, 매직 쿠키, 옵션 53, `options`, END, [`MIN_REPLY_LEN`]까지 0). 255바이트가 넘는
    /// 옵션 값은 같은 번호로 나눠 적는다(RFC 3396).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![0u8; FIXED_LEN];
        out[0] = BOOTREPLY;
        out[1] = HTYPE_ETHERNET;
        out[2] = 6;
        out[4..8].copy_from_slice(&self.xid.to_be_bytes());
        out[10..12].copy_from_slice(&self.flags.to_be_bytes());
        out[12..16].copy_from_slice(&self.ciaddr.octets());
        out[16..20].copy_from_slice(&self.yiaddr.octets());
        out[24..28].copy_from_slice(&self.giaddr.octets());
        out[28..34].copy_from_slice(&self.chaddr.0);
        out.extend_from_slice(&MAGIC_COOKIE);
        out.extend([opt::MESSAGE_TYPE, 1, self.kind.code()]);
        for (code, value) in &self.options {
            if value.is_empty() {
                out.extend([*code, 0]);
            }
            for chunk in value.chunks(255) {
                out.extend([*code, chunk.len() as u8]);
                out.extend_from_slice(chunk);
            }
        }
        out.push(opt::END);
        if out.len() < MIN_REPLY_LEN {
            out.resize(MIN_REPLY_LEN, 0);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// BOOTP 고정부(236바이트): op 1, 이더넷, xid, secs 0, flags, ciaddr, 나머지 주소 0, chaddr(MAC + 0 10바이트), sname·
    /// file 0
    fn fixed(xid: &str, flags: &str, ciaddr: &str, mac: &str) -> String {
        format!(
            "01010600 {xid} 0000 {flags} {ciaddr} 00000000 00000000 00000000 {mac}{} {}",
            "00".repeat(10),
            "00".repeat(192)
        )
    }

    // 아래 표본들은 실제 캡처가 아니다. 이 작업 환경에는 세 클라이언트도 캡처할 망도 없어, 각 클라이언트가 보내는 옵션
    // 구성(순서·번호·길이)을 RFC 2131/2132와 각 구현의 알려진 동작에 맞춰 손으로 짠 바이트다. 실험실(svc01·svc02)에서 실제
    // 게스트의 패킷으로 다시 확인한다(계획 107-5 실험실 항목).

    /// ISC dhclient 4.4 DISCOVER 모양: 53, 50(지난 임대), 12(호스트 이름), 55(긴 목록), END, 300바이트까지 0
    fn dhclient_discover() -> Vec<u8> {
        let mut b = hex(&format!(
            "{} 63825363 350101 32040a000005 0c05766d2d6131 370d 011c02030f06770c2c2f1a792a ff",
            fixed("3903f326", "0000", "00000000", "525400123456")
        ));
        b.resize(300, 0);
        b
    }

    /// systemd-networkd 255 REQUEST(SELECTING) 모양: 53, 61(255 + IAID + DUID), 57(최대 크기), 50, 54, 12, 55, END
    fn networkd_request() -> Vec<u8> {
        hex(&format!(
            "{} 63825363 350103 \
             3d14ff5a6b7c8d00020000ab11e2a7c4d5f6a7b8c9d0 \
             39020240 32040a000005 36040a000001 0c05766d2d6131 \
             370b 01030c0f1a1c2a333a3b77 ff",
            fixed("7d1c0a55", "0000", "00000000", "525400123456")
        ))
    }

    /// busybox udhcpc 1.36 DISCOVER 모양: 53, 61(1 + MAC), 57(576), 55, 60(vendor), END
    fn udhcpc_discover() -> Vec<u8> {
        hex(&format!(
            "{} 63825363 350101 3d0701525400123456 39020240 3707 0103060c0f1c2a \
             3c0c75646863702031 2e33362e31 ff",
            fixed("0a1b2c3d", "0000", "00000000", "525400123456")
        ))
    }

    /// busybox udhcpc 1.36 REQUEST(RENEWING) 모양: ciaddr에 쥔 주소, 50·54 없음(RFC 2131 §4.3.2)
    fn udhcpc_renew() -> Vec<u8> {
        hex(&format!(
            "{} 63825363 350103 3d0701525400123456 39020240 3707 0103060c0f1c2a ff",
            fixed("0a1b2c3e", "0000", "0a000005", "525400123456")
        ))
    }

    const MAC: MacAddr = MacAddr([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    #[test]
    fn dhclient_discover_is_parsed() {
        let r = Request::parse(&dhclient_discover()).unwrap();
        assert_eq!(r.kind, MessageType::Discover);
        assert_eq!(r.xid, 0x3903_f326);
        assert_eq!(r.flags, 0);
        assert_eq!(r.ciaddr, Ipv4Addr::UNSPECIFIED);
        assert_eq!(r.chaddr, MAC);
        assert_eq!(r.requested_ip, Some(ip("10.0.0.5")));
        assert_eq!(r.server_id, None);
        assert_eq!(r.client_id, None);
        assert_eq!(
            r.parameters,
            [1, 28, 2, 3, 15, 6, 119, 12, 44, 47, 26, 121, 42]
        );
    }

    #[test]
    fn networkd_request_is_parsed() {
        let r = Request::parse(&networkd_request()).unwrap();
        assert_eq!(r.kind, MessageType::Request);
        assert_eq!(r.xid, 0x7d1c_0a55);
        assert_eq!(r.requested_ip, Some(ip("10.0.0.5")));
        assert_eq!(r.server_id, Some(ip("10.0.0.1")));
        assert_eq!(
            r.client_id.as_ref().map(|c| (c[0], c.len())),
            Some((255, 20))
        );
        assert_eq!(r.parameters, [1, 3, 12, 15, 26, 28, 42, 51, 58, 59, 119]);
    }

    #[test]
    fn udhcpc_discover_and_renew_are_parsed() {
        let r = Request::parse(&udhcpc_discover()).unwrap();
        assert_eq!(r.kind, MessageType::Discover);
        assert_eq!(
            r.client_id.as_deref(),
            Some(&[1, 0x52, 0x54, 0, 0x12, 0x34, 0x56][..])
        );
        assert_eq!(r.parameters, [1, 3, 6, 12, 15, 28, 42]);
        let r = Request::parse(&udhcpc_renew()).unwrap();
        assert_eq!(r.kind, MessageType::Request);
        assert_eq!(r.ciaddr, ip("10.0.0.5"));
        assert_eq!((r.requested_ip, r.server_id), (None, None));
    }

    #[test]
    fn broken_messages_are_refused() {
        let good = udhcpc_discover();
        assert_eq!(Request::parse(&good[..239]), Err(CodecError::TooShort(239)));
        let mut b = good.clone();
        b[0] = BOOTREPLY;
        assert_eq!(Request::parse(&b), Err(CodecError::NotRequest(2)));
        let mut b = good.clone();
        b[2] = 8;
        assert_eq!(Request::parse(&b), Err(CodecError::NotEthernet(1, 8)));
        let mut b = good.clone();
        b[FIXED_LEN] = 0;
        assert_eq!(Request::parse(&b), Err(CodecError::NoCookie));
        // 길이가 끝을 넘는 옵션
        let mut b = good[..FIXED_LEN + 4].to_vec();
        b.extend([53, 1, 1, 61, 9, 1, 2]);
        assert_eq!(Request::parse(&b), Err(CodecError::Truncated(61)));
        let mut b = good[..FIXED_LEN + 4].to_vec();
        b.extend([53, 1, 1, 50]);
        assert_eq!(Request::parse(&b), Err(CodecError::Truncated(50)));
        // 주소 옵션 길이
        let mut b = good[..FIXED_LEN + 4].to_vec();
        b.extend([53, 1, 3, 50, 3, 10, 0, 0, 255]);
        assert_eq!(Request::parse(&b), Err(CodecError::BadLength(50, 3)));
        let mut b = good[..FIXED_LEN + 4].to_vec();
        b.extend([12, 1, b'a', 255]);
        assert_eq!(Request::parse(&b), Err(CodecError::NoMessageType));
        let mut b = good[..FIXED_LEN + 4].to_vec();
        b.extend([53, 1, 9, 255]);
        assert_eq!(Request::parse(&b), Err(CodecError::UnknownType(9)));
        let mut b = good[..FIXED_LEN + 4].to_vec();
        b.extend([53, 2, 1, 1, 255]);
        assert_eq!(
            Request::parse(&b),
            Err(CodecError::BadLength(opt::MESSAGE_TYPE, 2))
        );
    }

    #[test]
    fn options_skip_pad_stop_at_end_and_join_repeats() {
        let parsed = parse_options(&[
            0, 0, 53, 1, 1, 12, 2, b'a', b'b', 0, 12, 1, b'c', 255, 12, 1, b'z',
        ])
        .unwrap();
        assert_eq!(parsed, vec![(53, vec![1]), (12, b"abc".to_vec())]);
        // END가 없으면 끝까지
        assert_eq!(parse_options(&[53, 1, 3]).unwrap(), vec![(53, vec![3])]);
    }

    /// 오버로드(옵션 52)는 무시한다: `sname`·`file`에 든 옵션은 읽지 않고 옵션 칸만 본다.
    #[test]
    fn overloaded_fields_are_ignored() {
        let mut b = udhcpc_discover();
        // file 칸(108..236)에 옵션 50을 넣고 옵션 52 = 1(file)을 더한다.
        b[108..115].copy_from_slice(&[50, 4, 10, 0, 0, 9, 255]);
        let end = b.len() - 1;
        b.truncate(end);
        b.extend([52, 1, 1, 255]);
        let r = Request::parse(&b).unwrap();
        assert_eq!(r.requested_ip, None);
    }

    #[test]
    fn replies_are_encoded_as_bootreply() {
        let reply = Reply {
            kind: MessageType::Offer,
            xid: 0x0a1b_2c3d,
            flags: FLAG_BROADCAST,
            ciaddr: Ipv4Addr::UNSPECIFIED,
            yiaddr: ip("10.0.0.5"),
            giaddr: Ipv4Addr::UNSPECIFIED,
            chaddr: MAC,
            options: vec![
                (opt::SERVER_ID, vec![10, 0, 0, 1]),
                (opt::SUBNET_MASK, vec![255, 255, 255, 0]),
            ],
        };
        let b = reply.encode();
        assert_eq!(b.len(), MIN_REPLY_LEN);
        assert_eq!(&b[..4], &[2, 1, 6, 0]);
        assert_eq!(&b[4..8], &[0x0a, 0x1b, 0x2c, 0x3d]);
        assert_eq!(&b[10..12], &[0x80, 0]);
        assert_eq!(&b[16..20], &[10, 0, 0, 5]);
        assert_eq!(&b[28..34], &MAC.0);
        assert!(b[34..FIXED_LEN].iter().all(|x| *x == 0));
        assert_eq!(&b[FIXED_LEN..FIXED_LEN + 4], &MAGIC_COOKIE);
        assert_eq!(
            &b[FIXED_LEN + 4..FIXED_LEN + 4 + 16],
            &[53, 1, 2, 54, 4, 10, 0, 0, 1, 1, 4, 255, 255, 255, 0, 255]
        );
        assert!(b[FIXED_LEN + 20..].iter().all(|x| *x == 0));
        // 긴 값은 255바이트씩 나눈다.
        let long = Reply {
            options: vec![(opt::HOSTNAME, vec![b'a'; 300])],
            ..reply
        };
        let b = long.encode();
        let opts = &b[FIXED_LEN + 4..];
        assert_eq!(&opts[3..5], &[12, 255]);
        assert_eq!(&opts[5 + 255..5 + 257], &[12, 45]);
        assert_eq!(parse_options(opts).unwrap()[1], (12, vec![b'a'; 300]));
    }
}
