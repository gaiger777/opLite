//! 가짜 노드 흐름 보관(계획 89-5): 노드의 `flows.redb`·분 칸 대신 기록 목록을 들고 피어 RPC `ReadFlows`와 같은 답(노드가 먼저 접어
//! 합친 줄, 규칙 맞은 수)을 낸다. API 시험과 두 노드 시험이 노드마다 하나씩 쓴다.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use orbivisor_peer::{FlowSource, ReadFlowsReply, ReadFlowsRequest};
use orbivisor_types::flow::{
    FlowAnswer, FlowRecord, FlowRows, HitsAnswer, RuleRef, Verdict, hour_of,
};
use uuid::Uuid;

#[derive(Default)]
pub struct FakeFlows {
    /// 이 노드가 기록한 칸(시간 칸·분 칸 구별 없이)
    pub records: Mutex<Vec<FlowRecord>>,
    /// 참이면 읽기가 실패한다(답하지 못하는 노드)
    pub fail: AtomicBool,
    /// 경보 셈: (VM, 판정) → 수. 없으면 수집기가 돌지 않는 노드(값을 모름)
    pub recent: Mutex<Option<HashMap<(Uuid, Verdict), u64>>>,
    /// 받은 읽기 수
    pub reads: Mutex<usize>,
}

impl FakeFlows {
    pub fn push(&self, r: FlowRecord) {
        self.records.lock().unwrap().push(r);
    }
}

impl FlowSource for FakeFlows {
    fn read(&self, req: &ReadFlowsRequest) -> Result<ReadFlowsReply, String> {
        *self.reads.lock().unwrap() += 1;
        if self.fail.load(Ordering::SeqCst) {
            return Err("disk on fire".into());
        }
        let records = self.records.lock().unwrap().clone();
        Ok(match req {
            ReadFlowsRequest::Flows(q) => {
                let mut rows = FlowRows::default();
                let (h0, h1) = (hour_of(q.from_ms), hour_of(q.to_ms));
                for r in &records {
                    let h = hour_of(r.first_ms);
                    if (q.vms.is_empty() || q.vms.contains(&r.key.vm))
                        && q.filter.admits(&r.key)
                        && (h0..=h1).contains(&h)
                    {
                        rows.add(q.group_by.row(r));
                    }
                }
                ReadFlowsReply::Flows(FlowAnswer {
                    rows: rows.finish(|_| true).0,
                    truncated: false,
                    truncated_before_ms: None,
                })
            }
            ReadFlowsRequest::Hits(q) => {
                let mut out = HitsAnswer::default();
                let (h0, h1) = (hour_of(q.from_ms), hour_of(q.to_ms));
                for r in records
                    .iter()
                    .filter(|r| (h0..=h1).contains(&hour_of(r.first_ms)))
                {
                    match &r.key.rule {
                        RuleRef::Group { group, index } if *group == q.group => {
                            out.rules.entry(*index).or_default().add(
                                r.key.verdict,
                                r.count,
                                r.last_ms,
                            );
                        }
                        RuleRef::DefaultIn
                            if q.nics
                                .iter()
                                .any(|n| n.vm == r.key.vm && n.nic == r.key.nic) =>
                        {
                            out.default_in.add(r.key.verdict, r.count, r.last_ms);
                        }
                        _ => {}
                    }
                }
                ReadFlowsReply::Hits(out)
            }
        })
    }

    fn recent(&self, vm: Uuid, verdict: Verdict, _since_ms: i64) -> Option<u64> {
        self.recent
            .lock()
            .unwrap()
            .as_ref()
            .map(|m| m.get(&(vm, verdict)).copied().unwrap_or(0))
    }
}
