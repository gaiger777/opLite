//! 클러스터 사이 옮기기 통로(계획 90-6 — 설계 §8.2).
//!
//! - **원본 쪽**([`Tunnel`]): 채널마다 유닉스 소켓 `{run_dir}/fleet/<task>/<채널>.sock`(0600)을 듣는다. QEMU(메모리·NBD 미러)가
//!   연결하면 연결마다 대상 클러스터에 `GET /fleet/incoming/{vm}/tunnel/{채널}`을 HTTPS Upgrade(`orbivisor-tunnel/1`, 원격
//!   토큰 + 표)로 보낸다. 주소는 `endpoints` 차례로 3초씩 — 대상 노드 API가 앞, 원격 URL이 뒤. 101이면 두 바이트 흐름을 잇고
//!   채널마다 바이트를 세며 방향마다 토큰 버킷으로 대역폭을 묶는다. 한쪽이 쓰기를 닫으면 다른 쪽 쓰기도 닫고(반쯤 닫힘),
//!   오류면 양쪽을 닫는다.
//! - **대상 쪽**([`tunnel`] 끝점): 토큰(그 VM의 `vm.fleet_move`)·표·`incoming` 기록을 확인하고, 받은 노드가 대상 노드 T면
//!   `{run_dir}/fleet-in/<vm>/<채널>.sock`에, 아니면 피어 RPC `FleetTunnel`로 T에 이은 뒤 101로 답한다. T는 표·기록을 다시
//!   보고([`FleetTunnels`]) 예약마다 동시 연결 16개까지 받는다(429 `too_many_channels`).
//!
//! 통로 경로는 OpenAPI 밖이다(날 바이트 Upgrade).

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::header::{CONNECTION, UPGRADE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use hyper_util::rt::TokioIo;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::{FleetTunnelRequest, FleetTunnelSource, TunnelEnd, TunnelRefusal};
use orbivisor_types::authz::Privilege;
use orbivisor_types::fleet_move::{
    FleetIncomingState, MAX_TUNNEL_CHANNELS, TICKET_HEADER, TUNNEL_PROTOCOL, valid_channel,
};
use orbivisor_types::node::FLEET_MIGRATE;
use orbivisor_types::vm::{Vm, VmSpec};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::AbortHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::auth::{Principal, unix_now};
use crate::cluster::require_feature;
use crate::error::ApiError;
use crate::remote_client::{NO_UPGRADE, RemoteClient, RemoteError};
use crate::state::AppState;

/// 주소 하나에 통로를 여는(TCP·TLS·101) 시간(설계 §8.2)
pub const CONNECT_EACH: Duration = Duration::from_secs(3);

/// 대상 노드가 받을 볼륨을 아직 만드는 중이라는 거절(502)의 글. 원본은 다 만들 때까지 다시 연다.
pub(crate) const STILL_PREPARING: &str = "still being prepared by the target node";

/// 만드는 중이면 이만큼 뒤에 다시 연다.
const PREPARE_RETRY: Duration = Duration::from_secs(1);

/// 만들기를 이만큼까지 기다린다(1 TiB를 0으로 채우는 데 150 MiB/s로 두 시간쯤). 대상의 풀이 멈춰도 VM을 끝없이 붙잡지 않는다.
const PREPARE_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);
/// 한 번에 옮기는 조각
const CHUNK: usize = 64 * 1024;

// ---------------------------------------------------------------------------------------------------------------
// 대역폭(토큰 버킷)·바이트 잇기
// ---------------------------------------------------------------------------------------------------------------

/// 토큰 버킷: 초마다 `rate`바이트, 쌓이는 것은 `burst`까지. 모자라면 빚을 지고 그만큼 잔다(함께 쓰는 연결들이 빚을
/// 나눠 진다 — 합이 `rate`를 넘지 않는다).
pub(crate) struct Bucket {
    rate: f64,
    burst: f64,
    state: Mutex<(f64, Instant)>,
}

impl Bucket {
    /// 초마다 `rate`바이트(0이면 없음)
    pub(crate) fn new(rate: u64) -> Option<Self> {
        (rate > 0).then(|| {
            let rate = rate as f64;
            let burst = (rate / 10.0).max(CHUNK as f64);
            Self {
                rate,
                burst,
                state: Mutex::new((burst, Instant::now())),
            }
        })
    }

