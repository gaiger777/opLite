//! 다른 노드에 꽂힌 USB 장치를 VM의 노드로 잇는 RPC(계획 187 §2). `UsbOpen`은 바이트 흐름(콘솔·클러스터 사이 통로와 같은 꼴)이고
//! `UsbSwitch`는 마이그레이션 전환 때의 멈춤·풀기다. 받는 노드는 요청에 적힌 것이 아니라 상대 인증서의 노드와 자기가 읽은 VM 기록으로
//! 받을지 정한다.

use std::io;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bytes::Bytes;
use orbivisor_driver::usb_relay::unread;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use uuid::Uuid;

/// `UsbOpen`의 요청이 든 메타데이터(JSON)
pub const USB_OPEN_METADATA: &str = "orbivisor-usb";

/// 장치를 연다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbOpen {
    pub vm: Uuid,
    /// `VmSpec.usb`의 순번
    pub slot: u8,
    /// 마이그레이션의 대상이다: 지금 연결이 닫힐 때까지 기다린다.
    #[serde(default)]
    pub next: bool,
}

/// 전환 때 VM의 노드가 장치 노드에 시키는 일
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbSwitch {
    pub vm: Uuid,
    pub slot: u8,
    pub step: UsbStep,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsbStep {
    /// 장치 → VM을 멈춘다.
    Hold,
    /// 멈춘 QEMU가 읽지 않은 것을 돌려준다. 대상이 그것부터 받는다.
    Handover(Vec<u8>),
    /// 다시 흘린다.
    Release,
}

/// `UsbSwitch`의 답: 지금 연결에 장치 노드가 넘긴 바이트. VM의 노드는 QEMU의 소켓에 이만큼 넣었는지 본다([`UsbLink::given`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbSwitched {
    pub sent: u64,
}

/// 이 노드에 꽂힌 장치를 여는 처리. `node`는 상대 인증서로 확인한 노드다.
#[async_trait::async_trait]
pub trait UsbDesk: Send + Sync {
    async fn open(&self, node: Uuid, req: &UsbOpen) -> Result<UnixStream, String>;
    async fn switch(&self, node: Uuid, req: &UsbSwitch) -> Result<u64, String>;
}

/// VM의 노드에서 본 연결 하나: 장치 노드의 흐름을 QEMU의 소켓에 잇는다. 버리면 끊는다.
pub struct UsbLink {
    /// QEMU의 소켓에 넣은 바이트
    given: Arc<AtomicU64>,
    /// QEMU 쪽 소켓(읽지 않은 양을 보는 데만 쓴다)
    socket: OwnedFd,
    task: tokio::task::JoinHandle<()>,
}

impl UsbLink {
    pub(crate) fn new(
        inbound: tonic::Streaming<Bytes>,
        qemu: UnixStream,
        send: mpsc::Sender<Bytes>,
    ) -> io::Result<Self> {
        use std::os::fd::AsFd;
        let given = Arc::new(AtomicU64::new(0));
        Ok(Self {
            socket: qemu.as_fd().try_clone_to_owned()?,
            task: tokio::spawn(carry(inbound, qemu, send, given.clone())),
            given,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.task.is_finished()
    }

    /// QEMU의 소켓에 넣은 바이트
    pub fn given(&self) -> u64 {
        self.given.load(Ordering::Acquire)
    }

    /// QEMU가 넣은 것을 다 읽었는지
    pub fn all_read(&self) -> bool {
        unread(&self.socket).is_ok_and(|n| n == 0)
    }
}

impl Drop for UsbLink {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// 두 방향을 잇는다. 장치 쪽이 끝나면 QEMU 쪽도 닫는다(QEMU는 장치가 빠진 것으로 본다). QEMU가 닫으면 보내는 흐름만 끝내고 장치
/// 쪽이 끝나기를 기다린다: 여기서 응답 흐름을 버리면 RPC가 취소돼 QEMU가 마지막에 보낸 것이 사라진다.
async fn carry(
    mut inbound: tonic::Streaming<Bytes>,
    qemu: UnixStream,
    send: mpsc::Sender<Bytes>,
    given: Arc<AtomicU64>,
) {
    let (mut read, mut write) = qemu.into_split();
    let to_qemu = async {
        let mut open = true;
        while let Ok(Some(data)) = inbound.message().await {
            open = open && write.write_all(&data).await.is_ok();
            if open {
                given.fetch_add(data.len() as u64, Ordering::Release);
            }
        }
    };
    let from_qemu = async move {
        let mut buf = vec![0u8; 64 * 1024];
        while let Ok(n @ 1..) = read.read(&mut buf).await {
            if send.send(Bytes::copy_from_slice(&buf[..n])).await.is_err() {
                break;
            }
        }
        drop(send);
        std::future::pending().await
    };
    tokio::select! {
        () = to_qemu => {}
        () = from_qemu => {}
    }
}
