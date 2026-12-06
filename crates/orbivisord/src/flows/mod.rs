//! 노드 흐름 수집기(계획 89 §4·§6): 집행 평면이 남긴 새 연결 기록을 받아 기록한 NIC·방향·상대·프로토콜·포트·판정·규칙의
//! 열쇠로 분 칸([`aggregate`])에 모은다. 기록 길은 둘이고 같은 꼴([`Observation`])로 들어온다:
//! - 단순 NIC(계획 89-3): nftables 기록 줄 → NFLOG(netlink, [`orbivisor_driver::nflog`]) → [`Collector::packet`].
//! - SDN NIC(계획 89-4): OVN ACL 로그(`ovn-controller.log`, [`ovn_log`]) → [`Collector::ovn_log`] — 같은 [`Observation`]과
//!   [`Collector::observe`]를 쓴다.
//!
//! 같은 연결(NIC·방향·상대·프로토콜·보낸·받는 포트·꼬리표)의 기록이 1초 안에 다시 오면 하나로 센다([`Dedup`]) — 답을 받기
//! 전의 UDP 패킷과 다시 보낸 SYN은 conntrack에서 아직 "새 연결"이라 두 평면 모두 기록이 되풀이된다(설계 §16 위험의 대비).
//!
//! 상대는 기록 때 그 시각의 Raft로 푼다([`resolve`]). 상한(`limit`)으로 놓친 기록은 관측 NIC의 카운터 `fl_<tap>`(상한 앞에서
//! 셈)과 받은 기록 수를 견주어(OVN은 기록 상한 미터가 버린 수로) 그 분 칸에 `sampled`로 남긴다. 수집기 상태는 1분에 한 번
//! 노드 status `flows`에 쓴다.

// 수집 에이전트는 Linux에만 있다 — 다른 곳에서는 시험만 쓴다.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

pub mod aggregate;
pub mod ovn_log;
pub mod query;
pub mod resolve;
pub mod store;

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use orbivisor_driver::nflog::{NflogPacket, parse_headers, parse_messages};
use orbivisor_types::flow::{FlowDir, LogTag, NodeFlows};
use orbivisor_types::flow_watch::NicRef;
use orbivisor_types::vm::MacAddr;

use self::aggregate::{Aggregator, minute_of};
use self::ovn_log::{MeterDrops, OvnLogSource};
use self::resolve::Table;

/// 받은 새 연결 기록 하나(두 평면이 같은 꼴로 낸다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// 기록한 NIC
    pub nic: NicRef,
    /// 그 NIC 쪽에서 본 방향
    pub dir: FlowDir,
    /// 상대 주소(들어오기면 보낸 주소, 나가기면 받는 주소)
    pub peer: IpAddr,
    /// 상대 MAC(같은 L2 — 이더넷 머리를 받은 때만)
    pub peer_mac: Option<MacAddr>,
    /// IP 프로토콜 번호
    pub proto: u8,
    /// tcp·udp·sctp는 보낸 포트(같은 연결 견주기에만 — 분 칸 열쇠에는 들지 않음), 그 밖은 0
    pub sport: u16,
    /// tcp·udp는 목적지 포트, icmp·icmpv6은 형, 그 밖은 0
    pub port: u16,
    pub tag: LogTag,
    /// 받은 시각(유닉스 밀리초)
    pub at_ms: i64,
}

/// 같은 연결의 되풀이 기록을 하나로 세는 창
pub const DEDUP_MS: i64 = 1_000;

/// 같은 연결의 되풀이 기록(1초 안)을 하나로 센다(두 평면 공통).
#[derive(Debug, Default)]
pub struct Dedup {
    last: HashMap<DedupKey, i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DedupKey {
    nic: NicRef,
    dir: FlowDir,
    peer: IpAddr,
    proto: u8,
    sport: u16,
    port: u16,
    tag: LogTag,
}

impl Dedup {
    /// 이 기록을 셀까(같은 연결의 앞 기록이 [`DEDUP_MS`] 안이면 아님 — 창은 처음 센 기록부터)
    pub fn admit(&mut self, o: &Observation) -> bool {
        let key = DedupKey {
            nic: o.nic,
            dir: o.dir,
            peer: o.peer,
            proto: o.proto,
            sport: o.sport,
            port: o.port,
            tag: o.tag.clone(),
        };
        match self.last.get(&key) {
            Some(t) if (0..DEDUP_MS).contains(&(o.at_ms - t)) => false,
            _ => {
                self.last.insert(key, o.at_ms);
                true
            }
        }
    }