    /// `n`바이트를 보내도 될 때까지 기다린다.
    pub(crate) async fn take(&self, n: usize) {
        let wait = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let refill = now.duration_since(s.1).as_secs_f64() * self.rate;
            s.0 = (s.0 + refill).min(self.burst) - n as f64;
            s.1 = now;
            (s.0 < 0.0).then(|| Duration::from_secs_f64(-s.0 / self.rate))
        };
        if let Some(wait) = wait {
            tokio::time::sleep(wait).await;
        }
    }
}

/// 한 방향을 옮긴다: `r`이 EOF면 `w`의 쓰기를 닫고 끝난다(반쯤 닫힘). 옮긴 바이트를 `count`에 더한다.
async fn pump<R, W>(
    mut r: R,
    mut w: W,
    count: Option<&AtomicU64>,
    bucket: Option<&Bucket>,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = r.read(&mut buf).await?;
        if n == 0 {
            return w.shutdown().await;
        }
        if let Some(b) = bucket {
            b.take(n).await;
        }
        w.write_all(&buf[..n]).await?;
        if let Some(c) = count {
            c.fetch_add(n as u64, Ordering::Relaxed);
        }
    }
}

/// 한 방향의 바이트 수와 대역폭
#[derive(Clone, Copy, Default)]
pub(crate) struct Meter<'a> {
    pub count: Option<&'a AtomicU64>,
    pub bucket: Option<&'a Bucket>,
}

/// 두 바이트 연결을 잇는다: 한쪽 읽기가 EOF면 다른 쪽 쓰기를 닫고 반대 방향은 계속 흐른다. 두 방향이 모두 끝나거나
/// 어느 쪽이든 오류면 끝난다(오류면 두 연결을 버려 양쪽이 닫힌다).
pub(crate) async fn splice<A, B>(a: A, b: B, a_to_b: Meter<'_>, b_to_a: Meter<'_>) -> io::Result<()>
where
    A: AsyncRead + AsyncWrite,
    B: AsyncRead + AsyncWrite,
{
    let (ar, aw) = tokio::io::split(a);
    let (br, bw) = tokio::io::split(b);
    tokio::try_join!(
        pump(ar, bw, a_to_b.count, a_to_b.bucket),
        pump(br, aw, b_to_a.count, b_to_a.bucket)
    )
    .map(|_| ())
}

// ---------------------------------------------------------------------------------------------------------------
// 원본 쪽
// ---------------------------------------------------------------------------------------------------------------

/// 통로가 이을 곳
pub struct TunnelTarget {
    /// 원격 클러스터의 클라이언트(저장한 CA·토큰 — 주소는 `endpoints`로 바꿔 쓴다)
    pub client: RemoteClient,
    /// 시도할 주소(앞이 먼저 — [`tunnel_endpoints`])
    pub endpoints: Vec<String>,
    /// 옮기는 VM
    pub vm: Uuid,
    /// 예약이 준 통로 표
    pub ticket: String,
    /// 방향마다 초당 바이트(0 = 제한 없음)
    pub bandwidth: u64,
}

/// 예약이 준 주소 뒤에 원격 URL을 붙인다(같은 것은 한 번만)
pub fn tunnel_endpoints(reserved: &[String], remote_url: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in reserved.iter().map(String::as_str).chain([remote_url]) {
        let e = e.trim_end_matches('/');
        if !e.is_empty() && !out.iter().any(|o| o == e) {
            out.push(e.to_string());
        }
    }
    out
}

/// 채널 하나가 옮긴 바이트
#[derive(Debug, Default)]
pub struct ChannelBytes {
    /// 대상 쪽으로 보낸 바이트
    pub sent: AtomicU64,
    /// 대상 쪽에서 받은 바이트
    pub received: AtomicU64,
    /// 지금 열린 연결 수
    pub open: AtomicU64,
}

struct Shared {
    target: TunnelTarget,
    channels: Mutex<BTreeMap<String, Arc<ChannelBytes>>>,
    up: Option<Bucket>,
    down: Option<Bucket>,
    last_error: Mutex<Option<String>>,
    tasks: Mutex<Vec<AbortHandle>>,
}

impl Shared {
    fn counter(&self, channel: &str) -> Arc<ChannelBytes> {
        self.channels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(channel.to_string())
            .or_default()
            .clone()
    }

    fn keep(&self, task: AbortHandle) {
        let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        tasks.retain(|t| !t.is_finished());
        tasks.push(task);
    }

