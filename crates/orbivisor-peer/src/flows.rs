//! 흐름 읽기 RPC(`ReadFlows`, 계획 89-5 §6.5): API 노드가 모든 노드(위트니스 빼고)에 그 노드의 흐름 보관(`flows.redb`)과 분 칸을
//! 묻는다. 각 노드가 자기 칸을 먼저 접어 합치고(답 상한 [`MAX_FLOWS_REPLY_BYTES`] — 넘으면 수가 작은 줄을 빼고 `truncated`), API
//! 노드가 답들을 다시 합친다. 읽기는 둘: 흐름 표([`FlowQuery`])와 보안 그룹 규칙 맞은 수([`HitsQuery`]). 답하는 처리는 opld가
//! [`FlowSource`]로 넣는다(없으면 `unimplemented` — 옛 노드와 같아 API가 그 노드를 `incomplete_nodes`로 보인다).

use orbivisor_types::flow::{FlowAnswer, FlowQuery, HitsAnswer, HitsQuery, Verdict};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 노드 하나의 답 상한(설계 §6.5 — 16 MiB)
pub const MAX_FLOWS_REPLY_BYTES: usize = 16 << 20;

/// 흐름 읽기. 바깥 꼬리표(`{"flows": …}`)로 둔다 — 안쪽 꼬리표(`tag`)는 serde가 값을 한 번 버퍼에 담아 풀면서 정수 열쇠 맵
/// (`HitsAnswer::rules`)을 풀지 못한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadFlowsRequest {
    /// 흐름 표(묶기·거르기 — 노드가 먼저 합침)
    Flows(FlowQuery),
    /// 보안 그룹 규칙 맞은 수
    Hits(HitsQuery),
}

/// 흐름 읽기의 답(바깥 꼬리표 — 위와 같은 까닭)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadFlowsReply {
    Flows(FlowAnswer),
    Hits(HitsAnswer),
}

/// 이 노드의 흐름 보관을 읽는 처리(opld가 넣는다)
pub trait FlowSource: Send + Sync {
    /// 읽기. 파일을 읽으므로 막히는 호출이다(서버·API는 막혀도 되는 실행기에서 부른다). 읽지 못하면 오류 글.
    fn read(&self, req: &ReadFlowsRequest) -> Result<ReadFlowsReply, String>;

    /// 경보 `flow_denied`(계획 89 §9.4): VM이 `since_ms`부터(그 분 칸부터) 기록한 판정 `verdict`의 새 연결 수. 이 노드에
    /// 수집기가 돌지 않으면 없음(값을 모름).
    fn recent(&self, vm: Uuid, verdict: Verdict, since_ms: i64) -> Option<u64>;
}

#[cfg(test)]
mod tests {
    use orbivisor_types::flow::{FlowRow, VerdictCounts};

    use super::*;

    /// 피어 JSON으로 오가도 맞은 수의 정수 열쇠가 남는다.
    #[test]
    fn replies_round_trip() {
        let mut hits = HitsAnswer::default();
        hits.rules.insert(
            3,
            VerdictCounts {
                denied: 2,
                last_ms: Some(9),
                ..VerdictCounts::default()
            },
        );
        for reply in [
            ReadFlowsReply::Hits(hits),
            ReadFlowsReply::Flows(FlowAnswer::default()),
            // 날 비트(u128)는 64비트를 넘어도 남는다(흐름 제안).
            ReadFlowsReply::Flows(FlowAnswer {
                rows: vec![FlowRow {
                    count: 1,
                    days: (1 << 90) | 1,
                    ..FlowRow::default()
                }],
                ..FlowAnswer::default()
            }),
        ] {
            let json = serde_json::to_vec(&reply).unwrap();
            assert_eq!(
                serde_json::from_slice::<ReadFlowsReply>(&json).unwrap(),
                reply
            );
        }
        let req = ReadFlowsRequest::Flows(FlowQuery::default());
        let json = serde_json::to_vec(&req).unwrap();
        assert_eq!(
            serde_json::from_slice::<ReadFlowsRequest>(&json).unwrap(),
            req
        );
    }
}
