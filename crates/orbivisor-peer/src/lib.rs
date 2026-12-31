//! 노드 간 통신과 클러스터 PKI.
//!
//! 노드는 gRPC(HTTP/2) over mTLS로 이야기한다. 클러스터 CA가 서명한 인증서를 가진 노드만 연결할 수
//! 있고, 서버는 상대 인증서의 노드 id가 지금 멤버인지도 확인한다. 메시지는 Rust 타입을 serde JSON으로
//! 보낸다(`build.rs`). 서비스는 Raft RPC, 리더 전달, 생존 확인, 관찰 노드의 Follow, VM 콘솔 중계, 라이브 마이그레이션
//! 받기, 로컬 디스크 복제 받기, UEFI 변수·TPM 상태 파일 보내기와 펌웨어 사본 받기, 게스트 에이전트, 감사 로그 읽기, 경보·알림 기록 읽기, 지표와 지표 기록 읽기·VM 기록 밀어 넘기기, 펜싱 방법으로 전원 읽기, 리더의 최적 배치 상태 읽기,
//! Ceph를 세울 노드의 디스크 목록과 Ceph 상태 읽기, 노드 토폴로지·하드웨어의 지금 값 읽기, VM 내보내기 파일 내려받기, 계량 곁
//! 장부 메우기, 노드 흐름 보관 읽기, 리더의 fleet 캐시 읽기, 디스크 암호화 KEK 나누기, 클러스터 사이 옮기기 통로(대상 노드로 바이트 흐름 넘기기)다.

pub mod ai;
pub mod alerts;
pub mod audit;
pub mod ceph;
pub mod certs;
mod client;
mod codec;
pub mod exec_log;
#[cfg(feature = "fault-it")]
pub mod fault;
pub mod fence;
pub mod file_restore;
pub mod firmware;
pub mod fleet;
pub mod flows;
pub mod ft;
pub mod guest;
pub mod hardware;
pub mod history;
pub mod keys;
pub mod logs;
pub mod metering;
pub mod metrics;
pub mod migration;
pub mod monitor;
pub mod os_packages;
pub use orbivisor_pki as pki;
pub mod placement;
pub mod ransomware;
pub mod replica;
mod san;
mod server;
pub mod state_backup;
pub mod tls;
pub mod topology;
pub mod update_bundle;
pub mod usb;
pub mod vm_export;
mod wire;
pub mod wire_keys;

pub use ai::{
    AiAnswer, AiAsker, AiCallRequest, AiEventStream, AiFault, AiOp, AiProposalAct, AiRecord,
    AiReply, AiSource, AiStreamFrame, AiStreamRequest,
};
pub use alerts::AlertsSource;
pub use audit::{AuditReply, AuditSource, AuditVerifyOutcome, AuditVerifyRequest};
pub use ceph::{
    CephAdminRequest, CephSource, CephStatusReply, CephStatusRequest, NodeDisksReply,
    NodeDisksRequest,
};
pub use certs::{CertDesk, CertSyncReply, CertSyncRequest, IssuedCert};
pub use client::{ConsoleError, ConsoleReceiver, ConsoleSender, ConsoleStream, GrpcNetwork, Peers};
pub use exec_log::{ExecLogReply, ExecLogRequest, ExecLogSource};
pub use fence::{FenceSource, FenceStatusReply, FenceStatusRequest};
pub use file_restore::{
    DownloadHead, DownloadPiece, DownloadStream, FileRestoreAnswer, FileRestoreCallRequest,
    FileRestoreDownloadRequest, FileRestoreFault, FileRestoreOp, FileRestoreReply,
    FileRestoreSource,
};
pub use firmware::{
    PurgeFirmwareRequest, PushFirmwareRequest, TpmStateError, UefiVarsChunk, UefiVarsError,
    VarsTemplates, read_chunks, sha256_hex,
};
pub use fleet::{
    FleetSource, FleetTunnelRequest, FleetTunnelSource, MAX_FLEET_REPLY_BYTES, ReadFleetReply,
    ReadFleetRequest, TunnelEnd, TunnelRefusal,
};
pub use flows::{FlowSource, MAX_FLOWS_REPLY_BYTES, ReadFlowsReply, ReadFlowsRequest};
pub use ft::{FtBeat, FtBeats, FtPrepared, FtProgressReply, FtRound, FtSource};
pub use guest::{
    GuestAgentError, GuestAgentOp, GuestAgentReply, GuestAgentRequest, GuestAgentSource,
};
pub use hardware::{BmcTestRequest, HardwareRequest, HardwareSource};
pub use keys::{KekFetchReply, KekFetchRequest, KekSource};
pub use logs::{LogSourcesReply, LogSourcesRequest, NodeLogsSource};
pub use metering::{
    MAX_METERING_PAGE_BYTES, MeteringRangeRequest, OpenUsageReply, OpenUsageRequest,
    OpenUsageSource,
};
pub use metrics::{
    HistoryError, MAX_HISTORY_BYTES, MetricsReply, MetricsSource, MetricsTick,
    PushMetricsHistoryReply, PushMetricsHistoryRequest, StreamMetricsRequest,
};
pub use migration::{
    IncomingDisk, IncomingError, IncomingMigration, MigrateIncomingRequest,
    MigrateIncomingResponse, MigrationReceiver, Transport,
};
pub use monitor::{LEASE_LIVENESS, NodeMonitor, NodeMonitorConfig, renew_liveness};
pub use os_packages::{
    OsPackagesReply, OsPackagesRequest, OsPackagesSource, OsPatchesReply, OsPatchesRequest,
};
pub use placement::{PlacementRequest, PlacementSource, ShortfallRequest};
pub use ransomware::{WriteWatchReply, WriteWatchRequest, WriteWatchSource};
pub use replica::{
    PrepareMode, PrepareVolume, ReplicaAbortRequest, ReplicaError, ReplicaFinishRequest,
    ReplicaPrepareRequest, ReplicaPrepareResponse, ReplicaReceiver,
};
pub use san::{
    SanAcceptPathsReply, SanAcceptPathsRequest, SanScanRequest, SanSource, SanVgStepReply,
    SanVgStepRequest,
};
pub use server::{PeerService, ServeError, serve};
pub use state_backup::{StateBackupDownloadRequest, StateBackupFilesReply, StateBackupSource};
pub use topology::{TopologyRequest, TopologySource};
pub use update_bundle::{UpdateBundleFileRequest, UpdateBundleSource};
pub use vm_export::{ExportDownloadRequest, ExportSource};
pub use wire_keys::{WireKey, WireKeys};

