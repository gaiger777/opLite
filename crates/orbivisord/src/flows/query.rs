//! 이 노드의 흐름 읽기(계획 89-5 §6.5): 보관([`FlowStore`] — 닫힌 시간·분)과 수집기 메모리의 분 칸(아직 보관에 쓰지 않은 분)을 한
//! 질의로 합친다. 피어 RPC `ReadFlows`와 이 노드의 API가 같은 [`FlowNode`]를 읽고([`FlowSource`]), 수집 에이전트가 1분마다
//! [`FlowNode::flush`]로 닫힌 분을 보관에 더한다.
//!
//! 분 칸은 [`FLUSH_LAG`]분 늦게 쓴다 — 놓친 기록 표시(`sampled`)는 카운터·미터를 읽은 뒤(10초·60초) 지난 분 칸에 붙으므로 그
//! 사이를 기다린다. 쓰기와 읽기는 한 자물쇠로 줄 세워(쓰기 하나 ↔ 읽기 여럿) 같은 분을 보관과 메모리에서 두 번 세지 않는다.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use orbivisor_peer::{FlowSource, MAX_FLOWS_REPLY_BYTES, ReadFlowsReply, ReadFlowsRequest};
use orbivisor_types::flow::{
    FlowAnswer, FlowNic, FlowQuery, FlowRows, HitsAnswer, HitsQuery, MS_PER_HOUR, RuleRef, Verdict,
    hour_of,
};
use uuid::Uuid;

use super::aggregate::{Aggregator, minute_of};
use super::store::{FLOWS_FILE, FlowStore, StoreLimits};

/// 닫힌 분을 보관에 쓰기까지 기다리는 분 수
pub const FLUSH_LAG: i64 = 2;

/// 이 노드의 흐름: 보관과 분 칸
pub struct FlowNode {
    /// 보관(열지 못했으면 없음 — 그때는 분 칸만 답한다)
    store: Option<FlowStore>,
    /// 수집기의 분 칸(수집 에이전트가 같은 것에 쓴다)
    pub aggregator: Arc<Mutex<Aggregator>>,
    /// 이 분까지는 보관에 있다(쓰기·읽기 자물쇠를 겸함)
    flushed: RwLock<Option<i64>>,
    /// 수집기가 돈다(아니면 경보 셈은 값을 모름)
    collecting: AtomicBool,
}

impl FlowNode {
    /// `{data_dir}/flows.redb`를 연다. 열지 못하면 경고하고 보관 없이(분 칸만).
    pub fn open(data_dir: &Path, limits: StoreLimits) -> Self {
        let path = data_dir.join(FLOWS_FILE);
        let store = match FlowStore::open(&path, limits) {
            Ok(s) => Some(s),
            Err(e) => {
                tracing::warn!(error = format!("{e:#}"), path = %path.display(), "cannot open the flow store; flows are kept in memory for 60 minutes only");
                None
            }
        };
        Self::with_store(store)
    }

    pub fn with_store(store: Option<FlowStore>) -> Self {
        Self {
            store,
            aggregator: Arc::default(),
            flushed: RwLock::new(None),
            collecting: AtomicBool::new(false),
        }
    }

    /// 수집기가 돌기 시작했다(경보 셈이 값을 낸다).
    pub fn set_collecting(&self, on: bool) {
        self.collecting.store(on, Ordering::Relaxed);
    }

    /// 닫힌 분(지금 분 − [`FLUSH_LAG`]까지, `all`이면 지금 분까지 — 멈출 때)을 보관에 더하고 파일 상한을 지킨다.
    pub fn flush(&self, now_ms: i64, all: bool) -> anyhow::Result<()> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        let through = minute_of(now_ms) - if all { 0 } else { FLUSH_LAG };
        let mut flushed = self.flushed.write().unwrap();
        let from = flushed.map_or(i64::MIN, |m| m + 1);
        if through < from {
            return Ok(());
        }
        let mut cells = Vec::new();
        self.aggregator
            .lock()
            .unwrap()
            .each_in(from, through, |c| cells.push(c.clone()));
        store.add(&cells)?;
        *flushed = Some(through);
        drop(flushed);
        store.enforce_cap()?;
        Ok(())
    }

    /// 보존 정리(하루 한 번): `live`는 지금 있는 VM(주면 지운 VM의 줄도 지운다).
    pub fn prune(&self, now_ms: i64, live: Option<&HashSet<Uuid>>) -> anyhow::Result<()> {
        if let Some(store) = &self.store
            && let Some(r) = store.prune(now_ms, live, false)?
            && r.expired + r.deleted_vms > 0
        {
            tracing::info!(
                expired = r.expired,
                deleted_vms = r.deleted_vms,
                "pruned the flow store"
            );
        }
        Ok(())
    }

    /// 흐름 질의: 보관의 시간 칸 + 아직 쓰지 않은 분 칸(`live`면 분 칸만, 분 단위).
    pub fn flows(&self, q: &FlowQuery) -> anyhow::Result<FlowAnswer> {
        let mut rows = FlowRows::default();
        let mut truncated_before_ms = None;
        let (from_minute, to_minute) = if q.live {
            (minute_of(q.from_ms), minute_of(q.to_ms))
        } else {
            // 시간 칸 단위로 자른다.
            let from = i64::from(hour_of(q.from_ms)) * MS_PER_HOUR;
            let to = (i64::from(hour_of(q.to_ms)) + 1) * MS_PER_HOUR - 1;
            (minute_of(from), minute_of(to))
        };
        let flushed = self.flushed.read().unwrap();
        let memory_from = if q.live {
            from_minute
        } else {
            if let Some(store) = &self.store {
                truncated_before_ms = store.read(q, &mut rows)?;
            }
            flushed.map_or(from_minute, |m| from_minute.max(m + 1))
        };
        let vms: HashSet<Uuid> = q.vms.iter().copied().collect();
        self.aggregator
            .lock()
            .unwrap()
            .each_in(memory_from, to_minute, |c| {
                if (vms.is_empty() || vms.contains(&c.key.vm)) && q.filter.admits(&c.key) {
                    rows.add(q.row(c));
                }
            });
        drop(flushed);
        let mut bytes = 0usize;
        let (rows, truncated) = rows.finish(|row| {
            bytes += serde_json::to_vec(row).map_or(0, |v| v.len() + 1);
            bytes <= MAX_FLOWS_REPLY_BYTES
        });
        Ok(FlowAnswer {
            rows,
            truncated,
            truncated_before_ms,
        })
    }
}

