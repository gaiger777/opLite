//! 다른 노드로 가는 gRPC 클라이언트: Raft 네트워크, 리더 전달, 생존 확인, 관찰 노드의 Follow, 콘솔,
//! 마이그레이션 받기, UEFI 변수 받기, 감사 로그 읽기, 지표 읽기.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use openraft::error::{
    InstallSnapshotError, NetworkError, RPCError, RaftError, RemoteError, Unreachable,
};
use openraft::network::{RPCOption, RaftNetwork, RaftNetworkFactory};
use openraft::raft::{
    AppendEntriesRequest, AppendEntriesResponse, InstallSnapshotRequest, InstallSnapshotResponse,
    VoteRequest, VoteResponse,
};
use orbivisor_cluster::types::{LeaderRequest, NodeId, OrbNode, TypeConfig};
use orbivisor_cluster::{
    ClusterError, Failure, FollowClient, FollowFrame, Forwarder, LinkBook, LinkSelector, Pick,
};
use orbivisor_types::alert::{AlertsQuery, AlertsReply};
use orbivisor_types::audit::{AuditEntry, AuditQuery};
use orbivisor_types::ca::SignRequest;
use orbivisor_types::ceph::{CephReport, NodeDisk};
use orbivisor_types::fence::FenceMethodStatus;
use orbivisor_types::metrics::{HistoryQuery, HistoryReply, MetricsQuery};
use orbivisor_types::placement::PlacementStatus;
use tokio::runtime::Handle;
use tokio_stream::wrappers::ReceiverStream;
use tonic::metadata::MetadataValue;
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Endpoint, Identity};
use tonic::{Code, Request, Status, Streaming};
use uuid::Uuid;

use crate::ceph::{CephAdminRequest, CephStatusRequest, NodeDisksRequest};
use crate::certs::{CertSyncRequest, IssuedCert};
use crate::fence::FenceStatusRequest;
use crate::file_restore::{
    DownloadHead, DownloadPiece, DownloadStream, FileRestoreCallRequest, FileRestoreChunk,
    FileRestoreDownloadRequest, FileRestoreFault, FileRestoreReply,
};
use crate::firmware::{
    Expect, MAX_TPM_BYTES, PurgeFirmwareRequest, PushFirmwareRequest, TpmStateError,
    TpmStateRequest, UefiVarsError, UefiVarsRequest,
};
use crate::ft::{FtBeat, FtBeats, FtPrepared, FtProgressReply, FtRound};
use crate::guest::{GuestAgentError, GuestAgentReply, GuestAgentRequest};
use crate::hardware::{BmcTestRequest, HardwareRequest};
use crate::metrics::{HistoryError, MetricsReply, PushMetricsHistoryRequest};
use crate::migration::{
    IncomingError, IncomingMigration, MigrateIncomingRequest, MigrateIncomingResponse,
};
use crate::pki::NodeTls;
use crate::placement::{PlacementRequest, ShortfallRequest};
use crate::proto::peer_client::PeerClient;
use crate::replica::{
    ReplicaAbortRequest, ReplicaError, ReplicaFinishRequest, ReplicaPrepareRequest,
    ReplicaPrepareResponse,
};
use crate::state_backup::{StateBackupDownloadRequest, StateBackupFilesReply};
use crate::topology::TopologyRequest;
use crate::update_bundle::UpdateBundleFileRequest;
use crate::usb::{USB_OPEN_METADATA, UsbLink, UsbOpen, UsbSwitch};
use crate::vm_export::ExportDownloadRequest;
use crate::wire::FollowRequest;
use crate::wire_keys::WireKey;
use crate::{
    CONTROL_KEEPALIVE_INTERVAL, CONTROL_KEEPALIVE_TIMEOUT, FIRMWARE_EPOCH_METADATA,
    KEEPALIVE_INTERVAL, KEEPALIVE_TIMEOUT, MAX_MESSAGE_BYTES, TARGET_METADATA, VM_METADATA,
};

/// 연결을 맺기까지 기다리는 최대 시간. 전달자가 쓰기 한 번을 기다리는 시간(`orbivisor_cluster`의 3초)보다 짧아야
/// 답 없는 링크로 보낸 쓰기가 버려지기 전에 연결 실패로 끝나, 같은 시도 안에서 다음 링크로 다시 간다(쓰기는 연결
/// 실패만 센다).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// 리더 요청 하나를 기다리는 최대 시간. 리더가 AddVoter에서 새 노드를 따라잡게 기다리는 시간
/// (`orbivisor_cluster::CATCH_UP_TIMEOUT`, 60초)에 쓰기 시간을 더한 것보다 길어야 한다.
const LEADER_REQUEST_TIMEOUT: Duration = Duration::from_secs(90);

/// 리스 갱신(`RenewLease`·`RenewVip`) 하나를 기다리는 최대 시간. 갱신하는 쪽이 future를 버리는 시간(HA 리스는
/// `fence_after`가 20초 이상일 때 4초)보다 짧으면 끊긴 링크를 이 제한 시간 초과로 보고, 바깥이 더 짧으면(짧은
/// `fence_after`) 버려진 호출을 가드([`Attempt`])가 초과로 센다.
const LEASE_RPC_TIMEOUT: Duration = Duration::from_secs(3);

/// Follow를 열고 응답 헤더를 받기까지 기다리는 최대 시간
const FOLLOW_OPEN_TIMEOUT: Duration = Duration::from_secs(3);

/// 받을 준비(`MigrateIncoming`)를 기다리는 최대 시간. 대상 노드가 VM 상태를 따라잡고(최대 10초),
/// 디스크를 켜고, QEMU를 띄우는 시간이다.
const MIGRATE_INCOMING_TIMEOUT: Duration = Duration::from_secs(120);

/// 받기 확인(`MigrateIncomingWait`)을 기다리는 최대 시간. 대상 노드의 드라이버가 받기를 최대 120초
/// 기다리므로(`incoming_wait`) 그보다 길어야 그 결과를 받는다.
const MIGRATE_INCOMING_WAIT_TIMEOUT: Duration = Duration::from_secs(180);

/// 받기 취소(`MigrateIncomingAbort`)를 기다리는 최대 시간. 받는 QEMU를 강제로 끄고 디스크를 끈다.
const MIGRATE_INCOMING_ABORT_TIMEOUT: Duration = Duration::from_secs(60);

/// 복제 받을 준비(`ReplicaPrepare`)를 기다리는 최대 시간. 대상 노드가 남은 겹층을 합치고 복제본을 만든 뒤
/// 받는 QEMU를 띄운다.
const REPLICA_PREPARE_TIMEOUT: Duration = Duration::from_secs(300);

/// 복제 회차 끝내기(`ReplicaFinish`)를 기다리는 최대 시간. 받는 QEMU가 쓴 것을 내보내고 겹층을 복제본에
/// 합친다(`qemu-img commit`).
const REPLICA_FINISH_TIMEOUT: Duration = Duration::from_secs(600);

/// 복제 회차 버리기(`ReplicaAbort`)를 기다리는 최대 시간. 받는 QEMU를 강제로 끄고 겹층을 지운다.
const REPLICA_ABORT_TIMEOUT: Duration = Duration::from_secs(60);

/// UEFI 변수 파일 받기(`UefiVars`)를 기다리는 최대 시간. AAVMF 변수 파일은 64 MiB지만 대부분 0이라
/// 길이만 온다.
const UEFI_VARS_TIMEOUT: Duration = Duration::from_secs(60);

/// TPM 상태 받기(`TpmState`)를 기다리는 최대 시간. 수십 KiB다.
const TPM_STATE_TIMEOUT: Duration = Duration::from_secs(30);

/// 펌웨어 사본 밀어 두기(`PushFirmware`)를 기다리는 최대 시간. 변수 파일의 0 조각은 길이만 간다.
const PUSH_FIRMWARE_TIMEOUT: Duration = Duration::from_secs(60);

/// 다른 노드로 가는 연결. 주소마다 채널 하나를 만들어 다시 쓴다(끊기면 tonic이 다시 잇는다).
/// 연결할 때 이 노드의 인증서를 내밀고, 상대 인증서는 클러스터 CA로 확인한다.
///
/// 노드는 첫 링크(클러스터 주소)로 가리킨다. 링크가 둘 이상인 노드(`set_link_book`의 책, 책을 붙이기 전의 Raft는
/// 멤버십의 `OrbNode`)는 호출마다 [`LinkSelector`]로 링크를 고르고 그 링크의 채널로 보내며, 결과로 넘어가기를
/// 정한다(설계 §7). 요청이 나가지 않은 호출(연결하지 못함)은 다시 고른 다른 링크로 한 번 더 보낸다. 우선 링크로
/// 보내 보는 시험 호출은
/// control 채널의 짧은 호출만이다. 채널은 링크마다 따로다.
///
/// 실행기를 주면(`with_runtimes`) 주소마다 채널을 둘 둔다. Raft·리더 전달(리스 갱신과 쓰기 전달)·ping·Follow는
/// control 채널, 콘솔·마이그레이션 보내기·UEFI 변수·감사 로그·지표 읽기는 bulk 채널이고, 채널의 연결
/// 작업은 부른 쪽 실행기와 관계없이 그 채널의 실행기에서 돈다. 주지 않으면 채널 하나를 처음 부른
/// 쪽 실행기에서 돌린다.
pub struct Peers {
    tls: ClientTlsConfig,
    channels: Mutex<HashMap<(Lane, String), Channel>>,
    /// control·bulk 채널의 연결 작업을 돌릴 실행기
    runtimes: Option<(Handle, Handle)>,
    /// 노드마다 지금 쓰는 링크
    links: LinkSelector,
    /// 노드마다의 링크 목록. 붙이기 전에는 모든 노드가 링크 하나다(Raft는 멤버십의 링크를 쓴다).
    book: OnceLock<Arc<LinkBook>>,
}

/// 호출 결과 가운데 링크 실패로 셀 것
#[derive(Clone, Copy, PartialEq, Eq)]
enum Counts {
    /// 연결 실패와 제한 시간 초과(짧은 호출)
    All,
    /// 연결 실패만(오래 걸릴 수 있는 호출)
    ConnectOnly,
}