/// 생성된 gRPC 클라이언트와 서버. 생성 코드가 단위 구조체 코덱을 `default()`로 만든다.
#[allow(clippy::default_constructed_unit_structs)]
mod proto {
    tonic::include_proto!("opl.peer.v1.Peer");
}

/// 콘솔 스트림에서 VM id를 담는 메타데이터 키
pub const VM_METADATA: &str = "opl-vm";

/// `UefiVars`에서 요청한 노드가 아는 VM의 펌웨어 회차를 담는 메타데이터 키. 주는 노드는 자기 클러스터 상태가 아직
/// 초기화를 받지 못했어도 이 회차보다 낡은 변수를 주지 않는다. 옛 노드는 키를 모르고 무시한다.
pub const FIRMWARE_EPOCH_METADATA: &str = "opl-firmware-epoch";

/// 호출이 가려는 노드의 id를 담는 메타데이터 키. 받는 노드는 이것이 자기 id가 아니면(다른 노드를 가리키는 링크)
/// 처리하지 않고 `permission_denied`로 답하며 같은 키에 자기 id를 싣는다. 보내는 쪽은 그것을 링크 실패로 센다.
pub const TARGET_METADATA: &str = "orbivisor-target";

/// 한 메시지의 최대 크기. Raft 로그 묶음과 스냅샷 조각을 JSON으로 보내므로 기본값(4MiB)보다 크게 둔다.
pub const MAX_MESSAGE_BYTES: usize = 64 << 20;

/// HTTP/2 keepalive ping 간격(TCP keepalive도 같은 값). 반쯤 끊긴 연결을 알아채려고 쓴다.
pub(crate) const KEEPALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);

/// keepalive ping 응답을 기다리는 최대 시간. 넘으면 연결을 끊는다.
pub(crate) const KEEPALIVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// 제어 채널(Raft·리스 갱신)의 HTTP/2 keepalive ping 간격과 응답 기다림. 패킷을 버리는 끊김(망 분리·스위치 장애)에서는
/// 요청이 제한 시간으로 끝나도 h2 연결은 남아, 망이 돌아와도 TCP 재전송 백오프(수 초~수십 초)를 기다린다 — 실험실에서
/// 16초 끊김 뒤 Raft가 30초(위 간격 + 기다림)에야 이어져 `fence_after`(30초)를 넘겼다(계획 117). 짧게 잡아 끊긴 동안 연결을
/// 버리고, 돌아오면 새 연결로 곧 잇는다. 큰 전송을 싣는 대량 채널은 위 값을 그대로 쓴다.
pub(crate) const CONTROL_KEEPALIVE_INTERVAL: std::time::Duration =
    std::time::Duration::from_secs(2);
pub(crate) const CONTROL_KEEPALIVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
