//! SDN NIC의 흐름 기록(계획 89-4): chassis의 `ovn-controller.log`에서 우리 기록 ACL의 `acl_log` 줄을 꼬리 읽기해
//! [`FlowKey`]로 바꾼다. 리더 `OvnSync`가 관측 NIC의 ACL에 `log`·`name`(꼬리표 `ov1:…`)·`meter`를 달고(새 연결만 —
//! `ct.new` 짝, `orbivisor-api` `ovn_sync::acl`), SDN 에이전트가 `acl_log` 모듈을 파일에 info로 쓰게 한다.
//!
//! - [`parse_line`]: 줄 하나(실험실 OVN 26.03 꼴 — 고정물 `fixtures/acl-log-ovn-26.03.txt`). 우리 꼬리표가 아닌 ACL 기록·다른
//!   모듈 줄은 [`Line::Other`], 우리 꼬리표인데 읽을 수 없는 줄은 [`Line::Bad`](`parse_errors`로 드러남).
//! - [`flow_key`]: `to-lport`(VM이 받음)는 `dl_dst` MAC의 NIC·방향 `in`·상대 = 보낸 주소, `from-lport`(VM이 보냄)는 `dl_src`
//!   MAC의 NIC·`out`·상대 = 받는 주소. 포트는 tcp·udp·sctp 목적지 포트, icmp·icmpv6은 형.
//! - [`Dedup`]: 같은 연결(5튜플·방향·꼬리표)의 줄이 1초 안에 다시 오면 하나로 센다 — 답을 받기 전 UDP 패킷과 다시 보낸
//!   SYN은 conntrack에서 아직 "새 연결"이라 줄이 되풀이된다(설계 §16 위험의 대비).
//! - [`LogTail`]: 꼬리 읽기 — 처음에는 끝에서 시작, inode가 바뀌면(logrotate) 옛 파일의 남은 줄을 다 읽고 새 파일을 처음부터,
//!   크기가 줄면(copytruncate) 처음부터.
//! - [`MeterDrops`]: 기록 상한 미터가 버린 수(`OvnHost::meter_drops`)가 늘었으면 그 분 칸이 `sampled`.
//!
//! 수집기 틀(분 칸·상대 풀기·노드 상태 — 계획 89-3 `flows/{mod,aggregate,resolve}.rs`)에 잇는 것은 그 틀과 합칠 때다:
//! [`OvnLogSource::poll`]이 `(FlowKey, 시각 ms)`를 내고 NIC 찾기는 MAC → [`NicRef`] 닫힘으로 받는다.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::net::IpAddr;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use orbivisor_types::flow::{FlowDir, FlowKey, LogTag};
use orbivisor_types::flow_watch::NicRef;
use orbivisor_types::network::Network;
use orbivisor_types::security_group::Cidr;
use orbivisor_types::vm::{MacAddr, Vm};

/// 배포판의 chassis `ovn-controller` 로그 자리(Ubuntu·RHEL 계열 모두)
pub const DEFAULT_OVN_LOG: &str = "/var/log/ovn/ovn-controller.log";
/// 같은 연결의 되풀이 줄을 하나로 세는 창
pub const DEDUP_MS: i64 = 1_000;
/// 한 줄 상한(넘는 줄은 버리고 `parse_errors`)
const MAX_LINE: usize = 64 * 1024;
/// 한 번에 읽는 상한(밀린 로그를 여러 차례에 나눠 읽는다)
const MAX_READ: u64 = 8 * 1024 * 1024;

/// ACL 단계(OVN `direction`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AclDir {
    /// VM 포트에서 들어오는 패킷(VM이 보냄) — 보낸 VM의 chassis
    FromLport,
    /// VM 포트로 나가는 패킷(VM이 받음) — 받는 VM의 chassis
    ToLport,
}

/// 우리 기록 ACL의 `acl_log` 줄 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclLogLine {
    /// 줄 머리 시각(유닉스 밀리초, UTC)
    pub at_ms: i64,
    pub tag: LogTag,
    pub direction: AclDir,
    pub dl_src: MacAddr,
    pub dl_dst: MacAddr,
    pub src: IpAddr,
    pub dst: IpAddr,
    /// IP 프로토콜 번호
    pub proto: u8,
    /// tcp·udp·sctp 보낸 포트(되풀이 줄 견주기에만), 그 밖은 0
    pub src_port: u16,
    /// tcp·udp·sctp 목적지 포트, icmp·icmpv6 형, 그 밖은 0
    pub port: u16,
}