/// 호출 하나가 고른 링크. 결과를 링크 선택에 알린다. 알리지 않고 버려지면(부른 쪽의 제한 시간) 제한 시간 초과로
/// 센다. openraft가 다른 까닭(복제 스트림을 다시 만듦)으로 버린 호출도 초과로 세지만, 넘어가기는 연속 두 번이나
/// 마지막 성공 뒤 400 ms(`LINK_DEAD_AFTER`)를 요구하므로 살아 있는 링크는 대개 버리지 않는다.
struct Attempt<'a> {
    links: &'a LinkSelector,
    addr: String,
    pick: Pick,
    counts: Counts,
    done: bool,
}

impl Attempt<'_> {
    /// 결과를 링크 선택에 알린다.
    fn finish<T>(mut self, result: &Result<T, Status>) {
        self.done = true;
        let failure = match result {
            Ok(_) => None,
            Err(s) => match s.code() {
                // 서버가 내려가는 중이라 답한 것("shutting down"), 이미 보낸 호출이 keepalive 만료로 끝난 것도 여기에
                // 든다. 곧 닿지 않을 노드·연결이다(다시 보낼지는 [`not_sent`]가 따로 본다).
                Code::Unavailable => Some(Failure::Connect),
                // 링크가 다른 노드를 가리킨다(그 노드는 처리하지 않았다).
                Code::PermissionDenied if s.metadata().contains_key(TARGET_METADATA) => {
                    Some(Failure::Connect)
                }
                // tonic은 자기 제한 시간을 `Cancelled`로 돌려준다.
                Code::DeadlineExceeded | Code::Cancelled => Some(Failure::Timeout),
                // 요청 중에 끊긴 연결이거나 처리 중의 오류다. 어느 쪽인지 몰라 세지 않는다.
                Code::Unknown | Code::Internal => return,
                // 상대가 답했다(권한·요청 오류).
                _ => None,
            },
        };
        match failure {
            None => self.links.ok(&self.addr, &self.pick.link, self.pick.sent),
            Some(Failure::Timeout) if self.counts == Counts::ConnectOnly => {}
            Some(failure) => self.links.failed(&self.addr, &self.pick.link, failure),
        }
    }
}

/// 요청이 상대에게 나가지 않았음이 확실한 실패: 연결하지 못함(TCP·TLS, 오류 원인 사슬의 `tonic::ConnectError`)이거나
/// 다른 노드가 처리하지 않고 거절함(대상 id). `Unavailable`이라도 이미 보낸 호출(keepalive ping 만료, 서버의
/// "shutting down")은 상대가 받았을 수 있다. `tonic::transport::Error`는 보낸 뒤의 오류도 감싸므로 보지 않는다.
fn not_sent(s: &Status) -> bool {
    if s.code() == Code::PermissionDenied && s.metadata().contains_key(TARGET_METADATA) {
        return true;
    }
    let mut source = std::error::Error::source(s);
    while let Some(e) = source {
        if e.is::<tonic::ConnectError>() {
            return true;
        }
        source = e.source();
    }
    false
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if !self.done && self.counts == Counts::All {
            self.links
                .failed(&self.addr, &self.pick.link, Failure::Timeout);
        }
    }
}

/// 채널의 keepalive (ping 간격, 응답 기다림): 제어 채널은 끊긴 연결을 몇 초 안에 버린다(`CONTROL_KEEPALIVE_INTERVAL`).
fn keepalive(lane: Lane) -> (Duration, Duration) {
    match lane {
        Lane::Control => (CONTROL_KEEPALIVE_INTERVAL, CONTROL_KEEPALIVE_TIMEOUT),
        Lane::Bulk | Lane::Usb => (KEEPALIVE_INTERVAL, KEEPALIVE_TIMEOUT),
    }
}

/// 채널의 쓰임
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Lane {
    Control,
    Bulk,
    /// USB 장치의 흐름(계획 187). 멈춘 VM은 읽지 않으므로 다른 요청과 연결을 나누지 않는다.
    Usb,
}

/// USB 흐름의 연결 하나에 쌓아 둘 수 있는 양. 읽지 않는 흐름 하나(1 MiB까지)가 다른 장치를 막지 않게 넉넉히 둔다.
const USB_WINDOW: u32 = 64 << 20;

/// tonic 채널의 작업(요청 버퍼, h2 연결)을 정한 실행기에 띄운다.
#[derive(Clone)]
struct OnRuntime(Handle);

impl<F> hyper::rt::Executor<F> for OnRuntime
where
    F: Future<Output = ()> + Send + 'static,
{
    fn execute(&self, fut: F) {
        self.0.spawn(fut);
    }
}

impl Peers {
    pub fn new(tls: &NodeTls) -> Self {
        Self {
            tls: ClientTlsConfig::new()
                .ca_certificate(Certificate::from_pem(&tls.ca_pem))
                .identity(Identity::from_pem(&tls.cert_pem, &tls.key_pem)),
            channels: Mutex::new(HashMap::new()),
            runtimes: None,
            links: LinkSelector::default(),
            book: OnceLock::new(),
        }
    }

    /// 노드의 링크 목록을 이 책에서 찾는다(처음 한 번만 붙는다). 클러스터 저장소를 연 뒤 붙인다.
    pub fn set_link_book(&self, book: Arc<LinkBook>) {
        let _ = self.book.set(book);
    }

    /// 우선 링크를 `retry`마다 다시 시도한다(기본 30초). 시험용이다.
    pub fn with_link_retry(mut self, retry: Duration) -> Self {
        self.links = LinkSelector::new(retry);
        self
    }

    /// 첫 링크가 `addr`인 노드에 지금 쓰는 링크(`host:port`)
    pub fn active_link(&self, addr: &str) -> String {
        self.links.active(addr).unwrap_or_else(|| addr.to_string())
    }

    /// 첫 링크가 `addr`인 노드의 링크 목록. 책을 붙이기 전에는 `fallback`이다.
    fn node_links(&self, addr: &str, fallback: impl FnOnce() -> Vec<String>) -> Vec<String> {
        match self.book.get() {
            Some(book) => book.links(addr),
            None => fallback(),
        }
    }

    /// control 채널의 연결 작업은 `control`, bulk 채널의 것은 `bulk` 실행기에서 돌린다.
    pub fn with_runtimes(mut self, control: Handle, bulk: Handle) -> Self {
        self.runtimes = Some((control, bulk));
        self
    }

    /// 호출 하나의 링크. 우선 링크로 보내 보는 시험 호출은 control 채널의 짧은 호출만 한다(큰·오래 걸리는 호출은
    /// 늘 지금 링크).
    fn pick(&self, lane: Lane, addr: &str, links: &[String], counts: Counts) -> Pick {
        if lane == Lane::Control && counts == Counts::All {
            self.links.pick(addr, links)
        } else {
            self.links.current(addr, links)
        }
    }

    /// 고른 링크의 클라이언트와 결과를 알릴 것. 링크로 채널을 만들지 못하면(잘못된 주소) 연결 실패로 센다(시험
    /// 호출이면 시험을 끝낸다).
    fn attempt(
        &self,
        lane: Lane,
        addr: &str,
        pick: Pick,
        counts: Counts,
    ) -> Result<(PeerClient<Channel>, Attempt<'_>), Status> {
        match self.channel(lane, &pick.link) {
            Ok(client) => Ok((
                client,
                Attempt {
                    links: &self.links,
                    addr: addr.to_string(),
                    pick,
                    counts,
                    done: false,
                },
            )),
            Err(e) => {
                self.links.failed(addr, &pick.link, Failure::Connect);
                Err(e)
            }
        }
    }

    /// 첫 링크가 `addr`이고 링크가 `links`인 노드로 `call`을 보낸다. 요청이 나가지 않았으면([`not_sent`], 채널을 만들지
    /// 못함) 다시 고른 다른 링크로 한 번 더 보낸다. 제한 시간 초과와 이미 보낸 호출의 다른 실패는 다시 보내지
    /// 않는다(받았을 수 있다).
    async fn send<R, F, Fut>(
        &self,
        lane: Lane,
        addr: &str,
        links: &[String],
        counts: Counts,
        mut call: F,
    ) -> Result<R, Status>
    where
        F: FnMut(PeerClient<Channel>) -> Fut,
        Fut: Future<Output = Result<R, Status>>,
    {
        let mut pick = self.pick(lane, addr, links, counts);
        let mut again = true;
        loop {
            let link = pick.link.clone();
            let (reply, unsent) = match self.attempt(lane, addr, pick, counts) {
                Ok((client, attempt)) => {
                    let reply = call(client).await;
                    attempt.finish(&reply);
                    let unsent = reply.as_ref().err().is_some_and(not_sent);
                    (reply, unsent)
                }
                Err(e) => (Err(e), true),
            };
            if unsent && std::mem::take(&mut again) {
                let next = self.links.current(addr, links);
                if next.link != link {
                    pick = next;
                    continue;
                }
            }
            return reply;
        }
    }

    /// [`send`](Self::send)를 control 채널로, 링크는 책에서
    async fn send_control<R, F, Fut>(
        &self,
        addr: &str,
        counts: Counts,
        call: F,
    ) -> Result<R, Status>
    where
        F: FnMut(PeerClient<Channel>) -> Fut,
        Fut: Future<Output = Result<R, Status>>,
    {
        let links = self.node_links(addr, || vec![addr.to_string()]);
        self.send(Lane::Control, addr, &links, counts, call).await
    }

    /// 오래 걸릴 수 있는 bulk 호출이라 연결 실패만 센다.
    async fn send_bulk<R, F, Fut>(&self, addr: &str, call: F) -> Result<R, Status>
    where
        F: FnMut(PeerClient<Channel>) -> Fut,
        Fut: Future<Output = Result<R, Status>>,
    {
        let links = self.node_links(addr, || vec![addr.to_string()]);
        self.send(Lane::Bulk, addr, &links, Counts::ConnectOnly, call)
            .await
    }