impl FlowNode {
    /// 규칙 맞은 수: 보관의 시간 칸 + 아직 쓰지 않은 분 칸
    pub fn hits(&self, q: &HitsQuery) -> anyhow::Result<HitsAnswer> {
        let flushed = self.flushed.read().unwrap();
        let mut out = match &self.store {
            Some(store) => store.hits(q)?,
            None => HitsAnswer::default(),
        };
        let from = minute_of(i64::from(hour_of(q.from_ms)) * MS_PER_HOUR);
        let to = minute_of((i64::from(hour_of(q.to_ms)) + 1) * MS_PER_HOUR - 1);
        let from = flushed.map_or(from, |m| from.max(m + 1));
        self.aggregator
            .lock()
            .unwrap()
            .each_in(from, to, |c| match &c.key.rule {
                RuleRef::Group { group, index } if *group == q.group => {
                    out.rules
                        .entry(*index)
                        .or_default()
                        .add(c.key.verdict, c.count, c.last_ms);
                }
                RuleRef::DefaultIn
                    if q.nics.contains(&FlowNic {
                        vm: c.key.vm,
                        nic: c.key.nic,
                    }) =>
                {
                    out.default_in.add(c.key.verdict, c.count, c.last_ms);
                }
                _ => {}
            });
        Ok(out)
    }
}

impl FlowSource for FlowNode {
    fn read(&self, req: &ReadFlowsRequest) -> Result<ReadFlowsReply, String> {
        let reply = match req {
            ReadFlowsRequest::Flows(q) => self.flows(q).map(ReadFlowsReply::Flows),
            ReadFlowsRequest::Hits(q) => self.hits(q).map(ReadFlowsReply::Hits),
        };
        reply.map_err(|e| format!("{e:#}"))
    }