/// 줄 하나를 읽은 것
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Ours(AclLogLine),
    /// 다른 모듈의 줄, 남의 ACL 기록
    Other,
    /// 우리 꼬리표(`ov<n>:`)의 기록인데 읽을 수 없음 — 까닭
    Bad(&'static str),
}

/// `2026-12-05T22:03:13.101Z`(소수 초는 없어도 됨) → 유닉스 밀리초
fn parse_time(s: &str) -> Option<i64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let (hms, frac) = match time.split_once('.') {
        Some((h, f)) => (h, Some(f)),
        None => (time, None),
    };
    let mut t = hms.splitn(3, ':').map(|p| p.parse::<i64>().ok());
    let (hh, mm, ss) = (t.next()??, t.next()??, t.next()??);
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let ms = match frac {
        None => 0,
        Some(f) if !f.is_empty() && f.bytes().all(|c| c.is_ascii_digit()) => {
            let f = &f[..f.len().min(3)];
            f.parse::<i64>().ok()? * 10i64.pow(3 - f.len() as u32)
        }
        Some(_) => return None,
    };
    // 그레고리력 날짜 → 1970-01-01부터의 날 수(Howard Hinnant의 days_from_civil)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + hh) * 60 + mm) * 60_000 + ss * 1_000 + ms)
}

/// `ovn-controller.log` 줄 하나. vlog 꼴 `<시각>|<순번>|<모듈>[(<스레드>)]|<수준>|<글>`의 `acl_log` 줄만 본다. 글은
/// `name="<이름>", verdict=<…>, severity=<…>, direction=<from-lport|to-lport>: <흐름>`이고 흐름은 OVS `flow_format`
/// (`tcp,vlan_tci=…,dl_src=…,dl_dst=…,nw_src=…,…,tp_src=…,tp_dst=…`)이다.
pub fn parse_line(line: &str) -> Line {
    let mut parts = line.splitn(5, '|');
    let (Some(time), Some(_), Some(module), Some(_), Some(msg)) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return Line::Other;
    };
    if module != "acl_log" && !module.starts_with("acl_log(") {
        return Line::Other;
    }
    let Some(rest) = msg.strip_prefix("name=\"") else {
        return Line::Other;
    };
    let Some((name, rest)) = rest.split_once('"') else {
        return Line::Other;
    };
    // 우리 꼬리표 판 머리(`ov1:` — 뒤 판도 `ov<n>:`)가 아니면 남의 ACL
    let ours = name
        .strip_prefix("ov")
        .and_then(|r| r.split_once(':'))
        .is_some_and(|(v, _)| !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit()));
    if !ours {
        return Line::Other;
    }
    let Ok(tag) = name.parse::<LogTag>() else {
        return Line::Bad("tag");
    };
    let Some(at_ms) = parse_time(time) else {
        return Line::Bad("time");
    };
    let Some((head, flow)) = rest.split_once(": ") else {
        return Line::Bad("format");
    };
    let direction = match head
        .split(", ")
        .find_map(|kv| kv.strip_prefix("direction="))
    {
        Some("from-lport") => AclDir::FromLport,
        Some("to-lport") => AclDir::ToLport,
        _ => return Line::Bad("direction"),
    };
    let mut fields = flow.trim_end().split(',');
    let kind = fields.next().unwrap_or_default();
    let mut kv: HashMap<&str, &str> = HashMap::new();
    for f in fields {
        if let Some((k, v)) = f.split_once('=') {
            kv.insert(k, v);
        }
    }
    let field = |k: &str| kv.get(k).copied();
    let num = |k: &str| field(k).and_then(|v| v.parse::<u16>().ok());
    let (proto, l4) = match kind {
        "tcp" | "tcp6" => (6, true),
        "udp" | "udp6" => (17, true),
        "sctp" | "sctp6" => (132, true),
        "icmp" => (1, false),
        "icmp6" => (58, false),
        "ip" | "ipv6" => match field("nw_proto").and_then(|v| v.parse::<u8>().ok()) {
            Some(p) => (p, false),
            None => return Line::Bad("protocol"),
        },
        _ => return Line::Bad("protocol"),
    };
    let addr = |v4: &str, v6: &str| {
        field(v4)
            .or_else(|| field(v6))
            .and_then(|v| v.parse::<IpAddr>().ok())
    };
    let (Some(src), Some(dst)) = (addr("nw_src", "ipv6_src"), addr("nw_dst", "ipv6_dst")) else {
        return Line::Bad("address");
    };
    let (Some(dl_src), Some(dl_dst)) = (
        field("dl_src").and_then(|m| m.parse::<MacAddr>().ok()),
        field("dl_dst").and_then(|m| m.parse::<MacAddr>().ok()),
    ) else {
        return Line::Bad("mac");
    };
    let (src_port, port) = if l4 {
        match (num("tp_src"), num("tp_dst")) {
            (Some(s), Some(d)) => (s, d),
            _ => return Line::Bad("port"),
        }
    } else if proto == 1 || proto == 58 {
        match num("icmp_type") {
            Some(t) => (0, t),
            None => return Line::Bad("icmp"),
        }
    } else {
        (0, 0)
    };
    Line::Ours(AclLogLine {
        at_ms,
        tag,
        direction,
        dl_src,
        dl_dst,
        src,
        dst,
        proto,
        src_port,
        port,
    })
}