    /// 링크 `addr`로 가는 채널의 클라이언트
    fn channel(&self, lane: Lane, addr: &str) -> Result<PeerClient<Channel>, Status> {
        #[cfg(feature = "fault-it")]
        crate::fault::check_send(addr)?;
        let (interval, wait) = keepalive(lane);
        let (lane, executor) = match &self.runtimes {
            Some((control, bulk)) => match lane {
                Lane::Control => (lane, Some(control.clone())),
                Lane::Bulk | Lane::Usb => (lane, Some(bulk.clone())),
            },
            None => (Lane::Control, None),
        };
        let mut channels = self.channels.lock().unwrap();
        let channel = match channels.get(&(lane, addr.to_string())) {
            Some(channel) => channel.clone(),
            None => {
                let mut endpoint = Endpoint::from_shared(format!("https://{addr}"))
                    .and_then(|e| e.tls_config(self.tls.clone()))
                    .map_err(|e| Status::invalid_argument(format!("bad address {addr}: {e}")))?
                    .connect_timeout(CONNECT_TIMEOUT);
                endpoint = endpoint
                    .http2_keep_alive_interval(interval)
                    .keep_alive_timeout(wait)
                    .keep_alive_while_idle(true)
                    .tcp_keepalive(Some(interval));
                if lane == Lane::Usb {
                    endpoint = endpoint
                        .initial_stream_window_size(1 << 20)
                        .initial_connection_window_size(USB_WINDOW);
                }
                if let Some(handle) = executor {
                    endpoint = endpoint.executor(OnRuntime(handle));
                }
                let channel = endpoint.connect_lazy();
                channels.insert((lane, addr.to_string()), channel.clone());
                channel
            }
        };
        Ok(PeerClient::new(channel)
            .max_decoding_message_size(MAX_MESSAGE_BYTES)
            .max_encoding_message_size(MAX_MESSAGE_BYTES))
    }

    /// 노드 `to`(첫 링크 `addr`)가 응답하면 그 노드의 id를 돌려준다. 링크가 다른 노드를 가리키면 그 노드가 거절해
    /// 다음 링크로 다시 보낸다.
    pub async fn ping(&self, to: NodeId, addr: &str, timeout: Duration) -> Result<NodeId, Status> {
        let reply = self
            .send_control(addr, Counts::All, |mut client| {
                let mut req = Request::new(());
                req.set_timeout(timeout);
                addressed(&mut req, Some(to));
                async move { within(timeout, client.ping(req)).await }
            })
            .await;
        Ok(reply?.into_inner())
    }

    /// 노드 `to`(첫 링크 `addr`)에 무중단 이중화의 심장 박동을 보내고 그 노드의 박동을 받는다(계획 177).
    pub async fn ft_beat(
        &self,
        to: NodeId,
        addr: &str,
        beats: Vec<FtBeat>,
        timeout: Duration,
    ) -> Result<Vec<FtBeat>, Status> {
        let reply = self
            .send_control(addr, Counts::All, |mut client| {
                let mut req = Request::new(FtBeats {
                    beats: beats.clone(),
                });
                req.set_timeout(timeout);
                addressed(&mut req, Some(to));
                async move { within(timeout, client.ft_beat(req)).await }
            })
            .await;
        Ok(reply?.into_inner().beats)
    }

    /// `addr`의 노드에 이 노드가 주인 VM의 보조를 띄우게 한다.
    pub async fn ft_prepare(&self, addr: &str, round: FtRound) -> Result<FtPrepared, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(round);
                req.set_timeout(MIGRATE_INCOMING_TIMEOUT);
                async move { client.ft_prepare(req).await }
            })
            .await;
        Ok(reply?.into_inner())
    }

    /// `addr`의 노드에서 도는 보조가 나아간 만큼
    pub async fn ft_progress(
        &self,
        addr: &str,
        round: FtRound,
        timeout: Duration,
    ) -> Result<FtProgressReply, Status> {
        let reply = self
            .send_control(addr, Counts::All, |mut client| {
                let mut req = Request::new(round);
                req.set_timeout(timeout);
                async move { within(timeout, client.ft_progress(req)).await }
            })
            .await;
        Ok(reply?.into_inner())
    }

    /// 노드 `to`(첫 링크 `addr`)의 Raft 자리(계획 142 넘겨받기 판단). 클러스터 저장소를 열기 전(켜질 때 지킴)에도 부른다.
    pub async fn failover_view(
        &self,
        to: NodeId,
        addr: &str,
        timeout: Duration,
    ) -> Result<orbivisor_cluster::types::FailoverView, Status> {
        let reply = self
            .send_control(addr, Counts::All, |mut client| {
                let mut req = Request::new(());
                req.set_timeout(timeout);
                addressed(&mut req, Some(to));
                async move { within(timeout, client.failover_view(req)).await }
            })
            .await;
        Ok(reply?.into_inner())
    }

    /// `addr`의 노드에 리더 요청을 보낸다. 그 노드가 리더가 아니면 `NotLeader`다. 리스 갱신은 짧게 기다리고
    /// 제한 시간 초과도 링크 실패로 센다. 다른 요청(쓰기, 따라잡기를 기다리는 `AddVoter`)은 연결 실패만 센다.
    pub async fn leader_request(
        &self,
        addr: &str,
        req: LeaderRequest,
    ) -> Result<u64, ClusterError> {
        self.leader_request_to(addr, None, req).await
    }

    /// [`leader_request`](Self::leader_request)와 같고, 리더의 id를 알면(`leader`) 실어 보내 다른 노드를 가리키는
    /// 링크면 다른 링크로 보낸다.
    async fn leader_request_to(
        &self,
        addr: &str,
        leader: Option<NodeId>,
        req: LeaderRequest,
    ) -> Result<u64, ClusterError> {
        let (timeout, counts) = match req {
            LeaderRequest::RenewLease { .. } | LeaderRequest::RenewVip { .. } => {
                (LEASE_RPC_TIMEOUT, Counts::All)
            }
            _ => (LEADER_REQUEST_TIMEOUT, Counts::ConnectOnly),
        };
        // 서버는 처리 결과를 늘 응답 본문에 담아 보내므로, `Status`는 전송 문제다. 새로 연결하지
        // 못하면 `Unavailable`이지만 요청 중에 끊기면 `Cancelled`, `Unknown`, `Internal` 등이 오므로
        // 권한·요청 오류가 아니면 모두 `Unreachable`로 돌려 다시 시도하게 한다.
        let reply = self
            .send_control(addr, counts, |mut client| {
                let mut req = Request::new(req.clone());
                req.set_timeout(timeout);
                addressed(&mut req, leader);
                async move { within(timeout, client.leader(req)).await }
            })
            .await;
        let reply = reply.map_err(|s| match s.code() {
            Code::PermissionDenied | Code::Unauthenticated | Code::InvalidArgument => {
                ClusterError::Raft(s.to_string())
            }
            _ => ClusterError::Unreachable(s.message().to_string()),
        })?;
        reply.into_inner().map_err(ClusterError::from)
    }

    /// `addr`의 노드에서 도는 VM의 콘솔(VNC 바이트 스트림)을 연다.
    pub async fn console(&self, addr: &str, vm: Uuid) -> Result<ConsoleStream, ConsoleError> {
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let mut req = Request::new(ReceiverStream::new(rx));
        let value = MetadataValue::try_from(vm.to_string())
            .map_err(|e| ConsoleError::Unavailable(e.to_string()))?;
        req.metadata_mut().insert(VM_METADATA, value);
        let unavailable = |s: Status| match s.code() {
            Code::FailedPrecondition => ConsoleError::NotRunning,
            _ => ConsoleError::Unavailable(s.message().to_string()),
        };
        // 요청 스트림은 한 번만 보낼 수 있어 다른 링크로 다시 보내지 않는다.
        let links = self.node_links(addr, || vec![addr.to_string()]);
        let pick = self.pick(Lane::Bulk, addr, &links, Counts::ConnectOnly);
        let (mut client, attempt) = self
            .attempt(Lane::Bulk, addr, pick, Counts::ConnectOnly)
            .map_err(unavailable)?;
        let reply = client.console(req).await;
        attempt.finish(&reply);
        let inbound = reply.map_err(unavailable)?.into_inner();
        Ok(ConsoleStream {
            sender: ConsoleSender { tx },
            receiver: ConsoleReceiver { inbound },
        })
    }

    /// `addr`의 노드(대상 노드)에 클러스터 사이 옮기기 통로 연결 하나를 연다(계획 90-6 `FleetTunnel`). 대상 노드가 표·예약을
    /// 확인하고 받는 소켓에 이은 뒤에 돌아온다. 돌려준 끝은 바이트 연결이다 — 쓰기를 닫으면(`shutdown`) 대상 소켓의 쓰기도
    /// 닫히고, 대상이 닫으면 읽기가 EOF다.
    pub async fn fleet_tunnel(
        &self,
        addr: &str,
        tunnel: &crate::fleet::FleetTunnelRequest,
    ) -> Result<tokio::io::DuplexStream, crate::fleet::TunnelRefusal> {
        use crate::fleet::TunnelRefusal;
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let mut req = Request::new(ReceiverStream::new(rx));
        let value = serde_json::to_string(tunnel)
            .ok()
            .and_then(|v| MetadataValue::try_from(v).ok())
            .ok_or_else(|| TunnelRefusal::Forbidden("invalid tunnel request".into()))?;
        req.metadata_mut()
            .insert(crate::fleet::FLEET_TUNNEL_METADATA, value);
        // 요청 스트림은 한 번만 보낼 수 있어 다른 링크로 다시 보내지 않는다.
        let links = self.node_links(addr, || vec![addr.to_string()]);
        let pick = self.pick(Lane::Bulk, addr, &links, Counts::ConnectOnly);
        let (mut client, attempt) = self
            .attempt(Lane::Bulk, addr, pick, Counts::ConnectOnly)
            .map_err(|s| TunnelRefusal::from_status(&s))?;
        let reply = client.fleet_tunnel(req).await;
        attempt.finish(&reply);
        let inbound = reply
            .map_err(|s| TunnelRefusal::from_status(&s))?
            .into_inner();
        let (near, far) = tokio::io::duplex(256 * 1024);
        tokio::spawn(crate::fleet::bridge_stream(inbound, far, tx, |b| b));
        Ok(near)
    }
}