    /// 창이 지난 것을 버린다(1초마다 — 메모리는 1초 동안의 연결 수만큼)
    pub fn prune(&mut self, now_ms: i64) {
        self.last.retain(|_, t| now_ms - *t < DEDUP_MS);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.last.len()
    }
}

/// 지금 유닉스 초
pub fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 지금 유닉스 밀리초
pub fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 노드 하나가 감당할 초당 기록 수(설계 §4.3 — 넘으면 `overloaded`)
const BUDGET_PER_S: u64 = 10_000;

/// 기록을 쓰지 못한 까닭(`parse_errors`로 센다)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unusable {
    /// 깨진 netlink 메시지
    Message,
    /// 우리 꼴(`ov1:… in|out`)이 아닌 접두사
    Prefix,
    /// IP 머리가 아님
    Headers,
    /// 기록한 포트(tap)를 모름 — 장치 번호가 없거나 VM NIC tap이 아님
    Nic,
}

/// NFLOG 접두사 `"<꼬리표> <in|out>"`
pub fn parse_prefix(prefix: &str) -> Option<(LogTag, FlowDir)> {
    let (tag, dir) = prefix.rsplit_once(' ')?;
    let dir = match dir {
        "in" => FlowDir::In,
        "out" => FlowDir::Out,
        _ => return None,
    };
    Some((tag.parse().ok()?, dir))
}

/// NFLOG 패킷 하나 → 기록과 기록한 tap 이름. 나가기 체인(`o_<tap>`)의 기록은 들어온 포트가, 들어오기 체인(`i_<tap>`)의
/// 기록은 나갈 포트가 그 NIC다. `ifname`은 장치 번호 → 이름.
pub fn from_nflog(
    p: &NflogPacket,
    table: &Table,
    ifname: &mut dyn FnMut(u32) -> Option<String>,
    at_ms: i64,
) -> Result<(Observation, String), Unusable> {
    let (tag, dir) = parse_prefix(&p.prefix).ok_or(Unusable::Prefix)?;
    let h = parse_headers(&p.payload).map_err(|_| Unusable::Headers)?;
    let port = match dir {
        FlowDir::Out => p.in_port(),
        FlowDir::In => p.out_port(),
    }
    .ok_or(Unusable::Nic)?;
    let tap = ifname(port).ok_or(Unusable::Nic)?;
    let nic = table.tap(&tap).ok_or(Unusable::Nic)?;
    let macs = p.macs();
    let (peer, peer_mac) = match dir {
        FlowDir::Out => (h.dst, macs.map(|(dst, _)| MacAddr(dst))),
        FlowDir::In => (h.src, macs.map(|(_, src)| MacAddr(src))),
    };
    // 방송·멀티캐스트 MAC은 VM이 아니다.
    let peer_mac = peer_mac.filter(|m| m.0[0] & 1 == 0);
    Ok((
        Observation {
            nic,
            dir,
            peer,
            peer_mac,
            proto: h.proto,
            sport: h.sport,
            port: h.dport,
            tag,
            at_ms,
        },
        tap,
    ))
}

/// `nft -j list counters table bridge opl_<태그>`의 관측 카운터(`fl_<tap>` → 패킷 수)
pub fn parse_counters(json: &str) -> HashMap<String, u64> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return HashMap::new();
    };
    v["nftables"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let c = item.get("counter")?;
            let tap = c["name"].as_str()?.strip_prefix("fl_")?;
            Some((tap.to_string(), c["packets"].as_u64()?))
        })
        .collect()
}

