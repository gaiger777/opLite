//! 분 칸(설계 §6.2): 수집기가 받은 기록([`Observation`])을 최근 60분의 분 칸에 모은다. 같은 열쇠([`FlowKey`])는 수를 더하고
//! 처음·마지막 시각을 넓힌다. VM·분마다 열쇠가 [`MAX_KEYS_PER_VM`]을 넘으면 상대를 /24(IPv6 /64)로 접고, 그래도
//! [`MAX_FOLDED_PER_VM`]을 넘으면 상대 없이(`peer = *`) 접는다(방향·프로토콜·포트·판정·규칙은 늘 남긴다). 모든 칸의 열쇠 합이
//! [`MAX_KEYS`]면 새 열쇠는 버리고 `overloaded`로 알린다. 상한으로 놓친 기록이 있던 NIC의 칸은 `sampled`.
//! 시간 칸·`flows.redb`(계획 89-5)는 닫힌 분 칸을 [`Aggregator::each_in`]으로 읽는다.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;

use orbivisor_types::flow::{FlowKey, FlowRecord, PeerRef};
use orbivisor_types::security_group::Cidr;
use uuid::Uuid;

use super::Observation;

/// 남기는 분 칸 수(최근 60분)
pub const MINUTES: i64 = 60;
/// VM·분마다 상대를 접지 않는 열쇠 수
pub const MAX_KEYS_PER_VM: usize = 2_000;
/// VM·분마다 /24로 접은 열쇠까지 센 수(넘으면 상대 없이)
pub const MAX_FOLDED_PER_VM: usize = MAX_KEYS_PER_VM + 500;
/// 모든 분 칸의 열쇠 합(설계 §4.3 — 수집기 메모리 예산)
pub const MAX_KEYS: usize = 200_000;

/// 분 번호(유닉스 밀리초 / 60,000)
pub fn minute_of(ms: i64) -> i64 {
    ms.div_euclid(60_000)
}

#[derive(Debug, Default)]
struct Minute {
    cells: HashMap<FlowKey, FlowRecord>,
    /// VM마다 열쇠 수
    per_vm: HashMap<Uuid, usize>,
}

/// 분 칸들
#[derive(Debug, Default)]
pub struct Aggregator {
    minutes: BTreeMap<i64, Minute>,
    keys: usize,
    /// [`MAX_KEYS`] 때문에 버린 기록 수(마지막으로 [`Aggregator::take_dropped`]한 뒤)
    dropped: u64,
}

/// 접은 상대: /24(IPv6 /64)
fn fold(ip: IpAddr) -> Option<Cidr> {
    let ip = ip.to_canonical();
    let prefix = if ip.is_ipv4() { 24 } else { 64 };
    Cidr::network(ip, prefix)
}

fn exact(ip: IpAddr) -> Option<Cidr> {
    let ip = ip.to_canonical();
    Cidr::network(ip, if ip.is_ipv4() { 32 } else { 128 })
}

impl Aggregator {
    /// 기록 하나를 그 분 칸에 더한다. `peer_ref`는 기록 때 푼 상대. 60분보다 오래된 기록은 버린다.
    pub fn record(&mut self, obs: &Observation, peer_ref: PeerRef) {
        let minute = minute_of(obs.at_ms);
        if let Some((&newest, _)) = self.minutes.last_key_value()
            && minute <= newest - MINUTES
        {
            return;
        }
        let mut key = FlowKey {
            vm: obs.nic.vm,
            nic: u16::try_from(obs.nic.index).unwrap_or(u16::MAX),
            dir: obs.dir,
            peer: exact(obs.peer),
            proto: obs.proto,
            port: obs.port,
            verdict: obs.tag.verdict,
            rule: obs.tag.rule.clone(),
        };
        let m = self.minutes.entry(minute).or_default();
        let used = m.per_vm.get(&key.vm).copied().unwrap_or(0);
        let mut folded = false;
        if !m.cells.contains_key(&key) && used >= MAX_KEYS_PER_VM {
            folded = true;
            key.peer = fold(obs.peer);
            if !m.cells.contains_key(&key) && used >= MAX_FOLDED_PER_VM {
                key.peer = None;
            }
        }
        if let Some(cell) = m.cells.get_mut(&key) {
            cell.count += 1;
            cell.first_ms = cell.first_ms.min(obs.at_ms);
            cell.last_ms = cell.last_ms.max(obs.at_ms);
            return;
        }
        if self.keys >= MAX_KEYS {
            self.dropped += 1;
            return;
        }
        self.keys += 1;
        *m.per_vm.entry(key.vm).or_default() += 1;
        m.cells.insert(
            key.clone(),
            FlowRecord {
                key,
                count: 1,
                first_ms: obs.at_ms,
                last_ms: obs.at_ms,
                peer_ref: (!folded).then_some(peer_ref),
                sampled: false,
                folded,
            },
        );
        self.prune();
    }