impl Peers {
    /// `addr`의 노드에 VM을 받을 준비를 시킨다. 받는 QEMU가 연 포트(디스크를 복사하면 NBD 포트도)를
    /// 돌려준다.
    pub async fn migrate_incoming(
        &self,
        addr: &str,
        req: MigrateIncomingRequest,
    ) -> Result<MigrateIncomingResponse, IncomingError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                req.set_timeout(MIGRATE_INCOMING_TIMEOUT);
                async move { client.migrate_incoming(req).await }
            })
            .await;
        reply.map_err(unreachable)?.into_inner()
    }

    /// `addr`의 노드에서 받는 QEMU가 받기를 마칠 때까지 기다린다.
    pub async fn migrate_incoming_wait(
        &self,
        addr: &str,
        migration: IncomingMigration,
    ) -> Result<(), IncomingError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(migration);
                req.set_timeout(MIGRATE_INCOMING_WAIT_TIMEOUT);
                async move { client.migrate_incoming_wait(req).await }
            })
            .await;
        reply.map_err(unreachable)?.into_inner()
    }

    /// `addr`의 노드에 확정 전의 마이그레이션을 버리게 한다(받는 QEMU를 끄고 디스크를 끈다).
    pub async fn migrate_incoming_abort(
        &self,
        addr: &str,
        migration: IncomingMigration,
    ) -> Result<(), IncomingError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(migration);
                req.set_timeout(MIGRATE_INCOMING_ABORT_TIMEOUT);
                async move { client.migrate_incoming_abort(req).await }
            })
            .await;
        reply.map_err(unreachable)?.into_inner()
    }
}

impl Peers {
    /// `addr`의 노드에 복제 회차를 받을 준비를 시킨다. 받는 QEMU의 NBD 포트와 내보내기 이름(또는 증분을
    /// 거절한 디스크)을 돌려준다.
    pub async fn replica_prepare(
        &self,
        addr: &str,
        req: ReplicaPrepareRequest,
    ) -> Result<ReplicaPrepareResponse, ReplicaError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                req.set_timeout(REPLICA_PREPARE_TIMEOUT);
                async move { client.replica_prepare(req).await }
            })
            .await;
        reply.map_err(replica_unreachable)?.into_inner()
    }

    /// `addr`의 노드에 복제 회차를 끝내게 한다(`ok`면 기록해 합치고, 아니면 버린다).
    pub async fn replica_finish(
        &self,
        addr: &str,
        req: ReplicaFinishRequest,
    ) -> Result<(), ReplicaError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                req.set_timeout(REPLICA_FINISH_TIMEOUT);
                async move { client.replica_finish(req).await }
            })
            .await;
        reply.map_err(replica_unreachable)?.into_inner()
    }

    /// `addr`의 노드에 복제 회차를 버리게 한다(받는 QEMU를 끄고 겹층을 지운다).
    pub async fn replica_abort(
        &self,
        addr: &str,
        req: ReplicaAbortRequest,
    ) -> Result<(), ReplicaError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req);
                req.set_timeout(REPLICA_ABORT_TIMEOUT);
                async move { client.replica_abort(req).await }
            })
            .await;
        reply.map_err(replica_unreachable)?.into_inner()
    }
}

impl Peers {
    /// 노드 `from`(첫 링크 `addr`)에서 VM의 UEFI 변수 파일을 받아 `dest`를 바꾼다(같은 디렉터리의 임시 파일에
    /// 받아 fsync한 뒤 이름을 바꾼다). 받은 크기가 `expect_len`과 다르거나 실패하면 `dest`는 그대로다.
    /// 받은 파일의 크기를 돌려준다. `epoch`는 이 노드가 아는 VM의 펌웨어 회차다: 그 노드의 변수가 이보다 낡았으면
    /// 그 노드가 주지 않는다(그 노드의 클러스터 상태가 초기화를 아직 받지 못했어도).
    pub async fn uefi_vars(
        &self,
        from: NodeId,
        addr: &str,
        vm: Uuid,
        dest: &Path,
        expect_len: Option<u64>,
        epoch: Option<u32>,
    ) -> Result<u64, UefiVarsError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(UefiVarsRequest { vm });
                req.set_timeout(UEFI_VARS_TIMEOUT);
                addressed(&mut req, Some(from));
                if let Some(value) = epoch.and_then(|e| MetadataValue::try_from(e.to_string()).ok())
                {
                    req.metadata_mut().insert(FIRMWARE_EPOCH_METADATA, value);
                }
                async move { client.uefi_vars(req).await }
            })
            .await;
        let chunks = reply?.into_inner();
        crate::firmware::write_file(chunks, dest, expect_len).await
    }
}

impl Peers {
    /// 노드 `from`(첫 링크 `addr`)에서 VM의 TPM 상태 파일을 받아 `dest`를 바꾼다(디렉터리 0700, 파일 0600, 임시
    /// 파일에 받아 fsync한 뒤 이름을 바꾼다). 받은 파일의 SHA-256이 `sha256`과 다르거나 실패하면 `dest`는 그대로다.
    pub async fn tpm_state(
        &self,
        from: NodeId,
        addr: &str,
        vm: Uuid,
        dest: &Path,
        sha256: &str,
    ) -> Result<u64, TpmStateError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(TpmStateRequest { vm });
                req.set_timeout(TPM_STATE_TIMEOUT);
                addressed(&mut req, Some(from));
                async move { client.tpm_state(req).await }
            })
            .await;
        let chunks = reply?.into_inner();
        let expect = Expect {
            sha256: Some(sha256),
            max: Some(MAX_TPM_BYTES),
            private: true,
            ..Default::default()
        };
        Ok(crate::firmware::write_checked(chunks, dest, expect).await?)
    }

    /// 노드 `to`(첫 링크 `addr`)에 VM의 펌웨어 사본(TPM 상태 + UEFI 변수)을 밀어 둔다. 그 노드에서 VM이 돌거나 그
    /// 노드가 `firmware_node`면 거절한다(`Invalid`). 이 RPC를 모르는 노드는 `Unsupported`다.
    pub async fn push_firmware(
        &self,
        to: NodeId,
        addr: &str,
        req: PushFirmwareRequest,
    ) -> Result<(), TpmStateError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                req.set_timeout(PUSH_FIRMWARE_TIMEOUT);
                addressed(&mut req, Some(to));
                async move { client.push_firmware(req).await }
            })
            .await;
        reply.map(|_| ()).map_err(Into::into)
    }

    /// 노드 `to`(첫 링크 `addr`)의 펌웨어 파일을 `req`대로 지운다(리뷰 1 I5). 이 RPC를 모르는 노드는 `Unsupported`다.
    pub async fn purge_firmware(
        &self,
        to: NodeId,
        addr: &str,
        req: PurgeFirmwareRequest,
    ) -> Result<(), TpmStateError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                req.set_timeout(PUSH_FIRMWARE_TIMEOUT);
                addressed(&mut req, Some(to));
                async move { client.purge_firmware(req).await }
            })
            .await;
        reply.map(|_| ()).map_err(Into::into)
    }

    /// 노드 `node`(첫 링크 `addr`)에서 도는 VM의 게스트 에이전트에 `req`를 보낸다. 그 노드가 이 RPC를 모르면
    /// `Unsupported`, 닿지 못하면 `Unreachable`이다.
    pub async fn guest_agent(
        &self,
        node: NodeId,
        addr: &str,
        req: GuestAgentRequest,
        timeout: Duration,
    ) -> Result<GuestAgentReply, GuestAgentError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.guest_agent(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(reply.into_inner()),
            Err(s) if s.code() == Code::Unimplemented => Err(GuestAgentError::Unsupported),
            Err(s) => Err(GuestAgentError::Unreachable(s.message().to_string())),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)의 AI 도우미에 `req`를 보낸다(계획 84 §4.4). 그 노드가 이 RPC를 모르면 409
    /// `cluster_upgrading`, 닿지 못하면 503 `node_unreachable`의 [`AiFault`]다.
    pub async fn ai_call(
        &self,
        node: NodeId,
        addr: &str,
        req: crate::ai::AiCallRequest,
        timeout: Duration,
    ) -> crate::ai::AiReply {
        use crate::ai::AiFault;
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.ai_call(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => reply.into_inner(),
            Err(s) if s.code() == Code::Unimplemented => Err(AiFault::unsupported()),
            Err(s) => Err(AiFault::unreachable(s.message())),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)의 대화 이벤트 흐름을 연다. 열림(또는 거절)은 `open_timeout` 안에 와야 하고, 그 뒤로는
    /// 시간 제한이 없다(받는 쪽이 흐름을 버리면 취소된다). 흐름이 끊기면 그냥 끝난다(받는 쪽이 다시 잇는다).
    pub async fn ai_stream(
        &self,
        node: NodeId,
        addr: &str,
        req: crate::ai::AiStreamRequest,
        open_timeout: Duration,
    ) -> Result<crate::ai::AiEventStream, crate::ai::AiFault> {
        use crate::ai::{AiFault, AiStreamFrame};
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                addressed(&mut req, Some(node));
                async move { within(open_timeout, client.ai_stream(req)).await }
            })
            .await;
        let mut frames = match reply {
            Ok(reply) => reply.into_inner(),
            Err(s) if s.code() == Code::Unimplemented => return Err(AiFault::unsupported()),
            Err(s) => return Err(AiFault::unreachable(s.message())),
        };
        match tokio::time::timeout(open_timeout, frames.next()).await {
            Ok(Some(Ok(AiStreamFrame::Open))) => {}
            Ok(Some(Ok(AiStreamFrame::Fault(fault)))) => return Err(fault),
            Ok(Some(Ok(AiStreamFrame::Event(_)))) => {
                return Err(AiFault::unreachable("the stream did not open"));
            }
            Ok(Some(Err(s))) => return Err(AiFault::unreachable(s.message())),
            Ok(None) => return Err(AiFault::unreachable("the stream ended")),
            Err(_) => return Err(AiFault::unreachable("timed out")),
        }
        Ok(frames
            .take_while(|frame| std::future::ready(frame.is_ok()))
            .filter_map(|frame| {
                std::future::ready(match frame {
                    Ok(AiStreamFrame::Event(event)) => Some(*event),
                    _ => None,
                })
            })
            .boxed())
    }

    /// 노드 `node`(첫 링크 `addr`)의 파일 복원 세션에 `req`를 보낸다(계획 69 §10.4). 그 노드가 이 RPC를 모르면 409
    /// `cluster_upgrading`, 닿지 못하면 503 `node_unreachable`의 [`FileRestoreFault`]다.
    pub async fn file_restore_call(
        &self,
        node: NodeId,
        addr: &str,
        req: FileRestoreCallRequest,
        timeout: Duration,
    ) -> FileRestoreReply {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.file_restore_call(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => reply.into_inner(),
            Err(s) if s.code() == Code::Unimplemented => Err(FileRestoreFault::unsupported()),
            Err(s) => Err(FileRestoreFault::unreachable(s.message())),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)의 세션에서 내려받기를 연다: 머리와 조각 흐름. 머리는 `open_timeout` 안에 와야 하고,
    /// 그 뒤로는 시간 제한이 없다(gRPC 흐름 제어가 되밀고, 받는 쪽이 흐름을 버리면 취소된다).
    pub async fn file_restore_download(
        &self,
        node: NodeId,
        addr: &str,
        req: FileRestoreDownloadRequest,
        open_timeout: Duration,
    ) -> Result<(DownloadHead, DownloadStream), FileRestoreFault> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                addressed(&mut req, Some(node));
                async move { within(open_timeout, client.file_restore_download(req)).await }
            })
            .await;
        let chunks = match reply {
            Ok(reply) => reply.into_inner(),
            Err(s) if s.code() == Code::Unimplemented => {
                return Err(FileRestoreFault::unsupported());
            }
            Err(s) => return Err(FileRestoreFault::unreachable(s.message())),
        };
        relay_chunks(chunks, open_timeout, |w| FileRestoreFault::unreachable(w)).await
    }

    /// 노드 `node`(첫 링크 `addr`)에서 VM 내보내기 `req`를 내려받는다(계획 72 §12.3): 머리와 조각 흐름. 머리는
    /// `open_timeout` 안에 와야 하고, 그 뒤로는 시간 제한이 없다. 그 노드가 이 RPC를 모르면 409 `cluster_upgrading`,
    /// 닿지 못하면 503 `node_unreachable`이다.
    pub async fn export_download(
        &self,
        node: NodeId,
        addr: &str,
        req: ExportDownloadRequest,
        open_timeout: Duration,
    ) -> Result<(DownloadHead, DownloadStream), FileRestoreFault> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                addressed(&mut req, Some(node));
                async move { within(open_timeout, client.export_download(req)).await }
            })
            .await;
        let chunks = match reply {
            Ok(reply) => reply.into_inner(),
            Err(s) if s.code() == Code::Unimplemented => {
                return Err(crate::vm_export::export_unsupported());
            }
            Err(s) => return Err(crate::vm_export::export_unreachable(s.message())),
        };
        relay_chunks(chunks, open_timeout, |w| {
            crate::vm_export::export_unreachable(w)
        })
        .await
    }

    /// 노드 `node`(첫 링크 `addr`)에서 이 클러스터의 상태 백업 파일 목록을 읽는다(계획 143-2). 그 노드가 이 RPC를 모르면
    /// 409 `cluster_upgrading`, 닿지 못하면 503 `node_unreachable`이다.
    pub async fn state_backup_files(
        &self,
        node: NodeId,
        addr: &str,
        timeout: Duration,
    ) -> StateBackupFilesReply {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.state_backup_files(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => reply.into_inner(),
            Err(s) if s.code() == Code::Unimplemented => {
                Err(crate::state_backup::state_backup_unsupported())
            }
            Err(s) => Err(crate::state_backup::state_backup_unreachable(s.message())),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)에서 상태 백업 파일 하나를 내려받는다: 머리와 조각 흐름. 머리는 `open_timeout` 안에
    /// 와야 한다. 오류는 [`Peers::state_backup_files`]와 같다.
    pub async fn state_backup_download(
        &self,
        node: NodeId,
        addr: &str,
        req: StateBackupDownloadRequest,
        open_timeout: Duration,
    ) -> Result<(DownloadHead, DownloadStream), FileRestoreFault> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                addressed(&mut req, Some(node));
                async move { within(open_timeout, client.state_backup_download(req)).await }
            })
            .await;
        let chunks = match reply {
            Ok(reply) => reply.into_inner(),
            Err(s) if s.code() == Code::Unimplemented => {
                return Err(crate::state_backup::state_backup_unsupported());
            }
            Err(s) => return Err(crate::state_backup::state_backup_unreachable(s.message())),
        };
        relay_chunks(chunks, open_timeout, |w| {
            crate::state_backup::state_backup_unreachable(w)
        })
        .await
    }

    /// 노드 `node`(첫 링크 `addr`)가 가진 업데이트 묶음 패키지 하나를 가져온다: 머리와 조각 흐름. 머리는 `open_timeout` 안에
    /// 와야 한다.
    pub async fn update_bundle_file(
        &self,
        node: NodeId,
        addr: &str,
        req: UpdateBundleFileRequest,
        open_timeout: Duration,
    ) -> Result<(DownloadHead, DownloadStream), FileRestoreFault> {
        let chunks = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                addressed(&mut req, Some(node));
                async move { within(open_timeout, client.update_bundle_file(req)).await }
            })
            .await
            .map_err(|s| crate::update_bundle::package_unreachable(s.message()))?
            .into_inner();
        relay_chunks(chunks, open_timeout, |w| {
            crate::update_bundle::package_unreachable(w)
        })
        .await
    }
}

