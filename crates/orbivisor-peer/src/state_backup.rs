//! 상태 백업 파일 목록·내려받기의 노드 사이 RPC(계획 143-2 고침): 상태 백업 저장소가 한 노드의 로컬(공유가 아닌) 백업 풀에
//! 있으면 API 노드가 그 노드에 묻는다 — 목록은 JSON 한 번(`StateBackupFiles`), 내려받기는 서버 흐름(`StateBackupDownload`,
//! VM 내보내기와 같은 [`FileRestoreChunk`](crate::file_restore::FileRestoreChunk) 흐름)이다. 받는 노드는 저장소·접두사를
//! 요청에서 받지 않고 자기 Raft의 상태 백업 설정과 이 클러스터 id로 정한다 — 요청이 고를 수 있는 것은 파일 이름 하나이고, 그
//! 이름은 [`valid_file_name`] 꼴만 받는다(경로 넘김 막기). 권한·감사는 API 노드가 본다. 처리는 orbivisor-api가
//! [`StateBackupSource`]로 넣는다.

use async_trait::async_trait;
use bytes::{BufMut, Bytes};
use orbivisor_types::state_backup::{StateBackupFile, valid_file_name};
use serde::{Deserialize, Serialize};
use tonic::Status;
use tonic::codec::EncodeBuf;

use crate::codec::Binary;
use crate::file_restore::{DownloadHead, DownloadStream, FileRestoreFault};

/// `StateBackupFiles`의 답: 파일 목록 또는 API 오류 그대로(상태 코드·코드·문구)
pub type StateBackupFilesReply = Result<Vec<StateBackupFile>, FileRestoreFault>;

/// `StateBackupDownload` 요청: 이 클러스터 상태 백업 접두사 안의 파일 이름 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateBackupDownloadRequest {
    /// `YYYYMMDDTHHMMSSZ.osb`(또는 `…-N.osb`)
    pub name: String,
}

/// 요청은 JSON을 이진 메시지에 담는다(VM 내보내기 흐름과 같은 코덱). 이름이 상태 백업 파일 꼴이 아니면 받지 않는다.
impl Binary for StateBackupDownloadRequest {
    fn encode(self, dst: &mut EncodeBuf<'_>) {
        dst.put_slice(&serde_json::to_vec(&self).unwrap_or_default());
    }

    fn decode(src: Bytes) -> Result<Self, Status> {
        let req: Self = serde_json::from_slice(&src).map_err(|e| {
            Status::invalid_argument(format!("bad state backup download request: {e}"))
        })?;
        if !valid_file_name(&req.name) {
            return Err(Status::invalid_argument(format!(
                "{:?} is not a state backup file name",
                req.name
            )));
        }
        Ok(req)
    }
}

/// 이 노드에서 읽는 상태 백업 저장소(orbivisor-api)
#[async_trait]
pub trait StateBackupSource: Send + Sync {
    /// 이 클러스터의 상태 백업 파일 목록(새것부터)
    async fn files(&self) -> StateBackupFilesReply;

    /// 파일 하나를 내려받기 시작한다: 머리와 조각 흐름. 시작 전 거절은 API 오류 그대로다.
    async fn download(
        &self,
        req: StateBackupDownloadRequest,
    ) -> Result<(DownloadHead, DownloadStream), FileRestoreFault>;
}

/// 그 노드가 이 RPC를 모른다(409 `cluster_upgrading`)
pub fn state_backup_unsupported() -> FileRestoreFault {
    FileRestoreFault::new(
        409,
        "cluster_upgrading",
        "the node holding the state backup store does not serve state backup files yet; upgrade it first",
    )
}

/// 그 노드에 닿지 못했다(503 `node_unreachable`)
pub fn state_backup_unreachable(why: impl std::fmt::Display) -> FileRestoreFault {
    FileRestoreFault::new(
        503,
        "node_unreachable",
        format!("the node holding the state backup store did not answer: {why}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_json_with_a_state_backup_name() {
        let req = StateBackupDownloadRequest {
            name: "20261223T023000Z.osb".into(),
        };
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v, serde_json::json!({ "name": "20261223T023000Z.osb" }));
        let text = serde_json::to_vec(&req).unwrap();
        assert_eq!(
            StateBackupDownloadRequest::decode(Bytes::from(text)).unwrap(),
            req
        );
        assert!(StateBackupDownloadRequest::decode(Bytes::from_static(b"{")).is_err());
    }

    #[test]
    fn other_names_are_refused() {
        for name in [
            "",
            "../20261223T023000Z.osb",
            "state/x/20261223T023000Z.osb",
            "/etc/passwd",
            "20261223T023000Z.osb/../../x",
            "20261223T023000Z.txt",
            "store.json",
        ] {
            let text = serde_json::to_vec(&serde_json::json!({ "name": name })).unwrap();
            let e = StateBackupDownloadRequest::decode(Bytes::from(text)).unwrap_err();
            assert_eq!(e.code(), tonic::Code::InvalidArgument, "{name}");
        }
    }

    #[test]
    fn faults_keep_api_codes() {
        let f = state_backup_unsupported();
        assert_eq!((f.status, f.code.as_str()), (409, "cluster_upgrading"));
        let f = state_backup_unreachable("timed out");
        assert_eq!((f.status, f.code.as_str()), (503, "node_unreachable"));
        assert!(f.message.ends_with("timed out"), "{}", f.message);
    }
}
