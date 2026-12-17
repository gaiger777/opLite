//! 노드 하드웨어의 지금 값 RPC(`ReadHardware`, 계획 82 §7): API가 노드 상세 "하드웨어"에 그 노드의 센서 값(온도·RPM·전압)과
//! SMART 요약·원천 상태를 묻는다. 값은 늘 바뀌어 Raft에 두지 않는다. 답하는 처리는 opld가 [`HardwareSource`]로 넣는다
//! (수집기가 도는 Linux 노드만 — 없으면 `unimplemented`).

use async_trait::async_trait;
use orbivisor_types::hardware::{BmcTest, HardwareLive};
use orbivisor_types::pdu::PduPowerReading;
use serde::{Deserialize, Serialize};

/// 지금 값 읽기(값 없음). 수집기가 캐시한 값을 돌려준다(새로 읽지 않는다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareRequest {}

/// BMC 연결 시험(값 없음 — 그 노드에 저장된 `NodeHardware` 설정으로 한 번 읽는다, 계획 82-5)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BmcTestRequest {}

/// 이 노드 하드웨어의 지금 값을 읽는 처리
#[async_trait]
pub trait HardwareSource: Send + Sync {
    /// 지금 값. 읽지 못하면 오류다(`failed_precondition`).
    async fn live(&self) -> Result<HardwareLive, String>;

    /// 저장된 설정의 BMC를 한 번 읽는다(읽기 작업과 같은 자물쇠). BMC 설정이 없으면 오류다(`failed_precondition`).
    async fn test_bmc(&self) -> Result<BmcTest, String>;

    /// 리더가 읽은 이 노드의 PDU 전력(계획 123 §6)을 전력 캐시에 넣는다. 전력 수집기가 없으면 오류다(`failed_precondition`).
    async fn pdu_power(&self, reading: PduPowerReading) -> Result<(), String> {
        let _ = reading;
        Err("this node does not take PDU power".into())
    }
}