impl Peers {
    /// 노드 `from`(첫 링크 `addr`)의 감사 로그에서 `query`에 맞는 항목을 읽는다(새 것부터, 최대 `limit + 1`개).
    /// 그 노드가 감사 로그를 껐으면 None이다.
    pub async fn read_audit(
        &self,
        from: NodeId,
        addr: &str,
        query: AuditQuery,
        timeout: Duration,
    ) -> Result<Option<Vec<AuditEntry>>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(query.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(from));
                async move { client.read_audit(req).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner().entries)),
            Err(s) if s.code() == Code::FailedPrecondition => Ok(None),
            Err(s) => Err(s),
        }
    }
}

impl Peers {
    /// 노드 `from`(첫 링크 `addr`)의 감사 로그 해시 사슬을 확인한다(계획 127-1).
    pub async fn verify_audit(
        &self,
        from: NodeId,
        addr: &str,
        anchor: Option<orbivisor_types::audit_chain::AuditAnchor>,
        timeout: Duration,
    ) -> Result<crate::audit::AuditVerifyOutcome, Status> {
        use crate::audit::AuditVerifyOutcome as O;
        let req = crate::audit::AuditVerifyRequest {
            anchor,
            signatures: true,
        };
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(from));
                async move { client.verify_audit(req).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(O::Report(reply.into_inner())),
            Err(s) if s.code() == Code::FailedPrecondition => Ok(O::Disabled),
            Err(s) if s.code() == Code::Unimplemented => Ok(O::Unsupported),
            Err(s) => Err(s),
        }
    }
}

impl Peers {
    /// 노드 `from`(첫 링크 `addr`)에 있는 VM 로그의 끝을 읽는다(계획 138-2). 그 노드가 이 RPC를 모르면(옛 노드) None이다.
    pub async fn read_vm_log(
        &self,
        from: NodeId,
        addr: &str,
        query: orbivisor_types::vm_log::VmLogQuery,
        timeout: Duration,
    ) -> Result<Option<orbivisor_types::vm_log::VmLogTail>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(query.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(from));
                async move { within(timeout, client.read_vm_log(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }
}

impl Peers {
    /// 노드 `from`(첫 링크 `addr`)의 노드 경보와(`query.history`가 있으면) 보낸 기록을 읽는다(계획 60). 그 노드가 이
    /// RPC를 모르면(옛 노드, 경보 소스가 없는 노드) None이다.
    pub async fn read_alerts(
        &self,
        from: NodeId,
        addr: &str,
        query: AlertsQuery,
        timeout: Duration,
    ) -> Result<Option<AlertsReply>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(query.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(from));
                async move { within(timeout, client.read_alerts(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }
}

impl Peers {
    /// 노드 `from`(첫 링크 `addr`)의 메모리에 있는 지표를 읽는다. 그 노드가 지표를 모르면(옛 노드, 지표 소스가
    /// 없는 노드) None이다.
    pub async fn read_metrics(
        &self,
        from: NodeId,
        addr: &str,
        query: MetricsQuery,
        timeout: Duration,
    ) -> Result<Option<MetricsReply>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(query.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(from));
                async move { client.read_metrics(req).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }
}

impl Peers {
    /// 노드 `from`(첫 링크 `addr`)의 새 표본을 틱마다 받는다(계획 100-2). 그 노드가 밀어 주지 않으면(옛 노드, 지표
    /// 소스가 없는 노드) `Ok(None)`이다. 흐름은 노드가 끊기거나 다시 시작하면 끝난다.
    pub async fn stream_metrics(
        &self,
        from: NodeId,
        addr: &str,
        req: crate::metrics::StreamMetricsRequest,
        open_timeout: Duration,
    ) -> Result<Option<BoxStream<'static, crate::metrics::MetricsTick>>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(req.clone());
                addressed(&mut req, Some(from));
                async move { within(open_timeout, client.stream_metrics(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(
                (reply.into_inner())
                    .take_while(|tick| std::future::ready(tick.is_ok()))
                    .filter_map(|tick| std::future::ready(tick.ok()))
                    .boxed(),
            )),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 노드 `from`(첫 링크 `addr`)의 지표 기록을 범위로 읽는다(계획 60 §7). 그 노드가 이 RPC를 모르면(옛 노드, 지표
    /// 소스가 없는 노드) `Unsupported`, 닿지 못하면 `Unreachable`이다.
    pub async fn read_metrics_history(
        &self,
        from: NodeId,
        addr: &str,
        query: HistoryQuery,
        timeout: Duration,
    ) -> Result<HistoryReply, HistoryError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(query.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(from));
                async move { within(timeout, client.read_metrics_history(req)).await }
            })
            .await;
        reply.map(|r| r.into_inner()).map_err(Into::into)
    }

    /// 노드 `to`(첫 링크 `addr`)에 VM `vm`의 기록 파일(`bytes`)을 밀어 넘긴다(계획 60 §6). 받은 쪽이 자기 파일과 합쳐
    /// 디스크에 쓴 뒤에 `Ok`다. 그 노드가 이 RPC를 모르면 `Unsupported`, 기록을 끈 노드면 `Disabled`다.
    pub async fn push_metrics_history(
        &self,
        to: NodeId,
        addr: &str,
        vm: Uuid,
        bytes: Bytes,
        timeout: Duration,
    ) -> Result<(), HistoryError> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(PushMetricsHistoryRequest {
                    vm,
                    bytes: bytes.clone(),
                });
                req.set_timeout(timeout);
                addressed(&mut req, Some(to));
                async move { within(timeout, client.push_metrics_history(req)).await }
            })
            .await;
        reply.map(|_| ()).map_err(Into::into)
    }
}

impl Peers {
    /// 노드 `via`(첫 링크 `addr`)에게 노드 `node`의 전원을 `node`의 펜싱 방법으로 읽어 달라고 한다. `via`가 이
    /// RPC를 모르면(옛 노드) None이다. `via`가 `node`나 그 `NodeFence`를 모르면 `failed_precondition`이다.
    pub async fn fence_status(
        &self,
        via: NodeId,
        addr: &str,
        node: Uuid,
        timeout: Duration,
    ) -> Result<Option<Vec<FenceMethodStatus>>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(FenceStatusRequest { node });
                req.set_timeout(timeout);
                addressed(&mut req, Some(via));
                async move { within(timeout, client.fence_status(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner().methods)),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }
}

impl Peers {
    /// 노드 `to`(첫 링크 `addr`)에 이 노드의 노드 간 암호화 키를 알린다.
    pub async fn announce_wire_key(
        &self,
        to: NodeId,
        addr: &str,
        key: &WireKey,
        timeout: Duration,
    ) -> Result<(), Status> {
        self.send_bulk(addr, |mut client| {
            let mut req = Request::new(key.clone());
            req.set_timeout(timeout);
            addressed(&mut req, Some(to));
            async move { within(timeout, client.announce_wire_key(req)).await }
        })
        .await?;
        Ok(())
    }

