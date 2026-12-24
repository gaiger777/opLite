//! 업데이트 묶음 패키지의 노드 사이 RPC(계획 152): 노드가 자기에게 맞는 패키지 하나를 그것을 가진 노드에서 가져온다(서버 흐름
//! `UpdateBundleFile`, 메시지는 [`FileRestoreChunk`](crate::file_restore::FileRestoreChunk)). 주는 노드는 자기 Raft의 묶음 목록에
//! 있는 이름만 준다. 받는 노드는 주는 노드를 믿지 않고 서명한 목록의 크기·해시로 확인한다. 처리는 orbivisor-api가
//! [`UpdateBundleSource`]로 넣는다.

use async_trait::async_trait;
use bytes::{BufMut, Bytes};
use serde::{Deserialize, Serialize};
use tonic::Status;
use tonic::codec::EncodeBuf;
use uuid::Uuid;

use crate::codec::Binary;
use crate::file_restore::{DownloadHead, DownloadStream, FileRestoreFault};

/// `UpdateBundleFile` 요청
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateBundleFileRequest {
    pub bundle: Uuid,
    /// 묶음 목록에 있는 패키지 파일 이름
    pub file: String,
}

/// 요청은 JSON을 이진 메시지에 담는다(상태 백업 흐름과 같은 코덱).
impl Binary for UpdateBundleFileRequest {
    fn encode(self, dst: &mut EncodeBuf<'_>) {
        dst.put_slice(&serde_json::to_vec(&self).unwrap_or_default());
    }

    fn decode(src: Bytes) -> Result<Self, Status> {
        serde_json::from_slice(&src)
            .map_err(|e| Status::invalid_argument(format!("bad update bundle request: {e}")))
    }
}

/// 이 노드가 가진 묶음 패키지(orbivisor-api)
#[async_trait]
pub trait UpdateBundleSource: Send + Sync {
    async fn file(
        &self,
        req: UpdateBundleFileRequest,
    ) -> Result<(DownloadHead, DownloadStream), FileRestoreFault>;
}

/// 그 노드에 닿지 못했다(503 `node_unreachable`)
pub fn package_unreachable(why: &str) -> FileRestoreFault {
    FileRestoreFault::new(
        503,
        "node_unreachable",
        format!("the node holding the update package did not answer: {why}"),
    )
}
