//! conntrack 읽기(계획 178-1): OVN 부하 분산기가 나눈 연결(`ct_mark`의 natted 비트)을 netlink로 떠 온다. 메시지 풀기
//! ([`parse_dump`])는 순수 함수라 어디서나 시험하고, 떠 오기([`dump_balanced`])는 Linux에만 있다. 입력은 길이를 검사하고
//! 모르는 속성은 건너뛴다(패닉 없음).

use std::collections::{BTreeMap, HashMap};
use std::net::Ipv4Addr;

const NLMSG_HDRLEN: usize = 16;
const NFGEN_LEN: usize = 4;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
/// `NFNL_SUBSYS_CTNETLINK << 8 | IPCTNL_MSG_CT_NEW`(떠 온 항목의 형)
const MSG_NEW: u16 = 1 << 8;
/// OVN `ct_mark.natted` — 부하 분산이 목적지를 바꾼 연결
pub const MARK_NATTED: u32 = 0x2;

/// 부하 분산된 연결 하나
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Balanced {
    /// 커널 항목 번호(`CTA_ID`) — 같은 포트를 다시 쓴 새 연결을 가린다.
    pub id: u32,
    pub proto: u8,
    pub client: (Ipv4Addr, u16),
    pub vip: (Ipv4Addr, u16),
    pub member: (Ipv4Addr, u16),
    /// TCP 상태(`TCP_CONNTRACK_*`). TCP가 아니면 없다.
    pub tcp_state: Option<u8>,
    /// 클라이언트 → 멤버, 멤버 → 클라이언트 바이트(`nf_conntrack_acct`가 꺼진 채 생긴 연결은 0)
    pub bytes_in: u64,
    pub bytes_out: u64,
}

impl Balanced {
    /// 지금 열려 있는가(TCP는 ESTABLISHED(3), 그 밖은 항목이 있는 동안)
    pub fn open(&self) -> bool {
        self.tcp_state.is_none_or(|s| s == 3)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConntrackError {
    #[error("truncated netlink message")]
    Truncated,
    #[error("netlink error {0}")]
    Netlink(i32),
}

fn align4(n: usize) -> usize {
    (n + 3) & !3
}

/// 속성들(형의 위 두 비트는 뗌). 길이가 틀리면 거기서 멈춘다.
fn attrs(mut buf: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let head = buf.get(..4)?;
        let len = u16::from_ne_bytes([head[0], head[1]]) as usize;
        let kind = u16::from_ne_bytes([head[2], head[3]]) & 0x3fff;
        let data = buf.get(4..len)?;
        buf = &buf[align4(len).min(buf.len())..];
        Some((kind, data))
    })
}

fn find(buf: &[u8], kind: u16) -> Option<&[u8]> {
    attrs(buf).find(|(k, _)| *k == kind).map(|(_, d)| d)
}

fn be16(b: &[u8]) -> Option<u16> {
    Some(u16::from_be_bytes(b.try_into().ok()?))
}

fn be32(b: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(b.try_into().ok()?))
}

/// 한 방향의 (보낸 쪽, 받는 쪽, 프로토콜). IPv4이고 포트가 있는 것만.
type Tuple = ((Ipv4Addr, u16), (Ipv4Addr, u16), u8);

fn tuple(buf: &[u8]) -> Option<Tuple> {
    // CTA_TUPLE_IP(1){SRC 1, DST 2}, CTA_TUPLE_PROTO(2){NUM 1, SPORT 2, DPORT 3}
    let (ip, l4) = (find(buf, 1)?, find(buf, 2)?);
    let addr = |k| be32(find(ip, k)?).map(Ipv4Addr::from);
    let port = |k| be16(find(l4, k)?);
    Some((
        (addr(1)?, port(2)?),
        (addr(2)?, port(3)?),
        *find(l4, 1)?.first()?,
    ))
}