/// 기록 줄 → 흐름 열쇠. 기록한 NIC는 `to-lport`면 받는 쪽 MAC(`dl_dst`), `from-lport`면 보낸 쪽 MAC(`dl_src`)으로 찾는다
/// (`nic_of` — 수집기의 풀기 표). 그 MAC의 NIC를 모르면 없음.
pub fn flow_key(l: &AclLogLine, nic_of: impl Fn(&MacAddr) -> Option<NicRef>) -> Option<FlowKey> {
    let (mac, dir, peer) = match l.direction {
        AclDir::ToLport => (&l.dl_dst, FlowDir::In, l.src),
        AclDir::FromLport => (&l.dl_src, FlowDir::Out, l.dst),
    };
    let nic = nic_of(mac)?;
    Some(FlowKey {
        vm: nic.vm,
        nic: u16::try_from(nic.index).ok()?,
        dir,
        peer: Some(Cidr {
            addr: peer,
            prefix: if peer.is_ipv4() { 32 } else { 128 },
        }),
        proto: l.proto,
        port: l.port,
        verdict: l.tag.verdict,
        rule: l.tag.rule.clone(),
    })
}

/// SDN 네트워크의 VM NIC MAC → NIC(수집기 틀의 풀기 표가 생기기 전까지 쓰는 것 — 같은 일을 그 표가 하면 그것을 쓴다).
/// 템플릿 VM은 뺀다.
pub fn sdn_macs(vms: &[Vm], networks: &[Network]) -> HashMap<MacAddr, NicRef> {
    let sdn: std::collections::BTreeSet<&str> = networks
        .iter()
        .filter(|n| n.spec.is_sdn())
        .map(|n| n.name.as_str())
        .collect();
    let mut out = HashMap::new();
    for vm in vms.iter().filter(|v| !v.spec.template) {
        for (index, nic) in vm.spec.nics.iter().enumerate() {
            if let Some(mac) = nic.mac
                && sdn.contains(nic.network.as_str())
            {
                out.insert(
                    mac,
                    NicRef {
                        vm: vm.id,
                        index: index as u32,
                    },
                );
            }
        }
    }
    out
}

/// 같은 연결의 되풀이 줄(1초 안)을 하나로 센다.
#[derive(Debug, Default)]
pub struct Dedup {
    last: HashMap<DedupKey, i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DedupKey {
    direction: AclDir,
    src: IpAddr,
    dst: IpAddr,
    proto: u8,
    src_port: u16,
    port: u16,
    tag: LogTag,
}

impl Dedup {
    /// 이 줄을 셀까(같은 연결의 앞 줄이 [`DEDUP_MS`] 안이면 아님 — 창은 처음 센 줄부터)
    pub fn admit(&mut self, l: &AclLogLine) -> bool {
        let key = DedupKey {
            direction: l.direction,
            src: l.src,
            dst: l.dst,
            proto: l.proto,
            src_port: l.src_port,
            port: l.port,
            tag: l.tag.clone(),
        };
        match self.last.get(&key) {
            Some(t) if (0..DEDUP_MS).contains(&(l.at_ms - t)) => false,
            _ => {
                self.last.insert(key, l.at_ms);
                true
            }
        }
    }