    /// 가장 새 분 칸에서 60분 넘게 앞선 칸을 지운다.
    fn prune(&mut self) {
        let Some((&newest, _)) = self.minutes.last_key_value() else {
            return;
        };
        while let Some(entry) = self.minutes.first_entry() {
            if *entry.key() > newest - MINUTES {
                break;
            }
            self.keys -= entry.get().cells.len();
            entry.remove();
        }
    }

    /// NIC `(vm, nic)`가 분 `from..=to`에 상한으로 기록을 놓쳤다 — 그 분 칸의 그 NIC 열쇠에 `sampled`.
    pub fn mark_sampled(&mut self, vm: Uuid, nic: u16, from: i64, to: i64) {
        for (_, m) in self.minutes.range_mut(from..=to) {
            for cell in m.cells.values_mut() {
                if cell.key.vm == vm && cell.key.nic == nic {
                    cell.sampled = true;
                }
            }
        }
    }

    /// 분 `from..=to`의 칸을 하나씩 `each`에 넘긴다(보관에 쓰기·"지금" 질의·경보 셈).
    pub fn each_in(&self, from: i64, to: i64, mut each: impl FnMut(&FlowRecord)) {
        if from > to {
            return;
        }
        for m in self.minutes.range(from..=to).map(|(_, m)| m) {
            m.cells.values().for_each(&mut each);
        }
    }

    /// 분 칸들(분 번호 → 그 분의 칸, 열쇠 순)
    #[cfg(test)]
    pub fn minutes(&self) -> BTreeMap<i64, Vec<FlowRecord>> {
        self.minutes
            .iter()
            .map(|(minute, m)| {
                let mut cells: Vec<FlowRecord> = m.cells.values().cloned().collect();
                cells.sort_by(|a, b| a.key.cmp(&b.key));
                (*minute, cells)
            })
            .collect()
    }

    /// 지금 열쇠 수
    #[cfg(test)]
    pub fn keys(&self) -> usize {
        self.keys
    }