/// 상한으로 놓친 기록 셈(카운터 − 받은 기록). 카운터는 규칙 글을 다시 넣으면(테이블을 새로 만듦) 0부터 다시 센다 — 줄었으면
/// 그 값을 그 사이의 수로 본다(다시 넣은 앞의 몫은 놓친다 — 읽기 간격을 짧게 둔다).
#[derive(Debug, Default)]
struct Sampling {
    last: HashMap<String, u64>,
    /// 마지막 읽기 뒤 tap마다 받은 기록
    records: HashMap<String, u64>,
    /// 마지막 읽기 시각
    read_ms: Option<i64>,
}

/// 카운터 한 번 읽은 결과
#[derive(Debug, Default, PartialEq, Eq)]
struct Missed {
    /// tap마다 놓친 수(0 넘는 것만)
    taps: Vec<(String, u64)>,
    /// 카운터가 있는 tap의 받은 기록 합과 놓친 합
    counted: u64,
    missed: u64,
}

impl Sampling {
    fn record(&mut self, tap: &str) {
        *self.records.entry(tap.to_string()).or_default() += 1;
    }

    fn read(&mut self, counters: HashMap<String, u64>, now_ms: i64) -> Missed {
        let mut out = Missed::default();
        let first = self.read_ms.is_none();
        for (tap, value) in &counters {
            let delta = match self.last.get(tap) {
                Some(last) if value >= last => value - last,
                // 처음 본 카운터: 처음 읽기면 앞 몫을 모르므로 셈하지 않는다.
                None if first => 0,
                _ => *value,
            };
            let got = self.records.remove(tap).unwrap_or(0);
            let missed = if first { 0 } else { delta.saturating_sub(got) };
            out.counted += got;
            out.missed += missed;
            if missed > 0 {
                out.taps.push((tap.clone(), missed));
            }
        }
        out.taps.sort();
        self.last = counters;
        self.records.clear();
        self.read_ms = Some(now_ms);
        out
    }
}

/// 수집기 상태(노드 status `flows`) 셈
#[derive(Debug, Default)]
struct Stats {
    parse_errors: u64,
    last_record_ms: Option<u64>,
    /// 지난 쓰기 뒤
    records: u64,
    counted: u64,
    missed: u64,
    counters_read: bool,
    overflow: bool,
    since_ms: Option<i64>,
}

/// 수집기: 기록을 분 칸에 모으고 놓친 것·상태를 센다. 받는 쪽(NFLOG·OVN 로그)과 시각을 밖에서 주므로 시험에서 그대로 쓴다.
#[derive(Debug)]
pub struct Collector {
    pub aggregator: Arc<Mutex<Aggregator>>,
    table: Arc<Table>,
    /// 장치 번호 → 이름(표를 다시 만들면 비운다 — tap이 다시 만들어지면 번호가 바뀐다)
    ifnames: HashMap<u32, String>,
    sampling: Sampling,
    dedup: Dedup,
    ovn: OvnSampling,
    stats: Stats,
}

/// OVN 기록의 놓친 몫: 기록 상한 미터가 버린 수(chassis 단위 — ACL uuid로 된 chassis 미터를 꼬리표로 잇지 못한다)
#[derive(Debug, Default)]
struct OvnSampling {
    meter: MeterDrops,
    /// 마지막 미터 읽기 뒤 OVN 기록이 있던 NIC와 그 수
    nics: BTreeSet<NicRef>,
    records: u64,
    /// 마지막 미터 읽기 시각
    read_ms: Option<i64>,
}

impl Default for Collector {
    fn default() -> Self {
        Self::new(Arc::new(Table::default()))
    }
}

impl Collector {
    pub fn new(table: Arc<Table>) -> Self {
        Self {
            aggregator: Arc::default(),
            table,
            ifnames: HashMap::new(),
            sampling: Sampling::default(),
            dedup: Dedup::default(),
            ovn: OvnSampling::default(),
            stats: Stats::default(),
        }
    }

    /// 상대 풀기 표를 바꾼다.
    pub fn set_table(&mut self, table: Arc<Table>) {
        self.table = table;
        self.ifnames.clear();
    }