    fn recent(&self, vm: Uuid, verdict: Verdict, since_ms: i64) -> Option<u64> {
        if !self.collecting.load(Ordering::Relaxed) {
            return None;
        }
        let mut n = 0;
        self.aggregator
            .lock()
            .unwrap()
            .each_in(minute_of(since_ms), i64::MAX, |c| {
                if c.key.vm == vm && c.key.verdict == verdict {
                    n += c.count;
                }
            });
        Some(n)
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::flow::{
        FlowDir, FlowFilter, FlowGroupBy, LogTag, PeerKind, PeerRef, VerdictCounts, group_prefix,
    };
    use orbivisor_types::flow_watch::NicRef;

    use super::super::Observation;
    use super::*;

    const T: i64 = 492_000 * MS_PER_HOUR;

    fn record(node: &FlowNode, vm: u128, verdict: Verdict, rule: RuleRef, at_ms: i64) {
        let obs = Observation {
            nic: NicRef {
                vm: Uuid::from_u128(vm),
                index: 0,
            },
            dir: FlowDir::In,
            peer: "10.0.0.9".parse().unwrap(),
            peer_mac: None,
            proto: 6,
            sport: 40000,
            port: 22,
            tag: LogTag { verdict, rule },
            at_ms,
        };
        let peer = PeerRef {
            kind: PeerKind::External,
            id: None,
            nic: None,
        };
        node.aggregator.lock().unwrap().record(&obs, peer);
    }

    fn flows(node: &FlowNode, live: bool, from_ms: i64, to_ms: i64) -> Vec<u64> {
        node.flows(&FlowQuery {
            vms: vec![],
            from_ms,
            to_ms,
            live,
            group_by: FlowGroupBy::Port,
            filter: FlowFilter::default(),
            days: false,
        })
        .unwrap()
        .rows
        .iter()
        .map(|r| r.count)
        .collect()
    }

    fn node() -> FlowNode {
        FlowNode::with_store(Some(
            FlowStore::open_in_memory(StoreLimits::default()).unwrap(),
        ))
    }

    /// 닫힌 분은 늦게(2분) 보관에 쓰고, 질의는 보관 + 아직 쓰지 않은 분을 한 번씩만 센다.
    #[test]
    fn flushed_and_unflushed_minutes_are_counted_once() {
        let n = node();
        for m in 0..5 {
            record(
                &n,
                1,
                Verdict::Allow,
                RuleRef::DefaultOut,
                T + m * 60_000 + 5,
            );
        }
        assert_eq!(flows(&n, false, T, T), vec![5]);
        // 지금이 4분: 2분까지 쓴다.
        n.flush(T + 4 * 60_000, false).unwrap();
        assert_eq!(*n.flushed.read().unwrap(), Some(minute_of(T) + 2));
        assert_eq!(flows(&n, false, T, T), vec![5]);
        // 다시 불러도 같은 분을 두 번 쓰지 않는다.
        n.flush(T + 4 * 60_000, false).unwrap();
        assert_eq!(flows(&n, false, T, T), vec![5]);
        // 멈출 때는 열린 분까지
        n.flush(T + 4 * 60_000 + 1, true).unwrap();
        assert_eq!(flows(&n, false, T, T), vec![5]);
        // 분 칸이 비어도(다시 시작) 보관에 남는다.
        let store = n.store;
        let n = FlowNode::with_store(store);
        assert_eq!(flows(&n, false, T, T + 1), vec![5]);
        // "지금"은 분 칸만
        assert_eq!(flows(&n, true, T, T + 10 * 60_000), Vec::<u64>::new());
    }

    /// "지금"(live)은 물은 분만, 경보 셈은 수집기가 돌 때만 그 VM·판정을 분 칸에서 센다.
    #[test]
    fn live_and_recent_read_the_minutes() {
        let n = node();
        record(&n, 1, Verdict::Deny, RuleRef::DefaultIn, T + 5);
        record(&n, 1, Verdict::Deny, RuleRef::DefaultIn, T + 2 * 60_000);
        record(
            &n,
            1,
            Verdict::WouldDeny,
            RuleRef::DefaultIn,
            T + 2 * 60_000,
        );
        record(&n, 2, Verdict::Deny, RuleRef::DefaultIn, T + 2 * 60_000);
        assert_eq!(flows(&n, true, T + 60_000, T + 3 * 60_000), vec![1, 1, 1]);
        let vm = Uuid::from_u128(1);
        assert_eq!(n.recent(vm, Verdict::Deny, T), None);
        n.set_collecting(true);
        assert_eq!(n.recent(vm, Verdict::Deny, T), Some(2));
        assert_eq!(n.recent(vm, Verdict::Deny, T + 60_000), Some(1));
        assert_eq!(n.recent(vm, Verdict::WouldDeny, T), Some(1));
        assert_eq!(n.recent(Uuid::from_u128(3), Verdict::Deny, T), Some(0));
    }

    /// 맞은 수는 보관과 아직 쓰지 않은 분을 합친다. 보관이 없는 노드는 분 칸만.
    #[test]
    fn hits_merge_the_store_and_the_minutes() {
        let g: Uuid = "3f2a9c01-b2d4-4e5f-8a9b-0c1d2e3f4a5b".parse().unwrap();
        for n in [node(), FlowNode::with_store(None)] {
            record(&n, 1, Verdict::Allow, RuleRef::group(g, 1), T + 5);
            record(&n, 1, Verdict::Deny, RuleRef::DefaultIn, T + 6);
            n.flush(T + 10 * 60_000, false).unwrap();
            record(&n, 1, Verdict::Allow, RuleRef::group(g, 1), T + 10 * 60_000);
            let q = HitsQuery {
                group: group_prefix(g),
                nics: vec![FlowNic {
                    vm: Uuid::from_u128(1),
                    nic: 0,
                }],
                from_ms: T,
                to_ms: T,
            };
            let ReadFlowsReply::Hits(h) = n.read(&ReadFlowsRequest::Hits(q.clone())).unwrap()
            else {
                panic!("not hits");
            };
            assert_eq!(h.rules[&1].allowed, 2);
            assert_eq!(h.rules[&1].last_ms, Some(T + 10 * 60_000));
            assert_eq!(h.default_in.denied, 1);
            // 그룹을 건 NIC가 아니면 기본 막기는 세지 않는다.
            let other = HitsQuery { nics: vec![], ..q };
            let h = n.hits(&other).unwrap();
            assert_eq!(h.default_in, VerdictCounts::default());
        }
    }
}