fn entry(body: &[u8]) -> Option<Balanced> {
    let a = body.get(NFGEN_LEN..)?;
    // CTA_MARK 8, CTA_TUPLE_ORIG 1, CTA_TUPLE_REPLY 2, CTA_ID 12
    if be32(find(a, 8)?)? & MARK_NATTED == 0 {
        return None;
    }
    let (client, vip, proto) = tuple(find(a, 1)?)?;
    let (member, _, _) = tuple(find(a, 2)?)?;
    // CTA_PROTOINFO 4 → TCP 1 → STATE 1
    let tcp_state = find(a, 4)
        .and_then(|p| find(p, 1))
        .and_then(|t| find(t, 1))
        .and_then(|s| s.first().copied());
    // CTA_COUNTERS_ORIG 9, CTA_COUNTERS_REPLY 10 → BYTES 2
    let bytes = |k| {
        find(a, k)
            .and_then(|c| find(c, 2))
            .and_then(|b| Some(u64::from_be_bytes(b.try_into().ok()?)))
            .unwrap_or(0)
    };
    Some(Balanced {
        id: be32(find(a, 12)?)?,
        proto,
        client,
        vip,
        member,
        tcp_state,
        bytes_in: bytes(9),
        bytes_out: bytes(10),
    })
}

/// 데이터그램 하나를 풀어 `out`에 더한다. 떠 오기가 끝났으면(`NLMSG_DONE`) 참.
pub fn parse_dump(buf: &[u8], out: &mut Vec<Balanced>) -> Result<bool, ConntrackError> {
    let mut rest = buf;
    while rest.len() >= NLMSG_HDRLEN {
        let len = u32::from_ne_bytes(rest[..4].try_into().unwrap()) as usize;
        let kind = u16::from_ne_bytes(rest[4..6].try_into().unwrap());
        let body = rest
            .get(NLMSG_HDRLEN..len)
            .ok_or(ConntrackError::Truncated)?;
        match kind {
            NLMSG_DONE => return Ok(true),
            NLMSG_ERROR => {
                let code = body.get(..4).ok_or(ConntrackError::Truncated)?;
                return Err(ConntrackError::Netlink(i32::from_ne_bytes(
                    code.try_into().unwrap(),
                )));
            }
            MSG_NEW => out.extend(entry(body)),
            _ => {}
        }
        rest = &rest[align4(len).min(rest.len())..];
    }
    Ok(false)
}

