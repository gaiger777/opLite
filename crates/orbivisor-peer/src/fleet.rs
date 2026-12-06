//! fleet 읽기 RPC(`ReadFleet`, 계획 90-2 — 설계 §5.4): 허브의 API 노드가 리더가 아니면 리더 메모리의 fleet 캐시(원격 클러스터들의
//! 요약·인벤토리)를 묻는다. 거르기·찾기는 리더에서 하고 답은 원격 클러스터 몫만 싣는다(허브 자신은 API 노드가 로컬로 셈한다). 답하는
//! 처리는 opld가 [`FleetSource`]로 넣는다(없으면 `unimplemented` — 옛 노드와 같다).
//!
//! 통로 RPC(`FleetTunnel`, 계획 90-6 — 설계 §8.2): 다른 클러스터에서 온 통로 연결을 받은 API 노드가 대상 노드가 아니면 대상
//! 노드에 바이트 흐름으로 넘긴다. 대상 노드는 [`FleetTunnelSource`]로 받는 유닉스 소켓에 잇는다.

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

/// `FleetTunnel` 흐름의 요청(VM·채널·표)을 JSON으로 싣는 메타데이터 키(계획 90-6)
pub const FLEET_TUNNEL_METADATA: &str = "opl-fleet-tunnel";

/// 통로 연결 하나를 대상 노드에 여는 요청(계획 90-6 — 설계 §8.2). 받은 API 노드가 토큰·표·예약 기록을 확인한 뒤
/// 대상 노드에 넘기고, 대상 노드도 표와 기록을 다시 본다(노드 사이는 mTLS지만 다른 노드의 확인을 믿지 않는다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetTunnelRequest {
    pub vm: uuid::Uuid,
    pub channel: String,
    pub ticket: String,
}

/// 대상 노드가 통로 연결을 거절한 까닭
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TunnelRefusal {
    /// 표가 그 VM·채널의 것이 아니거나 지났다
    #[error("{0}")]
    Forbidden(String),
    /// 예약이 없거나 되돌리는 중이거나 이미 확정됐다
    #[error("{0}")]
    Gone(String),
    /// 그 예약의 통로 연결이 상한에 닿았다
    #[error("{0}")]
    Busy(String),
    /// 대상 노드에 닿지 못했거나 그 채널을 듣는 소켓이 없다
    #[error("{0}")]
    Unavailable(String),
}

impl TunnelRefusal {
    pub(crate) fn into_status(self) -> tonic::Status {
        match self {
            Self::Forbidden(m) => tonic::Status::permission_denied(m),
            Self::Gone(m) => tonic::Status::failed_precondition(m),
            Self::Busy(m) => tonic::Status::resource_exhausted(m),
            Self::Unavailable(m) => tonic::Status::unavailable(m),
        }
    }

    pub(crate) fn from_status(s: &tonic::Status) -> Self {
        let m = s.message().to_string();
        match s.code() {
            tonic::Code::PermissionDenied => Self::Forbidden(m),
            tonic::Code::FailedPrecondition => Self::Gone(m),
            tonic::Code::ResourceExhausted => Self::Busy(m),
            tonic::Code::Unimplemented => Self::Unavailable(
                "the target node does not serve fleet tunnels (upgrade it)".into(),
            ),
            _ => Self::Unavailable(m),
        }
    }
}

/// 대상 노드에서 연 통로 끝: 받는 쪽 유닉스 소켓과, 연결이 끝날 때까지 쥐는 자리(채널 상한 셈)
pub struct TunnelEnd {
    pub stream: tokio::net::UnixStream,
    pub slot: Box<dyn std::any::Any + Send + Sync>,
}

/// 대상 노드에서 통로 연결을 여는 처리(opld가 넣는다 — API의 `FleetTunnels`). 없으면 `unimplemented`.
#[async_trait::async_trait]
pub trait FleetTunnelSource: Send + Sync {
    /// 표·예약 기록을 확인하고 이 노드의 받는 소켓에 잇는다.
    async fn open(&self, req: &FleetTunnelRequest) -> Result<TunnelEnd, TunnelRefusal>;
}

/// gRPC 바이트 흐름과 바이트 연결(`io`)을 반쯤 닫힘까지 잇는다: `io`가 EOF면 보내는 흐름을 끝내고(`send`를 버림),
/// 받는 흐름이 끝나면 `io`의 쓰기를 닫는다. 두 방향이 모두 끝나거나 어느 쪽이든 오류면 끝난다(오류면 `io`를 버려
/// 양쪽이 닫힌다).
pub(crate) async fn bridge_stream<T, IO>(
    mut inbound: tonic::Streaming<bytes::Bytes>,
    io: IO,
    send: tokio::sync::mpsc::Sender<T>,
    wrap: fn(bytes::Bytes) -> T,
) where
    IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut read, mut write) = tokio::io::split(io);
    let outbound = async move {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = read.read(&mut buf).await?;
            if n == 0 {
                return Ok::<_, std::io::Error>(());
            }
            if send
                .send(wrap(bytes::Bytes::copy_from_slice(&buf[..n])))
                .await
                .is_err()
            {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
        }
    };
    let incoming = async move {
        loop {
            match inbound.message().await {
                Ok(Some(data)) => write.write_all(&data).await?,
                Ok(None) => {
                    write.shutdown().await?;
                    return Ok::<_, std::io::Error>(());
                }
                Err(s) => return Err(std::io::Error::other(s.message().to_string())),
            }
        }
    };
    let _ = tokio::try_join!(outbound, incoming);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunnel_refusals_survive_the_status_round_trip() {
        for r in [
            TunnelRefusal::Forbidden("f".into()),
            TunnelRefusal::Gone("g".into()),
            TunnelRefusal::Busy("b".into()),
            TunnelRefusal::Unavailable("u".into()),
        ] {
            assert_eq!(TunnelRefusal::from_status(&r.clone().into_status()), r);
        }
        let req = FleetTunnelRequest {
            vm: uuid::Uuid::nil(),
            channel: "nbd".into(),
            ticket: "v1.1.a.b.c".into(),
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.is_ascii());
        assert_eq!(
            serde_json::from_str::<FleetTunnelRequest>(&json).unwrap(),
            req
        );
    }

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