    /// 창이 지난 것을 버린다(차례마다 — 메모리는 1초 동안의 연결 수만큼)
    pub fn prune(&mut self, now_ms: i64) {
        self.last.retain(|_, t| now_ms - *t < DEDUP_MS);
    }

    pub fn len(&self) -> usize {
        self.last.len()
    }
}

/// 로그 파일 꼬리 읽기
#[derive(Debug)]
pub struct LogTail {
    path: PathBuf,
    /// 연 파일과 그 inode
    file: Option<(File, u64)>,
    pos: u64,
    partial: Vec<u8>,
    /// 처음 열기(끝에서 시작) 전
    fresh: bool,
    /// 상한을 넘어 버린 줄 수
    pub overlong: u64,
}

impl LogTail {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            file: None,
            pos: 0,
            partial: Vec::new(),
            fresh: true,
            overlong: 0,
        }
    }

    /// 지난 읽기 뒤 새로 쓰인 완전한 줄들(끝 줄바꿈이 없는 마지막 조각은 다음 차례로). 처음 열 때는 끝에서 시작한다(지난
    /// 기록을 다시 세지 않음). 파일이 없으면(아직·돌리는 중) 빈 목록 — 뒤에 생긴 파일은 처음부터 읽는다.
    pub fn poll(&mut self) -> io::Result<Vec<String>> {
        let mut lines = Vec::new();
        let meta = match std::fs::metadata(&self.path) {
            Ok(m) => Some(m),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        // 돌렸음(옮겨지고 새 파일) 또는 지워짐: 옛 파일의 남은 줄을 다 읽고 놓는다.
        let rotated = match (&self.file, &meta) {
            (Some((_, ino)), Some(m)) => *ino != m.ino(),
            (Some(_), None) => true,
            _ => false,
        };
        if rotated {
            self.read_to_end(&mut lines, u64::MAX)?;
            self.flush_partial(&mut lines);
            self.file = None;
            self.pos = 0;
        }
        let Some(meta) = meta else {
            self.fresh = false;
            return Ok(lines);
        };
        if self.file.is_none() {
            let f = File::open(&self.path)?;
            self.pos = if self.fresh { meta.len() } else { 0 };
            self.file = Some((f, meta.ino()));
            self.partial.clear();
        } else if meta.len() < self.pos {
            // 그 자리에서 잘림(copytruncate)
            self.pos = 0;
            self.partial.clear();
        }
        self.fresh = false;
        self.read_to_end(&mut lines, MAX_READ)?;
        Ok(lines)
    }

    fn read_to_end(&mut self, lines: &mut Vec<String>, limit: u64) -> io::Result<()> {
        let Some((f, _)) = self.file.as_mut() else {
            return Ok(());
        };
        f.seek(SeekFrom::Start(self.pos))?;
        let mut buf = Vec::new();
        let n = f.take(limit).read_to_end(&mut buf)?;
        self.pos += n as u64;
        let mut start = 0;
        for (i, b) in buf.iter().enumerate() {
            if *b == b'\n' {
                self.partial.extend_from_slice(&buf[start..i]);
                self.take_partial(lines);
                start = i + 1;
            }
        }
        self.partial.extend_from_slice(&buf[start..]);
        if self.partial.len() > MAX_LINE {
            self.overlong += 1;
            self.partial.clear();
        }
        Ok(())
    }

    fn take_partial(&mut self, lines: &mut Vec<String>) {
        if self.partial.len() > MAX_LINE {
            self.overlong += 1;
        } else {
            lines.push(String::from_utf8_lossy(&self.partial).into_owned());
        }
        self.partial.clear();
    }

    /// 돌린 옛 파일의 끝 조각(줄바꿈 없이 끝남)도 한 줄로
    fn flush_partial(&mut self, lines: &mut Vec<String>) {
        if !self.partial.is_empty() {
            self.take_partial(lines);
        }
    }
}

/// 기록 상한 미터가 버린 수의 바뀜
#[derive(Debug, Default)]
pub struct MeterDrops {
    last: Option<u64>,
}

impl MeterDrops {
    /// 미터 띠가 버린 합 `total`(chassis의 지금까지)을 받아 지난번 뒤로 버린 것이 있었는지. 첫 읽기는 기준만 잡는다.
    /// 합이 줄었으면(ovn-controller·OVS가 다시 시작) 그 합이 다시 센 것이다.
    pub fn update(&mut self, total: u64) -> bool {
        let dropped = match self.last {
            None => false,
            Some(last) if total >= last => total > last,
            Some(_) => total > 0,
        };
        self.last = Some(total);
        dropped
    }
}