    /// `endpoints`를 차례로 3초씩 시도한다. 원격이 상태로 답하면(표·예약 거절·상한) 다른 주소도 같으므로 그친다 —
    /// 닿지 못함·TLS·Upgrade를 넘기지 않는 앞단만 다음 주소로. 대상이 볼륨을 만드는 중이면 `None`이다.
    async fn try_connect(
        &self,
        channel: &str,
    ) -> Result<Option<crate::remote_client::RemoteUpgraded>, String> {
        let path = format!("/fleet/incoming/{}/tunnel/{channel}", self.target.vm);
        let mut errors = Vec::new();
        for endpoint in &self.target.endpoints {
            let mut headers = HeaderMap::new();
            headers.insert(
                TICKET_HEADER,
                HeaderValue::from_str(&self.target.ticket)
                    .map_err(|_| "the tunnel ticket is not a valid header value".to_string())?,
            );
            let client = match self.target.client.at(endpoint) {
                Ok(c) => c,
                Err(e) => {
                    errors.push(format!("{endpoint}: {e}"));
                    continue;
                }
            };
            match tokio::time::timeout(
                CONNECT_EACH,
                client.upgrade(&path, headers, TUNNEL_PROTOCOL),
            )
            .await
            {
                Ok(Ok(io)) => return Ok(Some(io)),
                Ok(Err(RemoteError::Status(_, m))) if m.contains(STILL_PREPARING) => {
                    return Ok(None);
                }
                Ok(Err(RemoteError::Status(status, message))) if message != NO_UPGRADE => {
                    errors.push(format!("{endpoint}: HTTP {status}: {message}"));
                    break;
                }
                Ok(Err(e)) => errors.push(format!("{endpoint}: {e}")),
                Err(_) => errors.push(format!("{endpoint}: timed out")),
            }
        }
        Err(format!(
            "cannot open the tunnel channel {channel:?}: {}",
            errors.join("; ")
        ))
    }

    /// 채널을 연다. 대상이 볼륨을 만드는 동안은 기다린다(통로를 버리면 멈춘다).
    async fn connect(&self, channel: &str) -> Result<crate::remote_client::RemoteUpgraded, String> {
        let deadline = Instant::now() + PREPARE_LIMIT;
        while Instant::now() < deadline {
            if let Some(io) = self.try_connect(channel).await? {
                return Ok(io);
            }
            tokio::time::sleep(PREPARE_RETRY).await;
        }
        Err(format!(
            "cannot open the tunnel channel {channel:?}: the volume was {STILL_PREPARING} after {} minutes",
            PREPARE_LIMIT.as_secs() / 60
        ))
    }

    /// 로컬 연결 하나를 대상에 잇는다. 잇지 못하면 로컬 연결을 닫는다(QEMU가 실패를 본다).
    async fn carry(self: Arc<Self>, channel: String, local: UnixStream) {
        let bytes = self.counter(&channel);
        let remote = match self.connect(&channel).await {
            Ok(io) => io,
            Err(e) => {
                tracing::warn!(vm = %self.target.vm, error = %e, "fleet tunnel");
                *self.last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                return;
            }
        };
        bytes.open.fetch_add(1, Ordering::Relaxed);
        let result = splice(
            local,
            remote,
            Meter {
                count: Some(&bytes.sent),
                bucket: self.up.as_ref(),
            },
            Meter {
                count: Some(&bytes.received),
                bucket: self.down.as_ref(),
            },
        )
        .await;
        bytes.open.fetch_sub(1, Ordering::Relaxed);
        if let Err(e) = result {
            let e = format!("the tunnel channel {channel:?} broke: {e}");
            tracing::info!(vm = %self.target.vm, error = %e, "fleet tunnel");
            *self.last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
        }
    }
}

/// 원본 노드의 통로(Task 하나). 버리면 듣기와 열린 연결을 모두 끊고 소켓 디렉터리를 지운다.
pub struct Tunnel {
    dir: PathBuf,
    shared: Arc<Shared>,
}

impl Tunnel {
    /// `{run_dir}/fleet/<task>`(0700)를 만든다. 채널은 [`Tunnel::channel`]로 연다.
    pub fn open(run_dir: &FsPath, task: Uuid, target: TunnelTarget) -> io::Result<Self> {
        let dir = run_dir.join("fleet").join(task.to_string());
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::create_dir_all(&dir)?;
        set_mode(&dir, 0o700)?;
        let bandwidth = target.bandwidth;
        Ok(Self {
            dir,
            shared: Arc::new(Shared {
                target,
                channels: Mutex::default(),
                up: Bucket::new(bandwidth),
                down: Bucket::new(bandwidth),
                last_error: Mutex::default(),
                tasks: Mutex::default(),
            }),
        })
    }