    /// 노드 `to`(첫 링크 `addr`)에 꽂힌 USB 장치를 열어 QEMU 쪽 연결 `qemu`에 잇는다(계획 187).
    pub async fn usb_open(
        &self,
        to: NodeId,
        addr: &str,
        open: &UsbOpen,
        qemu: tokio::net::UnixStream,
    ) -> Result<UsbLink, Status> {
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let mut req = Request::new(ReceiverStream::new(rx));
        let value = serde_json::to_string(open)
            .ok()
            .and_then(|v| MetadataValue::try_from(v).ok())
            .ok_or_else(|| Status::invalid_argument("invalid USB request"))?;
        req.metadata_mut().insert(USB_OPEN_METADATA, value);
        addressed(&mut req, Some(to));
        // 요청 스트림은 한 번만 보낼 수 있어 다른 링크로 다시 보내지 않는다.
        let links = self.node_links(addr, || vec![addr.to_string()]);
        let pick = self.pick(Lane::Usb, addr, &links, Counts::ConnectOnly);
        let (mut client, attempt) = self.attempt(Lane::Usb, addr, pick, Counts::ConnectOnly)?;
        let reply = client.usb_open(req).await;
        attempt.finish(&reply);
        UsbLink::new(reply?.into_inner(), qemu, tx).map_err(|e| Status::internal(e.to_string()))
    }

    /// 노드 `to`에 꽂힌 장치의 흐름을 멈추고, 넘기고, 푼다. 그 노드가 지금 연결에 넘긴 바이트를 준다.
    pub async fn usb_switch(
        &self,
        to: NodeId,
        addr: &str,
        switch: &UsbSwitch,
        timeout: Duration,
    ) -> Result<u64, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(switch.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(to));
                async move { within(timeout, client.usb_switch(req)).await }
            })
            .await?;
        Ok(reply.into_inner().sent)
    }

    /// 노드 `to`(첫 링크 `addr`)에 이 노드가 바라는 인증서를 알리고 서명된 것을 받는다. 위트니스·옛 노드는 `unimplemented`다.
    pub async fn sync_certs(
        &self,
        to: NodeId,
        addr: &str,
        wants: Vec<SignRequest>,
        timeout: Duration,
    ) -> Result<Vec<IssuedCert>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(CertSyncRequest {
                    wants: wants.clone(),
                });
                req.set_timeout(timeout);
                addressed(&mut req, Some(to));
                async move { within(timeout, client.sync_certs(req)).await }
            })
            .await?;
        Ok(reply.into_inner().certs)
    }
}

