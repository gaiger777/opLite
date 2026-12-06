//! fleet 읽기 RPC(`ReadFleet`, 계획 90-2 — 설계 §5.4): 허브의 API 노드가 리더가 아니면 리더 메모리의 fleet 캐시(원격 클러스터들의
//! 요약·인벤토리)를 묻는다. 거르기·찾기는 리더에서 하고 답은 원격 클러스터 몫만 싣는다(허브 자신은 API 노드가 로컬로 셈한다). 답하는
//! 처리는 opld가 [`FleetSource`]로 넣는다(없으면 `unimplemented` — 옛 노드와 같다).

use orbivisor_types::fleet::{
    FleetCluster, FleetClusterPage, FleetSearchParams, FleetSearchResult,
};
use serde::{Deserialize, Serialize};

/// 답 상한(설계 §5.4 — 16 MiB). API가 `limit`을 1,000줄로 묶어 보통 답은 이보다 훨씬 작다.
pub const MAX_FLEET_REPLY_BYTES: usize = 16 << 20;

/// fleet 읽기
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadFleetRequest {
    /// 원격 클러스터들(요약·신선함, 이름 순)
    Overview,
    /// 원격 하나와 그 인벤토리 쪽
    Cluster {
        /// 원격 리소스 이름
        remote: String,
        /// 이 종류의 줄만(`vm`·`node`·`network`·`pool`)
        #[serde(default)]
        kind: Option<String>,
        offset: usize,
        limit: usize,
    },
    /// 원격들의 인벤토리에서 찾기(맞음 정도·클러스터·이름 순, `limit`까지 — 합치기는 API 노드가)
    Search(FleetSearchParams),
}

/// fleet 읽기의 답
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadFleetReply {
    Overview(Vec<FleetCluster>),
    /// 그런 원격이 없으면 없음(쪽은 커서 상자에)
    Cluster(Option<Box<FleetClusterPage>>),
    Search(FleetSearchResult),
}

/// 리더의 fleet 캐시를 읽는 처리(opld가 넣는다)
pub trait FleetSource: Send + Sync {
    /// 읽기. 큰 캐시를 훑을 수 있어 막히는 호출로 다룬다. 리더가 아니면 오류 글(`failed_precondition`).
    fn read(&self, req: &ReadFleetRequest) -> Result<ReadFleetReply, String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_and_replies_round_trip() {
        for req in [
            ReadFleetRequest::Overview,
            ReadFleetRequest::Cluster {
                remote: "dr".into(),
                kind: Some("vm".into()),
                offset: 5,
                limit: 10,
            },
            ReadFleetRequest::Search(FleetSearchParams {
                q: "ip:10.0. web".into(),
                limit: Some(3),
                ..FleetSearchParams::default()
            }),
        ] {
            let json = serde_json::to_vec(&req).unwrap();
            assert_eq!(
                serde_json::from_slice::<ReadFleetRequest>(&json).unwrap(),
                req
            );
        }
        let reply = ReadFleetReply::Search(FleetSearchResult {
            items: vec![],
            incomplete: vec![],
            truncated: true,
        });
        let json = serde_json::to_vec(&reply).unwrap();
        assert_eq!(
            serde_json::from_slice::<ReadFleetReply>(&json).unwrap(),
            reply
        );
    }
}