/// 꼬리 읽기 + 줄 읽기 + 되풀이 셈의 수
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OvnLogStats {
    /// 읽은 줄
    pub lines: u64,
    /// 낸 흐름 기록
    pub records: u64,
    /// 우리 꼬리표인데 읽을 수 없던 줄 + 상한을 넘은 줄
    pub parse_errors: u64,
    /// 같은 연결의 되풀이로 하나로 센 줄
    pub repeats: u64,
    /// MAC의 NIC를 모르는 줄(지워진 VM, 다른 클러스터의 같은 이름 꼬리표)
    pub unknown_nic: u64,
}

/// `ovn-controller.log`의 흐름 기록 출처
#[derive(Debug)]
pub struct OvnLogSource {
    tail: LogTail,
    dedup: Dedup,
    pub stats: OvnLogStats,
}

impl OvnLogSource {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            tail: LogTail::new(path),
            dedup: Dedup::default(),
            stats: OvnLogStats::default(),
        }
    }

    /// 새 줄을 읽어 흐름 기록 `(열쇠, 시각 ms)`로(`nic_of` — MAC → NIC). 수집기가 1초마다 부른다.
    pub fn poll(
        &mut self,
        now_ms: i64,
        nic_of: impl Fn(&MacAddr) -> Option<NicRef>,
    ) -> io::Result<Vec<(FlowKey, i64)>> {
        let lines = self.tail.poll()?;
        let mut out = Vec::new();
        for line in &lines {
            self.stats.lines += 1;
            let l = match parse_line(line) {
                Line::Ours(l) => l,
                Line::Other => continue,
                Line::Bad(why) => {
                    self.stats.parse_errors += 1;
                    tracing::debug!(why, line = %line, "cannot read an OVN ACL log line");
                    continue;
                }
            };
            if !self.dedup.admit(&l) {
                self.stats.repeats += 1;
                continue;
            }
            match flow_key(&l, &nic_of) {
                Some(k) => {
                    self.stats.records += 1;
                    out.push((k, l.at_ms));
                }
                None => self.stats.unknown_nic += 1,
            }
        }
        self.stats.parse_errors += std::mem::take(&mut self.tail.overlong);
        self.dedup.prune(now_ms);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use orbivisor_types::flow::{RuleRef, Verdict};
    use uuid::Uuid;

    use super::*;

    /// 실험실 OVN 26.03.4(svc02, 따로 띄운 샌드박스)의 실제 줄 14개: tcp 받기·보내기, udp, 막힌 tcp 22와 다시 보낸 SYN,
    /// 기록만(`w`), icmp, tcp6
    const LAB: &str = include_str!("fixtures/acl-log-ovn-26.03.txt");

    fn a() -> MacAddr {
        "50:54:00:00:00:01".parse().unwrap()
    }
    fn b() -> MacAddr {
        "50:54:00:00:00:02".parse().unwrap()
    }
    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }
    fn ours(line: &str) -> AclLogLine {
        match parse_line(line) {
            Line::Ours(l) => l,
            other => panic!("{other:?} for {line}"),
        }
    }

    #[test]
    fn lab_lines_parse() {
        let lines: Vec<AclLogLine> = LAB.lines().map(ours).collect();
        assert_eq!(lines.len(), 14);
        // 1: 보낸 쪽 from-lport 나가기 기본 보내기
        assert_eq!(
            lines[0],
            AclLogLine {
                at_ms: parse_time("2026-12-05T22:03:13.101Z").unwrap(),
                tag: "ov1:a:default-out".parse().unwrap(),
                direction: AclDir::FromLport,
                dl_src: a(),
                dl_dst: b(),
                src: ip("10.0.0.1"),
                dst: ip("10.0.0.2"),
                proto: 6,
                src_port: 40000,
                port: 80,
            }
        );
        // 2: 받는 쪽 to-lport 규칙 0
        assert_eq!(lines[1].direction, AclDir::ToLport);
        assert_eq!(
            lines[1].tag.rule,
            RuleRef::Group {
                group: "3f2a9c01b2d4".into(),
                index: 0
            }
        );
        // udp 53
        assert_eq!(
            (lines[3].proto, lines[3].src_port, lines[3].port),
            (17, 5000, 53)
        );
        // 막힘(기본 들어오기)과 다시 보낸 SYN(같은 연결)
        assert_eq!(lines[5].tag.verdict, Verdict::Deny);
        assert_eq!(lines[5].tag.rule, RuleRef::DefaultIn);
        assert_eq!(
            (lines[7].src_port, lines[7].port, &lines[7].tag),
            (lines[5].src_port, lines[5].port, &lines[5].tag)
        );
        // 기록만
        assert_eq!(lines[9].tag.verdict, Verdict::WouldDeny);
        // icmp 에코 요청 = 형 8
        assert_eq!(
            (lines[11].proto, lines[11].port, lines[11].src_port),
            (1, 8, 0)
        );
        // IPv6
        assert_eq!(lines[13].proto, 6);
        assert_eq!(lines[13].src, ip("fd00::1"));
        assert_eq!(lines[13].dst, ip("fd00::2"));
        assert_eq!(lines[13].port, 80);
    }

    #[test]
    fn other_lines_and_broken_lines() {
        // 다른 모듈의 줄, 남의 ACL 이름, 이름 없는 ACL
        for l in [
            "2026-12-05T22:02:56.123Z|00001|vlog|INFO|opened log file /var/log/ovn/ovn-controller.log",
            "2026-12-05T22:02:57.001Z|00012|binding|INFO|Claiming lport p89x-a for this chassis.",
            "2026-12-05T22:03:13.101Z|00002|acl_log(ovn_pinctrl0)|INFO|name=\"neutron-1234\", verdict=allow, severity=info, direction=to-lport: tcp,dl_src=50:54:00:00:00:01,dl_dst=50:54:00:00:00:02,nw_src=10.0.0.1,nw_dst=10.0.0.2,tp_src=1,tp_dst=2",
            "2026-12-05T22:03:13.101Z|00002|acl_log(ovn_pinctrl0)|INFO|name=\"<unnamed>\", verdict=drop, severity=alert, direction=to-lport: tcp,dl_src=50:54:00:00:00:01",
            "",
            "garbage",
        ] {
            assert_eq!(parse_line(l), Line::Other, "{l}");
        }
        let line = LAB.lines().nth(1).unwrap();
        // 우리 꼬리표인데 깨짐
        let bad = |l: &str| match parse_line(l) {
            Line::Bad(why) => why,
            other => panic!("{other:?} for {l}"),
        };
        assert_eq!(
            bad(&line.replace("ov1:a:3f2a9c01b2d4.0", "ov1:x:3f2a9c01b2d4.0")),
            "tag"
        );
        assert_eq!(
            bad(&line.replace("ov1:a:3f2a9c01b2d4.0", "ov2:a:3f2a9c01b2d4.0")),
            "tag"
        );
        assert_eq!(
            bad(&line.replace("2026-12-05T22:03:13.101Z", "yesterday")),
            "time"
        );
        assert_eq!(
            bad(&line.replace("direction=to-lport", "direction=sideways")),
            "direction"
        );
        assert_eq!(
            bad(&line.replace("nw_src=10.0.0.1", "nw_src=10.0.0")),
            "address"
        );
        assert_eq!(
            bad(&line.replace("dl_dst=50:54:00:00:00:02", "dl_dst=x")),
            "mac"
        );
        assert_eq!(bad(&line.replace("tp_dst=80", "tp_dst=http")), "port");
        assert_eq!(bad(&line.replace(": tcp,", ": arp,")), "protocol");
        assert_eq!(bad(line.split(": ").next().unwrap()), "format");
        // 잘린 줄
        assert!(matches!(parse_line(&line[..line.len() / 2]), Line::Bad(_)));
    }

    /// 판마다 꼴 차이에 견딤: 스레드 표시 없는 모듈 이름, 소수 초 없는 시각, 일반 `ip` 흐름(프로토콜 번호), udp6
    #[test]
    fn variant_lines() {
        let l = ours(
            "2024-03-01T00:00:00Z|00002|acl_log|INFO|name=\"ov1:o:observe\", verdict=allow, severity=info, direction=from-lport: ip,vlan_tci=0x0000,dl_src=50:54:00:00:00:01,dl_dst=50:54:00:00:00:02,nw_src=10.0.0.1,nw_dst=10.0.0.2,nw_proto=47,nw_tos=0,nw_ecn=0,nw_ttl=64,nw_frag=no",
        );
        assert_eq!(l.at_ms, 1_709_251_200_000);
        assert_eq!((l.proto, l.port), (47, 0));
        assert_eq!(l.tag.verdict, Verdict::Observe);
        let l = ours(
            "2026-12-05T22:03:21.2Z|00023|acl_log(ovn_pinctrl0)|INFO|name=\"ov1:a:default-out\", verdict=allow, severity=info, direction=from-lport: udp6,vlan_tci=0x0000,dl_src=50:54:00:00:00:01,dl_dst=50:54:00:00:00:02,ipv6_src=fd00::1,ipv6_dst=fd00::2,ipv6_label=0x00000,nw_tos=0,nw_ecn=0,nw_ttl=64,nw_frag=no,tp_src=5353,tp_dst=53",
        );
        assert_eq!((l.proto, l.port), (17, 53));
        assert_eq!(l.at_ms % 1000, 200);
        assert_eq!(parse_time("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(
            parse_time("2000-02-29T12:34:56.789Z"),
            Some(951_827_696_789)
        );
        assert_eq!(parse_time("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_time("2026-12-05 22:03:13Z"), None);
    }

    /// 무작위 바이트·잘린 줄에 패닉 없음
    #[test]
    fn arbitrary_input_never_panics() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let base: Vec<&str> = LAB.lines().collect();
        for _ in 0..5_000 {
            let line = base[(next() % base.len() as u64) as usize];
            let mut bytes = line.as_bytes().to_vec();
            for _ in 0..(next() % 4) {
                let i = (next() % bytes.len() as u64) as usize;
                bytes[i] = (next() & 0xff) as u8;
            }
            let cut = (next() % (bytes.len() as u64 + 1)) as usize;
            let _ = parse_line(&String::from_utf8_lossy(&bytes[..cut]));
        }
    }

    #[test]
    fn keys_follow_the_nic_side() {
        let vm_a = Uuid::from_u128(1);
        let vm_b = Uuid::from_u128(2);
        let nic_of = |m: &MacAddr| {
            if *m == a() {
                Some(NicRef { vm: vm_a, index: 0 })
            } else if *m == b() {
                Some(NicRef { vm: vm_b, index: 1 })
            } else {
                None
            }
        };
        let lines: Vec<AclLogLine> = LAB.lines().map(ours).collect();
        // from-lport: 보낸 VM a의 out, 상대 = 받는 주소
        let k = flow_key(&lines[0], nic_of).unwrap();
        assert_eq!((k.vm, k.nic, k.dir), (vm_a, 0, FlowDir::Out));
        assert_eq!(k.peer.unwrap().to_string(), "10.0.0.2/32");
        assert_eq!((k.proto, k.port, k.verdict), (6, 80, Verdict::Allow));
        assert_eq!(k.rule, RuleRef::DefaultOut);
        // to-lport: 받는 VM b의 in, 상대 = 보낸 주소
        let k = flow_key(&lines[1], nic_of).unwrap();
        assert_eq!((k.vm, k.nic, k.dir), (vm_b, 1, FlowDir::In));
        assert_eq!(k.peer.unwrap().to_string(), "10.0.0.1/32");
        // IPv6 상대는 /128
        let k = flow_key(&lines[13], nic_of).unwrap();
        assert_eq!(k.peer.unwrap().prefix, 128);
        // 모르는 MAC
        assert_eq!(flow_key(&lines[0], |_| None), None);
    }

    #[test]
    fn repeats_within_a_second_count_once() {
        let mut d = Dedup::default();
        let lines: Vec<AclLogLine> = LAB.lines().map(ours).collect();
        // 막힌 tcp 22: 처음과 508ms 뒤 다시 보낸 SYN(같은 연결)
        assert!(d.admit(&lines[4]));
        assert!(d.admit(&lines[5]));
        assert!(!d.admit(&lines[6]), "the retransmitted SYN, sender side");
        assert!(!d.admit(&lines[7]), "the retransmitted SYN, receiver side");
        // 다른 연결(다른 보낸 포트)은 따로
        assert!(d.admit(&lines[8]));
        // 1초가 지나면 다시 셈
        let mut later = lines[5].clone();
        later.at_ms += DEDUP_MS;
        assert!(d.admit(&later));
        d.prune(later.at_ms + DEDUP_MS);
        assert_eq!(d.len(), 1, "lines[8] is younger than a second");
        d.prune(later.at_ms + 2 * DEDUP_MS);
        assert_eq!(d.len(), 0);
    }

    fn append(path: &std::path::Path, text: &str) {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        f.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn tail_starts_at_the_end_and_follows_rotation_and_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ovn-controller.log");
        let mut t = LogTail::new(&path);
        // 아직 없음
        assert!(t.poll().unwrap().is_empty());
        append(&path, "old 1\n");
        // 처음 나타난 파일은 (시작 뒤에 생겼으므로) 처음부터
        assert_eq!(t.poll().unwrap(), ["old 1"]);
        append(&path, "a\nb");
        assert_eq!(t.poll().unwrap(), ["a"], "the unfinished line waits");
        append(&path, "c\n");
        assert_eq!(t.poll().unwrap(), ["bc"]);
        // logrotate: 옮기고(남은 줄 하나 더 씀) 새 파일
        append(&path, "last of old\ntail");
        std::fs::rename(&path, dir.path().join("ovn-controller.log-1")).unwrap();
        append(&path, "new 1\n");
        assert_eq!(t.poll().unwrap(), ["last of old", "tail", "new 1"]);
        // copytruncate: 그 자리에서 비우고 다시 씀
        std::fs::write(&path, "").unwrap();
        append(&path, "x\n");
        assert_eq!(t.poll().unwrap(), ["x"]);
        assert!(t.poll().unwrap().is_empty());

        // 데몬이 시작할 때 이미 있던 파일은 끝에서(지난 기록을 다시 세지 않음)
        let mut t = LogTail::new(&path);
        assert!(t.poll().unwrap().is_empty());
        append(&path, "y\n");
        assert_eq!(t.poll().unwrap(), ["y"]);
        // 지워짐 → 다시 생김
        std::fs::remove_file(&path).unwrap();
        assert!(t.poll().unwrap().is_empty());
        append(&path, "z\n");
        assert_eq!(t.poll().unwrap(), ["z"]);
    }

    #[test]
    fn overlong_lines_are_dropped_and_counted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        std::fs::write(&path, "").unwrap();
        let mut s = OvnLogSource::new(&path);
        assert!(s.poll(0, |_| None).unwrap().is_empty());
        append(&path, &"x".repeat(MAX_LINE + 10));
        append(&path, "\nshort\n");
        assert!(s.poll(0, |_| None).unwrap().is_empty());
        assert_eq!(s.stats.parse_errors, 1);
        assert_eq!(s.stats.lines, 1, "only the short line");
    }

    #[test]
    fn source_reads_records_and_counts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ovn-controller.log");
        std::fs::write(&path, "before start\n").unwrap();
        let vm_b = Uuid::from_u128(2);
        let nic_of = |m: &MacAddr| (*m == b()).then_some(NicRef { vm: vm_b, index: 0 });
        let mut s = OvnLogSource::new(&path);
        assert!(s.poll(0, nic_of).unwrap().is_empty());
        let broken = LAB.lines().next().unwrap().replace("ov1:a:", "ov1:?:");
        append(
            &path,
            &format!("{LAB}2026-12-05T22:03:22.000Z|00024|binding|INFO|x\n{broken}\n"),
        );
        let now = parse_time("2026-12-05T22:03:22.000Z").unwrap();
        let out = s.poll(now, nic_of).unwrap();
        // b가 받은 to-lport 줄 7개 중 다시 보낸 SYN 하나를 뺀 6개
        assert_eq!(out.len(), 6, "{out:?}");
        assert!(
            out.iter()
                .all(|(k, _)| k.vm == vm_b && k.dir == FlowDir::In)
        );
        assert_eq!(
            s.stats,
            OvnLogStats {
                lines: 16,
                records: 6,
                parse_errors: 1,
                repeats: 2,
                unknown_nic: 6,
            }
        );
    }

    #[test]
    fn meter_drops_mark_sampled() {
        let mut m = MeterDrops::default();
        assert!(!m.update(10), "the first read sets the base");
        assert!(!m.update(10));
        assert!(m.update(12));
        assert!(!m.update(12));
        // ovn-controller가 다시 시작해 0부터
        assert!(!m.update(0));
        assert!(m.update(3));
        assert!(m.update(1), "counted again after a restart");
    }
}