impl Peers {
    /// 노드 `leader`(첫 링크 `addr`)에게 최적 배치 상태를 읽는다. 그 노드가 이 RPC를 모르면(옛 노드나 상태를 두지
    /// 않는 노드) None이다. 리더가 아니면 `failed_precondition`이다.
    pub async fn read_placement(
        &self,
        leader: NodeId,
        addr: &str,
        timeout: Duration,
    ) -> Result<Option<PlacementStatus>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(PlacementRequest {});
                req.set_timeout(timeout);
                addressed(&mut req, Some(leader));
                async move { within(timeout, client.read_placement(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }
}

impl Peers {
    /// 리더 `leader`(첫 링크 `addr`)에 배치가 자리 없음으로 거절했다고 알린다(계획 93-6 — 전원 관리자가 대기 노드를 깨움).
    /// 그 노드가 이 RPC를 모르면 None이다. 리더가 아니면 `failed_precondition`이다.
    pub async fn record_shortfall(
        &self,
        leader: NodeId,
        addr: &str,
        reason: String,
        timeout: Duration,
    ) -> Result<Option<()>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(ShortfallRequest {
                    reason: reason.clone(),
                });
                req.set_timeout(timeout);
                addressed(&mut req, Some(leader));
                async move { within(timeout, client.record_placement_shortfall(req)).await }
            })
            .await;
        match reply {
            Ok(_) => Ok(Some(())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }
}

impl Peers {
    /// 노드 `node`(첫 링크 `addr`)의 디스크 목록을 읽는다. 그 노드가 이 RPC를 모르면(옛 노드나 위트니스) None이다.
    /// 그 노드가 디스크를 읽지 못하면 `failed_precondition`이다.
    pub async fn node_disks(
        &self,
        node: NodeId,
        addr: &str,
        timeout: Duration,
    ) -> Result<Option<Vec<NodeDisk>>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(NodeDisksRequest {});
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.node_disks(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner().disks)),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)가 배열에 붙어 본 LUN(계획 181). 그 노드가 이 RPC를 모르면(옛 노드나 위트니스) None이다.
    pub async fn san_scan(
        &self,
        node: NodeId,
        addr: &str,
        access: &orbivisor_types::san::SanAccess,
        timeout: Duration,
    ) -> Result<Option<orbivisor_types::san::SanNodeScan>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(crate::san::SanScanRequest {
                    access: access.clone(),
                });
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.san_scan(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 볼륨 그룹을 늘리기 전에 노드 `node`(첫 링크 `addr`)가 할 일을 시킨다(계획 189).
    pub async fn san_vg_step(
        &self,
        node: NodeId,
        addr: &str,
        step: &orbivisor_types::san::SanVgStep,
        timeout: Duration,
    ) -> Result<Vec<orbivisor_types::san::SanLunSize>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(crate::san::SanVgStepRequest { step: step.clone() });
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.san_vg_step(req)).await }
            })
            .await?;
        Ok(reply.into_inner().luns)
    }

    /// 노드 `node`(첫 링크 `addr`)가 풀 `pool`로 가는 끊긴 FC 경로 `paths`를 받아들이게 하고 받아들인 것을 돌려준다(계획 189).
    pub async fn san_accept_paths(
        &self,
        node: NodeId,
        addr: &str,
        pool: uuid::Uuid,
        paths: Vec<orbivisor_types::san::SanFcPath>,
        timeout: Duration,
    ) -> Result<Vec<orbivisor_types::san::SanFcPath>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let paths = paths.clone();
                let mut req = Request::new(crate::san::SanAcceptPathsRequest { pool, paths });
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.san_accept_paths(req)).await }
            })
            .await?;
        Ok(reply.into_inner().paths)
    }

    /// 노드 `node`(첫 링크 `addr`) 토폴로지의 지금 값을 읽는다(계획 64). 그 노드가 이 RPC를 모르면(옛 노드, 토폴로지가
    /// 없는 노드) None이다. 그 노드가 읽지 못하면 `failed_precondition`이다.
    pub async fn read_topology(
        &self,
        node: NodeId,
        addr: &str,
        timeout: Duration,
    ) -> Result<Option<orbivisor_types::numa::TopologyLive>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(TopologyRequest {});
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.read_topology(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 노드 `node`(첫 링크 `addr`) 하드웨어의 지금 값을 읽는다(계획 82). 그 노드가 이 RPC를 모르면(옛 노드, 수집기가 없는
    /// 노드) None이다. 그 노드가 읽지 못하면 `failed_precondition`이다.
    pub async fn read_hardware(
        &self,
        node: NodeId,
        addr: &str,
        timeout: Duration,
    ) -> Result<Option<orbivisor_types::hardware::HardwareLive>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(HardwareRequest {});
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.read_hardware(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)가 VM들의 쓰기를 보고 배운 것을 읽는다(계획 203). 그 노드가 이 RPC를 모르면 None이다.
    pub async fn read_write_watch(
        &self,
        node: NodeId,
        addr: &str,
        timeout: Duration,
        request: crate::ransomware::WriteWatchRequest,
    ) -> Result<Option<crate::ransomware::WriteWatchReply>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(request.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.read_write_watch(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)의 실행 기록을 PCR 10 quote와 함께 읽는다(계획 170-2). 그 노드가 이 RPC를 모르면 None,
    /// 읽지 못하면 `failed_precondition`이다.
    pub async fn read_exec_log(
        &self,
        node: NodeId,
        addr: &str,
        timeout: Duration,
        request: crate::exec_log::ExecLogRequest,
    ) -> Result<Option<crate::exec_log::ExecLogReply>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(request.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.read_exec_log(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)의 로그를 읽는다(계획 138-1). 그 노드가 이 RPC를 모르거나 journald가 없으면 Unavailable,
    /// 묻지 못하면 Unreachable이다.
    pub async fn read_logs(
        &self,
        node: NodeId,
        addr: &str,
        query: orbivisor_types::logs::NodeLogQuery,
        timeout: Duration,
    ) -> Result<orbivisor_types::logs::NodeLogs, orbivisor_types::logs::LogsError> {
        self.send_bulk(addr, |mut client| {
            let mut req = Request::new(query.clone());
            req.set_timeout(timeout);
            addressed(&mut req, Some(node));
            async move { within(timeout, client.read_logs(req)).await }
        })
        .await
        .map(tonic::Response::into_inner)
        .map_err(crate::logs::from_status)
    }

    /// 노드 `node`(첫 링크 `addr`)의 로그 출처 목록(계획 138-1). 오류는 [`Self::read_logs`]와 같다.
    pub async fn log_sources(
        &self,
        node: NodeId,
        addr: &str,
        timeout: Duration,
    ) -> Result<Vec<orbivisor_types::logs::NodeLogSourceInfo>, orbivisor_types::logs::LogsError>
    {
        self.send_bulk(addr, |mut client| {
            let mut req = Request::new(crate::logs::LogSourcesRequest {});
            req.set_timeout(timeout);
            addressed(&mut req, Some(node));
            async move { within(timeout, client.log_sources(req)).await }
        })
        .await
        .map(|r| r.into_inner().sources)
        .map_err(crate::logs::from_status)
    }

    /// 노드 `node`(첫 링크 `addr`)와 그 게스트들 가운데 OS가 `os`인 것에 설치된 패키지의 이름(계획 199)
    pub async fn os_packages(
        &self,
        node: NodeId,
        addr: &str,
        os: &str,
        timeout: Duration,
    ) -> Result<crate::os_packages::OsPackagesReply, Status> {
        self.send_bulk(addr, |mut client| {
            let mut req = Request::new(crate::os_packages::OsPackagesRequest { os: os.into() });
            req.set_timeout(timeout);
            addressed(&mut req, Some(node));
            async move { within(timeout, client.os_packages(req)).await }
        })
        .await
        .map(|r| r.into_inner())
    }

    /// 노드 `node`(첫 링크 `addr`)의 보안 공지를 CVE의 설명까지 읽는다.
    pub async fn os_patches(
        &self,
        node: NodeId,
        addr: &str,
        timeout: Duration,
    ) -> Result<Option<orbivisor_types::os_patch::OsPatchReport>, Status> {
        self.send_bulk(addr, |mut client| {
            let mut req = Request::new(crate::os_packages::OsPatchesRequest {});
            req.set_timeout(timeout);
            addressed(&mut req, Some(node));
            async move { within(timeout, client.os_patches(req)).await }
        })
        .await
        .map(|r| r.into_inner().report)
    }

    /// 노드 `node`(첫 링크 `addr`)에게서 KEK `kek_id`를 받는다(계획 103). 그 노드가 이 RPC를 모르거나(옛 노드·위트니스) 그
    /// KEK가 없으면 None이다.
    pub async fn kek_fetch(
        &self,
        node: NodeId,
        addr: &str,
        kek_id: &str,
        timeout: Duration,
    ) -> Result<Option<[u8; 32]>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(crate::keys::KekFetchRequest {
                    kek_id: kek_id.to_string(),
                });
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.kek_fetch(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => reply
                .into_inner()
                .key
                .try_into()
                .map(Some)
                .map_err(|_| Status::internal("the key is not 32 bytes")),
            Err(s) if matches!(s.code(), Code::Unimplemented | Code::NotFound) => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)에게 자기 BMC를 한 번 읽어 보라고 한다(계획 82-5). 그 노드가 이 RPC를 모르면 None이다.
    /// BMC 설정이 없으면 `failed_precondition`이다.
    pub async fn test_bmc(
        &self,
        node: NodeId,
        addr: &str,
        timeout: Duration,
    ) -> Result<Option<orbivisor_types::hardware::BmcTest>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(BmcTestRequest {});
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.test_bmc(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)에 리더가 읽은 PDU 전력을 보낸다(계획 123 §6). 그 노드가 이 RPC를 모르면 None이다.
    pub async fn pdu_power(
        &self,
        node: NodeId,
        addr: &str,
        reading: orbivisor_types::pdu::PduPowerReading,
        timeout: Duration,
    ) -> Result<Option<()>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(reading);
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.pdu_power(req)).await }
            })
            .await;
        match reply {
            Ok(_) => Ok(Some(())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// Raft 구성원 `node`(첫 링크 `addr`)에서 설정 이력을 읽는다(계획 73 — 관찰 노드의 API가 쓴다). 그 노드가 이 RPC를
    /// 모르면(옛 노드) None이다.
    pub async fn read_history(
        &self,
        node: NodeId,
        addr: &str,
        request: crate::history::HistoryRequest,
        timeout: Duration,
    ) -> Result<Option<Vec<orbivisor_types::history::HistoryRecord>>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(request.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.read_history(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner().records)),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// Raft 구성원 `node`(첫 링크 `addr`)에서 계량 곁 장부 한 쪽을 읽는다(계획 87-2 메우기). 그 노드가 이 RPC를 모르면 None이다.
    pub async fn read_metering_range(
        &self,
        node: NodeId,
        addr: &str,
        request: crate::metering::MeteringRangeRequest,
        timeout: Duration,
    ) -> Result<Option<orbivisor_cluster::metering::MeteringPage>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(request.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.read_metering_range(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// Raft 구성원 `node`(첫 링크 `addr`)의 계량 곁 장부를 질의로 읽는다(계획 87-4 — 관찰 노드·빈 구간이 있는 구성원의
    /// 질의). 그 노드가 이 RPC를 모르면 None이다.
    pub async fn read_ledger(
        &self,
        node: NodeId,
        addr: &str,
        request: orbivisor_cluster::metering::LedgerRead,
        timeout: Duration,
    ) -> Result<Option<orbivisor_cluster::metering::LedgerReply>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(request.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.read_ledger(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// Raft 구성원 `node`(첫 링크 `addr`)의 곁 장부 요약과 그때의 적용 위치(계획 87 발견 2 — 구성원끼리 견준다). 그 노드가
    /// 이 RPC를 모르면 None이다.
    pub async fn read_ledger_digest(
        &self,
        node: NodeId,
        addr: &str,
        timeout: Duration,
    ) -> Result<Option<orbivisor_cluster::metering::LedgerDigest>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.read_ledger_digest(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)의 계량기가 아직 장부에 넣지 않은 시간 칸을 읽는다(계획 87-3 — 87-4 질의의 "지금 시간").
    /// 그 노드가 이 RPC를 모르면 None이다.
    pub async fn read_open_usage(
        &self,
        node: NodeId,
        addr: &str,
        request: crate::metering::OpenUsageRequest,
        timeout: Duration,
    ) -> Result<Option<crate::metering::OpenUsageReply>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(request.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.read_open_usage(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 노드 `node`(첫 링크 `addr`)의 흐름 보관을 읽는다(계획 89-5). 그 노드가 이 RPC를 모르면 None이다.
    pub async fn read_flows(
        &self,
        node: NodeId,
        addr: &str,
        request: crate::flows::ReadFlowsRequest,
        timeout: Duration,
    ) -> Result<Option<crate::flows::ReadFlowsReply>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(request.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.read_flows(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// 노드 `leader`(첫 링크 `addr`)의 fleet 캐시를 읽는다(계획 90-2). 그 노드가 이 RPC를 모르면 None이다. 리더가 아니면
    /// `failed_precondition`이다.
    pub async fn read_fleet(
        &self,
        leader: NodeId,
        addr: &str,
        request: crate::fleet::ReadFleetRequest,
        timeout: Duration,
    ) -> Result<Option<crate::fleet::ReadFleetReply>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(request.clone());
                req.set_timeout(timeout);
                addressed(&mut req, Some(leader));
                async move { within(timeout, client.read_fleet(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// mon 노드 `node`(첫 링크 `addr`)에서 Ceph 상태를 읽는다. 그 노드가 이 RPC를 모르면(옛 노드) None이다. 그
    /// 노드가 상태를 읽지 못하면(정족수 없음 등) `failed_precondition`이다.
    pub async fn ceph_status(
        &self,
        node: NodeId,
        addr: &str,
        timeout: Duration,
    ) -> Result<Option<CephReport>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(CephStatusRequest {});
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.ceph_status(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner().report)),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }

    /// mon 노드 `node`(첫 링크 `addr`)에 Ceph 관리 일 `op`를 부탁한다(계획 130). 그 노드가 이 RPC를 모르면(옛 노드) None,
    /// 명령이 실패하면 `failed_precondition`이다.
    pub async fn ceph_admin(
        &self,
        node: NodeId,
        addr: &str,
        op: &orbivisor_types::ceph::CephAdminOp,
        timeout: Duration,
    ) -> Result<Option<orbivisor_types::ceph::CephAdminReply>, Status> {
        let reply = self
            .send_bulk(addr, |mut client| {
                let mut req = Request::new(CephAdminRequest { op: op.clone() });
                req.set_timeout(timeout);
                addressed(&mut req, Some(node));
                async move { within(timeout, client.ceph_admin(req)).await }
            })
            .await;
        match reply {
            Ok(reply) => Ok(Some(reply.into_inner())),
            Err(s) if s.code() == Code::Unimplemented => Ok(None),
            Err(s) => Err(s),
        }
    }
}

/// `fut`을 `timeout`까지만 기다린다. gRPC 제한 시간은 요청을 보낸 뒤부터 재고 tonic의 연결 제한 시간은 TCP
/// 연결까지라, 받고 답하지 않는 상대(TLS 핸드셰이크에서 멈춤)에 보낸 호출은 이것이 끝낸다.
async fn within<T>(
    timeout: Duration,
    fut: impl Future<Output = Result<T, Status>>,
) -> Result<T, Status> {
    tokio::time::timeout(timeout, fut)
        .await
        .unwrap_or_else(|_| Err(Status::deadline_exceeded("timed out")))
}

/// 가려는 노드의 id(`target`)를 요청에 싣는다(받는 노드가 다른 노드면 거절한다).
fn addressed<T>(req: &mut Request<T>, target: Option<NodeId>) {
    if let Some(value) = target.and_then(|t| MetadataValue::try_from(t.0.to_string()).ok()) {
        req.metadata_mut().insert(TARGET_METADATA, value);
    }
}

/// 받는 쪽의 처리 결과는 응답 본문에 오므로 gRPC 상태는 전송·권한 문제다.
fn unreachable(s: Status) -> IncomingError {
    IncomingError::Unavailable(s.message().to_string())
}

/// [`unreachable`]과 같되 복제 RPC의 오류
fn replica_unreachable(s: Status) -> ReplicaError {
    ReplicaError::Unavailable(s.message().to_string())
}

#[derive(Debug, thiserror::Error)]
pub enum ConsoleError {
    #[error("the VM is not running on that node")]
    NotRunning,
    #[error("cannot open the console: {0}")]
    Unavailable(String),
}

/// 다른 노드의 VM 콘솔 연결
pub struct ConsoleStream {
    sender: ConsoleSender,
    receiver: ConsoleReceiver,
}

impl ConsoleStream {
    /// VNC로 보낸다. 연결이 끝났으면 false다.
    pub async fn send(&self, data: Bytes) -> bool {
        self.sender.send(data).await
    }

    /// VNC가 보낸 다음 바이트. 연결이 끝났으면 `None`이다.
    pub async fn recv(&mut self) -> Option<Bytes> {
        self.receiver.recv().await
    }

    /// 보내는 쪽과 받는 쪽으로 나눈다(두 방향을 따로 돌릴 때).
    pub fn into_split(self) -> (ConsoleSender, ConsoleReceiver) {
        (self.sender, self.receiver)
    }
}

/// 콘솔 연결의 보내는 쪽
pub struct ConsoleSender {
    tx: tokio::sync::mpsc::Sender<Bytes>,
}

impl ConsoleSender {
    /// VNC로 보낸다. 연결이 끝났으면 false다.
    pub async fn send(&self, data: Bytes) -> bool {
        self.tx.send(data).await.is_ok()
    }
}

/// 콘솔 연결의 받는 쪽
pub struct ConsoleReceiver {
    inbound: Streaming<Bytes>,
}

impl ConsoleReceiver {
    /// VNC가 보낸 다음 바이트. 연결이 끝났으면 `None`이다.
    pub async fn recv(&mut self) -> Option<Bytes> {
        self.inbound.message().await.ok().flatten()
    }
}

/// 관찰 노드가 투표 멤버에 거는 Follow(control 채널). 여는 데(응답 헤더까지) 3초를 넘기면 실패이고, 연 뒤에는
/// 제한 시간 없이 이어진다. 끊긴 연결은 keepalive가, 멈춘 스트림은 복제본이(진행 3초 없음) 알아챈다.
#[async_trait]
impl FollowClient for Peers {
    async fn follow(
        &self,
        to: NodeId,
        addr: &str,
        since: u64,
    ) -> Result<BoxStream<'static, Result<FollowFrame, ClusterError>>, ClusterError> {
        let unreachable = |s: Status| ClusterError::Unreachable(s.message().to_string());
        let reply = self
            .send_control(addr, Counts::All, |mut client| {
                let mut req = Request::new(FollowRequest { since });
                addressed(&mut req, Some(to));
                async move {
                    tokio::time::timeout(FOLLOW_OPEN_TIMEOUT, client.follow(req))
                        .await
                        .unwrap_or_else(|_| {
                            Err(Status::deadline_exceeded(format!(
                                "the follow stream did not open within {FOLLOW_OPEN_TIMEOUT:?}"
                            )))
                        })
                }
            })
            .await;
        let frames = reply.map_err(unreachable)?.into_inner();
        Ok(frames.map(move |f| f.map_err(unreachable)).boxed())
    }
}

#[async_trait]
impl Forwarder for Peers {
    async fn forward(
        &self,
        leader: NodeId,
        addr: &str,
        req: LeaderRequest,
    ) -> Result<u64, ClusterError> {
        self.leader_request_to(addr, Some(leader), req).await
    }
}

/// gRPC로 가는 Raft 네트워크. `Cluster::open`에 넘긴다. `OrbNode::addr()`(첫 링크)는 노드의 클러스터 주소이고,
/// 링크는 링크 책에서, 책을 붙이기 전에는 멤버십의 `OrbNode.addrs`에서 고른다(다른 호출과 같은 목록이어야 링크
/// 선택이 처음부터 다시 세지 않는다). openraft가 제한 시간(`hard_ttl`)에 버린 RPC는 링크의 제한 시간 초과로 센다.
#[derive(Clone)]
pub struct GrpcNetwork {
    peers: Arc<Peers>,
}

impl GrpcNetwork {
    pub fn new(peers: Arc<Peers>) -> Self {
        Self { peers }
    }
}

impl RaftNetworkFactory<TypeConfig> for GrpcNetwork {
    type Network = GrpcConnection;

    async fn new_client(&mut self, target: NodeId, node: &OrbNode) -> GrpcConnection {
        GrpcConnection {
            target,
            addr: node.addr().to_string(),
            links: node.addrs.clone(),
            peers: self.peers.clone(),
        }
    }
}

pub struct GrpcConnection {
    target: NodeId,
    addr: String,
    links: Vec<String>,
    peers: Arc<Peers>,
}

type RpcResult<T, E = openraft::error::Infallible> =
    Result<T, RPCError<NodeId, OrbNode, RaftError<NodeId, E>>>;

/// 연결하지 못한 것과 권한이 없는 것(멤버에서 빠진 노드)은 `Unreachable`로 돌려 openraft가 잠시
/// 쉬었다가 다시 시도하게 한다.
fn rpc_error<E: std::error::Error>(s: Status) -> RPCError<NodeId, OrbNode, RaftError<NodeId, E>> {
    if matches!(
        s.code(),
        Code::Unavailable | Code::PermissionDenied | Code::Unauthenticated
    ) {
        RPCError::Unreachable(Unreachable::new(&s))
    } else {
        RPCError::Network(NetworkError::new(&s))
    }
}

impl GrpcConnection {
    fn request<T>(&self, message: T, option: &RPCOption) -> Request<T> {
        let mut req = Request::new(message);
        req.set_timeout(option.hard_ttl());
        addressed(&mut req, Some(self.target));
        req
    }

    /// 대상 노드의 링크 목록
    fn links(&self) -> Vec<String> {
        self.peers.node_links(&self.addr, || self.links.clone())
    }

    /// `rpc`를 보낸다. 연결하지 못하면 다른 링크로 다시 보내므로, 링크가 둘 이상이면 보낼 때마다 복사한다.
    async fn send<T: Clone, R, F, Fut>(
        &self,
        rpc: T,
        option: &RPCOption,
        mut call: F,
    ) -> Result<R, Status>
    where
        F: FnMut(PeerClient<Channel>, Request<T>) -> Fut,
        Fut: Future<Output = Result<R, Status>>,
    {
        let links = self.links();
        let again = links.len() > 1;
        let mut rpc = Some(rpc);
        self.peers
            .send(Lane::Control, &self.addr, &links, Counts::All, |client| {
                let message = if again { rpc.clone() } else { rpc.take() };
                let message = message.expect("a single link is tried once");
                call(client, self.request(message, option))
            })
            .await
    }
}

impl RaftNetwork<TypeConfig> for GrpcConnection {
    async fn append_entries(
        &mut self,
        rpc: AppendEntriesRequest<TypeConfig>,
        option: RPCOption,
    ) -> RpcResult<AppendEntriesResponse<NodeId>> {
        let reply = self
            .send(rpc, &option, |mut client, req| async move {
                client.append_entries(req).await
            })
            .await;
        let reply = reply.map_err(rpc_error)?.into_inner();
        reply.map_err(|e| RPCError::RemoteError(RemoteError::new(self.target, e)))
    }

    async fn install_snapshot(
        &mut self,
        rpc: InstallSnapshotRequest<TypeConfig>,
        option: RPCOption,
    ) -> RpcResult<InstallSnapshotResponse<NodeId>, InstallSnapshotError> {
        let reply = self
            .send(rpc, &option, |mut client, req| async move {
                client.install_snapshot(req).await
            })
            .await;
        let reply = reply.map_err(rpc_error)?.into_inner();
        reply.map_err(|e| RPCError::RemoteError(RemoteError::new(self.target, e)))
    }

    async fn vote(
        &mut self,
        rpc: VoteRequest<NodeId>,
        option: RPCOption,
    ) -> RpcResult<VoteResponse<NodeId>> {
        let reply = self
            .send(rpc, &option, |mut client, req| async move {
                client.vote(req).await
            })
            .await;
        let reply = reply.map_err(rpc_error)?.into_inner();
        reply.map_err(|e| RPCError::RemoteError(RemoteError::new(self.target, e)))
    }
}

/// 내려받기 흐름(머리 하나 뒤 조각)을 받아 머리와 조각 채널로 바꾼다. 머리는 `open_timeout` 안에 와야 한다. 받는 쪽이
/// 채널을 버리면 흐름을 버린다(gRPC 취소 → 주는 노드가 읽기를 멈춘다).
async fn relay_chunks(
    mut chunks: tonic::Streaming<FileRestoreChunk>,
    open_timeout: Duration,
    unreachable: fn(&str) -> FileRestoreFault,
) -> Result<(DownloadHead, DownloadStream), FileRestoreFault> {
    let first = tokio::time::timeout(open_timeout, chunks.message())
        .await
        .map_err(|_| unreachable("timed out"))?;
    let head = match first {
        Ok(Some(FileRestoreChunk::Head(head))) => head,
        Ok(Some(FileRestoreChunk::Fault(f))) => return Err(f),
        Ok(_) => return Err(unreachable("the download ended early")),
        Err(s) => return Err(unreachable(s.message())),
    };
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    tokio::spawn(async move {
        loop {
            let piece = match chunks.message().await {
                Ok(Some(FileRestoreChunk::Data(d))) => Ok(DownloadPiece::Data(d)),
                Ok(Some(FileRestoreChunk::Done { entries })) => {
                    let _ = tx.send(Ok(DownloadPiece::Done { entries })).await;
                    return;
                }
                Ok(Some(FileRestoreChunk::Failed(m))) => Err(m),
                Ok(Some(_)) => Err("unexpected download message".to_string()),
                Ok(None) => Err("the download ended early".to_string()),
                Err(s) => Err(s.message().to_string()),
            };
            let end = piece.is_err();
            if tx.send(piece).await.is_err() || end {
                return;
            }
        }
    });
    Ok((head, rx))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 제어 채널은 끊긴 연결을 `fence_after`(fast 10초)보다 훨씬 짧게 버리고, 대량 채널은 큰 전송 중 ping이 늦어도 끊지
    /// 않게 길게 둔다(계획 117 실험실 — 16초 끊김 뒤 Raft가 30초에야 이어짐).
    #[test]
    fn the_control_lane_drops_dead_connections_within_seconds() {
        let (interval, wait) = keepalive(Lane::Control);
        assert!(interval + wait <= Duration::from_secs(5));
        assert_eq!(
            keepalive(Lane::Bulk),
            (KEEPALIVE_INTERVAL, KEEPALIVE_TIMEOUT)
        );
    }
}