    /// 열쇠 상한으로 버린 기록 수(읽으면 0으로)
    pub fn take_dropped(&mut self) -> u64 {
        std::mem::take(&mut self.dropped)
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::flow::{FlowDir, LogTag, PeerKind, RuleRef, Verdict};
    use orbivisor_types::flow_watch::NicRef;

    use super::*;

    fn obs(vm: Uuid, peer: &str, port: u16, at_ms: i64) -> Observation {
        Observation {
            nic: NicRef { vm, index: 0 },
            dir: FlowDir::In,
            peer: peer.parse().unwrap(),
            peer_mac: None,
            proto: 6,
            sport: 40000,
            port,
            tag: LogTag {
                verdict: Verdict::Allow,
                rule: RuleRef::DefaultOut,
            },
            at_ms,
        }
    }

    fn ext() -> PeerRef {
        PeerRef {
            kind: PeerKind::External,
            id: None,
            nic: None,
        }
    }

    #[test]
    fn same_keys_add_up_within_a_minute() {
        let vm = Uuid::from_u128(1);
        let mut a = Aggregator::default();
        a.record(&obs(vm, "10.0.0.5", 22, 60_000), ext());
        a.record(&obs(vm, "10.0.0.5", 22, 60_500), ext());
        a.record(&obs(vm, "10.0.0.5", 22, 30_000), ext());
        a.record(&obs(vm, "10.0.0.6", 22, 61_000), ext());
        a.record(&obs(vm, "::ffff:10.0.0.6", 22, 62_000), ext());
        let minutes = a.minutes();
        assert_eq!(minutes.keys().copied().collect::<Vec<_>>(), vec![0, 1]);
        let m1 = &minutes[&1];
        assert_eq!(m1.len(), 2);
        assert_eq!(m1[0].key.peer, Some("10.0.0.5/32".parse().unwrap()));
        assert_eq!(
            (m1[0].count, m1[0].first_ms, m1[0].last_ms),
            (2, 60_000, 60_500)
        );
        // IPv4에 대응한 IPv6 주소는 IPv4로
        assert_eq!(m1[1].count, 2);
        assert_eq!(m1[1].peer_ref, Some(ext()));
        assert_eq!(a.keys(), 3);
    }

    /// VM·분마다 열쇠 상한: 넘으면 /24로, 그것도 넘으면 상대 없이 접는다. 다른 VM은 따로 센다.
    #[test]
    fn keys_fold_past_the_per_vm_limit() {
        let vm = Uuid::from_u128(1);
        let mut a = Aggregator::default();
        let ip = |i: usize| format!("10.{}.{}.{}", i / 65_536, (i / 256) % 256, i % 256);
        for i in 0..MAX_KEYS_PER_VM {
            a.record(&obs(vm, &ip(i), 80, 0), ext());
        }
        // 이미 있는 열쇠는 그대로 더한다.
        a.record(&obs(vm, &ip(0), 80, 1), ext());
        // 넘친 새 상대는 /24로
        a.record(&obs(vm, "192.168.7.9", 80, 2), ext());
        a.record(&obs(vm, "192.168.7.10", 80, 3), ext());
        let cells = &a.minutes()[&0];
        let folded: Vec<_> = cells.iter().filter(|c| c.folded).collect();
        assert_eq!(folded.len(), 1);
        assert_eq!(folded[0].key.peer, Some("192.168.7.0/24".parse().unwrap()));
        assert_eq!((folded[0].count, folded[0].peer_ref.clone()), (2, None));
        // /24 칸까지 넘치면 상대 없이(위의 /24 칸 하나와 함께 꼭 채운다)
        for i in 0..(MAX_FOLDED_PER_VM - MAX_KEYS_PER_VM - 1) {
            a.record(
                &obs(
                    vm,
                    &format!("172.16.{}.1", i % 250),
                    80 + (i / 250) as u16,
                    4,
                ),
                ext(),
            );
        }
        a.record(&obs(vm, "8.8.8.8", 443, 5), ext());
        a.record(&obs(vm, "9.9.9.9", 443, 6), ext());
        let cells = &a.minutes()[&0];
        let star: Vec<_> = cells.iter().filter(|c| c.key.peer.is_none()).collect();
        assert_eq!(star.len(), 1);
        assert_eq!(
            (star[0].count, star[0].key.port, star[0].folded),
            (2, 443, true)
        );
        // 다른 VM은 상한이 따로다.
        a.record(&obs(Uuid::from_u128(2), "8.8.8.8", 443, 7), ext());
        assert!(
            a.minutes()[&0]
                .iter()
                .any(|c| c.key.vm == Uuid::from_u128(2) && !c.folded)
        );
    }

    /// 60분보다 오래된 칸은 지우고, 오래된 기록은 버린다. 전체 열쇠 상한은 새 열쇠를 버린다.
    #[test]
    fn old_minutes_are_pruned_and_the_total_is_capped() {
        let vm = Uuid::from_u128(1);
        let mut a = Aggregator::default();
        a.record(&obs(vm, "10.0.0.1", 1, 0), ext());
        a.record(&obs(vm, "10.0.0.1", 1, 59 * 60_000), ext());
        assert_eq!(a.minutes().len(), 2);
        a.record(&obs(vm, "10.0.0.1", 1, 60 * 60_000), ext());
        assert_eq!(
            a.minutes().keys().copied().collect::<Vec<_>>(),
            vec![59, 60]
        );
        a.record(&obs(vm, "10.0.0.2", 1, 0), ext());
        assert_eq!(a.keys(), 2);

        let mut a = Aggregator::default();
        let mut n = 0u32;
        'fill: for minute in 0..MINUTES {
            for vm in 0..200u128 {
                for i in 0..MAX_KEYS_PER_VM {
                    if a.keys() == MAX_KEYS {
                        break 'fill;
                    }
                    a.record(
                        &obs(
                            Uuid::from_u128(vm),
                            &format!("10.0.{}.{}", i / 256, i % 256),
                            1,
                            minute * 60_000,
                        ),
                        ext(),
                    );
                    n += 1;
                }
            }
        }
        assert_eq!(n as usize, MAX_KEYS);
        a.record(&obs(Uuid::from_u128(999), "10.0.0.1", 1, 1), ext());
        assert_eq!(a.keys(), MAX_KEYS);
        assert_eq!(a.take_dropped(), 1);
        assert_eq!(a.take_dropped(), 0);
    }

    #[test]
    fn sampled_marks_only_that_nic_and_range() {
        let (x, y) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let mut a = Aggregator::default();
        a.record(&obs(x, "10.0.0.1", 1, 0), ext());
        a.record(&obs(x, "10.0.0.1", 1, 60_000), ext());
        a.record(&obs(x, "10.0.0.1", 1, 120_000), ext());
        a.record(&obs(y, "10.0.0.1", 1, 60_000), ext());
        a.mark_sampled(x, 0, 1, 2);
        let m = a.minutes();
        assert!(!m[&0][0].sampled);
        assert!(m[&1].iter().all(|c| c.sampled == (c.key.vm == x)));
        assert!(m[&2][0].sampled);
    }
}