/// 멤버 하나의 셈: 앞서 뜬 뒤로 새로 생긴 연결과 바이트, 지금 열린 연결
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tally {
    pub new: u64,
    pub open: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

/// (프로토콜, VIP, 멤버)
pub type Target = (u8, (Ipv4Addr, u16), (Ipv4Addr, u16));

/// 연결 하나를 가리키는 열쇠: 커널 번호, 묶음, 클라이언트
type Connection = (u32, Target, (Ipv4Addr, u16));

/// 뜬 목록을 앞의 것과 견주어 멤버마다 센다. 두 번 뜨는 사이에 생겼다가 항목까지 사라진 연결은 세지 못한다.
#[derive(Debug, Default)]
pub struct Counter {
    /// 앞서 본 연결과 그때의 바이트. 처음에는 없다(이미 있던 연결을 새것으로 세지 않게).
    seen: Option<HashMap<Connection, (u64, u64)>>,
}

impl Counter {
    pub fn observe(&mut self, dump: &[Balanced]) -> BTreeMap<Target, Tally> {
        let mut out: BTreeMap<Target, Tally> = BTreeMap::new();
        let mut now = HashMap::with_capacity(dump.len());
        for c in dump {
            let target = (c.proto, c.vip, c.member);
            let key = (c.id, target, c.client);
            let bytes = (c.bytes_in, c.bytes_out);
            // 떠 오는 동안 표가 바뀌면 커널이 같은 항목을 두 번 줄 수 있다.
            if now.insert(key, bytes).is_some() {
                continue;
            }
            let t = out.entry(target).or_default();
            t.open += u64::from(c.open());
            let Some(seen) = &self.seen else { continue };
            let before = seen.get(&key);
            t.new += u64::from(before.is_none());
            let (i, o) = before.copied().unwrap_or_default();
            t.bytes_in += bytes.0.saturating_sub(i);
            t.bytes_out += bytes.1.saturating_sub(o);
        }
        self.seen = Some(now);
        out
    }
}

/// 부하 분산된 IPv4 연결을 모두 떠 온다(커널이 mark로 거른다). 막히는 호출이다.
#[cfg(target_os = "linux")]
pub fn dump_balanced() -> std::io::Result<Vec<Balanced>> {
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
    let timeout = libc::timeval {
        tv_sec: 2,
        tv_usec: 0,
    };
    // SAFETY: timeval 크기만큼 산 값
    let rc = unsafe {
        libc::setsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&timeout as *const libc::timeval).cast(),
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let msg = request();
    // SAFETY: msg는 len 바이트 산 버퍼
    if unsafe { libc::send(fd.as_raw_fd(), msg.as_ptr().cast(), msg.len(), 0) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut buf = vec![0u8; 64 << 10];
    let mut out = Vec::new();
    loop {
        // SAFETY: buf는 len 바이트 산 버퍼
        let n = unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        match parse_dump(&buf[..n as usize], &mut out) {
            Ok(true) => return Ok(out),
            Ok(false) => {}
            Err(ConntrackError::Netlink(code)) => {
                return Err(std::io::Error::from_raw_os_error(-code));
            }
            Err(e) => return Err(std::io::Error::other(e)),
        }
    }
}

/// `IPCTNL_MSG_CT_GET` 떠 오기 요청: IPv4, `CTA_MARK`·`CTA_MARK_MASK`(21)가 [`MARK_NATTED`]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn request() -> Vec<u8> {
    let mut msg = Vec::new();
    msg.extend(((NLMSG_HDRLEN + NFGEN_LEN + 16) as u32).to_ne_bytes());
    msg.extend(((1u16 << 8) | 1).to_ne_bytes());
    // NLM_F_REQUEST | NLM_F_DUMP
    msg.extend((1u16 | 0x300).to_ne_bytes());
    msg.extend([0; 8]);
    msg.extend([libc::AF_INET as u8, 0, 0, 0]);
    for kind in [8u16, 21] {
        msg.extend(8u16.to_ne_bytes());
        msg.extend(kind.to_ne_bytes());
        msg.extend(MARK_NATTED.to_be_bytes());
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attr(kind: u16, data: &[u8]) -> Vec<u8> {
        let mut out = ((4 + data.len()) as u16).to_ne_bytes().to_vec();
        out.extend(kind.to_ne_bytes());
        out.extend(data);
        out.resize(align4(out.len()), 0);
        out
    }

    fn nest(kind: u16, parts: &[Vec<u8>]) -> Vec<u8> {
        attr(kind | 0x8000, &parts.concat())
    }

    fn message(kind: u16, body: &[u8]) -> Vec<u8> {
        let mut out = ((NLMSG_HDRLEN + body.len()) as u32).to_ne_bytes().to_vec();
        out.extend(kind.to_ne_bytes());
        out.extend([0; 10]);
        out.extend(body);
        out
    }

    fn side(kind: u16, src: ([u8; 4], u16), dst: ([u8; 4], u16)) -> Vec<u8> {
        nest(
            kind,
            &[
                nest(1, &[attr(1, &src.0), attr(2, &dst.0)]),
                nest(
                    2,
                    &[
                        attr(1, &[6]),
                        attr(2, &src.1.to_be_bytes()),
                        attr(3, &dst.1.to_be_bytes()),
                    ],
                ),
            ],
        )
    }

    const CLIENT: ([u8; 4], u16) = ([10, 0, 0, 1], 60238);
    const VIP: ([u8; 4], u16) = ([10, 0, 0, 100], 80);
    const MEMBER: ([u8; 4], u16) = ([10, 0, 0, 3], 8080);

    fn conn(mark: u32) -> Vec<u8> {
        let body = [
            vec![2, 0, 0, 0],
            side(1, CLIENT, VIP),
            side(2, MEMBER, CLIENT),
            nest(4, &[nest(1, &[attr(1, &[3])])]),
            attr(8, &mark.to_be_bytes()),
            nest(
                9,
                &[attr(1, &5u64.to_be_bytes()), attr(2, &500u64.to_be_bytes())],
            ),
            nest(
                10,
                &[
                    attr(1, &4u64.to_be_bytes()),
                    attr(2, &9000u64.to_be_bytes()),
                ],
            ),
            attr(12, &77u32.to_be_bytes()),
        ]
        .concat();
        message(MSG_NEW, &body)
    }

    #[test]
    fn a_balanced_connection_names_the_vip_and_the_member() {
        let mut out = vec![];
        assert_eq!(parse_dump(&conn(2), &mut out), Ok(false));
        let ip = |(a, p): ([u8; 4], u16)| (Ipv4Addr::from(a), p);
        assert_eq!(
            out,
            [Balanced {
                id: 77,
                proto: 6,
                client: ip(CLIENT),
                vip: ip(VIP),
                member: ip(MEMBER),
                tcp_state: Some(3),
                bytes_in: 500,
                bytes_out: 9000,
            }]
        );
        assert!(out[0].open());
    }

    #[test]
    fn other_marks_are_skipped_and_done_ends_the_dump() {
        let mut out = vec![];
        let buf = [conn(0), conn(6), message(NLMSG_DONE, &[0; 4])].concat();
        assert_eq!(parse_dump(&buf, &mut out), Ok(true));
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn errors_and_cut_messages_do_not_panic() {
        let err = message(NLMSG_ERROR, &(-1i32).to_ne_bytes());
        assert_eq!(
            parse_dump(&err, &mut vec![]),
            Err(ConntrackError::Netlink(-1))
        );
        let whole = conn(2);
        for n in 0..whole.len() {
            let _ = parse_dump(&whole[..n], &mut vec![]);
            // 머리의 길이는 맞고 속성이 잘린 것
            if n >= NLMSG_HDRLEN {
                let mut cut = whole[..n].to_vec();
                cut[..4].copy_from_slice(&(n as u32).to_ne_bytes());
                let _ = parse_dump(&cut, &mut vec![]);
            }
        }
    }

    fn balanced(id: u32, member: u8, state: u8, bytes: u64) -> Balanced {
        Balanced {
            id,
            proto: 6,
            client: (Ipv4Addr::new(10, 0, 0, 1), 40000),
            vip: (Ipv4Addr::new(10, 0, 0, 100), 80),
            member: (Ipv4Addr::new(10, 0, 0, member), 80),
            tcp_state: Some(state),
            bytes_in: bytes,
            bytes_out: bytes * 10,
        }
    }

    #[test]
    fn the_counter_counts_what_changed_since_the_last_dump() {
        let mut c = Counter::default();
        let one = |m: BTreeMap<Target, Tally>, member: u8| {
            m.into_iter()
                .find(|(t, _)| t.2.0.octets()[3] == member)
                .map(|(_, t)| t)
        };
        let tally = |new, open, bytes| {
            Some(Tally {
                new,
                open,
                bytes_in: bytes,
                bytes_out: bytes * 10,
            })
        };
        // 처음 뜬 것은 이미 있던 연결이다.
        assert_eq!(one(c.observe(&[balanced(1, 2, 3, 100)]), 2), tally(0, 1, 0));
        // 1은 닫히는 중(7 = TIME_WAIT)이고, 같은 포트의 새 연결(다른 번호)이 다른 멤버로 갔다. 두 번 온 항목은 한 번.
        let dump = [
            balanced(1, 2, 7, 150),
            balanced(2, 3, 3, 30),
            balanced(2, 3, 3, 30),
        ];
        let m = c.observe(&dump);
        assert_eq!(one(m.clone(), 2), tally(0, 0, 50));
        assert_eq!(one(m, 3), tally(1, 1, 30));
        assert_eq!(c.observe(&[]), BTreeMap::new());
    }

    #[test]
    fn the_request_length_matches() {
        let r = request();
        assert_eq!(
            r.len(),
            u32::from_ne_bytes(r[..4].try_into().unwrap()) as usize
        );
    }
}