    /// 기록 하나를 모은다(두 평면 공통). `tap`은 카운터와 견줄 이름(nftables만 — 카운터는 되풀이 기록도 세므로 받은 수에
    /// 넣고 나서 되풀이를 거른다).
    pub fn observe(&mut self, obs: &Observation, tap: Option<&str>) {
        if let Some(tap) = tap {
            self.sampling.record(tap);
        }
        self.stats.records += 1;
        self.stats.last_record_ms = Some(obs.at_ms.max(0) as u64);
        if !self.dedup.admit(obs) {
            return;
        }
        let peer = self.table.peer(obs.peer, obs.peer_mac);
        self.aggregator.lock().unwrap().record(obs, peer);
    }

    /// 되풀이 셈의 지난 창을 버린다(1초마다).
    pub fn prune(&mut self, now_ms: i64) {
        self.dedup.prune(now_ms);
    }

    /// `ovn-controller.log`의 새 기록을 모은다(1초마다). MAC → NIC는 풀기 표, 읽을 수 없던 줄은 `parse_errors`.
    pub fn ovn_log(&mut self, source: &mut OvnLogSource) -> io::Result<()> {
        let errors = source.stats.parse_errors;
        let table = self.table.clone();
        let got = source.poll(|mac| table.nic_of_mac(mac));
        self.stats.parse_errors += source.stats.parse_errors - errors;
        for obs in got? {
            self.ovn.nics.insert(obs.nic);
            self.ovn.records += 1;
            self.observe(&obs, None);
        }
        Ok(())
    }

    /// 기록 상한 미터가 이 chassis에서 지금까지 버린 합(`OvnHost::meter_drops`)을 읽었다(1분마다): 지난 읽기 뒤 버린 것이
    /// 있으면 그 사이 OVN 기록이 있던 NIC의 분 칸에 `sampled`.
    pub fn meter_drops(&mut self, total: u64, now_ms: i64) {
        let from = self.ovn.read_ms.replace(now_ms).unwrap_or(now_ms);
        let dropped = self.ovn.meter.update(total);
        let nics = std::mem::take(&mut self.ovn.nics);
        self.stats.counters_read = true;
        self.stats.counted += std::mem::take(&mut self.ovn.records);
        self.stats.missed += dropped;
        if dropped == 0 {
            return;
        }
        let mut agg = self.aggregator.lock().unwrap();
        for nic in nics {
            let index = u16::try_from(nic.index).unwrap_or(u16::MAX);
            agg.mark_sampled(nic.vm, index, minute_of(from), minute_of(now_ms));
        }
    }

    /// OVN 기록을 받은 적이 있다(미터를 읽을 만함 — chassis가 아니거나 기록 ACL이 없으면 읽지 않는다).
    pub fn ovn_seen(&self) -> bool {
        self.ovn.read_ms.is_some() || self.ovn.records > 0
    }

    /// 못 쓴 기록 하나
    pub fn unusable(&mut self, _why: Unusable) {
        self.stats.parse_errors += 1;
    }

    /// 받기 버퍼가 넘쳐 기록을 잃었다(놓친 수는 카운터가 센다).
    pub fn overflowed(&mut self) {
        self.stats.overflow = true;
    }

    /// NFLOG 데이터그램 하나(netlink 메시지 여럿)
    pub fn datagram(
        &mut self,
        buf: &[u8],
        at_ms: i64,
        ifname: &mut dyn FnMut(u32) -> Option<String>,
    ) {
        for msg in parse_messages(buf) {
            match msg {
                Ok(p) => self.packet(&p, at_ms, ifname),
                Err(_) => self.unusable(Unusable::Message),
            }
        }
    }