    /// 채널 `name`의 유닉스 소켓(0600)을 열고 그 경로를 돌려준다. 소켓에 연결이 올 때마다 대상에 통로 연결을 연다.
    pub fn channel(&self, name: &str) -> io::Result<PathBuf> {
        if !valid_channel(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid tunnel channel {name:?}"),
            ));
        }
        let path = self.dir.join(format!("{name}.sock"));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        set_mode(&path, 0o600)?;
        let shared = self.shared.clone();
        let name = name.to_string();
        let accept = tokio::spawn(async move {
            while let Ok((local, _)) = listener.accept().await {
                let conn = tokio::spawn(shared.clone().carry(name.clone(), local));
                shared.keep(conn.abort_handle());
            }
        });
        self.shared.keep(accept.abort_handle());
        Ok(path)
    }

    /// 채널마다 옮긴 바이트(보냄, 받음)
    pub fn bytes(&self) -> BTreeMap<String, (u64, u64)> {
        self.shared
            .channels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    (
                        v.sent.load(Ordering::Relaxed),
                        v.received.load(Ordering::Relaxed),
                    ),
                )
            })
            .collect()
    }

    /// 모든 채널이 대상 쪽으로 보낸 바이트(진행률)
    pub fn sent(&self) -> u64 {
        self.bytes().values().map(|(s, _)| s).sum()
    }

    /// 지금 열린 통로 연결 수
    pub fn open_connections(&self) -> u64 {
        self.shared
            .channels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|c| c.open.load(Ordering::Relaxed))
            .sum()
    }

    /// 마지막으로 통로를 열지 못했거나 끊긴 까닭
    pub fn last_error(&self) -> Option<String> {
        self.shared
            .last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        for t in self
            .shared
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            t.abort();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn set_mode(path: &FsPath, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

// ---------------------------------------------------------------------------------------------------------------
// 대상 쪽
// ---------------------------------------------------------------------------------------------------------------

/// 대상 노드의 통로 받는 끝(API 끝점과 피어 RPC `FleetTunnel`이 함께 쓴다): 받는 소켓 `{run_dir}/fleet-in/<vm>/<채널>.sock`
/// (90-7이 받는 QEMU·NBD 서버를 그 자리에 띄운다)에 잇고, 예약마다 열린 연결을 [`MAX_TUNNEL_CHANNELS`]까지 센다.
pub struct FleetTunnels {
    cluster: Arc<Cluster>,
    node: Uuid,
    run_dir: PathBuf,
    open: Arc<Mutex<HashMap<Uuid, usize>>>,
    /// 꺼진 채 옮기기 채널(`nbd:<i>`·`file:*`)을 받는 것(계획 90-8 — 이 노드의 Task 실행기가 건다)
    receiver: Mutex<Option<Arc<crate::tasks::fleet_receive::FleetReceiver>>>,
}

/// 열린 통로 연결 하나의 자리(버리면 센 것을 돌려놓는다)
struct Slot {
    vm: Uuid,
    open: Arc<Mutex<HashMap<Uuid, usize>>>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = open.get_mut(&self.vm) {
            *n -= 1;
            if *n == 0 {
                open.remove(&self.vm);
            }
        }
    }
}

impl FleetTunnels {
    /// `run_dir`은 드라이버의 실행 디렉터리(opld `run_dir`)
    pub fn new(cluster: Arc<Cluster>, node: Uuid, run_dir: PathBuf) -> Self {
        Self {
            cluster,
            node,
            run_dir,
            open: Arc::default(),
            receiver: Mutex::default(),
        }
    }

    /// 꺼진 채 옮기기 채널을 받는 것을 건다(나중에 건 것이 이긴다 — 실행기를 다시 띄움).
    pub(crate) fn set_receiver(&self, receiver: Arc<crate::tasks::fleet_receive::FleetReceiver>) {
        *self.receiver.lock().unwrap_or_else(|e| e.into_inner()) = Some(receiver);
    }

    /// 받는 소켓 자리 `{run_dir}/fleet-in/<vm>/<채널>.sock`
    pub fn socket_path(&self, vm: Uuid, channel: &str) -> PathBuf {
        self.run_dir
            .join("fleet-in")
            .join(vm.to_string())
            .join(format!("{channel}.sock"))
    }

    /// 이 노드의 받는 소켓에 잇는다(표·기록은 부르는 쪽이 확인했다).
    async fn connect(&self, vm: Uuid, channel: &str) -> Result<TunnelEnd, TunnelRefusal> {
        let slot = {
            let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
            let n = open.entry(vm).or_default();
            if *n >= MAX_TUNNEL_CHANNELS {
                return Err(TunnelRefusal::Busy(format!(
                    "the reservation of VM {vm} already has {MAX_TUNNEL_CHANNELS} tunnel connections"
                )));
            }
            *n += 1;
            Slot {
                vm,
                open: self.open.clone(),
            }
        };
        // 꺼진 채 옮기기 채널(계획 90-8)은 받는 소켓이 아니라 이 노드가 스스로 받는다(쓰기 `qemu-nbd`·파일).
        if orbivisor_types::fleet_move::cold_channel(channel).is_some() {
            let receiver = self
                .receiver
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .ok_or_else(|| {
                    TunnelRefusal::Unavailable(
                        "this node cannot receive the disks of a stopped move".into(),
                    )
                })?;
            let record = self
                .cluster
                .get::<VmSpec>(vm)
                .map_err(|e| TunnelRefusal::Unavailable(e.to_string()))?
                .ok_or_else(|| TunnelRefusal::Gone(format!("VM {vm}: there is no reservation")))?;
            let dir = self.socket_path(vm, channel);
            let dir = dir.parent().unwrap_or(&self.run_dir);
            let (stream, held) = receiver.open(&record, channel, dir).await?;
            return Ok(TunnelEnd {
                stream,
                slot: Box::new((slot, held)),
            });
        }
        let stream = UnixStream::connect(self.socket_path(vm, channel))
            .await
            .map_err(|e| {
                TunnelRefusal::Unavailable(format!(
                    "the target node does not listen on tunnel channel {channel:?} of VM {vm}: {e}"
                ))
            })?;
        Ok(TunnelEnd {
            stream,
            slot: Box::new(slot),
        })
    }
}

#[async_trait::async_trait]
impl FleetTunnelSource for FleetTunnels {
    async fn open(&self, req: &FleetTunnelRequest) -> Result<TunnelEnd, TunnelRefusal> {
        let vm = verify(&self.cluster, req.vm, &req.channel, &req.ticket, unix_now())?;
        if vm.status.node != Some(self.node) {
            return Err(TunnelRefusal::Gone(format!(
                "VM {} is not received on this node",
                req.vm
            )));
        }
        self.connect(req.vm, &req.channel).await
    }
}

/// 통로 연결 하나를 확인한다: 채널 이름, 그 VM의 예약(`incoming`, 되돌리는 중 아님), 표(그 VM·Task·채널, 지나지 않음,
/// 기록의 표 id와 같음).
fn verify(
    cluster: &Cluster,
    id: Uuid,
    channel: &str,
    ticket: &str,
    now: u64,
) -> Result<Vm, TunnelRefusal> {
    let gone = |m: &str| TunnelRefusal::Gone(format!("VM {id}: {m}"));
    if !valid_channel(channel) {
        return Err(TunnelRefusal::Forbidden(format!(
            "invalid tunnel channel {channel:?}"
        )));
    }
    let vm = cluster
        .get::<VmSpec>(id)
        .map_err(|e| TunnelRefusal::Unavailable(e.to_string()))?
        .ok_or_else(|| gone("there is no reservation (it was aborted or never made)"))?;
    let incoming = vm
        .status
        .incoming
        .as_ref()
        .ok_or_else(|| gone("the VM was already committed to this cluster"))?;
    if incoming.state == FleetIncomingState::Aborting {
        return Err(gone("the reservation is being aborted"));
    }
    let key = crate::fleet_incoming::ticket_key_of(cluster)
        .ok_or_else(|| TunnelRefusal::Unavailable("the cluster has not been initialized".into()))?;
    match crate::fleet_incoming::check_ticket(&key, ticket, id, incoming.from.task, channel, now) {
        Some(t) if t == incoming.ticket_id => Ok(vm),
        _ => Err(TunnelRefusal::Forbidden(format!(
            "the tunnel ticket is not valid for VM {id} and channel {channel:?}"
        ))),
    }
}

fn refusal(r: TunnelRefusal) -> ApiError {
    match r {
        TunnelRefusal::Forbidden(m) => ApiError::new(StatusCode::FORBIDDEN, "ticket_invalid", m),
        TunnelRefusal::Gone(m) => ApiError::conflict("incoming_aborted", m),
        TunnelRefusal::Busy(m) => {
            ApiError::new(StatusCode::TOO_MANY_REQUESTS, "too_many_channels", m)
        }
        TunnelRefusal::Unavailable(m) => {
            ApiError::new(StatusCode::BAD_GATEWAY, "tunnel_unavailable", m)
        }
    }
}

/// 통로 바이트 연결(대상 노드 소켓 또는 피어 흐름)
trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

/// `GET /fleet/incoming/{vm}/tunnel/{channel}`(설계 §8.2 — OpenAPI 밖): `Upgrade: orbivisor-tunnel/1`·토큰(그 VM의
/// `vm.fleet_move`)·`X-Orbivisor-Ticket`이 맞으면 대상 노드의 받는 소켓에 잇고 101. Upgrade 머리가 없으면 426
/// `upgrade_not_passed`(앞단 프록시가 넘기지 않음), 표가 틀리면 403 `ticket_invalid`, 예약이 없거나 되돌리는 중이면 409
/// `incoming_aborted`, 상한이면 429 `too_many_channels`, 대상 소켓·노드에 닿지 못하면 502 `tunnel_unavailable`.
pub async fn tunnel(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path((id, channel)): Path<(Uuid, String)>,
    mut req: Request,
) -> Result<Response, ApiError> {
    require_feature(&state.cluster, FLEET_MIGRATE)?;
    if !valid_channel(&channel) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_channel",
            format!("invalid tunnel channel {channel:?}"),
        ));
    }
    let asked = req
        .headers()
        .get(UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case(TUNNEL_PROTOCOL));
    let on_upgrade = req
        .extensions_mut()
        .remove::<hyper::upgrade::OnUpgrade>()
        .filter(|_| asked)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::UPGRADE_REQUIRED,
                "upgrade_not_passed",
                NO_UPGRADE,
            )
        })?;
    let ticket = req
        .headers()
        .get(TICKET_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    if let Some(vm) = state.cluster.get::<VmSpec>(id)? {
        state
            .authz
            .require(&principal, Privilege::VmFleetMove, &vm)?;
    }
    let vm = verify(&state.cluster, id, &channel, &ticket, unix_now()).map_err(refusal)?;
    let node = vm
        .status
        .node
        .ok_or_else(|| refusal(TunnelRefusal::Gone(format!("VM {id} has no target node"))))?;
    // 대상 노드면 받는 소켓(자리는 잇기가 끝날 때까지 쥔다), 아니면 대상 노드로 넘기는 피어 흐름
    type Held = Box<dyn std::any::Any + Send + Sync>;
    let end: (Box<dyn Io>, Option<Held>) = if node == state.node {
        let TunnelEnd { stream, slot } = state
            .fleet_tunnels
            .connect(id, &channel)
            .await
            .map_err(refusal)?;
        (Box::new(stream), Some(slot))
    } else {
        let peers = state.peers.clone().ok_or_else(|| {
            refusal(TunnelRefusal::Unavailable(
                "this node cannot reach other nodes".into(),
            ))
        })?;
        let addr = state
            .cluster
            .members()
            .addr(NodeId(node))
            .map(str::to_string)
            .ok_or_else(|| {
                refusal(TunnelRefusal::Unavailable(format!(
                    "the target node {node} is not a member"
                )))
            })?;
        let stream = peers
            .fleet_tunnel(
                &addr,
                &FleetTunnelRequest {
                    vm: id,
                    channel: channel.clone(),
                    ticket,
                },
            )
            .await
            .map_err(refusal)?;
        (Box::new(stream), None)
    };
    tokio::spawn(async move {
        let (far, _slot) = end;
        match on_upgrade.await {
            Ok(upgraded) => {
                let _ = splice(
                    TokioIo::new(upgraded),
                    far,
                    Meter::default(),
                    Meter::default(),
                )
                .await;
            }
            Err(e) => tracing::info!(vm = %id, error = %e, "fleet tunnel upgrade failed"),
        }
    });
    Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(CONNECTION, "upgrade")
        .header(UPGRADE, TUNNEL_PROTOCOL)
        .body(Body::empty())
        .map_err(ApiError::internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_put_the_target_node_first_once() {
        assert_eq!(
            tunnel_endpoints(&["https://10.0.0.2:8006".into()], "https://b.example/"),
            ["https://10.0.0.2:8006", "https://b.example"]
        );
        assert_eq!(
            tunnel_endpoints(&["https://b.example".into()], "https://b.example/"),
            ["https://b.example"]
        );
        assert_eq!(tunnel_endpoints(&[], "https://b"), ["https://b"]);
    }

    /// 메모리 파이프 둘을 잇고 반쯤 닫힘이 건너가는지 본다: 한쪽이 쓰기를 닫으면 다른 쪽이 EOF를 읽고, 그 뒤에도 반대
    /// 방향은 흐르며, 바이트를 센다.
    #[tokio::test]
    async fn splice_carries_half_close_and_counts() {
        let (mut client, near) = tokio::io::duplex(1024);
        let (far, mut server) = tokio::io::duplex(1024);
        let (up, down) = (AtomicU64::new(0), AtomicU64::new(0));
        let joined = async {
            splice(
                near,
                far,
                Meter {
                    count: Some(&up),
                    bucket: None,
                },
                Meter {
                    count: Some(&down),
                    bucket: None,
                },
            )
            .await
        };
        let talk = async {
            client.write_all(b"hello").await.unwrap();
            client.shutdown().await.unwrap();
            let mut got = Vec::new();
            server.read_to_end(&mut got).await.unwrap();
            assert_eq!(got, b"hello");
            // 반쯤 닫힌 뒤에도 거꾸로 흐른다.
            server.write_all(b"world!").await.unwrap();
            server.shutdown().await.unwrap();
            let mut got = Vec::new();
            client.read_to_end(&mut got).await.unwrap();
            assert_eq!(got, b"world!");
        };
        let (r, ()) = tokio::join!(joined, talk);
        r.unwrap();
        assert_eq!(up.load(Ordering::Relaxed), 5);
        assert_eq!(down.load(Ordering::Relaxed), 6);
    }

    /// 한쪽이 끊기면(버림) 다른 쪽도 닫힌다.
    #[tokio::test]
    async fn splice_closes_both_when_one_side_goes_away() {
        let (mut client, near) = tokio::io::duplex(1024);
        let (far, server) = tokio::io::duplex(1024);
        let task = tokio::spawn(splice(near, far, Meter::default(), Meter::default()));
        drop(server);
        let mut got = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut got))
            .await
            .unwrap()
            .unwrap();
        assert!(got.is_empty());
        // 클라이언트 쪽 쓰기는 끊긴 상대로 가다 오류가 되고 잇기가 끝난다.
        let _ = client.write_all(&[0; 4096]).await;
        drop(client);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap()
            .ok();
    }

    /// 버킷은 쌓인 만큼 바로 주고 나머지는 초당 `rate`로 준다(멈춘 시계로 잰다).
    #[tokio::test(start_paused = true)]
    async fn bucket_limits_the_rate() {
        assert!(Bucket::new(0).is_none());
        let rate = 1 << 20;
        let bucket = Bucket::new(rate).unwrap();
        let start = Instant::now();
        for _ in 0..64 {
            bucket.take(CHUNK).await; // 4 MiB
        }
        let took = start.elapsed().as_secs_f64();
        // 첫 100 ms 몫(쌓인 것)은 기다리지 않는다.
        assert!((3.8..=4.0).contains(&took), "{took}");
    }

    #[test]
    fn refusals_become_api_errors() {
        let e = refusal(TunnelRefusal::Forbidden("x".into()));
        assert_eq!(
            (e.status, e.code),
            (StatusCode::FORBIDDEN, "ticket_invalid")
        );
        let e = refusal(TunnelRefusal::Busy("x".into()));
        assert_eq!(
            (e.status, e.code),
            (StatusCode::TOO_MANY_REQUESTS, "too_many_channels")
        );
        let e = refusal(TunnelRefusal::Gone("x".into()));
        assert_eq!(
            (e.status, e.code),
            (StatusCode::CONFLICT, "incoming_aborted")
        );
        let e = refusal(TunnelRefusal::Unavailable("x".into()));
        assert_eq!(e.code, "tunnel_unavailable");
    }
}
