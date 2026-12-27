//! 앞 판 확인(계획 179): 저장소의 기록을 이 판의 자료형으로 풀었다가 다시 적는다.

use orbivisor_types::state_check::rewrite;
use serde_json::{Result, Value};

/// Raft 로그 한 줄
pub fn log_entry(entry: &Value) -> Result<Value> {
    rewrite::<openraft::Entry<crate::types::TypeConfig>>(entry)
}

/// 스냅샷에 실린 설정 이력 한 줄
pub fn history_row(row: &Value) -> Result<Value> {
    rewrite::<crate::history::SnapshotRow>(row)
}