    /// NFLOG 패킷 하나
    pub fn packet(
        &mut self,
        p: &NflogPacket,
        at_ms: i64,
        ifname: &mut dyn FnMut(u32) -> Option<String>,
    ) {
        let table = self.table.clone();
        let ifnames = &mut self.ifnames;
        let mut cached = |index: u32| -> Option<String> {
            if let Some(name) = ifnames.get(&index) {
                return Some(name.clone());
            }
            let name = ifname(index)?;
            ifnames.insert(index, name.clone());
            Some(name)
        };
        match from_nflog(p, &table, &mut cached, at_ms) {
            Ok((obs, tap)) => self.observe(&obs, Some(&tap)),
            Err(why) => {
                // 이름을 모르는 장치 번호는 tap이 새로 생긴 것일 수 있다 — 다음에 다시 찾는다.
                if why == Unusable::Nic {
                    self.ifnames.clear();
                }
                self.unusable(why)
            }
        }
    }

    /// 관측 카운터를 읽었다: tap마다 놓친 기록이 있으면 지난 읽기부터 지금까지의 분 칸에 `sampled`.
    pub fn counters(&mut self, counters: HashMap<String, u64>, now_ms: i64) {
        let from = self.sampling.read_ms.unwrap_or(now_ms);
        let missed = self.sampling.read(counters, now_ms);
        self.stats.counters_read = true;
        self.stats.counted += missed.counted;
        self.stats.missed += missed.missed;
        if missed.taps.is_empty() {
            return;
        }
        let mut agg = self.aggregator.lock().unwrap();
        for (tap, _) in &missed.taps {
            if let Some(nic) = self.table.tap(tap) {
                let index = u16::try_from(nic.index).unwrap_or(u16::MAX);
                agg.mark_sampled(nic.vm, index, minute_of(from), minute_of(now_ms));
            }
        }
    }

    /// 지난 부름 뒤의 수집기 상태. `active`(이 노드에 관측 NIC가 있음)도 아니고 받은 기록도 없으면 없음.
    pub fn status(&mut self, now_ms: i64, active: bool) -> Option<NodeFlows> {
        let since = self
            .stats
            .since_ms
            .replace(now_ms)
            .unwrap_or(now_ms - 60_000);
        let secs = ((now_ms - since) / 1000).max(1) as u64;
        let dropped = self.aggregator.lock().unwrap().take_dropped();
        let next = Stats {
            parse_errors: self.stats.parse_errors,
            last_record_ms: self.stats.last_record_ms,
            since_ms: Some(now_ms),
            ..Stats::default()
        };
        let s = std::mem::replace(&mut self.stats, next);
        if !active && s.records == 0 {
            return None;
        }
        let per_s = s.records / secs;
        let sampled_pct = s.counters_read.then(|| {
            let total = s.counted + s.missed;
            if total == 0 {
                0
            } else {
                ((s.missed * 100).div_ceil(total)).min(100) as u8
            }
        });
        Some(NodeFlows {
            records_per_s: u32::try_from(per_s).unwrap_or(u32::MAX),
            parse_errors: s.parse_errors,
            overloaded: per_s > BUDGET_PER_S || dropped > 0 || s.overflow,
            last_record_ms: s.last_record_ms,
            sampled_pct,
        })
    }
}

#[cfg(target_os = "linux")]
mod agent;
#[cfg(target_os = "linux")]
pub use agent::FlowAgent;

/// 이 노드의 관측 tap(이 노드에서 도는 VM의 관측 NIC) — 카운터를 읽고 상태를 쓸지 정한다.
pub fn observed_here(
    observed: &std::collections::BTreeMap<NicRef, orbivisor_types::flow_watch::LogPolicy>,
    vms: &[orbivisor_types::vm::Vm],
    me: uuid::Uuid,
) -> BTreeSet<String> {
    let here: BTreeSet<uuid::Uuid> = vms
        .iter()
        .filter(|vm| vm.status.node == Some(me))
        .map(|vm| vm.id)
        .collect();
    observed
        .keys()
        .filter(|n| here.contains(&n.vm))
        .map(|n| orbivisor_types::network::tap_name(n.vm, n.index as usize))
        .collect()
}

/// 카운터를 읽는 간격(규칙 글을 다시 넣으면 카운터가 0부터 다시 세므로 짧게)
pub const COUNTERS_EVERY: Duration = Duration::from_secs(10);
/// 노드 상태를 쓰는 간격
pub const STATUS_EVERY: Duration = Duration::from_secs(60);

#[cfg(test)]
mod tests;
