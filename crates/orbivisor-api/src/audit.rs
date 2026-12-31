//! 감사 로그. 항목을 채널로 받아 쓰기 스레드가 `{dir}/audit.log`에 한 줄 JSON으로 덧붙이고
//! (요청이 디스크를 기다리지 않음), 같은 줄을 tracing 대상 `opl_audit`로도 내보낸다.
//! 파일이 커지면 `audit.log.1`, `.2`… 로 밀고, 읽을 때는 새 파일부터 거꾸로 훑는다.
//! 항목은 미들웨어 [`layer`]가 바꾸는 요청마다 만든다. 인증 추출기와 핸들러는 요청의
//! [`AuditSlot`]에 주체와 짧은 설명을 남긴다. `GET /api/v1/audit`는 모든 노드의 감사 로그를
//! 노드 사이 RPC(`ReadAudit`)로 읽어 합친다.
//! 줄마다 해시 사슬(`seq`·`prev`·`hash`, 계획 127-1 — [`orbivisor_types::audit_chain`])을 둬 고치거나 지운 줄이 드러난다.
//! `GET /api/v1/audit/verify`는 모든 노드의 사슬을 노드 사이 RPC(`VerifyAudit`)로 확인한다.

use std::collections::{HashSet, VecDeque};
use std::convert::Infallible;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use axum::extract::{FromRequestParts, MatchedPath, Request, State};
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, Method};
use axum::middleware::Next;
use axum::response::Response;
use orbivisor_cluster::ChangeContext;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::{AuditSource, AuditVerifyOutcome};
use orbivisor_types::audit::{
    AuditAuth, AuditEntry, AuditNodeVerify, AuditOutcome, AuditQuery, AuditResponse, AuditTarget,
    AuditVerifyResponse, AuditVerifyState,
};
use orbivisor_types::audit_chain::{
    self, AuditAnchor, AuditFailReason, AuditFailing, AuditRetention, ChainLine, ChainReport,
    ChainVerifier,
};
use orbivisor_types::audit_sign::LineSigner;
use orbivisor_types::history::{Actor, ActorAuth, ChangeMeta, ChangeSource, clean_reason};
use orbivisor_types::node::NodeSpec;
use serde::Deserialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::auth::Principal;
use crate::error::{ApiError, Json, Query};
use crate::limit::ClientIp;
use crate::state::AppState;

/// 쓰기 채널의 용량. 가득 차면 항목을 버리고 버린 수를 센다.
const CHANNEL_CAPACITY: usize = 10_000;
/// 쓴 것이 있으면 이만큼마다 `sync_data`
const SYNC_INTERVAL: Duration = Duration::from_secs(1);
/// `shutdown`이 남은 것을 쓰기를 기다리는 최대 시간
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
/// 항목의 문자열 필드(`path`·`target.key`·`detail`·`user`·`action`)의 최대 바이트. 넘으면 잘라 `…`을 붙인다.
const MAX_FIELD_BYTES: usize = 512;
/// `method`의 최대 바이트. HTTP는 메서드 이름의 길이를 막지 않는다.
const MAX_METHOD_BYTES: usize = 32;
/// 인증 없는 항목(`user` 없음)은 IP마다 이 창에 `UNAUTHENTICATED_PER_WINDOW`개까지만 적는다.
const UNAUTHENTICATED_WINDOW: Duration = Duration::from_secs(60);
const UNAUTHENTICATED_PER_WINDOW: u32 = 60;
/// 인증 없는 항목을 세는 IP의 최대 수. 넘치면 가장 오래된 창부터 버린다.
const UNAUTHENTICATED_IPS: usize = 10_000;
const FILE_NAME: &str = "audit.log";
/// 다른 노드의 감사 로그를 읽는 데 기다리는 최대 시간
const PEER_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// 하루를 넘는 범위를 읽을 때(기간 보존이면 파일이 많다)
const PEER_LONG_READ_TIMEOUT: Duration = Duration::from_secs(30);
/// 읽기 API의 기본 범위(`until`부터 거슬러)
const DEFAULT_RANGE_MS: u64 = 24 * 60 * 60 * 1000;
const DEFAULT_LIMIT: u32 = 200;
/// 다른 노드의 사슬 확인을 기다리는 최대 시간(모든 파일을 읽는다)
const PEER_VERIFY_TIMEOUT: Duration = Duration::from_secs(600);
/// 열 때 마지막 사슬 줄을 찾으려고 읽는 파일 끝의 크기
const RESUME_TAIL_BYTES: u64 = 1 << 20;

/// 감사 로그 설정
#[derive(Debug, Clone)]
pub struct AuditConfig {
    /// 파일을 두는 디렉터리(없으면 0700으로 만든다)
    pub dir: PathBuf,
    /// 항목의 `node`에 넣을 이 노드의 이름
    pub node: String,
    /// 한 파일의 최대 크기(바이트). 넘으면 회전한다.
    pub max_file_size: u64,
    /// 지금 파일을 포함한 최대 파일 수
    pub max_files: usize,
}

/// 줄 서명(계획 151-1)
pub struct AuditSigning {
    pub signer: LineSigner,
    /// 확인할 때 믿는 클러스터 CA
    pub ca_pem: String,
    /// 교체한 옛 CA들
    pub past_cas: Vec<orbivisor_types::ca::PastCa>,
    /// 이 노드
    pub node: Uuid,
}

/// 노드의 감사 로그. 꺼져 있으면 아무것도 적지 않고 읽으면 빈 목록이다.
pub struct AuditLog {
    inner: Option<Inner>,
    shared: Arc<Shared>,
}

/// 요청 쪽과 쓰기 스레드가 함께 보는 상태(계획 151-2)
#[derive(Default)]
struct Shared {
    failing: Mutex<Option<AuditFailing>>,
    /// 쓰기 스레드가 아직 받지 않은 항목 수
    queued: AtomicUsize,
    policy: Mutex<Policy>,
    retention: Mutex<Option<AuditRetention>>,
    /// 감사 로그를 쓰지 못해 거절한 요청 수(실패가 끝나면 `audit.recovered`에 적는다)
    refused: AtomicU64,
}

/// 쓰기 스레드가 따르는 클러스터 설정(계획 151)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Policy {
    keep: Keep,
    /// 저장 실패 때 `block`이다 — 디스크 바닥에서 일찍 지우지 않고 실패로 둔다.
    block: bool,
}

/// 회전한 파일을 언제 지우는지
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Keep {
    /// 아직 설정을 읽지 못했다. 아무것도 지우지 않는다.
    #[default]
    Unknown,
    /// 노드 설정의 파일 수(`max_files`)
    Files,
    /// 이 일수가 지난 뒤
    Days(u32),
}

impl Shared {
    /// 실패 상태로 둔다. 이미 실패 중이면 시작한 때와 까닭을 바꾸지 않는다(대기열 넘침은 더 나쁜 까닭으로 바꾼다).
    fn fail(&self, reason: AuditFailReason) {
        let mut failing = self.failing.lock().unwrap();
        match &mut *failing {
            Some(f) if f.reason == AuditFailReason::Overflow => f.reason = reason,
            Some(_) => {}
            None => {
                tracing::error!(
                    reason = reason.as_str(),
                    "the audit log cannot be written; entries wait in memory"
                );
                *failing = Some(AuditFailing {
                    since: now_ms(),
                    reason,
                });
            }
        }
    }

    fn reason(&self) -> Option<AuditFailReason> {
        self.failing.lock().unwrap().map(|f| f.reason)
    }
}

struct Inner {
    shared: Arc<Shared>,
    node: String,
    dir: PathBuf,
    tx: SyncSender<Msg>,
    /// 채널이 가득 차 버린 항목 수. 쓰기 스레드가 다음 항목 앞에 `audit.dropped`로 적는다.
    dropped: Arc<AtomicU64>,
    /// 인증 없는 항목의 IP별 창(쓰기 스레드가 끝난 창을 훑는다)
    unauthenticated: Arc<std::sync::Mutex<Unauthenticated>>,
    /// 쓰기 스레드가 끝난 뒤의 기록을 이미 경고했다.
    stopped: std::sync::atomic::AtomicBool,
    /// 디스크에 쓰고 fsync한 마지막 사슬 줄 — 노드가 닻으로 Raft에 쓴다.
    head: Head,
    signing: Option<Arc<AuditSigning>>,
    /// 사슬 확인은 한 번에 하나만(모든 파일을 읽으므로 API·노드 사이 RPC·닻이 겹쳐 디스크를 붙잡지 않게)
    verifying: tokio::sync::Mutex<Option<Verified>>,
}

/// 이미 확인한 회전 파일(오래된 것부터 inode·크기·바뀐 시각)과 거기까지의 확인기
struct Verified {
    files: Vec<FileId>,
    verifier: ChainVerifier,
}

type FileId = (u64, u64, i64, i64);

fn file_id(path: &Path) -> io::Result<FileId> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(path)?;
    Ok((m.ino(), m.size(), m.mtime(), m.mtime_nsec()))
}

/// 디스크에 쓰고 fsync한 마지막 사슬 줄과 그때 남은 가장 오래된 사슬 줄
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainHead {
    pub seq: u64,
    pub hash: String,
    /// 남은 파일의 첫 사슬 줄 `seq`(쓰기 스레드가 회전 때 센다 — 바깥에서 파일을 고쳐도 바뀌지 않는다)
    pub oldest: u64,
    /// 줄에 서명한 키의 지문
    pub key: Option<String>,
}

type Head = Arc<Mutex<Option<ChainHead>>>;

enum Msg {
    Entry(Box<AuditEntry>),
    /// 남은 것을 쓰고 fsync한 뒤 스레드를 끝낸다.
    Shutdown(tokio::sync::oneshot::Sender<()>),
}

impl AuditLog {
    pub fn disabled() -> Self {
        let shared = Shared::default();
        *shared.failing.lock().unwrap() = Some(AuditFailing {
            since: now_ms(),
            reason: AuditFailReason::Disabled,
        });
        Self {
            inner: None,
            shared: Arc::new(shared),
        }
    }

    /// 지금 감사 로그를 쓰지 못하면 그 상태(계획 151-2). 꺼져 있어도 쓰지 못하는 것이다.
    pub fn failing(&self) -> Option<AuditFailing> {
        *self.shared.failing.lock().unwrap()
    }

    /// 클러스터 설정을 쓰기 스레드에 알린다(1초 안에 따른다). 처음 부르기 전에는 아무 파일도 지우지 않는다.
    pub(crate) fn set_policy(&self, settings: &orbivisor_types::settings::AuditSettings) {
        *self.shared.policy.lock().unwrap() = Policy {
            keep: settings.retention_days.map_or(Keep::Files, Keep::Days),
            block: settings.on_failure == orbivisor_types::settings::AuditOnFailure::Block,
        };
    }

    /// 기간 보존의 상태(1시간마다 센다). 기간을 정하지 않았으면 None
    pub(crate) fn retention(&self) -> Option<AuditRetention> {
        *self.shared.retention.lock().unwrap()
    }

    /// 쓰지 못해 거절한 요청을 센다.
    pub(crate) fn count_refused(&self) {
        self.shared.refused.fetch_add(1, Ordering::Relaxed);
    }

    /// 감사 로그를 적는지(`disabled`가 아닌지)
    pub fn is_enabled(&self) -> bool {
        self.inner.is_some()
    }

    /// 디렉터리를 만들고 쓰기 스레드를 띄운다.
    pub fn open(config: AuditConfig) -> io::Result<Self> {
        let log = Self::start(config, CHANNEL_CAPACITY, None, None)?;
        log.set_policy(&Default::default());
        Ok(log)
    }

    /// 데몬이 여는 길: `signing`이 있으면 줄마다 서명하고, 닻 지킴이가 클러스터 설정을 알릴 때까지 아무 파일도 지우지 않는다.
    pub fn open_signed(config: AuditConfig, signing: Option<AuditSigning>) -> io::Result<Self> {
        Self::start(config, CHANNEL_CAPACITY, None, signing)
    }

    /// `gate`가 있으면 쓰기 스레드는 그것을 받을 때까지 기다린다(시험에서 채널을 채우려고).
    fn start(
        config: AuditConfig,
        capacity: usize,
        gate: Option<Receiver<()>>,
        signing: Option<AuditSigning>,
    ) -> io::Result<Self> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&config.dir)?;
        // 이미 있던 디렉터리도 0700으로 맞춘다.
        std::fs::set_permissions(&config.dir, std::fs::Permissions::from_mode(0o700))?;
        let signing = signing.map(Arc::new);
        let shared = Arc::new(Shared::default());
        let writer = Writer::open(&config, signing.clone())?;
        let state = shared.clone();
        let head = writer.head.clone();
        let (tx, rx) = sync_channel(capacity);
        let dropped = Arc::new(AtomicU64::new(0));
        let counter = dropped.clone();
        let node = config.node.clone();
        let unauthenticated = Arc::new(std::sync::Mutex::new(Unauthenticated::default()));
        let table = unauthenticated.clone();
        std::thread::Builder::new()
            .name("opl-audit".into())
            .spawn(move || {
                if let Some(gate) = gate {
                    let _ = gate.recv();
                }
                run(writer, rx, capacity, &state, &counter, &node, &table);
            })?;
        Ok(Self {
            shared: shared.clone(),
            inner: Some(Inner {
                shared,
                node: config.node,
                dir: config.dir,
                tx,
                dropped,
                unauthenticated,
                stopped: Default::default(),
                head,
                signing,
                verifying: Default::default(),
            }),
        })
    }

    /// 디스크에 쓰고 fsync한 마지막 사슬 줄. 꺼져 있거나 아직 없으면 None
    pub fn head(&self) -> Option<ChainHead> {
        self.inner.as_ref()?.head.lock().unwrap().clone()
    }

    /// 이 노드의 감사 로그 해시 사슬을 확인한다(계획 127-1). `anchor`가 있으면 로그가 그 줄을 같은 해시로 담는지도 본다.
    /// 읽는 사이에 회전하면 줄이 빠져 보일 수 있어, 문제가 있으면 한 번 더 읽어 그 결과를 돌려준다. 한 번에 하나만 확인하고
    /// 뒤에 온 것은 앞 것이 끝나기를 기다린다. `signatures`면 줄 서명도 본다(계획 151-1). 꺼져 있으면 None
    pub async fn verify(
        &self,
        anchor: Option<&AuditAnchor>,
        signatures: bool,
    ) -> Option<io::Result<ChainReport>> {
        self.verify_with(anchor, signatures, true).await
    }

    /// 닻 지킴이의 확인: `full`이 아니면 앞 확인이 끝난 회전 파일은 다시 읽지 않는다.
    pub(crate) async fn check(
        &self,
        anchor: Option<&AuditAnchor>,
        full: bool,
    ) -> Option<io::Result<ChainReport>> {
        self.verify_with(anchor, true, full).await
    }

    async fn verify_with(
        &self,
        anchor: Option<&AuditAnchor>,
        signatures: bool,
        full: bool,
    ) -> Option<io::Result<ChainReport>> {
        let inner = self.inner.as_ref()?;
        let mut verified = inner.verifying.lock().await;
        let trust = inner.signing.as_ref().filter(|_| signatures).map(|s| {
            audit_chain::Trust {
                ca_pem: Some(s.ca_pem.clone()),
                past: s.past_cas.clone(),
                node: Some(s.node),
                // 서명한 줄을 닻으로 둔 적이 있으면 서명이 사라질 수 없다.
                required: anchor.is_some_and(|a| a.key.is_some()),
                ..audit_chain::Trust::default()
            }
        });
        let anchor = anchor.map(audit_chain::ChainAnchor::from);
        // 이 확인을 버리면(요청이 끊김, 노드가 멈춤) 파일 읽기도 멈춘다.
        let cancel = Arc::new(AtomicBool::new(false));
        let _guard = CancelOnDrop(cancel.clone());
        let mut report = None;
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            let (dir, anchor, trust) = (inner.dir.clone(), anchor.clone(), trust.clone());
            let cancel = cancel.clone();
            // 서명을 보지 않는 확인(옛 노드의 요청)은 기억한 것을 쓰지도 바꾸지도 않는다.
            let known = if signatures { verified.take() } else { None };
            let known = known.filter(|_| !full && attempt == 0);
            let read = tokio::task::spawn_blocking(move || {
                let mut verifier = ChainVerifier::new(None);
                if let Some(trust) = trust {
                    verifier = verifier.with_trust(trust);
                }
                let known = known.map(|k| Verified {
                    verifier: k.verifier.cancelled_by(cancel.clone()),
                    ..k
                });
                verify_dir(&dir, verifier.cancelled_by(cancel), anchor, known)
            })
            .await
            .map_err(io::Error::other)
            .and_then(|r| r);
            let read = read.map(|(report, seen)| {
                if signatures && !report.broken() {
                    *verified = seen;
                }
                report
            });
            let broken = read.as_ref().is_ok_and(ChainReport::broken);
            report = Some(read);
            if !broken {
                break;
            }
        }
        report
    }

    /// 항목을 적는다(기다리지 않음). `node`는 이 노드의 이름으로 바꾸고 긴 필드는 자른다.
    /// 인증 없는 항목은 IP(IPv6는 /64)마다 1분에 60개까지만 적고, 넘친 수는 창이 끝나면 쓰기
    /// 스레드가 1초 안에(그 전에 그 IP가 다시 오면 그 항목 앞에, 또는 `shutdown` 때)
    /// `audit.suppressed`로 적는다.
    pub fn record(&self, entry: AuditEntry) {
        self.record_at(entry, Instant::now());
    }

    /// `now`는 인증 없는 항목의 창을 재는 시각이다(시험이 넣는다).
    fn record_at(&self, mut entry: AuditEntry, now: Instant) {
        let Some(inner) = &self.inner else { return };
        truncate_fields(&mut entry);
        if entry.user.is_none() {
            let key = unauthenticated_key(&entry.ip);
            let (write, suppressed) = inner.unauthenticated.lock().unwrap().admit(&key, now);
            for s in suppressed {
                inner.send(suppressed_entry(s));
            }
            if !write {
                return;
            }
        }
        inner.send(entry);
    }

    /// 조건에 맞는 항목을 새 것부터 `limit + 1`개까지 돌려준다(시간 내림차순).
    pub async fn read(&self, query: AuditQuery) -> io::Result<Vec<AuditEntry>> {
        let Some(inner) = &self.inner else {
            return Ok(Vec::new());
        };
        let dir = inner.dir.clone();
        tokio::task::spawn_blocking(move || read_dir(&dir, &query))
            .await
            .map_err(io::Error::other)?
    }

    /// 남은 `audit.suppressed`와 채널에 남은 것을 쓰고 fsync한다. 그 뒤의 항목은 적지 않는다.
    /// 5초 안에 끝나지 않으면 경고하고 돌아간다.
    pub async fn shutdown(&self) {
        self.shutdown_within(SHUTDOWN_TIMEOUT).await;
    }

    async fn shutdown_within(&self, timeout: Duration) {
        let Some(inner) = &self.inner else { return };
        let (ack, done) = tokio::sync::oneshot::channel();
        let tx = inner.tx.clone();
        let finish = async move {
            // 채널이 가득 차 있을 수 있다. 막히는 send 대신 자리가 날 때까지 다시 시도해,
            // 제한 시간이 지나면 남는 것 없이 그만둔다.
            let mut msg = Msg::Shutdown(ack);
            loop {
                match tx.try_send(msg) {
                    Ok(()) => break,
                    Err(TrySendError::Full(back)) => {
                        msg = back;
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(TrySendError::Disconnected(_)) => return,
                }
            }
            let _ = done.await;
        };
        if tokio::time::timeout(timeout, finish).await.is_err() {
            tracing::warn!("the audit log did not finish writing within {timeout:?}; giving up");
        }
    }
}

/// 버리면 참이 된다.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// 디렉터리의 로그를 확인한다. `known`이 지금 회전 파일들의 앞부분이고 닻이 그 뒤면 거기서 이어 읽는다.
fn verify_dir(
    dir: &Path,
    fresh: ChainVerifier,
    anchor: Option<audit_chain::ChainAnchor>,
    known: Option<Verified>,
) -> io::Result<(ChainReport, Option<Verified>)> {
    let files = audit_chain::log_files(dir)?;
    let rotated = files.iter().filter(|p| **p != file_path(dir, 0)).count();
    let file_ids = || -> Vec<Option<FileId>> {
        let ids = files[..rotated].iter().map(|p| file_id(p).ok());
        ids.collect()
    };
    let before = file_ids();
    let ids: Vec<FileId> = before.iter().copied().map_while(|id| id).collect();
    let known = known.filter(|k| {
        ids.starts_with(&k.files)
            && !k.files.is_empty()
            && anchor
                .as_ref()
                .is_none_or(|a| k.verifier.last_seq().is_some_and(|last| a.seq > last))
    });
    let (skip, mut verifier) = match known {
        Some(k) => (k.files.len(), k.verifier),
        None => (0, fresh),
    };
    verifier.set_anchor(anchor);
    audit_chain::read_files(&files[skip..rotated], &mut verifier, false)?;
    // 읽는 사이에 회전하면 이름이 밀려 다른 파일을 읽었을 수 있다. 그대로일 때만 기억한다.
    let seen = (ids.len() == rotated && file_ids() == before).then(|| Verified {
        files: ids,
        verifier: verifier.clone(),
    });
    audit_chain::read_files(&files[rotated..], &mut verifier, true)?;
    Ok((verifier.finish(), seen))
}

/// 다른 노드가 노드 사이 RPC로 이 노드의 감사 로그를 읽는다.
#[async_trait]
impl AuditSource for AuditLog {
    async fn read(&self, query: AuditQuery) -> Result<Vec<AuditEntry>, String> {
        AuditLog::read(self, query).await.map_err(|e| e.to_string())
    }

    fn enabled(&self) -> bool {
        self.is_enabled()
    }

    async fn verify(
        &self,
        anchor: Option<AuditAnchor>,
        signatures: bool,
    ) -> Option<Result<ChainReport, String>> {
        let report = AuditLog::verify(self, anchor.as_ref(), signatures).await?;
        Some(report.map_err(|e| e.to_string()))
    }
}

/// `GET /audit`의 조건
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct AuditParams {
    /// 이 시각부터(포함): 유닉스 밀리초나 RFC 3339. 기본은 `until`의 24시간 전
    pub since: Option<String>,
    /// 이 시각까지(포함): 유닉스 밀리초나 RFC 3339. 기본은 지금
    pub until: Option<String>,
    /// 사용자 이름(정확히 같은 것)
    pub user: Option<String>,
    /// 노드 이름(정확히 같은 것)
    pub node: Option<String>,
    /// 동작(`POST /vms/{key}`)이나 경로에 들어 있는 문자열
    pub action: Option<String>,
    /// 최대 개수(1~5000, 기본 200)
    pub limit: Option<u32>,
    /// 이 폴더에 관한 줄만(계획 83 기록 탭): 줄이 남긴 폴더 id(폴더 쓰기의 그 폴더와 옛·새 부모, grant의 대상 폴더,
    /// 옮기기의 대상·원본 폴더)나 경로·대상이 그 폴더 id인 줄. 폴더 id를 남기지 않은 옛 줄은 설명(`detail`)에 그 폴더의
    /// 지금 경로가 든 줄도
    pub folder: Option<Uuid>,
    /// `folder`의 하위 폴더에 관한 줄도(기본 거짓)
    #[serde(default)]
    pub deep: bool,
}

/// 폴더 거르기(계획 83): 그 폴더와 `deep`이면 하위 폴더의 id. 없는 폴더는 404.
fn folder_filter(state: &AppState, folder: Uuid, deep: bool) -> Result<HashSet<Uuid>, ApiError> {
    let folders = state
        .cluster
        .list::<orbivisor_types::folder::FolderSpec>()?
        .1;
    if !folders.iter().any(|f| f.id == folder) {
        return Err(ApiError::not_found(format!("folder {folder} not found")));
    }
    let mut ids = vec![folder];
    let mut set = HashSet::from([folder]);
    if deep {
        let mut i = 0;
        while i < ids.len() {
            let parent = ids[i];
            for f in &folders {
                if f.spec.parent == Some(parent) && set.insert(f.id) {
                    ids.push(f.id);
                }
            }
            i += 1;
        }
    }
    Ok(set)
}

/// 모든 노드의 감사 로그를 새 것부터 읽는다. 루트의 `audit.read`(admin·auditor)가 있어야 한다. 읽지 못한 노드는
/// `unreachable`에,
/// 감사 로그를 끈 노드는 `disabled`에, `limit`보다 많으면 잘라 `truncated`다.
#[utoipa::path(get, path = "/audit", tag = "audit",
    params(AuditParams),
    responses((status = 200, body = AuditResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_audit(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(params): Query<AuditParams>,
) -> Result<Json<AuditResponse>, ApiError> {
    // 감사 로그는 루트의 `audit.read`(폴더별 읽기는 없다, 계획 62 §16)
    state
        .authz
        .require_root(&principal, orbivisor_types::authz::Privilege::AuditRead)?;
    let until = match &params.until {
        Some(s) => parse_time("until", s)?,
        None => now_ms(),
    };
    let since = match &params.since {
        Some(s) => parse_time("since", s)?,
        None => until.saturating_sub(DEFAULT_RANGE_MS),
    };
    let limit = params.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=AuditQuery::MAX_LIMIT).contains(&limit) {
        return Err(ApiError::bad_request(format!(
            "limit must be between 1 and {}",
            AuditQuery::MAX_LIMIT
        )));
    }
    let folders = params
        .folder
        .map(|f| folder_filter(&state, f, params.deep))
        .transpose()?;
    // 폴더 거르기는 노드마다 한다(리뷰 1 S-M2 — 거른 뒤 `limit`으로 자른다). 그 칸을 모르는 옛 노드(공간 기능 전)는
    // 최대로 읽어 여기서 거르고, 최대만큼 돌려주면 더 있을 수 있어 `truncated`다.
    let query = AuditQuery {
        since,
        until,
        user: params.user,
        action: params.action,
        limit,
        folder_paths: folders.as_ref().map_or_else(Vec::new, |f| {
            f.iter()
                .map(|id| crate::folders::folder_path(&state.cluster, *id))
                .collect()
        }),
        folders: folders.clone(),
    };
    let old_query = folders.as_ref().map(|_| AuditQuery {
        limit: AuditQuery::MAX_LIMIT,
        folders: None,
        folder_paths: Vec::new(),
        ..query.clone()
    });
    // 위트니스는 API가 없어 감사 로그도 없다. Node 리소스가 없는 멤버는 id를 이름으로 쓴다.
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let members = state.cluster.members();
    let reads = members
        .voters
        .iter()
        .chain(&members.learners)
        .chain(&members.observers)
        .filter_map(|(id, addr)| {
            let node = nodes.iter().find(|n| n.id == id.0);
            if node.is_some_and(|n| n.spec.witness) {
                return None;
            }
            let name = node.map_or_else(|| id.0.to_string(), |n| n.name.clone());
            if params.node.as_ref().is_some_and(|want| *want != name) {
                return None;
            }
            let knows_folders = id.0 == state.node
                || node.is_some_and(|n| {
                    n.status
                        .features
                        .iter()
                        .any(|f| f == orbivisor_types::node::FOLDER_WORKSPACES)
                });
            let (old, q) = match &old_query {
                Some(old) if !knows_folders => (true, old.clone()),
                _ => (false, query.clone()),
            };
            let state = &state;
            Some(async move { (old, read_node(state, *id, addr, name, q).await) })
        });
    let mut entries = Vec::new();
    let mut unreachable = Vec::new();
    let mut disabled = Vec::new();
    let mut truncated = false;
    for (old, (name, read)) in crate::fan_out::gather(reads.collect()).await {
        match read {
            // 거르지 않은 옛 노드의 결과(그 노드의 줄에는 `folders`가 없어 경로·대상으로 맞춘다)
            Ok(Some(mut read)) if old => {
                truncated |= refilter(&mut read, &query);
                entries.extend(read);
            }
            Ok(Some(read)) => entries.extend(read),
            Ok(None) => disabled.push(name),
            Err(e) => {
                tracing::warn!(node = %name, error = %e, "cannot read the audit log of a node");
                unreachable.push(name);
            }
        }
    }
    unreachable.sort();
    disabled.sort();
    entries.sort_by_key(|e| std::cmp::Reverse((e.time, e.id)));
    let truncated = truncated || entries.len() > limit as usize;
    entries.truncate(limit as usize);
    Ok(Json(AuditResponse {
        entries,
        unreachable,
        disabled,
        truncated,
    }))
}

/// 모든 노드의 감사 로그 해시 사슬을 확인한다(계획 127-1). 감사 로그 읽기와 같은 권한(루트의 `audit.read`)이다. 노드마다
/// Raft 노드 상태의 닻(`audit`)과도 견준다. 확인을 모르는 옛 노드는 `unsupported`, 닿지 않으면 `unreachable`, 감사 로그를
/// 끈 노드는 `disabled`다. 모든 파일을 읽으므로 몇 초 걸릴 수 있다.
#[utoipa::path(get, path = "/audit/verify", tag = "audit",
    responses((status = 200, body = AuditVerifyResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn verify_audit(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<AuditVerifyResponse>, ApiError> {
    state
        .authz
        .require_root(&principal, orbivisor_types::authz::Privilege::AuditRead)?;
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let members = state.cluster.members();
    let checks = members
        .voters
        .iter()
        .chain(&members.learners)
        .chain(&members.observers)
        .filter_map(|(id, addr)| {
            let node = nodes.iter().find(|n| n.id == id.0);
            if node.is_some_and(|n| n.spec.witness) {
                return None;
            }
            let name = node.map_or_else(|| id.0.to_string(), |n| n.name.clone());
            let anchor = node.and_then(|n| n.status.audit.clone());
            let supported = id.0 == state.node
                || node.is_some_and(|n| {
                    n.status
                        .features
                        .iter()
                        .any(|f| f == orbivisor_types::node::AUDIT_CHAIN)
                });
            let state = &state;
            Some(async move {
                if !supported {
                    return AuditNodeVerify::without_report(
                        name,
                        AuditVerifyState::Unsupported,
                        anchor,
                        None,
                    );
                }
                verify_node(state, *id, addr, name, anchor).await
            })
        });
    let mut nodes = crate::fan_out::gather(checks.collect()).await;
    nodes.sort_by(|a, b| a.node.cmp(&b.node));
    Ok(Json(AuditVerifyResponse { nodes }))
}

/// 노드 하나의 사슬 확인. 이 노드면 파일을 직접, 다른 노드면 노드 사이 RPC로 확인한다.
async fn verify_node(
    state: &AppState,
    id: NodeId,
    addr: &str,
    name: String,
    anchor: Option<AuditAnchor>,
) -> AuditNodeVerify {
    use AuditVerifyState as S;
    let unreachable = |name, anchor, e: String| {
        tracing::warn!(node = %name, error = %e, "cannot verify the audit log of a node");
        AuditNodeVerify::without_report(name, S::Unreachable, anchor, Some(e))
    };
    if id.0 == state.node {
        return match state.audit.verify(anchor.as_ref(), true).await {
            None => AuditNodeVerify::without_report(name, S::Disabled, anchor, None),
            Some(Ok(report)) => AuditNodeVerify::from_report(name, report, anchor, None),
            Some(Err(e)) => unreachable(name, anchor, e.to_string()),
        };
    }
    let Some(peers) = &state.peers else {
        return unreachable(name, anchor, "no node-to-node connection".into());
    };
    let read = tokio::time::timeout(
        PEER_VERIFY_TIMEOUT,
        peers.verify_audit(id, addr, anchor.clone(), PEER_VERIFY_TIMEOUT),
    )
    .await;
    match read {
        Ok(Ok(AuditVerifyOutcome::Report(report))) => {
            AuditNodeVerify::from_report(name, report, anchor, None)
        }
        Ok(Ok(AuditVerifyOutcome::Disabled)) => {
            AuditNodeVerify::without_report(name, S::Disabled, anchor, None)
        }
        Ok(Ok(AuditVerifyOutcome::Unsupported)) => {
            AuditNodeVerify::without_report(name, S::Unsupported, anchor, None)
        }
        Ok(Err(status)) => unreachable(name, anchor, status.message().to_string()),
        Err(_) => unreachable(name, anchor, "timed out".into()),
    }
}

/// 폴더 칸을 모르는 옛 노드가 최대로 읽어 준 것을 `query`로 다시 거른다. 최대만큼 돌려줬으면 걸러진 것 밖에 더
/// 있을 수 있어 참(`truncated`)이다.
fn refilter(read: &mut Vec<AuditEntry>, query: &AuditQuery) -> bool {
    let full = read.len() >= AuditQuery::MAX_LIMIT as usize;
    read.retain(|e| query.matches(e));
    full
}

/// 노드 하나의 감사 로그. 이 노드면 파일을 직접, 다른 노드면 노드 사이 RPC로 읽는다.
/// 감사 로그를 끈 노드면 None이다.
async fn read_node(
    state: &AppState,
    id: NodeId,
    addr: &str,
    name: String,
    query: AuditQuery,
) -> (String, Result<Option<Vec<AuditEntry>>, String>) {
    if id.0 == state.node {
        if !state.audit.is_enabled() {
            return (name, Ok(None));
        }
        let read = state.audit.read(query).await.map(Some);
        return (name, read.map_err(|e| e.to_string()));
    }
    let Some(peers) = &state.peers else {
        return (name, Err("no node-to-node connection".into()));
    };
    let until = query.until.min(now_ms());
    let limit = if until.saturating_sub(query.since) > DEFAULT_RANGE_MS {
        PEER_LONG_READ_TIMEOUT
    } else {
        PEER_READ_TIMEOUT
    };
    let read = tokio::time::timeout(limit, peers.read_audit(id, addr, query, limit)).await;
    let read = match read {
        Ok(Ok(entries)) => Ok(entries),
        Ok(Err(status)) => Err(status.message().to_string()),
        Err(_) => Err("timed out".into()),
    };
    (name, read)
}

/// 유닉스 밀리초나 RFC 3339 시각
pub(crate) fn parse_time(field: &str, value: &str) -> Result<u64, ApiError> {
    if let Ok(ms) = value.parse::<u64>() {
        return Ok(ms);
    }
    OffsetDateTime::parse(value, &Rfc3339)
        .ok()
        .and_then(|t| u64::try_from(t.unix_timestamp_nanos() / 1_000_000).ok())
        .ok_or_else(|| {
            ApiError::bad_request(format!(
                "{field} must be unix milliseconds or an RFC 3339 time, not {value:?}"
            ))
        })
}

/// 요청 하나의 감사 정보. 미들웨어가 요청 확장에 넣고, 인증 추출기와 핸들러가 채운다.
#[derive(Clone, Default)]
pub(crate) struct AuditSlot(Arc<Mutex<SlotData>>);

tokio::task_local! {
    /// 지금 처리하는 바꾸는 요청의 감사 slot. 깊은 곳(Task 만들기)이 인자 없이 요청한 사용자를 찾는다.
    static REQUEST: AuditSlot;
}

/// 지금 요청을 보낸 사용자(바꾸는 API 요청 안에서만, 인증 뒤). 정리 작업·스케줄러처럼 요청 밖이면 None.
pub(crate) fn requester() -> Option<Uuid> {
    REQUEST
        .try_with(|slot| slot.0.lock().unwrap().principal.as_ref().map(|p| p.user))
        .ok()
        .flatten()
}

/// 지금 요청이 Task를 만들었다(처음 것만 감사 항목에 — 결과는 Task에). 요청 밖이면 아무것도 하지 않는다.
pub(crate) fn note_task(id: Uuid) {
    let _ = REQUEST.try_with(|slot| {
        slot.0.lock().unwrap().task.get_or_insert(id);
    });
}

/// 지금 요청을 보낸 주체(바꾸는 API 요청 안에서만, 인증 뒤). 요청 밖이면 None
pub(crate) fn principal() -> Option<Principal> {
    REQUEST
        .try_with(|slot| slot.0.lock().unwrap().principal.clone())
        .ok()
        .flatten()
}

#[derive(Default)]
struct SlotData {
    principal: Option<Principal>,
    auth: Option<AuditAuth>,
    detail: Option<String>,
    /// 상태 번호와 다른 결과(미리 보기·302 실패)
    outcome: Option<AuditOutcome>,
    /// 이 요청이 만든 처음 Task
    task: Option<Uuid>,
    /// 이 요청이 쓰는 것의 출처(계획 73 — 설정 이력). 주체를 알면 사용자를 채운다.
    change: Option<ChangeContext>,
    /// `Orbivisor-Client`가 있었다(없고 세션이면 출처는 웹)
    client_header: bool,
    /// 이 요청이 다룬 폴더(계획 83 리뷰 1 — 폴더 기록 탭)
    folders: Vec<Uuid>,
    /// 적지 않는다(아무것도 바꾸지 않는 VM 동작·이동 미리 보기 — 계획 84 §6.3)
    quiet: bool,
}

impl AuditSlot {
    fn set_principal(&self, principal: Principal, auth: AuditAuth) {
        let mut data = self.0.lock().unwrap();
        if let Some(change) = &data.change {
            let session = auth == AuditAuth::Session;
            let client_header = data.client_header;
            change.update(|m| {
                m.actor = Actor {
                    user: Some(principal.name.clone()),
                    user_id: Some(principal.user),
                    auth: match principal.token {
                        Some(token) => ActorAuth::Token {
                            name: token.to_string(),
                        },
                        None => ActorAuth::Session,
                    },
                    task: None,
                };
                if session && !client_header {
                    m.source = ChangeSource::Web;
                }
            });
        }
        data.principal = Some(principal);
        data.auth = Some(auth);
    }
}

/// 쓰기를 한 도구(`cli/0.1.0`·`terraform/0.1.0`·`web` — 설정 이력의 출처, 계획 73)
pub const CLIENT_HEADER: HeaderName = HeaderName::from_static("orbivisor-client");
/// 바꾸는 까닭(설정 이력에 남는다, 200자 — 계획 73)
pub const REASON_HEADER: HeaderName = HeaderName::from_static("orbivisor-change-reason");

/// 다른 클러스터(허브)의 중계가 붙이는 `<허브 클러스터>/<사용자>`(계획 90-3). 권한에는 쓰지 않고 감사 줄 `detail`에만
/// 남긴다 — 주체는 여전히 토큰 주인이고, 이 값은 그 토큰을 쓴 쪽이 댄 말이다.
pub const ON_BEHALF_OF_HEADER: HeaderName = HeaderName::from_static("x-orbivisor-on-behalf-of");
/// [`ON_BEHALF_OF_HEADER`]에서 남기는 최대 바이트
const MAX_ON_BEHALF_OF: usize = 200;

/// 감사 `detail`에 덧붙일 `on-behalf-of=<값>`. 보이는 ASCII만 남기고(허브는 그 밖을 퍼센트 인코딩한다) 200바이트로 자른다.
fn on_behalf_of(headers: &HeaderMap) -> Option<String> {
    let value: String = headers
        .get(&ON_BEHALF_OF_HEADER)?
        .as_bytes()
        .iter()
        .filter(|b| b.is_ascii_graphic())
        .take(MAX_ON_BEHALF_OF)
        .map(|b| char::from(*b))
        .collect();
    (!value.is_empty()).then(|| format!("on-behalf-of={value}"))
}

/// 요청 머리에서 출처를 만든다(주체는 인증 뒤 [`AuditSlot::set_principal`]이 채운다).
fn change_meta(headers: &HeaderMap, request: Uuid) -> (ChangeMeta, bool) {
    let client = headers
        .get(&CLIENT_HEADER)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    let reason = headers
        .get(&REASON_HEADER)
        .and_then(|v| clean_reason(&String::from_utf8_lossy(v.as_bytes())));
    let meta = ChangeMeta {
        source: client
            .as_deref()
            .map_or(ChangeSource::Api, ChangeSource::from_client),
        reason,
        request: Some(request),
        ..ChangeMeta::default()
    };
    (meta, client.is_some())
}

/// API 토큰으로 온 요청이면 이력의 주체 칸에 토큰 이름을 적는다(인증 추출기가 저장소에서 찾아 부른다).
pub(crate) fn note_token_name(parts: &Parts, name: &str) {
    let Some(slot) = parts.extensions.get::<AuditSlot>() else {
        return;
    };
    if let Some(change) = &slot.0.lock().unwrap().change {
        change.update(|m| {
            if let ActorAuth::Token { name: n } = &mut m.actor.auth {
                *n = name.to_string();
            }
        });
    }
}

/// 이 요청은 감사에 적지 않는다(감사 로그를 쓰지 못해 거절한 요청 — 수만 센다).
pub(crate) fn note_quiet(parts: &Parts) {
    if let Some(slot) = parts.extensions.get::<AuditSlot>() {
        slot.0.lock().unwrap().quiet = true;
    }
}

/// 인증 결과를 요청의 slot에 적는다. 실패해도 Bearer 토큰으로 시도했으면 그것은 남긴다.
pub(crate) fn note_auth(parts: &Parts, principal: Option<&Principal>) {
    let Some(slot) = parts.extensions.get::<AuditSlot>() else {
        return;
    };
    let auth = if bearer(&parts.headers) {
        AuditAuth::Token
    } else {
        AuditAuth::Session
    };
    match principal {
        Some(p) => slot.set_principal(p.clone(), auth),
        None if auth == AuditAuth::Token => slot.0.lock().unwrap().auth = Some(auth),
        None => {}
    }
}

fn bearer(headers: &HeaderMap) -> bool {
    headers
        .get(AUTHORIZATION)
        .is_some_and(|v| v.as_bytes().starts_with(b"Bearer "))
}

/// 핸들러가 감사 항목에 남기는 것. 미들웨어 없이 불린 라우터에서는 아무것도 하지 않는다.
pub struct AuditNote(Option<AuditSlot>);

impl AuditNote {
    /// 아무것도 적지 않는 것: 한 요청이 다른 처리기를 여러 번 부를 때(감사는 부른 요청 하나에 — 계획 113 retry-failed)
    pub(crate) fn none() -> Self {
        AuditNote(None)
    }

    /// 미들웨어가 가진 요청의 것(핸들러는 추출기로 받는다)
    pub(crate) fn of(parts: &Parts) -> Self {
        AuditNote(parts.extensions.get::<AuditSlot>().cloned())
    }

    /// 짧은 설명(비밀은 넣지 않는다)
    pub(crate) fn detail(&self, detail: impl Into<String>) {
        if let Some(slot) = &self.0 {
            slot.0.lock().unwrap().detail = Some(detail.into());
        }
    }

    /// 앞 설명 뒤에 잇는다(한 요청이 여러 칸을 바꿀 때).
    pub(crate) fn also(&self, detail: impl Into<String>) {
        if let Some(slot) = &self.0 {
            let mut data = slot.0.lock().unwrap();
            let detail = detail.into();
            data.detail = Some(match data.detail.take() {
                Some(before) => format!("{before}; {detail}"),
                None => detail,
            });
        }
    }

    /// 이 요청이 다룬 폴더(계획 83 리뷰 1): 폴더 기록 탭이 경로 문자열 대신 id로 거른다. 없음(루트)·겹침은 버린다.
    pub(crate) fn folders(&self, folders: impl IntoIterator<Item = Option<Uuid>>) {
        if let Some(slot) = &self.0 {
            let mut data = slot.0.lock().unwrap();
            for f in folders.into_iter().flatten() {
                if !data.folders.contains(&f) {
                    data.folders.push(f);
                }
            }
        }
    }

    /// 이 요청은 감사에 적지 않는다: 아무것도 바꾸지 않고 검사만 하는 VM 동작·이동 미리 보기(계획 84 §6.3 —
    /// `POST /vm-checks`와 같은 판단). 처리기가 `dry_run`을 알아본 뒤에만 부른다.
    pub(crate) fn quiet(&self) {
        if let Some(slot) = &self.0 {
            slot.0.lock().unwrap().quiet = true;
        }
    }

    /// 미리 보기(`dry_run`)였다 — 아무것도 바꾸지 않았다.
    pub(crate) fn dry_run(&self) {
        self.outcome(AuditOutcome::DryRun);
    }

    /// 응답은 성공 꼴(302)이지만 실패했다(OIDC 콜백).
    pub(crate) fn failed(&self) {
        self.outcome(AuditOutcome::Failed);
    }

    fn outcome(&self, outcome: AuditOutcome) {
        if let Some(slot) = &self.0 {
            slot.0.lock().unwrap().outcome = Some(outcome);
        }
    }

    /// 요청의 주체(로그인·로그아웃처럼 인증 추출기를 쓰지 않는 핸들러)
    pub(crate) fn principal(&self, principal: Principal, auth: AuditAuth) {
        if let Some(slot) = &self.0 {
            slot.set_principal(principal, auth);
        }
    }

    /// 요청 밖에서 처리기를 부를 때(선언형 적용 Task — 계획 73)의 메모: 남긴 설명은 버린다(적용이 단계마다 따로 적는다).
    pub(crate) fn detached() -> Self {
        Self(None)
    }
}

/// `fut`을 `principal`이 보낸 요청 안처럼 돌린다(선언형 적용 Task가 처리기를 부를 때 — Task를 만든 사용자·SDN 주소 규칙의
/// 주체를 깊은 곳이 찾는다, 계획 73). 감사 줄은 쓰지 않는다.
pub(crate) async fn as_principal<F: std::future::Future>(
    principal: Principal,
    fut: F,
) -> F::Output {
    let slot = AuditSlot::default();
    slot.0.lock().unwrap().principal = Some(principal);
    REQUEST.scope(slot, fut).await
}

impl<S: Send + Sync> FromRequestParts<S> for AuditNote {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self::of(parts))
    }
}

/// 적지 않는 바꾸지 않는 POST(계획 71 VM 만들기 미리 확인)
const QUIET_CHECK: &str = "/vm-checks";
/// 적지 않는 여러 대 만들기 미리 보기(계획 124 — 입력마다 부름)
const QUIET_BATCH_CHECK: &str = "/vm-batch-checks";
/// 적지 않는 조각 업로드의 조각(계획 77-8 리뷰 I9 — 100 GiB면 6,400줄). 열기·끝내기·버리기는 적는다.
const QUIET_CHUNK: (Method, &str) = (Method::PUT, "/uploads/{id}");
/// 적지 않는 자기 화면 설정(계획 161 — 화면을 옮길 때마다 최근 항목이 바뀐다. 권한·리소스와 무관)
const QUIET_PREFS: &str = "/auth/preferences";

/// 바꾸는 방식이지만 적지 않는 경로
pub(crate) fn quiet_route(method: &Method, template: &str) -> bool {
    template == QUIET_CHECK
        || template == QUIET_BATCH_CHECK
        || template == QUIET_PREFS
        || (*method == QUIET_CHUNK.0 && template == QUIET_CHUNK.1)
}

/// 라우트가 맞은 요청 가운데 바꾸는 것(GET·HEAD·OPTIONS가 아닌 것)과 콘솔 열기, OIDC 로그인 콜백을 적는다. VM 만들기
/// 미리 확인(`POST /vm-checks`, 계획 71 §9)은 아무것도 바꾸지 않고 빌더가 입력마다 부르므로 적지 않는다 — 주체 자리는
/// 그대로 두어 검사(SDN 주소 규칙 등)가 만들기와 같은 주체를 본다. 조각 업로드의 조각(`PUT /uploads/{id}`)도 적지 않는다.
pub(crate) async fn layer(
    State(state): State<Arc<AppState>>,
    ClientIp(ip): ClientIp,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(template) = req
        .extensions()
        .get::<MatchedPath>()
        .map(|m| api_path(m.as_str()).to_string())
    else {
        return next.run(req).await;
    };
    let method = req.method().clone();
    let read = matches!(method, Method::GET | Method::HEAD | Method::OPTIONS);
    // 주체 찾기(계획 83)는 읽기지만 사용자 이름 열거를 감사에 남긴다.
    // 상태 백업 파일 내려받기(계획 143-2)는 읽기지만 클러스터 비밀을 담은 파일을 내보내므로 남긴다.
    // 백업 API의 펌웨어 읽기(계획 196)도 게스트의 비밀(TPM 상태)을 내보낸다.
    if read
        && template != "/vms/{key}/console"
        && template != "/auth/oidc/callback"
        && template != "/principals"
        && template != "/cluster/state-backup/files/{name}"
        && template != "/backup-data/{id}/firmware/{kind}"
    {
        return next.run(req).await;
    }
    let path = api_path(req.uri().path()).to_string();
    let on_behalf_of = on_behalf_of(req.headers());
    // 감사 줄 id를 먼저 정해 같은 요청의 설정 이력 줄과 잇는다(계획 73 §7.1).
    let id = Uuid::now_v7();
    let (meta, client_header) = change_meta(req.headers(), id);
    let change = ChangeContext::new(meta);
    let slot = AuditSlot(Arc::new(Mutex::new(SlotData {
        change: Some(change.clone()),
        client_header,
        ..SlotData::default()
    })));
    // 도우미의 도구 호출(계획 84 §5.2): 주체가 요청 확장에 실려 와 인증 추출기가 slot을 채우지 않으므로 여기서 적는다.
    let ai_call = req
        .extensions()
        .get::<crate::ai::tools::dispatch::AiCallTag>()
        .cloned();
    // 사람이 승인한 도우미 제안의 적용(§6.4): 승인한 사람의 주체가 확장에 실려 온다. 변경 출처는 `assistant`다 — 이 표시는
    // 데몬 안에서만 만들 수 있으므로(요청 확장) 바깥 손님은 머리로 이 출처를 댈 수 없다.
    let approval = req
        .extensions()
        .get::<crate::ai::proposal::ApprovalTag>()
        .cloned();
    if (ai_call.is_some() || approval.is_some())
        && let Some(principal) = req.extensions().get::<Principal>().cloned()
    {
        let auth = if principal.token.is_some() {
            AuditAuth::Token
        } else {
            AuditAuth::Session
        };
        slot.set_principal(principal, auth);
    }
    if approval.is_some() {
        change.update(|m| m.source = ChangeSource::Assistant);
    }
    let ai_detail = match (&ai_call, &approval) {
        (Some(tag), _) => Some(tag.audit_detail()),
        (None, Some(tag)) => Some(format!("ai.proposal.apply proposal={}", tag.proposal)),
        (None, None) => None,
    };
    req.extensions_mut().insert(slot.clone());
    let start = Instant::now();
    let response = REQUEST
        .scope(slot.clone(), change.scope(next.run(req)))
        .await;
    let data = std::mem::take(&mut *slot.0.lock().unwrap());
    if quiet_route(&method, &template) || data.quiet {
        return response;
    }
    let principal = data.principal;
    state.audit.record(AuditEntry {
        id,
        time: now_ms(),
        // record가 이 노드의 이름으로 채운다.
        node: String::new(),
        user: principal.as_ref().map(|p| p.name.clone()),
        user_id: principal.as_ref().map(|p| p.user),
        role: principal.as_ref().map(|p| p.role),
        auth: data.auth.unwrap_or(AuditAuth::None),
        ip: ip.to_canonical().to_string(),
        action: format!("{method} {template}"),
        target: target(&template, &path),
        method: method.to_string(),
        path,
        status: response.status().as_u16(),
        duration_ms: start.elapsed().as_millis() as u64,
        // 도우미의 미리 보기 POST는 어느 대화의 어느 도구 호출인지 설명 앞에 적는다.
        // 다른 클러스터의 중계로 온 요청은 허브 쪽 사용자를 끝에 덧붙인다(계획 90-3).
        detail: [ai_detail, data.detail, on_behalf_of]
            .into_iter()
            .flatten()
            .reduce(|a, b| format!("{a}; {b}")),
        outcome: data.outcome,
        task: data.task,
        folders: data.folders,
        seq: None,
        prev: None,
        hash: None,
    });
    response
}

/// 응답 머리를 보낸 뒤에 끝나는 흐름(파일 복원 내려받기, 계획 69 §13)의 감사 항목. 미들웨어는 GET을 적지 않으므로 흐름이
/// 끝날 때(끊겨도) 핸들러가 바이트·항목 수를 담아 적는다.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_stream(
    state: &AppState,
    principal: &Principal,
    ip: std::net::IpAddr,
    template: &str,
    path: &str,
    status: u16,
    started: Instant,
    detail: String,
) {
    debug_assert!(
        crate::authz_routes::audited(&Method::GET, template, path),
        "{template} is recorded but not in AUDITED_READS"
    );
    let path = api_path(path).to_string();
    let target = target(template, &path);
    record_action(
        state,
        principal,
        ip,
        format!("GET {template}"),
        target,
        path,
        status,
        started,
        detail,
    );
}

/// 미들웨어 밖에서 이름 붙인 동작(`remote.console` — 계획 90-3)의 GET 감사 항목. `path`는 `/api/v1` 아래 경로다.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_action(
    state: &AppState,
    principal: &Principal,
    ip: std::net::IpAddr,
    action: String,
    target: Option<AuditTarget>,
    path: String,
    status: u16,
    started: Instant,
    detail: String,
) {
    state.audit.record(AuditEntry {
        id: Uuid::now_v7(),
        time: now_ms(),
        node: String::new(),
        user: Some(principal.name.clone()),
        user_id: Some(principal.user),
        role: Some(principal.role),
        auth: if principal.token.is_some() {
            AuditAuth::Token
        } else {
            AuditAuth::Session
        },
        ip: ip.to_canonical().to_string(),
        action,
        target,
        method: "GET".into(),
        path,
        status,
        duration_ms: started.elapsed().as_millis() as u64,
        detail: Some(detail),
        outcome: None,
        task: None,
        folders: Vec::new(),
        seq: None,
        prev: None,
        hash: None,
    });
}

/// 도우미 도구가 부른 읽기(요청 확장 [`AiCallTag`] — 데몬 안에서만 붙는다)면 [`record_action`]의 detail 끝에 붙일 글
/// ` assistant conversation=… turn=… call=…`(계획 138-4 — 로그 읽기 감사 줄에서 도우미가 읽은 것을 가린다). 아니면 빈 글.
///
/// [`AiCallTag`]: crate::ai::tools::dispatch::AiCallTag
pub(crate) fn via_assistant(
    tag: Option<&axum::Extension<crate::ai::tools::dispatch::AiCallTag>>,
) -> String {
    tag.map_or_else(String::new, |t| format!(" {}", t.audit_detail()))
}

/// `/api/v1` 아래의 경로
pub(crate) fn api_path(path: &str) -> &str {
    path.strip_prefix("/api/v1").unwrap_or(path)
}

/// 템플릿의 첫 조각과, 템플릿의 첫 `{…}` 자리에 있는 실제 경로 조각. 매개변수가 없으면 None.
fn target(template: &str, path: &str) -> Option<AuditTarget> {
    let mut segments = template.split('/').filter(|s| !s.is_empty());
    let kind = segments.next()?;
    let index = template.split('/').position(|s| s.starts_with('{'))?;
    let key = path.split('/').nth(index)?;
    Some(AuditTarget {
        kind: kind.into(),
        key: key.into(),
    })
}

/// 쓰기 스레드. 쓰지 못하는 동안(계획 151-2)은 채널의 항목을 `backlog`에 `capacity`개까지 쌓아 두고 1초마다 다시 써 본다.
fn run(
    mut writer: Writer,
    rx: Receiver<Msg>,
    capacity: usize,
    shared: &Shared,
    dropped: &AtomicU64,
    node: &str,
    unauthenticated: &std::sync::Mutex<Unauthenticated>,
) {
    let mut backlog: VecDeque<AuditEntry> = VecDeque::new();
    let accept = |entry: AuditEntry, backlog: &mut VecDeque<AuditEntry>| {
        if backlog.len() < capacity {
            backlog.push_back(entry);
        } else {
            dropped.fetch_add(1, Ordering::Relaxed);
        }
    };
    let suppressed_entries = |suppressed: Vec<Suppressed>| {
        suppressed.into_iter().map(|s| AuditEntry {
            node: node.into(),
            ..suppressed_entry(s)
        })
    };
    // 1초마다 끝난 인증 없는 창의 넘친 수를 적고 `sync_data`한다.
    let mut last_sync = Instant::now();
    settle(&mut writer, &mut backlog, shared, dropped, node, capacity);
    loop {
        let wait = SYNC_INTERVAL.saturating_sub(last_sync.elapsed());
        match rx.recv_timeout(wait) {
            Ok(Msg::Entry(entry)) => {
                shared.queued.fetch_sub(1, Ordering::Relaxed);
                accept(*entry, &mut backlog);
                if writer.failed.is_none() {
                    settle(&mut writer, &mut backlog, shared, dropped, node, capacity);
                }
            }
            Ok(Msg::Shutdown(ack)) => {
                let suppressed = unauthenticated.lock().unwrap().drain();
                for entry in suppressed_entries(suppressed) {
                    accept(entry, &mut backlog);
                }
                writer.recover();
                settle(&mut writer, &mut backlog, shared, dropped, node, capacity);
                writer.sync();
                if writer.failed.is_some() {
                    tracing::error!(
                        entries = backlog.len(),
                        "audit entries were lost: the log could not be written before stopping"
                    );
                }
                let _ = ack.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                writer.sync();
                return;
            }
        }
        if last_sync.elapsed() >= SYNC_INTERVAL {
            let suppressed = unauthenticated.lock().unwrap().sweep(Instant::now());
            for entry in suppressed_entries(suppressed) {
                accept(entry, &mut backlog);
            }
            if writer.failed.is_some() {
                writer.recover();
            } else {
                writer.sync();
            }
            writer.follow(*shared.policy.lock().unwrap(), now_ms());
            *shared.retention.lock().unwrap() = writer.retention;
            settle(&mut writer, &mut backlog, shared, dropped, node, capacity);
            last_sync = Instant::now();
        }
    }
}

/// 쓰기의 실패 여부를 `shared`에 옮기고, 쓸 수 있으면 끝난 실패(`audit.recovered`)와 버린 수, 밀린 항목을 적는다. 넘침은
/// 대기열이 절반 아래로 내려가야 끝난다.
fn settle(
    writer: &mut Writer,
    backlog: &mut VecDeque<AuditEntry>,
    shared: &Shared,
    dropped: &AtomicU64,
    node: &str,
    capacity: usize,
) {
    if let Some(reason) = writer.failed {
        return shared.fail(reason);
    }
    let overflowing = shared.reason() == Some(AuditFailReason::Overflow)
        && shared.queued.load(Ordering::Relaxed) >= capacity.div_ceil(2);
    let ended = if overflowing {
        None
    } else {
        shared.failing.lock().unwrap().take()
    };
    if let Some(f) = ended {
        let refused = shared.refused.swap(0, Ordering::Relaxed);
        let mut entry = system_entry(
            "audit.recovered",
            AuditTarget {
                kind: "nodes".into(),
                key: node.into(),
            },
            format!(
                "reason={} since={} refused_requests={refused}",
                f.reason.as_str(),
                f.since
            ),
        );
        entry.node = node.into();
        writer.write(&entry);
    }
    if !overflowing {
        write_dropped(writer, dropped, node);
    }
    while writer.failed.is_none()
        && let Some(entry) = backlog.pop_front()
    {
        writer.write(&entry);
    }
    if let Some(reason) = writer.failed {
        shared.fail(reason);
    }
}

/// 버린 항목이 있으면 그 수를 `audit.dropped` 항목으로 적는다.
fn write_dropped(writer: &mut Writer, dropped: &AtomicU64, node: &str) {
    let n = dropped.swap(0, Ordering::Relaxed);
    if n == 0 {
        return;
    }
    writer.write(&AuditEntry {
        id: Uuid::now_v7(),
        time: now_ms(),
        node: node.into(),
        user: None,
        user_id: None,
        role: None,
        auth: AuditAuth::None,
        ip: String::new(),
        method: String::new(),
        path: String::new(),
        action: "audit.dropped".into(),
        target: None,
        status: 0,
        duration_ms: 0,
        detail: Some(format!("{n} entries dropped")),
        outcome: None,
        task: None,
        folders: Vec::new(),
        seq: None,
        prev: None,
        hash: None,
    });
}

/// 요청이 아닌 노드의 일(예: 본딩 포트 상태 바뀜)을 적는 항목. 사용자·IP·경로가 없고 `node`는 `record`가
/// 채운다(사용자 없는 항목이라 IP별 제한을 함께 받는다).
pub fn system_entry(action: &str, target: AuditTarget, detail: impl Into<String>) -> AuditEntry {
    AuditEntry {
        id: Uuid::now_v7(),
        time: now_ms(),
        node: String::new(),
        user: None,
        user_id: None,
        role: None,
        auth: AuditAuth::None,
        ip: String::new(),
        method: String::new(),
        path: String::new(),
        action: action.into(),
        target: Some(target),
        status: 0,
        duration_ms: 0,
        detail: Some(detail.into()),
        outcome: None,
        task: None,
        folders: Vec::new(),
        seq: None,
        prev: None,
        hash: None,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Inner {
    /// 이 노드의 이름을 넣어 쓰기 스레드에 넘긴다. 채널이 가득 찼거나 스레드가 끝났으면 버리고 센다.
    fn send(&self, mut entry: AuditEntry) {
        entry.node.clone_from(&self.node);
        // 받는 쪽이 먼저 빼지 않게 보내기 전에 센다.
        self.shared.queued.fetch_add(1, Ordering::Relaxed);
        let sent = self.tx.try_send(Msg::Entry(Box::new(entry)));
        if sent.is_err() {
            self.shared.queued.fetch_sub(1, Ordering::Relaxed);
        }
        match sent {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.shared.fail(AuditFailReason::Overflow);
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {
                self.shared.fail(AuditFailReason::Stopped);
                if !self.stopped.swap(true, Ordering::Relaxed) {
                    tracing::warn!("the audit log writer has stopped; entries are not recorded");
                }
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// 긴 문자열 필드를 `MAX_FIELD_BYTES`로 자른다(UTF-8 글자 경계, 잘랐으면 끝에 `…`).
fn truncate_fields(entry: &mut AuditEntry) {
    let fields = [
        (Some(&mut entry.path), MAX_FIELD_BYTES),
        (entry.target.as_mut().map(|t| &mut t.key), MAX_FIELD_BYTES),
        (entry.detail.as_mut(), MAX_FIELD_BYTES),
        (entry.user.as_mut(), MAX_FIELD_BYTES),
        (Some(&mut entry.action), MAX_FIELD_BYTES),
        (Some(&mut entry.method), MAX_METHOD_BYTES),
    ];
    for (field, max) in fields {
        let Some(field) = field else { continue };
        if field.len() > max {
            let mut end = max;
            while !field.is_char_boundary(end) {
                end -= 1;
            }
            field.truncate(end);
            field.push('…');
        }
    }
}

/// 한 IP(IPv6는 /64)의 끝난(또는 버린) 창에서 적지 않은 수
#[derive(Debug, PartialEq)]
struct Suppressed {
    key: String,
    count: u64,
    /// 그 창의 시작
    since: Instant,
}

/// 인증 없는 항목 `count`개를 적지 않았다는 항목. `ip`는 세는 단위(IPv6는 `…::/64`)다.
fn suppressed_entry(s: Suppressed) -> AuditEntry {
    // 창 시작(Instant)을 벽시계 시각으로 옮긴다.
    let ago = Instant::now()
        .saturating_duration_since(s.since)
        .as_millis() as u64;
    let since =
        time::OffsetDateTime::from_unix_timestamp((now_ms().saturating_sub(ago) / 1000) as i64)
            .ok()
            .and_then(|t| {
                t.format(&time::format_description::well_known::Rfc3339)
                    .ok()
            })
            .unwrap_or_default();
    AuditEntry {
        id: Uuid::now_v7(),
        time: now_ms(),
        // record·쓰기 스레드가 이 노드의 이름으로 채운다.
        node: String::new(),
        user: None,
        user_id: None,
        role: None,
        auth: AuditAuth::None,
        ip: s.key,
        method: String::new(),
        path: String::new(),
        action: "audit.suppressed".into(),
        target: None,
        status: 0,
        duration_ms: 0,
        detail: Some(format!(
            "{} unauthenticated requests not recorded since {since}",
            s.count
        )),
        outcome: None,
        task: None,
        folders: Vec::new(),
        seq: None,
        prev: None,
        hash: None,
    }
}

/// 인증 없는 항목을 세는 단위. IPv4는 주소, IPv6는 /64 네트워크(로그인 시도 제한과 같은 규칙)
fn unauthenticated_key(ip: &str) -> String {
    match ip.parse::<std::net::IpAddr>().map(crate::limit::counted_ip) {
        Ok(v6 @ std::net::IpAddr::V6(_)) => format!("{v6}/64"),
        Ok(v4) => v4.to_string(),
        Err(_) => ip.to_string(),
    }
}

/// 인증 없는 항목의 IP별 1분 창
#[derive(Default)]
struct Unauthenticated {
    windows: std::collections::HashMap<String, Window>,
    /// (창 시작, 키) 순서. 가장 오래된 창과 끝난 창을 훑지 않고 찾는다.
    order: std::collections::BTreeSet<(Instant, String)>,
}

struct Window {
    start: Instant,
    written: u32,
    /// 이 창에서 적지 않은 수
    suppressed: u64,
}

impl Window {
    fn new(start: Instant) -> Self {
        Self {
            start,
            written: 1,
            suppressed: 0,
        }
    }

    fn suppressed(&self, key: String) -> Option<Suppressed> {
        (self.suppressed > 0).then_some(Suppressed {
            key,
            count: self.suppressed,
            since: self.start,
        })
    }
}

impl Unauthenticated {
    /// `key`의 인증 없는 항목을 적을지와, 그 앞에 먼저 적을 넘친 수를 돌려준다.
    fn admit(&mut self, key: &str, now: Instant) -> (bool, Vec<Suppressed>) {
        let mut first = Vec::new();
        if let Some(w) = self.windows.get_mut(key) {
            if now.duration_since(w.start) < UNAUTHENTICATED_WINDOW {
                if w.written < UNAUTHENTICATED_PER_WINDOW {
                    w.written += 1;
                    return (true, first);
                }
                w.suppressed += 1;
                return (false, first);
            }
            // 쓰기 스레드가 훑기 전에 다시 왔다. 앞 창에서 넘친 수를 먼저 적고 새 창을 연다.
            let old = std::mem::replace(w, Window::new(now));
            self.order.remove(&(old.start, key.to_string()));
            self.order.insert((now, key.to_string()));
            first.extend(old.suppressed(key.to_string()));
            return (true, first);
        }
        if self.windows.len() >= UNAUTHENTICATED_IPS
            && let Some((_, oldest)) = self.order.pop_first()
            && let Some(w) = self.windows.remove(&oldest)
        {
            first.extend(w.suppressed(oldest));
        }
        self.windows.insert(key.to_string(), Window::new(now));
        self.order.insert((now, key.to_string()));
        (true, first)
    }

    /// 끝난 창을 모두 지우고, 그 가운데 넘친 수가 있는 것을 돌려준다.
    fn sweep(&mut self, now: Instant) -> Vec<Suppressed> {
        let mut out = Vec::new();
        while let Some((start, _)) = self.order.first()
            && now.duration_since(*start) >= UNAUTHENTICATED_WINDOW
        {
            let (_, key) = self.order.pop_first().expect("first above");
            if let Some(w) = self.windows.remove(&key) {
                out.extend(w.suppressed(key));
            }
        }
        out
    }

    /// 넘친 수가 남은 것을 모두 꺼낸다(종료 때).
    fn drain(&mut self) -> Vec<Suppressed> {
        self.order.clear();
        self.windows
            .drain()
            .filter_map(|(key, w)| w.suppressed(key))
            .collect()
    }
}

/// `n`번째 파일(0은 지금 파일)
fn file_path(dir: &Path, n: usize) -> PathBuf {
    if n == 0 {
        dir.join(FILE_NAME)
    } else {
        dir.join(format!("{FILE_NAME}.{n}"))
    }
}

/// 지금 파일과 회전, 해시 사슬
struct Writer {
    dir: PathBuf,
    node: String,
    max_file_size: u64,
    max_files: usize,
    /// 열지 못했으면 없다(다음 쓰기에서 다시 연다).
    file: Option<File>,
    size: u64,
    dirty: bool,
    /// 마지막으로 쓴 사슬 줄의 `seq`와 해시(새 사슬이면 0과 빈 문자열)
    seq: u64,
    prev: String,
    /// 남은 파일의 첫 사슬 줄 `seq`(열 때와 회전 때 센다). 아직 사슬 줄이 없으면 None
    oldest: Option<u64>,
    /// 썼지만 아직 fsync하지 않은 마지막 줄. `sync`가 `head`로 옮긴다.
    pending: Option<ChainHead>,
    head: Head,
    signing: Option<Arc<AuditSigning>>,
    /// 쓰지 못하는 까닭. 있는 동안 [`write`](Self::write)를 부르지 않는다([`recover`](Self::recover)가 푼다).
    failed: Option<AuditFailReason>,
    /// 마지막으로 fsync한 파일 크기와 그 뒤에 쓴 줄. fsync가 한 번 실패하면 뒤의 fsync가 성공해도 앞 줄이 디스크에 있다고 믿을
    /// 수 없으므로, 그 자리로 자르고 같은 바이트를 다시 쓴다.
    synced_size: u64,
    unsynced: Vec<String>,
    policy: Policy,
    /// 로그에 적은 가장 새 보존 표시(일수, 켠 때의 가장 오래된 줄)
    marked: Option<(u32, u64)>,
    /// 지난 정리(기한 지난 파일 지우기)와 지난 셈. 없으면 다음 회차에 한다.
    housekept: Option<Instant>,
    counted: Option<Instant>,
    /// 지우지 못한 마지막 때. 1초마다 지운 기록만 쌓이지 않게 한 시간 뒤에 다시 한다.
    expire_failed: Option<Instant>,
    /// 디스크 때문에 일찍 지운 마지막 때(유닉스 밀리초)
    cut_short: u64,
    retention: Option<AuditRetention>,
    /// 믿는 벽시계 시각과 그것을 본 때(처음에는 로그의 마지막 줄). 여기서 흐른 시간과 벽시계가 어긋나면 시계가 뛴 것이다.
    clock: (Instant, u64),
    /// 시계가 뛰어 이때(유닉스 밀리초)까지 기한 지우기를 멈춘다.
    hold_until: u64,
    #[cfg(test)]
    faults: Arc<tests::Faults>,
}

impl Writer {
    fn open(config: &AuditConfig, signing: Option<Arc<AuditSigning>>) -> io::Result<Self> {
        let mut writer = Self {
            dir: config.dir.clone(),
            node: config.node.clone(),
            max_file_size: config.max_file_size,
            max_files: config.max_files.max(1),
            file: None,
            size: 0,
            dirty: false,
            seq: 0,
            prev: String::new(),
            oldest: None,
            pending: None,
            head: Arc::default(),
            signing,
            failed: None,
            synced_size: 0,
            unsynced: Vec::new(),
            policy: Policy::default(),
            marked: None,
            housekept: None,
            counted: None,
            expire_failed: None,
            cut_short: 0,
            retention: None,
            clock: (Instant::now(), now_ms()),
            hold_until: 0,
            #[cfg(test)]
            faults: Arc::default(),
        };
        writer.cut_torn_tail()?;
        writer.reopen()?;
        writer.synced_size = writer.size;
        writer.count_oldest();
        let signed = writer.resume()?;
        // 지금 파일의 마지막 키 알림이 이 인증서가 아니면(처음, 다시 합류, 이름을 더해 다시 서명함) 알린다. 서명 없는 줄로
        // 끝나도(옛 판으로 내렸다가 올림) 알려, 그 서명이 앞 줄들을 덮게 한다.
        let noted = audit_chain::last_detail(&file_path(&writer.dir, 0), audit_chain::KEY_NOTICE)?;
        if let Some(s) = &writer.signing
            && (!signed || noted.as_deref() != Some(s.signer.cert_pem()))
        {
            writer.write_key_notice();
        }
        // 회전 직후에 멈췄으면 표시가 바로 앞 파일에 있다.
        for n in [0, 1] {
            let path = file_path(&writer.dir, n);
            if writer.hold_until == 0
                && let Ok(Some(d)) = audit_chain::last_detail(&path, audit_chain::CLOCK_JUMPED)
            {
                writer.hold_until = audit_chain::detail_number(&d, "hold_until").unwrap_or(0);
            }
            let mark = audit_chain::last_detail(&path, audit_chain::RETENTION_MARK);
            if writer.marked.is_none()
                && let Ok(Some(d)) = mark
            {
                let number = |key| audit_chain::detail_number(&d, key);
                writer.marked = number("days")
                    .and_then(|days| u32::try_from(days).ok())
                    .zip(number("since_seq"));
            }
        }
        let now = now_ms();
        // 앞서 있던 시계가 적은 먼 때까지 멈춰 있지 않게.
        writer.hold_until = writer.hold_until.min(now + CLOCK_HOLD_MS);
        // 설정을 알기 전에 다시 멈춰도 시계가 뛴 것이 로그에 남게 곧바로 본다.
        writer.check_clock(now);
        Ok(writer)
    }

    /// 지금 파일 끝의 줄바꿈 없는 조각(쓰다가 멈춘 줄 — 전원이 나간 때)을 잘라 낸다. 다 쓰지 못한 줄은 기록이 아니고, 남기면
    /// 다음 줄과 붙어 사슬 중간의 망가진 줄이 된다.
    fn cut_torn_tail(&self) -> io::Result<()> {
        let mut file = match OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(file_path(&self.dir, 0))
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let (start, tail) = read_tail(&mut file)?;
        if tail.is_empty() || tail.ends_with(b"\n") {
            return Ok(());
        }
        let keep = match tail.iter().rposition(|b| *b == b'\n') {
            Some(i) => start + i as u64 + 1,
            None if start == 0 => 0,
            // 끝 조각이 읽은 범위보다 길다(그런 줄은 쓰지 않는다) — 건드리지 않는다.
            None => return Ok(()),
        };
        tracing::warn!(
            bytes = file.metadata()?.len() - keep,
            "cutting an unfinished line off the end of the audit log"
        );
        file.set_len(keep)
    }

    /// 남은 파일의 첫 사슬 줄을 센다(열 때와 회전 뒤).
    fn count_oldest(&mut self) {
        let files = audit_chain::log_files(&self.dir).unwrap_or_default();
        self.oldest = audit_chain::first_chained_seq(&files);
    }

    /// 마지막 사슬 줄(가장 새 비지 않은 파일의 마지막 줄)에서 `seq`·해시를 이어받는다. 없거나 해시 없는 옛 줄(업그레이드 전)이면
    /// 새 사슬을 `audit.chain-started` 항목으로 시작한다. 회전한 파일 자리의 보통 파일이 아닌 것(심볼릭 링크 등)이나 읽지
    /// 못하는 파일은 경고하고 건너뛴다(켜기를 막지 않는다 — 확인이 문제로 알린다). 마지막 줄에 서명이 있거나 새 사슬이면 참
    fn resume(&mut self) -> io::Result<bool> {
        let mut last = None;
        for path in audit_chain::log_files(&self.dir)?.into_iter().rev() {
            let mut file = match audit_chain::open_log(&path) {
                Ok(audit_chain::LogFile::File(f)) => f,
                Ok(audit_chain::LogFile::Missing) => continue,
                Ok(audit_chain::LogFile::NotAFile) => {
                    tracing::warn!(path = %path.display(), "skipping an audit log file that is not a regular file");
                    continue;
                }
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "cannot read an audit log file");
                    continue;
                }
            };
            let tail = match read_tail(&mut file) {
                Ok((_, tail)) => tail,
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "cannot read an audit log file");
                    continue;
                }
            };
            if let Some(line) = tail
                .split(|b| *b == b'\n')
                .rev()
                .find(|l| !l.iter().all(u8::is_ascii_whitespace))
            {
                last = Some(audit_chain::classify(line));
                break;
            }
        }
        let detail = match last {
            Some(ChainLine::Chained {
                seq, hash, signed, ..
            }) => {
                self.seq = seq;
                self.clock.1 = signed.time;
                self.prev = hash.clone();
                let oldest = *self.oldest.get_or_insert(seq);
                let key = self.key();
                *self.head.lock().unwrap() = Some(ChainHead {
                    seq,
                    hash,
                    oldest,
                    key,
                });
                return Ok(signed.sig.is_some());
            }
            None => "new audit chain (empty log)",
            Some(_) => "new audit chain after entries without a hash",
        };
        let mut started = system_entry(
            "audit.chain-started",
            AuditTarget {
                kind: "nodes".into(),
                key: self.node.clone(),
            },
            detail,
        );
        started.node.clone_from(&self.node);
        // 서명하는 줄보다 키 알림이 먼저다.
        self.write_key_notice();
        self.write(&started);
        Ok(true)
    }

    fn reopen(&mut self) -> io::Result<()> {
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            // 심볼릭 링크를 따라가 다른 파일에 쓰지 않는다.
            .custom_flags(libc::O_NOFOLLOW)
            .open(file_path(&self.dir, 0))?;
        // 이미 있던 파일도 0600으로 맞춘다.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        self.size = file.metadata()?.len();
        self.file = Some(file);
        Ok(())
    }

    /// 사슬 칸을 넣어 한 줄을 덧붙인다. 붙인 뒤에 tracing(`opl_audit` — journald·rsyslog로 나감)에도 같은 줄을 내보내 바깥
    /// 사본이 그대로 증거가 된다. 실패하면 줄을 쥔 채 `failed`가 된다 — 사슬은 이어진 것이고 `recover`가 같은 바이트를 쓴다.
    fn write(&mut self, entry: &AuditEntry) {
        let mut entry = entry.clone();
        let seq = self.seq + 1;
        let signer = self.signing.clone();
        let signer = signer.as_ref().map(|s| &s.signer);
        let Ok(mut json) = audit_chain::seal_signed(&mut entry, seq, self.prev.clone(), signer)
        else {
            return;
        };
        if self.full(json.len()) {
            if let Err(e) = self.rotate_out(now_ms()) {
                // 파일 이름을 바꾸지 못했다. 기록을 잃지 않게 지금 파일에 이어 쓰고 다음 줄에서 다시 해 본다.
                tracing::warn!("cannot rotate the audit log: {e}");
            }
            // 회전하며 적은 줄이 `seq`를 썼으므로 이 줄을 다시 묶는다.
            if self.seq + 1 != seq {
                let sealed =
                    audit_chain::seal_signed(&mut entry, self.seq + 1, self.prev.clone(), signer);
                let Ok(again) = sealed else { return };
                json = again;
            }
        }
        self.write_sealed(entry, &json);
    }

    /// 뒤 줄에 서명할 키의 인증서를 적는다. 회전하지 않는다.
    fn write_key_notice(&mut self) {
        let Some(signing) = self.signing.clone() else {
            return;
        };
        self.write_own(audit_chain::KEY_NOTICE, signing.signer.cert_pem());
    }

    /// 로그 자신에 관한 줄을 적는다. 회전하지 않는다.
    fn write_own(&mut self, action: &str, detail: &str) {
        let target = AuditTarget {
            kind: "nodes".into(),
            key: self.node.clone(),
        };
        let mut entry = system_entry(action, target, detail);
        entry.node.clone_from(&self.node);
        let (seq, prev) = (self.seq + 1, self.prev.clone());
        let signing = self.signing.clone();
        let signer = signing.as_ref().map(|s| &s.signer);
        if let Ok(json) = audit_chain::seal_signed(&mut entry, seq, prev, signer) {
            self.write_sealed(entry, &json);
        }
    }

    fn key(&self) -> Option<String> {
        self.signing
            .as_ref()
            .map(|s| s.signer.fingerprint().to_string())
    }

    /// 줄 하나(줄바꿈 빼고 `len`바이트)를 더하면 지금 파일이 최대 크기를 넘는다.
    fn full(&self, len: usize) -> bool {
        self.file.is_some() && self.size > 0 && self.size + len as u64 + 1 > self.max_file_size
    }

    /// 사슬 칸을 넣은 줄로 사슬을 잇고 파일에 덧붙인다.
    fn write_sealed(&mut self, entry: AuditEntry, json: &str) {
        let seq = entry.seq.unwrap_or_default();
        tracing::info!(target: "opl_audit", "{json}");
        let hash = entry.hash.unwrap_or_default();
        self.seq = seq;
        self.prev.clone_from(&hash);
        let oldest = *self.oldest.get_or_insert(seq);
        self.pending = Some(ChainHead {
            seq,
            hash,
            oldest,
            key: self.key(),
        });
        self.unsynced.push(format!("{json}\n"));
        if self.failed.is_none()
            && let Err(e) = self.append(self.unsynced.len() - 1)
        {
            self.fail(AuditFailReason::Write, &e);
        }
    }

    fn fail(&mut self, reason: AuditFailReason, e: &io::Error) {
        if self.failed.is_none() {
            tracing::error!("cannot write the audit log: {e}");
        }
        self.failed = Some(reason);
        self.file = None;
    }

    /// `unsynced[from..]`를 지금 파일에 덧붙인다.
    fn append(&mut self, from: usize) -> io::Result<()> {
        if self.file.is_none() {
            self.reopen()?;
        }
        #[cfg(test)]
        self.faults.check(&self.faults.write)?;
        let file = self.file.as_mut().expect("opened above");
        for line in &self.unsynced[from..] {
            file.write_all(line.as_bytes())?;
            self.size += line.len() as u64;
        }
        self.dirty = true;
        Ok(())
    }

    /// 실패한 쓰기를 다시 해 본다: 마지막으로 fsync한 자리로 파일을 자르고 그 뒤의 줄을 모두 다시 쓴다.
    fn recover(&mut self) {
        // 디스크 바닥은 여유가 조금 더 생긴 뒤에 푼다(1초마다 풀렸다 막히지 않게).
        if self.failed.is_none()
            || (self.failed == Some(AuditFailReason::Disk)
                && self
                    .space()
                    .is_some_and(|s| s.free < self.stop_below(s) + DISK_SLACK))
        {
            return;
        }
        self.file = None;
        let again = self.reopen().and_then(|()| {
            if self.size > self.synced_size {
                self.file
                    .as_ref()
                    .expect("opened above")
                    .set_len(self.synced_size)?;
                self.size = self.synced_size;
            }
            self.append(0)
        });
        if let Err(e) = again {
            return self.fail(AuditFailReason::Write, &e);
        }
        self.failed = None;
        self.sync();
    }

    /// `.N` → `.N+1`, 지금 파일 → `.1`로 민 뒤 새 파일을 연다. 지우지 않는다. 밀다가 멈추면 번호에 빈 자리가 생기지만 차례는 그대로다.
    fn rotate(&mut self) -> io::Result<()> {
        self.sync();
        if self.failed.is_some() {
            return Err(io::Error::other("the current file is not synced"));
        }
        self.file = None;
        // 큰 번호부터, 있는 파일만
        for n in self.numbers()?.into_iter().chain([0]) {
            rename(&file_path(&self.dir, n), &file_path(&self.dir, n + 1))?;
        }
        // 지금 파일은 이제 새 파일이다. 여는 데 실패해도 다시 쓰기가 옛 파일의 크기로 자르지 않게 먼저 비운다.
        self.size = 0;
        self.synced_size = 0;
        self.reopen()?;
        self.synced_size = self.size;
        self.count_oldest();
        Ok(())
    }

    /// 남은 회전 파일의 번호(큰 것부터 = 오래된 것부터)
    fn numbers(&self) -> io::Result<Vec<usize>> {
        let mut out = Vec::new();
        for item in std::fs::read_dir(&self.dir)? {
            let name = item?.file_name();
            out.extend(name.to_str().and_then(audit_chain::log_file_number));
        }
        out.retain(|n| *n > 0);
        out.sort_unstable_by(|a, b| b.cmp(a));
        Ok(out)
    }

    /// 회전하고, 지울 때가 된 파일을 지운다. 새 파일은 키 알림과 보존 표시로 시작해 그 파일만으로 확인할 수 있다.
    fn rotate_out(&mut self, now: u64) -> io::Result<()> {
        let due = match self.policy.keep {
            Keep::Unknown => Vec::new(),
            Keep::Files => {
                self.rotate()?;
                self.trim_files()?;
                self.start_file();
                return Ok(());
            }
            Keep::Days(days) => {
                self.check_clock(now);
                self.older_than(days, now, u64::MAX)?
            }
        };
        self.expire(due, "age")
    }

    /// 파일 수로 지운다(기간을 정하지 않은 클러스터).
    fn trim_files(&mut self) -> io::Result<()> {
        for n in self.numbers()? {
            if n >= self.max_files {
                remove(&file_path(&self.dir, n))?;
            }
        }
        self.count_oldest();
        Ok(())
    }

    /// 새 파일의 첫머리
    fn start_file(&mut self) {
        if self.size > 0 || self.failed.is_some() {
            return;
        }
        self.write_key_notice();
        if let Some((days, since)) = self.marked.filter(|(days, _)| *days > 0) {
            self.mark(days, since);
        }
        // 유예 중에 다시 켜도 알게 가장 새 파일에 둔다.
        if now_ms() < self.hold_until {
            self.note_clock(self.clock.1);
        }
    }

    /// 벽시계가 흐른 시간과 어긋나면(앞이나 뒤로 뜀, 오래 꺼져 있었음) [`CLOCK_HOLD_MS`] 동안 기한 지우기를 멈춘다. 틀린
    /// 시각 하나로 모든 증거가 한꺼번에 기한을 넘기지 않게.
    fn check_clock(&mut self, now: u64) {
        let expected = self.clock.1 + self.clock.0.elapsed().as_millis() as u64;
        if now.abs_diff(expected) <= CLOCK_JUMP_MS {
            return;
        }
        tracing::warn!(
            expected,
            now,
            "the clock does not match the audit log; old audit log files are kept for now"
        );
        self.clock = (Instant::now(), now);
        self.hold_until = now + CLOCK_HOLD_MS;
        self.note_clock(expected);
    }

    fn note_clock(&mut self, expected: u64) {
        let (now, hold_until) = (self.clock.1, self.hold_until);
        let detail = format!("expected={expected} now={now} hold_until={hold_until}");
        self.write_own(audit_chain::CLOCK_JUMPED, &detail);
    }

    fn mark(&mut self, days: u32, since: u64) {
        let detail = format!("days={days} since_seq={since}");
        self.write_own(audit_chain::RETENTION_MARK, &detail);
        self.marked = Some((days, since));
    }

    /// 가장 새 줄도 `days`일이 지난 회전 파일(오래된 것부터 이어진 것만, 크기 합이 `bytes`를 채울 때까지). 시계가 뒤로 갔거나
    /// 줄의 시각을 믿을 수 없을 때 일찍 지우지 않게 마지막 줄의 시각과 파일이 바뀐 시각 가운데 늦은 것을 본다. 시각이 앞날인
    /// 파일(시계가 앞서 있던 때)은 그 뒤 파일이 기한을 넘겼을 때 함께 고른다. 시계가 뛴 뒤의 유예 동안에는 고르지 않는다.
    fn older_than(&self, days: u32, now: u64, mut bytes: u64) -> io::Result<Vec<Due>> {
        let age = u64::from(days) * DAY_MS;
        let mut out = Vec::new();
        if self
            .expire_failed
            .is_some_and(|t| t.elapsed() < COUNT_EVERY)
            || now < self.hold_until
        {
            return Ok(out);
        }
        // 뒤 파일이 기한을 넘기기를 기다리는 앞날 시각의 파일과 그 크기
        let (mut future, mut size) = (Vec::new(), 0);
        for n in self.numbers()? {
            let path = file_path(&self.dir, n);
            let audit_chain::LogFile::File(mut file) = audit_chain::open_log(&path)? else {
                continue;
            };
            let meta = file.metadata()?;
            let changed = meta
                .modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            if bytes == 0 {
                break;
            }
            let (_, tail) = read_tail(&mut file)?;
            let last = tail.split(|b| *b == b'\n').rev().find_map(line_place);
            let at = last.map_or(0, |(_, time)| time);
            let at = at.max(changed.as_millis() as u64);
            let ahead = at > now + CLOCK_JUMP_MS;
            if !ahead && at + age >= now {
                break;
            }
            let first = ends(&path)?.first;
            size += meta.len();
            future.push(Due { n, first, last });
            if !ahead {
                out.append(&mut future);
                bytes = bytes.saturating_sub(std::mem::take(&mut size));
            }
        }
        Ok(out)
    }

    /// 회전하면서 `due`(오래된 것부터 이어진 회전 파일)를 지운다. 차례가 중요하다: 지운 기록을 먼저 디스크에 내리고, 회전해 닻 줄이
    /// 가장 새 파일에 있지 않게 한 뒤 지운다 — 어디서 멈춰도 까닭 없이 사라진 줄이 없고 옛 확인기도 속지 않는다.
    fn expire(&mut self, due: Vec<Due>, reason: &str) -> io::Result<()> {
        if !due.is_empty() {
            let (from_seq, from) = due.iter().find_map(|d| d.first).unwrap_or_default();
            // 사슬 줄이 없는 파일(업그레이드 전)만 지우면 덮을 `seq`가 없다.
            let last = due.iter().filter_map(|d| d.last);
            let (to_seq, to) = last.max_by_key(|(seq, _)| *seq).unwrap_or_default();
            self.write_own(
                audit_chain::EXPIRED,
                &format!("from_seq={from_seq} to_seq={to_seq} from={from} to={to} reason={reason}"),
            );
        }
        // 회전하며 번호가 하나씩 밀린다.
        let removed = self.rotate().and_then(|()| {
            due.iter()
                .try_for_each(|d| remove(&file_path(&self.dir, d.n + 1)))
        });
        #[cfg(test)]
        let removed = removed.and_then(|()| self.faults.check(&self.faults.remove));
        if !due.is_empty() {
            self.expire_failed = removed.is_err().then(Instant::now);
        }
        removed?;
        self.count_oldest();
        self.start_file();
        Ok(())
    }

    /// 클러스터 설정을 따른다(1초마다): 보존 표시, 하루 한 번 정리, 디스크 바닥, 1시간마다 셈.
    fn follow(&mut self, mut policy: Policy, now: u64) {
        // 기간은 한 번 정하면 없앨 수 없다. 기간 없는 다른 클러스터로 옮겨 와도 이 로그의 기간을 지킨다.
        if policy.keep == Keep::Files
            && let Some((days, _)) = self.marked
            && days > 0
        {
            policy.keep = Keep::Days(days);
        }
        if policy.keep != self.policy.keep {
            (self.housekept, self.counted) = (None, None);
        }
        self.policy = policy;
        if self.failed.is_some() {
            return;
        }
        self.check_clock(now);
        if policy.keep == Keep::Unknown {
            return;
        }
        let days = match policy.keep {
            Keep::Days(days) => days,
            _ => 0,
        };
        // 켠 때의 가장 오래된 줄은 일수를 바꿔도 그대로다.
        let since = match self.marked {
            Some((was, since)) if was > 0 => since,
            _ => self.oldest.unwrap_or(1),
        };
        if self.marked.map_or(0, |(was, _)| was) != days {
            self.mark(days, since);
        }
        let due = |last: Option<Instant>, every| last.is_none_or(|t| t.elapsed() >= every);
        if due(self.housekept, HOUSEKEEP_EVERY) {
            self.housekept = Some(Instant::now());
            if let Err(e) = self.housekeep(now) {
                tracing::warn!("cannot remove old audit log files: {e}");
            }
        }
        if days > 0 {
            self.check_disk(now);
        }
        if due(self.counted, COUNT_EVERY) {
            self.counted = Some(Instant::now());
            self.retention = self.count(now).unwrap_or_default();
        }
    }

    /// 지울 때가 된 파일을 지운다. 조용한 노드의 기록도 기한에 지워지게 30일 넘은 지금 파일은 회전한다.
    fn housekeep(&mut self, now: u64) -> io::Result<()> {
        let Keep::Days(days) = self.policy.keep else {
            return self.trim_files();
        };
        let due = self.older_than(days, now, u64::MAX)?;
        let first = ends(&file_path(&self.dir, 0))?.first;
        if !due.is_empty() || first.is_some_and(|(_, time)| time + ROTATE_AFTER_MS < now) {
            self.expire(due, "age")?;
        }
        Ok(())
    }

    /// 감사 로그는 Raft와 같은 디스크에 있다. 바닥 아래면 `continue`는 90일 지난 것만 일찍 지우고 512 MiB에서, `block`은 지우지
    /// 않고 바닥에서 쓰기를 멈춘다.
    fn check_disk(&mut self, now: u64) {
        let Some(space) = self.space() else { return };
        if !self.policy.block && space.free < space.floor() {
            let need = space.floor() - space.free;
            let min = orbivisor_types::settings::MIN_AUDIT_RETENTION_DAYS;
            let cut = self.older_than(min, now, need).and_then(|due| {
                if due.is_empty() {
                    return Ok(false);
                }
                self.expire(due, "disk").map(|()| true)
            });
            match cut {
                Ok(true) => {
                    self.cut_short = now;
                    self.counted = None;
                }
                Ok(false) => {}
                Err(e) => tracing::warn!("cannot remove old audit log files: {e}"),
            }
        }
        if self.space().is_some_and(|s| s.free < self.stop_below(s)) {
            self.sync();
            let e = io::Error::other("not enough free disk space");
            self.fail(AuditFailReason::Disk, &e);
        }
    }

    /// 빈 자리가 이보다 적으면 쓰기를 멈춘다.
    fn stop_below(&self, space: Space) -> u64 {
        if self.policy.block {
            space.floor()
        } else {
            DISK_RESERVE
        }
    }

    fn space(&self) -> Option<Space> {
        #[cfg(test)]
        if let Some(space) = *self.faults.space.lock().unwrap() {
            return Some(space);
        }
        space(&self.dir)
    }

    /// 남은 기록과 디스크 예상
    fn count(&self, now: u64) -> io::Result<Option<AuditRetention>> {
        let Keep::Days(days) = self.policy.keep else {
            return Ok(None);
        };
        let files = audit_chain::log_files(&self.dir)?;
        let (mut bytes, mut recent) = (0, 0);
        for path in &files {
            let meta = std::fs::symlink_metadata(path)?;
            bytes += meta.len();
            let changed = meta
                .modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            if changed.as_millis() as u64 + WEEK_MS >= now {
                recent += meta.len();
            }
        }
        let mut oldest_at = now;
        for path in &files {
            if let Some((_, time)) = ends(path)?.first {
                oldest_at = time;
                break;
            }
        }
        let kept_ms = now.saturating_sub(oldest_at);
        // 하루도 안 된 로그는 속도를 알 수 없으므로 하루로 센다.
        let per_day = recent / (kept_ms.clamp(DAY_MS, WEEK_MS) / DAY_MS);
        let days_left = self
            .space()
            .and_then(|s| s.free.saturating_sub(s.floor()).checked_div(per_day))
            .and_then(|d| u32::try_from(d).ok())
            .filter(|d| *d <= orbivisor_types::settings::MAX_AUDIT_RETENTION_DAYS);
        // 앞으로 쌓일 날: 기한까지 남은 만큼. 그 뒤는 지우는 만큼 쓴다.
        let to_go = u64::from(days).saturating_sub(kept_ms / DAY_MS);
        let short = days_left.is_some_and(|d| u64::from(d) < to_go)
            || (self.cut_short > 0 && now < self.cut_short + WEEK_MS);
        Ok(Some(AuditRetention {
            oldest_at,
            bytes,
            days_left,
            short,
        }))
    }

    fn sync(&mut self) {
        if !self.dirty || self.failed.is_some() {
            return;
        }
        if let Some(file) = &self.file {
            let synced = file.sync_data();
            #[cfg(test)]
            let synced = synced.and_then(|()| self.faults.check(&self.faults.sync));
            if let Err(e) = synced {
                return self.fail(AuditFailReason::Sync, &e);
            }
        }
        self.dirty = false;
        self.synced_size = self.size;
        self.unsynced.clear();
        if let Some(mut head) = self.pending.take() {
            // 그사이 앞 파일을 지웠을 수 있다.
            head.oldest = self.oldest.unwrap_or(head.oldest);
            *self.head.lock().unwrap() = Some(head);
        }
    }
}

const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const WEEK_MS: u64 = 7 * DAY_MS;
/// 기간 보존이면 첫 줄이 이만큼 지난 지금 파일을 회전한다.
const ROTATE_AFTER_MS: u64 = 30 * DAY_MS;
/// 벽시계가 흐른 시간과 이만큼 넘게 어긋나면 시계가 뛴 것으로 본다.
const CLOCK_JUMP_MS: u64 = DAY_MS;
/// 시계가 뛴 뒤 기한 지우기를 멈추는 기간(고칠 시간)
const CLOCK_HOLD_MS: u64 = 3 * DAY_MS;
const HOUSEKEEP_EVERY: Duration = Duration::from_secs(24 * 3600);
const COUNT_EVERY: Duration = Duration::from_secs(3600);
/// `continue`에서도 Raft를 위해 남겨 두는 빈 자리
const DISK_RESERVE: u64 = 512 << 20;
/// 디스크 때문에 멈춘 쓰기를 다시 시작하는 여유
const DISK_SLACK: u64 = 64 << 20;

/// 파일 시스템의 빈 자리(바이트)
#[derive(Debug, Clone, Copy)]
struct Space {
    free: u64,
    total: u64,
}

impl Space {
    /// 디스크 바닥: 2 GiB와 5 % 가운데 큰 것
    fn floor(self) -> u64 {
        (2 << 30).max(self.total / 20)
    }
}

/// `dir`이 있는 파일시스템의 남은 바이트
pub(crate) fn free_bytes(dir: &Path) -> Option<u64> {
    space(dir).map(|s| s.free)
}

fn space(dir: &Path) -> Option<Space> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs는 숫자만 담은 구조체고, 경로는 NUL로 끝나는 살아 있는 문자열이다.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut s) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)]
    let (block, free, total) = (s.f_frsize as u64, s.f_bavail as u64, s.f_blocks as u64);
    Some(Space {
        free: free * block,
        total: total * block,
    })
}

/// 지울 회전 파일: 번호와 첫·마지막 줄의 (`seq`, 시각)
struct Due {
    n: usize,
    first: Option<(u64, u64)>,
    last: Option<(u64, u64)>,
}

/// 줄의 (`seq`, 시각). `seq`는 사슬 전의 줄이면 0
fn line_place(line: &[u8]) -> Option<(u64, u64)> {
    #[derive(Deserialize)]
    struct Place {
        #[serde(default)]
        seq: u64,
        time: u64,
    }
    let p: Place = serde_json::from_slice(line).ok()?;
    Some((p.seq, p.time))
}

/// 파일의 양 끝. 본문은 읽지 않는다.
#[derive(Default)]
struct Ends {
    /// 첫 줄과 마지막 줄의 (`seq`, 시각)
    first: Option<(u64, u64)>,
    last: Option<(u64, u64)>,
    /// 첫머리의 표시 줄 다음 첫 줄의 시각. 표시(사슬 시작·키 알림·보존)는 열거나 회전한 때의 시각이라 뒤에 이어 받은 줄이 더
    /// 이를 수 있다.
    began: Option<u64>,
}

fn ends(path: &Path) -> io::Result<Ends> {
    let audit_chain::LogFile::File(mut file) = audit_chain::open_log(path)? else {
        return Ok(Ends::default());
    };
    let mut head = Vec::new();
    (&mut file).take(HEAD_BYTES).read_to_end(&mut head)?;
    let began = head
        .split(|b| *b == b'\n')
        .filter_map(|l| parse(std::str::from_utf8(l).ok()?))
        .find(|e| {
            !matches!(
                e.action.as_str(),
                "audit.chain-started"
                    | audit_chain::KEY_NOTICE
                    | audit_chain::RETENTION_MARK
                    | audit_chain::CLOCK_JUMPED
            )
        })
        .map(|e| e.time);
    let first = head.split(|b| *b == b'\n').find_map(line_place);
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(HEAD_BYTES)))?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)?;
    let last = tail.split(|b| *b == b'\n').rev().find_map(line_place);
    Ok(Ends { first, last, began })
}

/// 파일의 시각 범위를 볼 때 읽는 양(줄 몇십 개)
const HEAD_BYTES: u64 = 64 << 10;

/// 파일 끝 `RESUME_TAIL_BYTES`를 읽는다(읽기 시작 자리와 바이트). 중간에서 시작했으면 첫 조각 줄은 뺀다.
fn read_tail(file: &mut File) -> io::Result<(u64, Vec<u8>)> {
    let len = file.metadata()?.len();
    let start = len.saturating_sub(RESUME_TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)?;
    if start == 0 {
        return Ok((0, tail));
    }
    let cut = tail
        .iter()
        .position(|b| *b == b'\n')
        .map_or(tail.len(), |i| i + 1);
    Ok((start + cut as u64, tail.split_off(cut)))
}

fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::rename(from, to) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// 새 파일부터 줄을 거꾸로 훑어 조건에 맞는 것을 `limit + 1`개까지 모은다. 망가진 줄은 건너뛴다.
fn read_dir(dir: &Path, query: &AuditQuery) -> io::Result<Vec<AuditEntry>> {
    let want = query.limit as usize + 1;
    let mut out = Vec::new();
    // 읽는 중에 회전하면 같은 항목이 두 파일에서 보일 수 있다.
    let mut seen = std::collections::HashSet::new();
    // 남은 파일의 번호(큰 것부터). 읽는 사이에 회전하면 번호가 하나씩 밀리므로 다 읽었거나 파일이 없어졌으면 다시 본다.
    let numbers = |from: usize| -> io::Result<Vec<usize>> {
        let files = audit_chain::log_files(dir)?;
        let numbers = files.iter().filter_map(|p| {
            audit_chain::log_file_number(p.file_name()?.to_str()?).filter(|n| *n >= from)
        });
        Ok(numbers.collect())
    };
    let mut left = Vec::new();
    let mut next = 0;
    loop {
        if left.is_empty() {
            left = numbers(next)?;
        }
        let Some(n) = left.pop() else { break };
        next = n + 1;
        let path = file_path(dir, n);
        if !path.exists() {
            left.clear();
            continue;
        }
        // 파일 안은 오래된 것부터다. 가장 새 것이 범위 앞이면 더 오래된 파일도 그렇고, 범위 밖인 파일은 본문을 읽지 않는다.
        let ends = match ends(&path) {
            Ok(ends) => ends,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if ends.last.is_some_and(|(_, time)| time < query.since) {
            break;
        }
        if ends.began.is_some_and(|time| time > query.until)
            && ends.last.is_some_and(|(_, time)| time > query.until)
        {
            continue;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for entry in text.lines().rev().filter_map(parse) {
            if query.matches(&entry) && seen.insert(entry.id) {
                out.push(entry);
                if out.len() >= want {
                    break;
                }
            }
        }
        if out.len() >= want {
            break;
        }
    }
    out.sort_by_key(|e| std::cmp::Reverse((e.time, e.id)));
    Ok(out)
}

fn parse(line: &str) -> Option<AuditEntry> {
    serde_json::from_str(line).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// 쓰기·fsync 실패를 넣는다.
    #[derive(Default)]
    pub(super) struct Faults {
        pub(super) write: AtomicBool,
        pub(super) sync: AtomicBool,
        pub(super) remove: AtomicBool,
        pub(super) space: Mutex<Option<Space>>,
    }

    impl Faults {
        pub(super) fn check(&self, fault: &AtomicBool) -> io::Result<()> {
            if fault.load(Ordering::Relaxed) {
                return Err(io::Error::from_raw_os_error(libc::ENOSPC));
            }
            Ok(())
        }
    }

    fn config(dir: &Path, max_file_size: u64, max_files: usize) -> AuditConfig {
        AuditConfig {
            dir: dir.join("audit"),
            node: "n1".into(),
            max_file_size,
            max_files,
        }
    }

    fn entry(time: u64, user: &str, action: &str) -> AuditEntry {
        AuditEntry {
            id: Uuid::now_v7(),
            time,
            node: "n1".into(),
            user: Some(user.into()),
            user_id: None,
            role: None,
            auth: AuditAuth::Session,
            ip: "127.0.0.1".into(),
            method: "POST".into(),
            path: "/vms".into(),
            action: action.into(),
            target: None,
            status: 201,
            duration_ms: 3,
            detail: None,
            outcome: None,
            task: None,
            folders: Vec::new(),
            seq: None,
            prev: None,
            hash: None,
        }
    }

    fn all(limit: u32) -> AuditQuery {
        AuditQuery {
            since: 0,
            until: u64::MAX,
            user: None,
            action: None,
            limit,
            folders: None,
            folder_paths: Vec::new(),
        }
    }

    /// 사슬 시작 항목(`audit.chain-started` — 열 때 쓴다)을 뺀 것
    fn logged(entries: Vec<AuditEntry>) -> Vec<AuditEntry> {
        entries
            .into_iter()
            .filter(|e| {
                !matches!(
                    e.action.as_str(),
                    "audit.chain-started" | audit_chain::CLOCK_JUMPED
                )
            })
            .collect()
    }

    /// 사슬 시작 항목을 뺀 시각
    fn times(entries: &[AuditEntry]) -> Vec<u64> {
        logged(entries.to_vec()).iter().map(|e| e.time).collect()
    }

    /// 파일의 항목(사슬 시작 항목은 뺀다)
    fn lines(path: &Path) -> Vec<AuditEntry> {
        logged(
            std::fs::read_to_string(path)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect(),
        )
    }

    /// 한 줄의 크기의 위 한도(두 자리 `seq`, 사슬 칸 포함)
    fn line_len(time: u64) -> u64 {
        let mut e = entry(time, "alice", "POST /vms");
        audit_chain::seal(&mut e, 10, "0".repeat(64)).unwrap().len() as u64 + 1
    }

    /// 디렉터리의 사슬을 확인한다.
    fn verify_log(dir: &Path, head: Option<ChainHead>) -> ChainReport {
        let anchor = head.map(|h| audit_chain::ChainAnchor {
            seq: h.seq,
            hash: h.hash,
            oldest_seq: Some(h.oldest),
        });
        audit_chain::verify_files(&audit_chain::log_files(dir).unwrap(), anchor).unwrap()
    }

    /// 다른 클러스터 중계의 `X-Orbivisor-On-Behalf-Of`는 보이는 ASCII만 200바이트까지 남긴다(계획 90-3).
    #[test]
    fn on_behalf_of_keeps_visible_ascii_only() {
        let mut headers = HeaderMap::new();
        assert_eq!(on_behalf_of(&headers), None);
        for (value, got) in [
            ("lab/alice", Some("on-behalf-of=lab/alice")),
            ("lab/a b\tc", Some("on-behalf-of=lab/abc")),
            ("   ", None),
        ] {
            headers.insert(&ON_BEHALF_OF_HEADER, value.parse().unwrap());
            assert_eq!(on_behalf_of(&headers).as_deref(), got, "{value:?}");
        }
        headers.insert(
            &ON_BEHALF_OF_HEADER,
            axum::http::HeaderValue::from_bytes(b"lab/\xea\xb9\x80x").unwrap(),
        );
        assert_eq!(
            on_behalf_of(&headers).as_deref(),
            Some("on-behalf-of=lab/x")
        );
        headers.insert(&ON_BEHALF_OF_HEADER, "a".repeat(300).parse().unwrap());
        assert_eq!(
            on_behalf_of(&headers).unwrap().len(),
            "on-behalf-of=".len() + 200
        );
    }

    #[test]
    fn target_is_the_first_segment_and_the_first_parameter() {
        let t = |template, path| target(template, path).map(|t| (t.kind, t.key));
        assert_eq!(
            t("/vms/{key}/actions/{action}", "/vms/web-1/actions/start"),
            Some(("vms".into(), "web-1".into()))
        );
        assert_eq!(
            t("/vms/{key}/snapshots/{name}", "/vms/web-1/snapshots/s1"),
            Some(("vms".into(), "web-1".into()))
        );
        assert_eq!(t("/users", "/users"), None);
        assert_eq!(t("/auth/login", "/auth/login"), None);
        assert_eq!(api_path("/api/v1/vms/{key}"), "/vms/{key}");
        assert_eq!(api_path("/vms"), "/vms");
    }

    #[tokio::test]
    async fn writes_and_reads_back_with_private_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 8);
        let log = AuditLog::open(config.clone()).unwrap();
        let mut first = entry(1_000, "alice", "POST /vms");
        // node는 이 노드의 이름으로 바뀐다.
        first.node = "other".into();
        log.record(first.clone());
        log.record(entry(2_000, "bob", "DELETE /vms/{key}"));
        log.shutdown().await;
        // shutdown 뒤의 항목은 적지 않는다.
        log.record(entry(3_000, "carol", "POST /vms"));

        let dir_mode = std::fs::metadata(&config.dir).unwrap().permissions().mode();
        assert_eq!(dir_mode & 0o777, 0o700);
        let file = config.dir.join("audit.log");
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        let read = logged(log.read(all(10)).await.unwrap());
        assert_eq!(times(&read), [2_000, 1_000]);
        assert_eq!(read[1].node, "n1");
        assert_eq!(read[1].id, first.id);
        assert_eq!(lines(&file).len(), 2);
    }

    /// 시스템 항목은 사용자·요청 없이 대상과 설명만 있고, 적으면 이 노드의 이름이 들어간다.
    #[tokio::test]
    async fn system_entries_have_a_target_and_detail_but_no_request() {
        let tmp = tempfile::tempdir().unwrap();
        let log = AuditLog::open(config(tmp.path(), 1 << 20, 8)).unwrap();
        let target = AuditTarget {
            kind: "nodes".into(),
            key: "n1".into(),
        };
        let entry = system_entry("node.bond-degraded", target.clone(), "bond0: eno2 down");
        assert_eq!(
            (
                entry.user.as_deref(),
                entry.auth,
                entry.ip.as_str(),
                entry.status
            ),
            (None, AuditAuth::None, "", 0)
        );
        log.record(entry);
        log.shutdown().await;
        let read = logged(log.read(all(10)).await.unwrap());
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].action, "node.bond-degraded");
        assert_eq!(read[0].target, Some(target));
        assert_eq!(read[0].detail.as_deref(), Some("bond0: eno2 down"));
        assert_eq!(read[0].node, "n1");
    }

    #[tokio::test]
    async fn disabled_writes_nothing_and_reads_empty() {
        let log = AuditLog::disabled();
        log.record(entry(1, "alice", "POST /vms"));
        log.shutdown().await;
        assert!(log.read(all(10)).await.unwrap().is_empty());
    }

    #[test]
    fn rotates_by_size_and_removes_the_oldest() {
        let tmp = tempfile::tempdir().unwrap();
        let line = line_len(1_000);
        // 한 파일에 세 줄, 파일은 모두 세 개
        let config = config(tmp.path(), line * 3, 3);
        std::fs::create_dir_all(&config.dir).unwrap();
        let mut writer = Writer::open(&config, None).unwrap();
        writer.policy = FILES;
        for t in 1_000..1_010 {
            writer.write(&entry(t, "alice", "POST /vms"));
        }
        writer.sync();
        let dir = &config.dir;
        assert_eq!(times(&lines(&dir.join("audit.log"))).last(), Some(&1_009));
        for n in 0..3 {
            let len = std::fs::metadata(file_path(dir, n)).unwrap().len();
            assert!(len <= line * 3, "audit.log.{n}: {len} bytes");
        }
        assert!(!dir.join("audit.log.3").exists());
        let mode = std::fs::metadata(dir.join("audit.log"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        // 회전한 파일까지 새 것부터 읽고, 가장 오래된 파일은 지워졌다.
        let read = times(&read_dir(dir, &all(100)).unwrap());
        let oldest = *read.last().unwrap();
        assert!(oldest > 1_000, "{read:?}");
        assert_eq!(read, (oldest..1_010).rev().collect::<Vec<_>>());
        // 사슬은 회전을 건너 이어지고, 지워진 앞은 정상이다(계획 127-1).
        let head = writer.head.lock().unwrap().clone();
        let report = verify_log(dir, head);
        assert!(
            !report.broken() && report.starts_after_rotation,
            "{report:?}"
        );
    }

    #[test]
    fn a_single_file_is_replaced_when_full() {
        let tmp = tempfile::tempdir().unwrap();
        let line = line_len(1_000);
        let config = config(tmp.path(), line * 2, 1);
        std::fs::create_dir_all(&config.dir).unwrap();
        let mut writer = Writer::open(&config, None).unwrap();
        writer.policy = FILES;
        for t in 1_000..1_005 {
            writer.write(&entry(t, "alice", "POST /vms"));
        }
        let dir = &config.dir;
        let left = times(&lines(&dir.join("audit.log")));
        assert!(left.len() <= 2 && left.last() == Some(&1_004), "{left:?}");
        assert!(!dir.join("audit.log.1").exists());
    }

    /// 계획 127-1: 다시 열어도 사슬을 이어 가고(사슬 시작은 처음 한 번), 머리는 fsync한 뒤에 옮긴다.
    #[test]
    fn the_chain_resumes_after_a_restart_and_the_head_follows_sync() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 4);
        std::fs::create_dir_all(&config.dir).unwrap();
        let mut writer = Writer::open(&config, None).unwrap();
        writer.sync();
        assert_eq!(writer.head.lock().unwrap().as_ref().map(|h| h.seq), Some(1));
        writer.write(&entry(now_ms(), "alice", "POST /vms"));
        // 아직 fsync하지 않은 줄은 닻이 되지 않는다.
        assert_eq!(writer.head.lock().unwrap().as_ref().map(|h| h.seq), Some(1));
        writer.sync();
        assert_eq!(writer.head.lock().unwrap().as_ref().map(|h| h.seq), Some(2));
        writer.write(&entry(now_ms(), "alice", "POST /vms"));
        writer.sync();
        drop(writer);
        let mut writer = Writer::open(&config, None).unwrap();
        assert_eq!(writer.head.lock().unwrap().as_ref().map(|h| h.seq), Some(3));
        writer.write(&entry(now_ms(), "alice", "POST /vms"));
        writer.rotate().unwrap();
        writer.write(&entry(now_ms(), "alice", "POST /vms"));
        writer.sync();
        let written: Vec<AuditEntry> = [1, 0]
            .iter()
            .flat_map(|n| {
                std::fs::read_to_string(file_path(&config.dir, *n))
                    .unwrap()
                    .lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect::<Vec<AuditEntry>>()
            })
            .collect();
        let seqs: Vec<_> = written.iter().map(|e| e.seq.unwrap()).collect();
        assert_eq!(seqs, [1, 2, 3, 4, 5]);
        assert_eq!(written[0].action, "audit.chain-started");
        assert_eq!(
            written[0].detail.as_deref(),
            Some("new audit chain (empty log)")
        );
        assert_eq!(
            (written[0].prev.as_deref(), written[0].node.as_str()),
            (Some(""), "n1")
        );
        assert_eq!(written[1].prev, written[0].hash);
        let head = writer.head.lock().unwrap().clone();
        assert_eq!(
            head,
            Some(ChainHead {
                seq: 5,
                hash: written[4].hash.clone().unwrap(),
                key: None,
                oldest: 1
            })
        );
        let report = verify_log(&config.dir, head);
        assert!(
            !report.broken() && !report.starts_after_rotation,
            "{report:?}"
        );
        assert_eq!(report.entries, 5);
    }

    /// 계획 127-1: 해시 없는 옛 로그(업그레이드 전) 뒤에는 새 사슬을 시작하고, 옛 줄은 문제가 아니다.
    /// 계획 127-1: 머리는 남은 가장 오래된 사슬 줄을 회전 때 세어 담고, 그보다 앞 줄을 지우면 확인이 찾는다.
    #[test]
    fn the_oldest_entry_follows_rotation_and_a_removed_start_is_found() {
        let tmp = tempfile::tempdir().unwrap();
        let line = line_len(1_000);
        let config = config(tmp.path(), line * 3, 2);
        std::fs::create_dir_all(&config.dir).unwrap();
        let mut writer = Writer::open(&config, None).unwrap();
        writer.policy = FILES;
        for t in 1_000..1_010 {
            writer.write(&entry(t, "alice", "POST /vms"));
        }
        writer.sync();
        let head = writer.head.lock().unwrap().clone().unwrap();
        let rotated = config.dir.join("audit.log.1");
        let first: AuditEntry = serde_json::from_str(
            std::fs::read_to_string(&rotated)
                .unwrap()
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(head.oldest, first.seq.unwrap());
        assert!(head.oldest > 1, "{head:?}");
        let report = verify_log(&config.dir, Some(head.clone()));
        assert!(
            !report.broken() && report.starts_after_rotation,
            "{report:?}"
        );
        // 가장 오래된 파일의 첫 줄을 지움: 회전처럼 보이지만 머리의 가장 오래된 줄과 어긋난다.
        let text = std::fs::read_to_string(&rotated).unwrap();
        let rest: String = text.lines().skip(1).map(|l| format!("{l}\n")).collect();
        std::fs::write(&rotated, rest).unwrap();
        let report = verify_log(&config.dir, Some(head.clone()));
        assert_eq!(
            report.problems.iter().map(|p| p.kind).collect::<Vec<_>>(),
            [audit_chain::ChainProblemKind::Missing],
            "{report:?}"
        );
        // 바깥에서 고쳐도 쓰기 스레드가 센 가장 오래된 줄은 그대로다(다음 닻도 어긋난다).
        writer.write(&entry(1_010, "alice", "POST /vms"));
        writer.sync();
        assert_eq!(
            writer.head.lock().unwrap().as_ref().unwrap().oldest,
            head.oldest
        );
    }

    /// 계획 127-1: 회전한 파일 자리의 심볼릭 링크는 켜기를 막지 않고 따라가지도 않는다(확인이 문제로 알린다).
    #[test]
    fn a_symlink_in_place_of_a_rotated_file_does_not_stop_opening() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 4);
        std::fs::create_dir_all(&config.dir).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        let mut e = entry(1, "alice", "POST /vms");
        let forged = audit_chain::seal(&mut e, 41, "ab".repeat(32)).unwrap();
        std::fs::write(&elsewhere, format!("{forged}\n")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, config.dir.join("audit.log.1")).unwrap();
        let mut writer = Writer::open(&config, None).unwrap();
        writer.sync();
        // 링크 너머의 사슬을 잇지 않고 새 사슬을 시작했다.
        assert_eq!(writer.head.lock().unwrap().as_ref().map(|h| h.seq), Some(1));
        let report = verify_log(&config.dir, None);
        assert_eq!(
            report.problems.iter().map(|p| p.kind).collect::<Vec<_>>(),
            [audit_chain::ChainProblemKind::NotAFile],
            "{report:?}"
        );
    }

    #[test]
    fn a_legacy_log_is_followed_by_a_new_chain() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 4);
        write_files(
            &config.dir,
            &[&[entry(1, "alice", "POST /vms"), entry(2, "bob", "POST /vms")]],
        );
        let mut writer = Writer::open(&config, None).unwrap();
        writer.write(&entry(3, "alice", "POST /vms"));
        writer.sync();
        let text = std::fs::read_to_string(config.dir.join("audit.log")).unwrap();
        let started: AuditEntry = serde_json::from_str(text.lines().nth(2).unwrap()).unwrap();
        assert_eq!(started.action, "audit.chain-started");
        assert_eq!(
            started.detail.as_deref(),
            Some("new audit chain after entries without a hash")
        );
        assert_eq!((started.seq, started.prev.as_deref()), (Some(1), Some("")));
        let report = verify_log(&config.dir, None);
        assert!(!report.broken(), "{report:?}");
        assert_eq!((report.unchained, report.entries), (2, 2));
        // 읽기는 옛 줄과 새 줄을 함께 돌려준다.
        assert_eq!(times(&read_dir(&config.dir, &all(10)).unwrap()), [3, 2, 1]);
    }

    /// 계획 127-1: 전원이 나가 다 쓰지 못한 끝 줄은 열 때 잘라 내고 사슬을 앞 줄에서 잇는다.
    #[test]
    fn an_unfinished_last_line_is_cut_when_opening() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 4);
        std::fs::create_dir_all(&config.dir).unwrap();
        let mut writer = Writer::open(&config, None).unwrap();
        writer.write(&entry(now_ms(), "alice", "POST /vms"));
        writer.sync();
        drop(writer);
        let file = config.dir.join("audit.log");
        let whole = std::fs::read(&file).unwrap();
        let mut torn = whole.clone();
        torn.extend_from_slice(b"{\"id\":\"0190");
        std::fs::write(&file, &torn).unwrap();
        let mut writer = Writer::open(&config, None).unwrap();
        assert!(std::fs::read(&file).unwrap().starts_with(&whole));
        writer.write(&entry(now_ms(), "alice", "POST /vms"));
        writer.sync();
        let report = verify_log(&config.dir, None);
        assert!(!report.broken(), "{report:?}");
        assert_eq!(report.entries, 3);
        // 줄 하나뿐인 조각도 자른다.
        std::fs::write(&file, b"{\"id\"").unwrap();
        drop(Writer::open(&config, None).unwrap());
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.starts_with("{\"id\":") && text.contains("audit.chain-started"),
            "{text}"
        );
    }

    /// 계획 127-1: 고친 줄·지운 꼬리를 찾는다(닻과 견줌).
    #[tokio::test]
    async fn verify_finds_an_edit_and_a_cut_tail() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 8);
        let log = AuditLog::open(config.clone()).unwrap();
        for t in 1..=3 {
            log.record(entry(t, "alice", "POST /vms"));
        }
        log.shutdown().await;
        let head = log.head().unwrap();
        assert_eq!(head.seq, 4);
        let anchor = AuditAnchor {
            seq: head.seq,
            hash: head.hash.clone(),
            oldest_seq: Some(head.oldest),
            at: 0,
            checked_at: 0,
            broken: None,
            key: None,
            failing: None,
            retention: None,
        };
        let report = log.verify(Some(&anchor), true).await.unwrap().unwrap();
        assert!(!report.broken(), "{report:?}");
        let file = config.dir.join("audit.log");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(
            &file,
            text.replacen("\"bob\"", "\"x\"", 1)
                .replacen("\"alice\"", "\"mallory\"", 1),
        )
        .unwrap();
        let report = log.verify(Some(&anchor), true).await.unwrap().unwrap();
        assert_eq!(
            report.problems.iter().map(|p| p.kind).collect::<Vec<_>>(),
            [audit_chain::ChainProblemKind::Modified]
        );
        let kept: String = text.lines().take(3).map(|l| format!("{l}\n")).collect();
        std::fs::write(&file, kept).unwrap();
        let report = log.verify(Some(&anchor), true).await.unwrap().unwrap();
        assert_eq!(
            report.problems.iter().map(|p| p.kind).collect::<Vec<_>>(),
            [audit_chain::ChainProblemKind::Truncated]
        );
        assert!(AuditLog::disabled().verify(None, true).await.is_none());
    }

    /// 파일들을 직접 만든다(각 목록은 오래된 것부터).
    fn write_files(dir: &Path, files: &[&[AuditEntry]]) {
        std::fs::create_dir_all(dir).unwrap();
        for (n, entries) in files.iter().enumerate() {
            let text: String = entries
                .iter()
                .map(|e| serde_json::to_string(e).unwrap() + "\n")
                .collect();
            std::fs::write(file_path(dir, n), text).unwrap();
        }
    }

    #[test]
    fn filters_newest_first_up_to_limit_plus_one() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        write_files(
            dir,
            &[
                &[
                    entry(500, "alice", "POST /vms"),
                    entry(600, "bob", "POST /vms/{key}/actions/start"),
                    entry(700, "alice", "POST /vms/{key}/actions/stop"),
                ],
                &[
                    entry(200, "alice", "POST /vms/{key}/actions/start"),
                    entry(300, "alice", "DELETE /vms/{key}"),
                    entry(400, "alice", "POST /vms/{key}/actions/start"),
                ],
            ],
        );
        let q = AuditQuery {
            since: 250,
            until: 650,
            user: Some("alice".into()),
            action: Some("/actions/".into()),
            limit: 10,
            folders: None,
            folder_paths: Vec::new(),
        };
        assert_eq!(times(&read_dir(dir, &q).unwrap()), [400]);

        let q = AuditQuery {
            user: Some("alice".into()),
            ..all(2)
        };
        // limit + 1개(합칠 때 넘침을 알 수 있게)
        assert_eq!(times(&read_dir(dir, &q).unwrap()), [700, 500, 400]);
        assert_eq!(times(&read_dir(dir, &all(0)).unwrap()), [700]);
    }

    /// 리뷰 1 S-M2: 폴더 거르기는 읽는 노드가 해서, 새 줄이 많아도 `limit` 안에 폴더 줄이 든다.
    #[test]
    fn folder_filter_is_applied_while_reading() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let f = Uuid::now_v7();
        let mut old = entry(100, "alice", "POST /folders/{id}/members");
        old.folders = vec![f];
        let mut rows = vec![old];
        rows.extend((0..50).map(|i| entry(200 + i, "bob", "POST /vms")));
        write_files(dir, &[&rows]);
        let q = AuditQuery {
            folders: Some(HashSet::from([f])),
            ..all(1)
        };
        assert_eq!(times(&read_dir(dir, &q).unwrap()), [100]);
    }

    /// 옛 노드의 결과는 다시 거르고, 최대만큼이면 잘렸다고 본다.
    #[test]
    fn old_nodes_are_refiltered_and_full_reads_are_truncated() {
        let f = Uuid::now_v7();
        let q = AuditQuery {
            folders: Some(HashSet::from([f])),
            ..all(10)
        };
        let mut hit = entry(100, "alice", "PATCH /folders/{id}");
        hit.path = format!("/folders/{f}");
        let mut read = vec![hit.clone(), entry(101, "bob", "POST /vms")];
        assert!(!refilter(&mut read, &q));
        assert_eq!(read, [hit.clone()]);
        let mut full: Vec<_> = (0..AuditQuery::MAX_LIMIT as u64)
            .map(|i| entry(i, "bob", "POST /vms"))
            .collect();
        assert!(refilter(&mut full, &q));
        assert!(full.is_empty());
    }

    #[test]
    fn skips_broken_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let good = |t| serde_json::to_string(&entry(t, "alice", "POST /vms")).unwrap();
        let text = format!(
            "{}\nnot json\n{{\"id\":1}}\n{}\n{{\"trunc",
            good(1),
            good(2)
        );
        std::fs::write(dir.join("audit.log"), text).unwrap();
        assert_eq!(times(&read_dir(dir, &all(10)).unwrap()), [2, 1]);
    }

    #[test]
    fn stops_at_files_older_than_since_and_skips_newer_than_until() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        write_files(
            dir,
            &[
                &[entry(900, "alice", "x")],
                &[entry(500, "alice", "x"), entry(600, "alice", "x")],
                &[entry(100, "alice", "x")],
            ],
        );
        // 가장 새 것이 since 앞인 파일(.2)에서 멈추므로 더 오래된 망가진 파일(.3)은 읽지 않는다.
        std::fs::write(file_path(dir, 3), [0xff, 0xfe]).unwrap();
        let q = AuditQuery {
            since: 550,
            until: 800,
            ..all(10)
        };
        assert_eq!(times(&read_dir(dir, &q).unwrap()), [600]);
        // 멈추지 않으면 망가진(UTF-8이 아닌) 파일을 읽다가 오류가 난다.
        assert!(read_dir(dir, &all(10)).is_err());
    }

    #[tokio::test]
    async fn an_overflow_is_recorded_as_audit_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let (open, gate) = std::sync::mpsc::channel();
        let log = AuditLog::start(config(tmp.path(), 1 << 20, 8), 2, Some(gate), None).unwrap();
        for t in 1..=5 {
            log.record(entry(t, "alice", "POST /vms"));
        }
        open.send(()).unwrap();
        log.shutdown().await;
        let file = tmp.path().join("audit/audit.log");
        let written = lines(&file);
        assert_eq!(written.len(), 4);
        // 대기열이 절반 아래로 내려간 뒤에 넘침이 끝난 것을 적는다(계획 151-2).
        assert_eq!(written[1].action, "audit.recovered");
        let dropped = &written[2];
        assert_eq!(dropped.action, "audit.dropped");
        assert_eq!(dropped.detail.as_deref(), Some("3 entries dropped"));
        assert_eq!((dropped.status, dropped.method.as_str()), (0, ""));
        assert_eq!(dropped.node, "n1");
        assert_eq!((written[0].time, written[3].time), (1, 2));
    }

    #[tokio::test]
    async fn long_fields_are_cut_at_512_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 8);
        let log = AuditLog::open(config.clone()).unwrap();
        let mut long = entry(1_000, &"u".repeat(600), "POST /vms");
        long.path = format!("/vms/{}", "a".repeat(60 * 1024));
        long.target = Some(orbivisor_types::audit::AuditTarget {
            kind: "vms".into(),
            key: "k".repeat(1_000),
        });
        // UTF-8 글자 경계에서 자른다(한 글자 3바이트).
        long.detail = Some("가".repeat(300));
        long.method = "M".repeat(400_000);
        long.action = format!("{} /vms", long.method);
        log.record(long);
        log.shutdown().await;

        let file = config.dir.join("audit.log");
        let written = &lines(&file)[0];
        assert_eq!(written.path, format!("/vms/{}…", "a".repeat(507)));
        let key = &written.target.as_ref().unwrap().key;
        assert_eq!(*key, format!("{}…", "k".repeat(512)));
        let detail = written.detail.as_deref().unwrap();
        assert_eq!(detail, format!("{}…", "가".repeat(170)));
        assert_eq!(written.method, format!("{}…", "M".repeat(32)));
        assert_eq!(written.action, format!("{}…", "M".repeat(512)));
        assert_eq!(
            *written.user.as_ref().unwrap(),
            format!("{}…", "u".repeat(512))
        );
        assert!(std::fs::metadata(&file).unwrap().len() < 4096);
    }

    /// `ip`에서 온 인증 없는 항목(로그인 실패 같은)
    fn anonymous(time: u64, ip: &str) -> AuditEntry {
        AuditEntry {
            user: None,
            auth: AuditAuth::None,
            ip: ip.into(),
            ..entry(time, "-", "POST /auth/login")
        }
    }

    #[tokio::test]
    async fn unauthenticated_entries_are_limited_per_ip_and_window() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 8);
        let log = AuditLog::open(config.clone()).unwrap();
        let start = Instant::now();
        // 한 창에 61개면 61번째는 적지 않는다. 다른 IP와 인증된 항목은 따로 센다.
        for t in 1..=61 {
            log.record_at(anonymous(t, "10.0.0.1"), start);
        }
        log.record_at(anonymous(100, "10.0.0.2"), start);
        for t in 200..300 {
            let signed_in = AuditEntry {
                ip: "10.0.0.1".into(),
                ..entry(t, "alice", "POST /vms")
            };
            log.record_at(signed_in, start);
        }
        log.record_at(anonymous(62, "10.0.0.1"), start + Duration::from_secs(59));
        // 다음 창에서 처음 적을 때 그 앞에 넘친 수를 적는다.
        log.record_at(
            anonymous(1_000, "10.0.0.1"),
            start + Duration::from_secs(60),
        );
        // 끝날 때 남은 넘친 수도 적는다.
        for t in 2_000..2_062 {
            log.record_at(anonymous(t, "10.0.0.3"), start);
        }
        log.shutdown().await;

        let written = lines(&config.dir.join("audit.log"));
        let from = |ip: &str| -> Vec<u64> {
            written
                .iter()
                .filter(|e| e.ip == ip && e.user.is_none() && e.action != "audit.suppressed")
                .map(|e| e.time)
                .collect()
        };
        assert_eq!(
            from("10.0.0.1"),
            (1..=60).chain([1_000]).collect::<Vec<_>>()
        );
        assert_eq!(from("10.0.0.2"), [100]);
        assert_eq!(from("10.0.0.3"), (2_000..2_060).collect::<Vec<_>>());
        assert_eq!(written.iter().filter(|e| e.user.is_some()).count(), 100);
        let at = written
            .iter()
            .position(|e| e.action == "audit.suppressed")
            .unwrap();
        let first = &written[at];
        assert_eq!(first.ip, "10.0.0.1");
        assert_suppressed(first, 2);
        assert_eq!(
            (first.method.as_str(), first.path.as_str(), first.status),
            ("", "", 0)
        );
        assert_eq!((first.node.as_str(), &first.user), ("n1", &None));
        assert_eq!(written[at + 1].time, 1_000);
        let last = written.last().unwrap();
        assert_eq!(last.action, "audit.suppressed");
        assert_eq!(last.ip, "10.0.0.3");
        assert_suppressed(last, 2);
    }

    /// `n`개를 적지 않았다는 항목이고, `detail`의 창 시작이 RFC 3339다.
    fn assert_suppressed(entry: &AuditEntry, n: u64) -> u64 {
        assert_eq!(entry.action, "audit.suppressed");
        let detail = entry.detail.as_deref().unwrap();
        let prefix = format!("{n} unauthenticated requests not recorded since ");
        let since = detail.strip_prefix(&prefix).expect(detail);
        let since =
            time::OffsetDateTime::parse(since, &time::format_description::well_known::Rfc3339)
                .expect(since);
        (since.unix_timestamp() * 1000) as u64
    }

    #[tokio::test]
    async fn an_ended_window_is_written_without_new_requests() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 8);
        let log = AuditLog::open(config.clone()).unwrap();
        // 61초 전에 시작한(이미 끝난) 창에서 넘쳤고, 그 IP는 다시 오지 않는다.
        let past = Instant::now().checked_sub(Duration::from_secs(61)).unwrap();
        for t in 1..=62 {
            log.record_at(anonymous(t, "10.0.0.1"), past);
        }
        // 넘치지 않은 끝난 창은 적지 않고 지운다.
        log.record_at(anonymous(100, "10.0.0.2"), past);
        let file = config.dir.join("audit.log");
        let deadline = Instant::now() + Duration::from_secs(5);
        let suppressed = loop {
            let written = lines(&file);
            if let Some(e) = written.iter().find(|e| e.action == "audit.suppressed") {
                break e.clone();
            }
            assert!(
                Instant::now() < deadline,
                "no audit.suppressed: {written:?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert_eq!(
            (suppressed.ip.as_str(), suppressed.node.as_str()),
            ("10.0.0.1", "n1")
        );
        let since = assert_suppressed(&suppressed, 2);
        let ago = now_ms() - since;
        assert!((59_000..=64_000).contains(&ago), "{ago} ms ago");
        {
            let table = log.inner.as_ref().unwrap().unauthenticated.lock().unwrap();
            assert!(table.windows.is_empty() && table.order.is_empty());
        }
        log.shutdown().await;
        let written = lines(&file);
        let count = |action: &str| written.iter().filter(|e| e.action == action).count();
        assert_eq!(count("audit.suppressed"), 1);
        assert_eq!(count("POST /auth/login"), 61);
    }

    #[test]
    fn a_sweep_takes_ended_windows_only() {
        let mut table = Unauthenticated::default();
        let start = Instant::now();
        for _ in 0..=UNAUTHENTICATED_PER_WINDOW {
            table.admit("10.0.0.1", start);
        }
        table.admit("10.0.0.2", start);
        table.admit("10.0.0.3", start + Duration::from_secs(30));
        assert_eq!(table.sweep(start + Duration::from_secs(59)), []);
        assert_eq!(
            table.sweep(start + Duration::from_secs(60)),
            [Suppressed {
                key: "10.0.0.1".into(),
                count: 1,
                since: start
            }]
        );
        assert_eq!(table.windows.keys().collect::<Vec<_>>(), ["10.0.0.3"]);
        assert_eq!(table.order.len(), 1);
    }

    #[tokio::test]
    async fn ipv6_is_limited_per_slash_64() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 8);
        let log = AuditLog::open(config.clone()).unwrap();
        let now = Instant::now();
        // 같은 /64 안의 다른 주소들은 한 한도를 나눠 쓴다.
        for t in 1..=61 {
            log.record_at(anonymous(t, &format!("2001:db8:1:2::{t:x}")), now);
        }
        log.record_at(anonymous(100, "2001:db8:1:3::1"), now);
        log.shutdown().await;
        let written = lines(&config.dir.join("audit.log"));
        let logins: Vec<&str> = written
            .iter()
            .filter(|e| e.action != "audit.suppressed")
            .map(|e| e.ip.as_str())
            .collect();
        assert_eq!(logins.len(), 61);
        // 항목의 ip는 실제 주소 그대로다.
        assert_eq!(logins[0], "2001:db8:1:2::1");
        assert_eq!(logins[59], "2001:db8:1:2::3c");
        assert_eq!(logins[60], "2001:db8:1:3::1");
        let suppressed = written.last().unwrap();
        assert_eq!(suppressed.ip, "2001:db8:1:2::/64");
        assert_suppressed(suppressed, 1);
        assert_eq!(unauthenticated_key("10.0.0.1"), "10.0.0.1");
        assert_eq!(unauthenticated_key("::ffff:10.0.0.1"), "10.0.0.1");
        assert_eq!(unauthenticated_key("not an ip"), "not an ip");
    }

    #[test]
    fn the_oldest_window_goes_when_too_many_ips_are_counted() {
        let mut table = Unauthenticated::default();
        let start = Instant::now();
        for _ in 0..=UNAUTHENTICATED_PER_WINDOW {
            table.admit("10.0.0.1", start);
        }
        for n in 1..UNAUTHENTICATED_IPS {
            let later = start + Duration::from_secs(1);
            assert_eq!(table.admit(&format!("ip-{n}"), later), (true, vec![]));
        }
        // 가장 오래된 창(10.0.0.1)을 버리면서 그 넘친 수를 바로 적게 돌려준다.
        assert_eq!(
            table.admit("10.9.9.9", start + Duration::from_secs(2)),
            (
                true,
                vec![Suppressed {
                    key: "10.0.0.1".into(),
                    count: 1,
                    since: start
                }]
            )
        );
        assert_eq!(table.windows.len(), UNAUTHENTICATED_IPS);
        assert_eq!(table.order.len(), UNAUTHENTICATED_IPS);
        assert!(!table.windows.contains_key("10.0.0.1"));
    }

    #[test]
    fn an_entry_in_two_files_is_read_once() {
        // 읽는 중에 회전하면 같은 항목이 두 파일에서 보일 수 있다.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let moved = entry(500, "alice", "POST /vms");
        write_files(
            dir,
            &[
                std::slice::from_ref(&moved),
                &[entry(400, "alice", "POST /vms"), moved.clone()],
            ],
        );
        assert_eq!(times(&read_dir(dir, &all(10)).unwrap()), [500, 400]);
    }

    #[test]
    fn files_beyond_max_files_go_once_the_policy_is_known() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 2);
        let old = |t| vec![entry(t, "alice", "POST /vms")];
        write_files(&config.dir, &[&old(4), &old(3), &old(2), &old(1)]);
        let mut writer = Writer::open(&config, None).unwrap();
        assert!(config.dir.join("audit.log.3").exists());
        writer.follow(FILES, now_ms());
        assert!(config.dir.join("audit.log.1").exists());
        assert!(!config.dir.join("audit.log.2").exists());
        assert!(!config.dir.join("audit.log.3").exists());
        assert_eq!(times(&read_dir(&config.dir, &all(10)).unwrap()), [4, 3]);
    }

    #[test]
    fn opening_tightens_permissions_and_refuses_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 8);
        let mode = |path: &Path| {
            std::fs::symlink_metadata(path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        let chmod = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        std::fs::create_dir_all(&config.dir).unwrap();
        chmod(&config.dir, 0o755);
        let file = config.dir.join("audit.log");
        std::fs::write(&file, "").unwrap();
        chmod(&file, 0o644);
        drop(AuditLog::open(config.clone()).unwrap());
        assert_eq!(mode(&config.dir), 0o700);
        assert_eq!(mode(&file), 0o600);

        // 지금 파일이 심볼릭 링크면 열지 않는다.
        std::fs::remove_file(&file).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::write(&elsewhere, "").unwrap();
        chmod(&elsewhere, 0o644);
        std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
        assert!(AuditLog::open(config).is_err());
        assert_eq!(mode(&elsewhere), 0o644);
    }

    #[test]
    fn shutdown_gives_up_when_the_writer_is_stuck() {
        let tmp = tempfile::tempdir().unwrap();
        let (open, gate) = std::sync::mpsc::channel();
        let log = AuditLog::start(config(tmp.path(), 1 << 20, 8), 1, Some(gate), None).unwrap();
        // 쓰기 스레드가 멈춘 채 채널이 찼다.
        log.record(entry(1, "alice", "POST /vms"));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let started = Instant::now();
        runtime.block_on(log.shutdown_within(Duration::from_millis(200)));
        assert!(started.elapsed() < Duration::from_secs(5));
        // 막힌 blocking 태스크가 남았으면 런타임을 떨어뜨릴 때 그것을 기다린다.
        let (dropped, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(runtime);
            let _ = dropped.send(());
        });
        let finished = done.recv_timeout(Duration::from_secs(5)).is_ok();
        open.send(()).unwrap();
        assert!(finished, "dropping the runtime waited for a blocked task");
    }

    fn signing() -> (AuditSigning, Uuid) {
        let node = Uuid::now_v7();
        let ca = orbivisor_peer::pki::ClusterCa::generate("c1").unwrap();
        let (key, csr) = orbivisor_peer::pki::node_key_and_csr().unwrap();
        let cert = ca.sign_node(&csr, node, &["n1".into()]).unwrap();
        let signing = AuditSigning {
            signer: LineSigner::new(&key, &cert).unwrap(),
            ca_pem: ca.cert_pem.clone(),
            past_cas: Vec::new(),
            node,
        };
        (signing, node)
    }

    fn notices(path: &Path) -> usize {
        std::fs::read_to_string(path)
            .unwrap()
            .matches("\"action\":\"audit.signing-key\"")
            .count()
    }

    /// 회전한 파일도 하나씩 떼어 확인할 수 있다: 저마다 키 알림으로 시작한다.
    #[test]
    fn each_file_starts_with_a_key_notice() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 4096, 8);
        std::fs::create_dir_all(&config.dir).unwrap();
        let (signing, node) = signing();
        let ca_pem = signing.ca_pem.clone();
        let mut w = Writer::open(&config, Some(Arc::new(signing))).unwrap();
        for i in 0..20 {
            w.write(&entry(now_ms() + i, "alice", "POST /vms"));
        }
        w.sync();
        let files = audit_chain::log_files(&config.dir).unwrap();
        assert!(files.len() >= 3, "{files:?}");
        let trust = audit_chain::Trust {
            ca_pem: Some(ca_pem),
            node: Some(node),
            required: true,
            every_signature: true,
            ..Default::default()
        };
        let verify = |files: &[PathBuf]| {
            let v = audit_chain::ChainVerifier::new(None).with_trust(trust.clone());
            audit_chain::verify_files_with(files, v).unwrap()
        };
        for file in &files {
            assert_eq!(notices(file), 1, "{file:?}");
            let r = verify(std::slice::from_ref(file));
            assert!(!r.broken(), "{file:?}: {r:?}");
        }
        let r = verify(&files);
        assert!(!r.broken() && r.keys.len() == 1, "{r:?}");
        assert_eq!(w.head.lock().unwrap().as_ref().unwrap().key, w.key());
    }

    #[test]
    fn the_key_notice_is_not_repeated_on_restart_with_the_same_cert() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 8);
        std::fs::create_dir_all(&config.dir).unwrap();
        let first = Arc::new(signing().0);
        for want in [1, 1] {
            let mut w = Writer::open(&config, Some(first.clone())).unwrap();
            w.write(&entry(1, "alice", "POST /vms"));
            w.sync();
            assert_eq!(notices(&config.dir.join(FILE_NAME)), want);
        }
        drop(Writer::open(&config, Some(Arc::new(signing().0))).unwrap());
        assert_eq!(notices(&config.dir.join(FILE_NAME)), 2);
    }

    /// `run`을 시험이 고른 쓰기로 돌린다.
    fn running(dir: &Path, capacity: usize) -> (AuditLog, Arc<Faults>) {
        let config = config(dir, 1 << 20, 8);
        std::fs::create_dir_all(&config.dir).unwrap();
        let writer = Writer::open(&config, None).unwrap();
        let (faults, head) = (writer.faults.clone(), writer.head.clone());
        let (tx, rx) = sync_channel(capacity);
        let (shared, dropped) = (Arc::new(Shared::default()), Arc::new(AtomicU64::new(0)));
        let (s, d) = (shared.clone(), dropped.clone());
        std::thread::spawn(move || run(writer, rx, capacity, &s, &d, "n1", &Default::default()));
        let inner = Inner {
            shared: shared.clone(),
            node: "n1".into(),
            dir: config.dir,
            tx,
            dropped,
            unauthenticated: Arc::default(),
            stopped: Default::default(),
            head,
            signing: None,
            verifying: Default::default(),
        };
        let inner = Some(inner);
        (AuditLog { inner, shared }, faults)
    }

    async fn until(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(10), "{what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// fsync가 실패하면 마지막으로 내려간 자리 뒤의 줄을 모두 같은 바이트로 다시 쓴다.
    #[test]
    fn lines_since_the_last_sync_are_rewritten_byte_for_byte() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 8);
        std::fs::create_dir_all(&config.dir).unwrap();
        let path = config.dir.join(FILE_NAME);
        let mut w = Writer::open(&config, None).unwrap();
        w.write(&entry(1, "alice", "a"));
        w.sync();
        let synced = std::fs::read(&path).unwrap();
        w.write(&entry(2, "alice", "b"));
        w.write(&entry(3, "alice", "c"));
        let whole = std::fs::read(&path).unwrap();
        w.faults.sync.store(true, Ordering::Relaxed);
        w.sync();
        assert_eq!(w.failed, Some(AuditFailReason::Sync));
        assert_eq!(w.head.lock().unwrap().as_ref().unwrap().seq, 2);
        // 디스크가 fsync하지 않은 줄을 잃고 쓰레기를 남겼다.
        let mut lost = synced;
        lost.extend(b"\0\0garbage");
        std::fs::write(&path, lost).unwrap();
        w.recover();
        assert_eq!(w.failed, Some(AuditFailReason::Sync));
        w.faults.sync.store(false, Ordering::Relaxed);
        w.recover();
        assert_eq!(w.failed, None);
        assert_eq!(std::fs::read(&path).unwrap(), whole);
        assert_eq!(w.head.lock().unwrap().as_ref().unwrap().seq, 4);
        w.write(&entry(4, "alice", "d"));
        w.sync();
        let r = verify_log(&config.dir, w.head.lock().unwrap().clone());
        assert!(!r.broken(), "{r:?}");
    }

    #[tokio::test]
    async fn recovery_is_recorded_with_reason_and_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let (log, faults) = running(tmp.path(), 4);
        faults.write.store(true, Ordering::Relaxed);
        log.record(entry(1, "alice", "first"));
        until("failing", || log.failing().is_some()).await;
        assert_eq!(log.failing().unwrap().reason, AuditFailReason::Write);
        // 쥐고 있는 첫 줄 말고 넷까지 쌓이고 둘은 버린다.
        for i in 2..=7 {
            log.record(entry(i, "alice", "waiting"));
            until("taken", || log.shared.queued.load(Ordering::Relaxed) == 0).await;
        }
        log.count_refused();
        faults.write.store(false, Ordering::Relaxed);
        until("recovered", || log.failing().is_none()).await;
        log.shutdown().await;
        let got = lines(&tmp.path().join("audit").join(FILE_NAME));
        let actions: Vec<_> = got.iter().map(|e| e.action.as_str()).collect();
        assert_eq!(
            actions,
            [
                "first",
                "audit.recovered",
                "audit.dropped",
                "waiting",
                "waiting",
                "waiting",
                "waiting"
            ]
        );
        let detail = got[1].detail.as_deref().unwrap();
        assert!(
            detail.starts_with("reason=write since=") && detail.ends_with(" refused_requests=1"),
            "{detail}"
        );
        assert_eq!(got[2].detail.as_deref(), Some("2 entries dropped"));
        let r = verify_log(&tmp.path().join("audit"), log.head());
        assert!(!r.broken(), "{r:?}");
    }

    #[tokio::test]
    async fn an_overflow_clears_below_half() {
        let tmp = tempfile::tempdir().unwrap();
        let (open, gate) = sync_channel(0);
        let log = AuditLog::start(config(tmp.path(), 1 << 20, 8), 2, Some(gate), None).unwrap();
        for i in 0..4 {
            log.record(entry(i, "alice", "x"));
        }
        assert_eq!(log.failing().unwrap().reason, AuditFailReason::Overflow);
        open.send(()).unwrap();
        until("cleared", || log.failing().is_none()).await;
        log.shutdown().await;
        // 쓰기가 멀쩡해도 대기열이 절반 넘게 차 있으면 넘침은 그대로다.
        let shared = Shared::default();
        shared.fail(AuditFailReason::Overflow);
        shared.queued.store(5, Ordering::Relaxed);
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 90, false);
        let dropped = AtomicU64::new(3);
        let mut backlog = VecDeque::from([entry(1, "alice", "waiting")]);
        settle(&mut w, &mut backlog, &shared, &dropped, "n1", 10);
        assert_eq!(shared.reason(), Some(AuditFailReason::Overflow));
        assert!(backlog.is_empty());
        assert_eq!(dropped.load(Ordering::Relaxed), 3);
        shared.queued.store(4, Ordering::Relaxed);
        settle(&mut w, &mut backlog, &shared, &dropped, "n1", 10);
        assert_eq!(shared.reason(), None);
        assert_eq!(dropped.load(Ordering::Relaxed), 0);
        let got = lines(&tmp.path().join("audit").join(FILE_NAME));
        assert!(got.iter().any(|e| e.action == "audit.recovered"), "{got:?}");
        assert!(AuditLog::disabled().failing().is_some());
    }

    /// 로그를 `days`일 보존으로 연다. 디스크는 넉넉하다.
    fn keeping(dir: &Path, days: u32, block: bool) -> Writer {
        let config = config(dir, 4096, 2);
        std::fs::create_dir_all(&config.dir).unwrap();
        let mut w = Writer::open(&config, None).unwrap();
        *w.faults.space.lock().unwrap() = Some(ROOMY);
        w.follow(days_policy(days, block), now_ms());
        w
    }

    const ROOMY: Space = Space {
        free: 500 << 30,
        total: 1000 << 30,
    };

    const FILES: Policy = Policy {
        keep: Keep::Files,
        block: false,
    };

    fn days_policy(days: u32, block: bool) -> Policy {
        Policy {
            keep: Keep::Days(days),
            block,
        }
    }

    /// 지금 시각의 줄로 회전 파일을 `n`개 넘게 채운다.
    fn fill(w: &mut Writer, n: usize) {
        while w.numbers().unwrap().len() < n {
            w.write(&entry(now_ms(), "alice", "POST /vms"));
        }
        w.sync();
    }

    fn after_days(days: u64) -> u64 {
        now_ms() + days * DAY_MS
    }

    fn assert_clean(w: &Writer) {
        let r = verify_log(&w.dir, w.head.lock().unwrap().clone());
        assert!(!r.broken(), "{r:?}");
    }

    fn actions(w: &Writer, action: &str) -> Vec<String> {
        audit_chain::log_files(&w.dir)
            .unwrap()
            .iter()
            .flat_map(|p| lines(p))
            .filter(|e| e.action == action)
            .filter_map(|e| e.detail)
            .collect()
    }

    /// 설정한 파일 수(2)를 넘어도 기한까지 남고, 기한이 지나면 지운 범위를 적고 지운다.
    #[test]
    fn expires_only_files_older_than_the_days() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 100, false);
        fill(&mut w, 5);
        w.housekeep(after_days(99)).unwrap();
        // 30일 넘은 지금 파일은 회전하지만 아무것도 지우지 않는다.
        assert_eq!(w.numbers().unwrap().len(), 6);
        assert!(actions(&w, "audit.expired").is_empty());
        w.housekeep(after_days(101)).unwrap();
        w.sync();
        let expired = actions(&w, "audit.expired");
        assert_eq!(expired.len(), 1, "{expired:?}");
        assert!(expired[0].starts_with("from_seq=1 to_seq="), "{expired:?}");
        assert!(expired[0].ends_with(" reason=age"), "{expired:?}");
        // 지운 기록이 든 파일(방금 회전)만 남는다.
        assert_eq!(w.numbers().unwrap(), [1]);
        assert_clean(&w);
    }

    /// 줄의 시각이 옛날이어도(시계가 뒤로 감) 파일이 최근에 바뀌었으면 지우지 않고, 파일 시각만 옛날이어도 그렇다.
    #[test]
    fn a_clock_that_went_back_does_not_expire_files_early() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 90, false);
        while w.numbers().unwrap().len() < 3 {
            w.write(&entry(1, "alice", "POST /vms"));
        }
        assert!(w.older_than(90, now_ms(), u64::MAX).unwrap().is_empty());
        fill(&mut w, 5);
        for n in w.numbers().unwrap() {
            let f = File::options()
                .append(true)
                .open(file_path(&w.dir, n))
                .unwrap();
            f.set_modified(UNIX_EPOCH).unwrap();
        }
        assert!(w.older_than(90, now_ms(), u64::MAX).unwrap().len() <= 3);
    }

    #[test]
    fn nothing_under_90_days_goes_even_below_the_floor() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 365, false);
        fill(&mut w, 4);
        let low = Space {
            free: 1 << 30,
            ..ROOMY
        };
        *w.faults.space.lock().unwrap() = Some(low);
        w.check_disk(after_days(89));
        assert_eq!((w.numbers().unwrap().len(), w.failed), (4, None));
        w.check_disk(after_days(91));
        assert_eq!(w.failed, None);
        assert_eq!(w.numbers().unwrap(), [1]);
        assert!(actions(&w, "audit.expired")[0].ends_with(" reason=disk"));
        assert!(w.count(now_ms()).unwrap().unwrap().short);
        w.sync();
        assert_clean(&w);
    }

    #[test]
    fn continue_stops_writing_at_512_mib_and_block_fails_at_the_floor() {
        for (block, enough, low, back) in [
            (false, 513 << 20, 511 << 20, 577 << 20),
            (true, 51 << 30, 49 << 30, 51 << 30),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let mut w = keeping(tmp.path(), 365, block);
            fill(&mut w, 2);
            let set = |w: &Writer, free| {
                *w.faults.space.lock().unwrap() = Some(Space { free, ..ROOMY });
            };
            set(&w, enough);
            w.check_disk(now_ms());
            assert_eq!(w.failed, None);
            set(&w, low);
            w.check_disk(after_days(200));
            assert_eq!(w.failed, Some(AuditFailReason::Disk));
            // `block`은 오래된 것도 지우지 않는다.
            assert_eq!(w.numbers().unwrap().len() >= 2, block);
            w.recover();
            assert_eq!(w.failed, Some(AuditFailReason::Disk));
            set(&w, back);
            w.recover();
            assert_eq!(w.failed, None);
            w.sync();
            assert_clean(&w);
        }
    }

    /// 지운 기록을 쓴 뒤 회전하거나 지우기 전에 멈추고 다시 켜도 확인이 맞고, 다음 정리가 마저 지운다.
    #[test]
    fn a_crash_between_expired_and_removal_verifies_clean() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 90, false);
        fill(&mut w, 4);
        let due = w.older_than(90, after_days(91), u64::MAX).unwrap();
        let to = due.last().unwrap().last.unwrap().0;
        w.write_own(
            audit_chain::EXPIRED,
            &format!("from_seq=1 to_seq={to} from=0 to=1 reason=age"),
        );
        w.sync();
        drop(w);
        let mut w = Writer::open(&config(tmp.path(), 4096, 2), None).unwrap();
        *w.faults.space.lock().unwrap() = Some(ROOMY);
        assert_clean(&w);
        // 지우다 멈춤: 가장 오래된 것 하나만 지워졌다.
        remove(&file_path(&w.dir, 4)).unwrap();
        w.count_oldest();
        w.clock = (Instant::now(), after_days(91));
        w.follow(days_policy(90, false), after_days(91));
        w.sync();
        assert_clean(&w);
        assert_eq!(w.numbers().unwrap(), [1]);
    }

    #[test]
    fn a_gap_in_file_numbers_is_read_through() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 90, false);
        fill(&mut w, 4);
        let count = |w: &Writer| read_dir(&w.dir, &all(10_000)).unwrap().len();
        let before = count(&w);
        rename(&file_path(&w.dir, 4), &file_path(&w.dir, 5)).unwrap();
        rename(&file_path(&w.dir, 3), &file_path(&w.dir, 4)).unwrap();
        assert_eq!(count(&w), before);
        drop(w);
        let mut w = Writer::open(&config(tmp.path(), 4096, 2), None).unwrap();
        w.policy = days_policy(90, false);
        fill(&mut w, 6);
        assert_eq!(w.numbers().unwrap(), [7, 6, 4, 3, 2, 1]);
        assert_clean(&w);
    }

    /// 보존을 모르는 확인기(계획 127)의 규칙 — 닻 줄이 가장 새 파일에 있으면 그때의 가장 오래된 줄도 있어야 한다 — 에도 걸리지
    /// 않는다: 지울 때 먼저 회전하므로 닻 줄이 가장 새 파일에 없다.
    #[test]
    fn expiry_does_not_trip_the_old_verifier() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 90, false);
        fill(&mut w, 3);
        w.write(&entry(now_ms(), "alice", "last"));
        w.sync();
        let anchor = w.head.lock().unwrap().clone().unwrap();
        w.housekeep(after_days(91)).unwrap();
        w.sync();
        let newest = std::fs::read_to_string(file_path(&w.dir, 0)).unwrap();
        assert!(!newest.contains(&anchor.hash));
        let oldest = w.head.lock().unwrap().as_ref().unwrap().oldest;
        assert!(oldest > anchor.oldest, "{oldest}");
        let r = verify_log(&w.dir, Some(anchor));
        assert!(!r.broken(), "{r:?}");
    }

    #[test]
    fn opening_removes_nothing_before_the_policy_is_known() {
        let tmp = tempfile::tempdir().unwrap();
        fill(&mut keeping(tmp.path(), 90, false), 5);
        let mut w = Writer::open(&config(tmp.path(), 4096, 2), None).unwrap();
        w.follow(Policy::default(), after_days(4000));
        fill(&mut w, 7);
        assert_eq!(w.numbers().unwrap().len(), 7);
        *w.faults.space.lock().unwrap() = Some(ROOMY);
        // 기간 없는 클러스터로 옮겨 와도 앞 클러스터의 기간을 지킨다.
        w.follow(FILES, now_ms());
        w.sync();
        assert_eq!(w.numbers().unwrap().len(), 7);
        assert!(w.retention.is_some());
        w.clock = (Instant::now(), after_days(91));
        w.housekept = None;
        w.follow(FILES, after_days(91));
        w.sync();
        assert_eq!(w.numbers().unwrap(), [1]);
        assert_eq!(actions(&w, "audit.expired").len(), 1);
        assert_clean(&w);
    }

    /// 시계가 앞으로 뛰면 [`CLOCK_HOLD_MS`] 동안 지우지 않는다. 다시 켜도 그렇다.
    #[test]
    fn a_clock_jump_holds_expiry() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 90, false);
        fill(&mut w, 4);
        let jumped = after_days(400);
        for _ in 0..2 {
            w.housekept = None;
            w.follow(days_policy(90, false), jumped);
        }
        w.rotate_out(jumped).unwrap();
        w.sync();
        let files = w.numbers().unwrap().len();
        assert!(files > 4, "{files}");
        assert!(w.hold_until > jumped);
        assert!(actions(&w, "audit.expired").is_empty());
        drop(w);
        let mut w = Writer::open(&config(tmp.path(), 4096, 2), None).unwrap();
        *w.faults.space.lock().unwrap() = Some(ROOMY);
        // 뛴 시계 그대로 다시 켠 것처럼(여는 길은 진짜 시각을 본다)
        w.clock = (Instant::now(), jumped);
        w.hold_until = jumped + CLOCK_HOLD_MS;
        w.follow(days_policy(90, false), jumped);
        w.sync();
        assert!(w.numbers().unwrap().len() >= files);
        assert!(actions(&w, "audit.expired").is_empty());
        // 유예가 지나도 그 시각이면 맞는 시각으로 본다.
        let later = jumped + CLOCK_HOLD_MS + 1;
        w.clock = (Instant::now(), later);
        w.housekept = None;
        w.follow(days_policy(90, false), later);
        w.sync();
        assert_eq!(w.numbers().unwrap(), [1]);
        assert_clean(&w);
    }

    /// 앞서 있던 시계가 남긴 먼 유예는 지금부터 [`CLOCK_HOLD_MS`]까지로 줄고, 설정을 알기 전에 뛴 것도 로그에 남는다.
    #[test]
    fn a_hold_from_the_future_is_shortened_and_early_jumps_are_noted() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 90, false);
        w.follow(Policy::default(), after_days(400));
        w.sync();
        assert!(w.hold_until > after_days(400));
        let noted = std::fs::read_to_string(file_path(&w.dir, 0)).unwrap();
        assert!(noted.contains(audit_chain::CLOCK_JUMPED));
        drop(w);
        let w = Writer::open(&config(tmp.path(), 4096, 2), None).unwrap();
        assert!(w.hold_until > now_ms() && w.hold_until <= now_ms() + CLOCK_HOLD_MS);
    }

    /// 꺼져 있던 동안(마지막 줄 뒤로) 시계가 뛴 것도 유예한다.
    #[test]
    fn a_clock_jump_while_stopped_holds_expiry() {
        let tmp = tempfile::tempdir().unwrap();
        fill(&mut keeping(tmp.path(), 90, false), 4);
        let mut w = Writer::open(&config(tmp.path(), 4096, 2), None).unwrap();
        *w.faults.space.lock().unwrap() = Some(ROOMY);
        w.follow(days_policy(90, false), after_days(400));
        w.sync();
        assert!(w.numbers().unwrap().len() >= 4);
        assert!(actions(&w, "audit.expired").is_empty());
    }

    /// 시계가 앞서 있던 때의 파일 하나가 뒤 파일의 기한을 막지 않고, 그 파일은 뒤 파일이 기한을 넘길 때 함께 지운다.
    #[test]
    fn a_file_from_the_future_does_not_stop_expiry() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 90, false);
        fill(&mut w, 4);
        let f = File::options()
            .append(true)
            .open(file_path(&w.dir, 3))
            .unwrap();
        f.set_modified(SystemTime::now() + Duration::from_secs(900 * 24 * 3600))
            .unwrap();
        assert!(w.older_than(90, now_ms(), u64::MAX).unwrap().is_empty());
        let due = w.older_than(90, after_days(91), u64::MAX).unwrap();
        assert_eq!(due.iter().map(|d| d.n).collect::<Vec<_>>(), [4, 3, 2, 1]);
        // 가장 오래된 것이 앞날 시각이어도 디스크 때문에 일찍 지울 때 뒤 파일까지 본다.
        rename(&file_path(&w.dir, 3), &file_path(&w.dir, 5)).unwrap();
        let due = w.older_than(90, after_days(91), 1).unwrap();
        assert_eq!(due.iter().map(|d| d.n).collect::<Vec<_>>(), [5, 4]);
    }

    /// 크고 띄엄띄엄한 번호가 있어도 회전·읽기는 있는 파일 수만큼만 일한다.
    #[test]
    fn a_large_file_number_does_not_slow_rotation() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 90, false);
        fill(&mut w, 2);
        std::fs::copy(file_path(&w.dir, 2), file_path(&w.dir, 4_000_000_000)).unwrap();
        let start = Instant::now();
        w.rotate().unwrap();
        read_dir(&w.dir, &all(10_000)).unwrap();
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(w.numbers().unwrap(), [4_000_000_001, 3, 2, 1]);
    }

    /// 서명을 모르는 옛 판이 쓴 줄로 끝나면 열 때 서명한 줄을 써 덮는다.
    #[test]
    fn opening_after_unsigned_lines_signs_again() {
        let tmp = tempfile::tempdir().unwrap();
        let config = config(tmp.path(), 1 << 20, 8);
        std::fs::create_dir_all(&config.dir).unwrap();
        let signing = Arc::new(signing().0);
        drop(Writer::open(&config, Some(signing.clone())).unwrap());
        let mut old = Writer::open(&config, None).unwrap();
        old.write(&entry(now_ms(), "alice", "old"));
        old.sync();
        drop(old);
        drop(Writer::open(&config, Some(signing)).unwrap());
        assert_eq!(notices(&file_path(&config.dir, 0)), 2);
    }

    /// 버린 확인은 읽기도 곧 멈춘다(끌 때, 요청이 끊겼을 때).
    #[test]
    fn a_cancelled_check_stops_reading() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 90, false);
        fill(&mut w, 3);
        let cancel = Arc::new(AtomicBool::new(false));
        let guard = CancelOnDrop(cancel.clone());
        let fresh = || ChainVerifier::new(None).cancelled_by(cancel.clone());
        let (whole, _) = verify_dir(&w.dir, fresh(), None, None).unwrap();
        drop(guard);
        let (cut, _) = verify_dir(&w.dir, fresh(), None, None).unwrap();
        assert!(whole.entries > 10 && cut.entries == 0, "{}", cut.entries);
    }

    /// 지우지 못하면 1초마다 지운 기록을 되풀이하지 않는다.
    #[test]
    fn a_failed_removal_is_not_repeated_every_second() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 90, false);
        fill(&mut w, 3);
        w.faults.remove.store(true, Ordering::Relaxed);
        w.clock = (Instant::now(), after_days(91));
        for _ in 0..3 {
            w.follow(days_policy(90, false), after_days(91));
            w.housekept = None;
        }
        w.sync();
        assert_eq!(actions(&w, "audit.expired").len(), 1);
    }

    #[test]
    fn an_idle_file_rotates_after_30_days() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 365, false);
        w.write(&entry(now_ms(), "alice", "one"));
        w.housekeep(after_days(29)).unwrap();
        assert!(w.numbers().unwrap().is_empty());
        w.housekeep(after_days(31)).unwrap();
        assert_eq!(w.numbers().unwrap(), [1]);
        w.sync();
        assert_clean(&w);
    }

    #[test]
    fn reading_skips_files_outside_the_range() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = keeping(tmp.path(), 365, false);
        fill(&mut w, 2);
        w.write(&entry(after_days(10), "alice", "later"));
        w.rotate_out(now_ms()).unwrap();
        w.write(&entry(after_days(20), "alice", "latest"));
        w.sync();
        // 새 파일들의 본문을 UTF-8이 아니게 해도 범위 밖이라 읽지 않는다.
        let mut bytes = std::fs::read(file_path(&w.dir, 3)).unwrap();
        let at = bytes.len() / 2;
        bytes[at] = 0xff;
        std::fs::write(file_path(&w.dir, 3), bytes).unwrap();
        let q = AuditQuery {
            since: after_days(5),
            ..all(10)
        };
        let got: Vec<_> = read_dir(&w.dir, &q)
            .unwrap()
            .into_iter()
            .map(|e| e.action)
            .collect();
        assert_eq!(got, ["latest", "later"]);
    }

    /// 매시간의 확인은 새 파일만 읽고, 앞 파일이 바뀌면(크기·시각) 처음부터 읽어 찾는다.
    #[tokio::test]
    async fn a_check_resumes_after_the_verified_files() {
        let tmp = tempfile::tempdir().unwrap();
        let log =
            AuditLog::start(config(tmp.path(), 4096, 100), 1000, None, Some(signing().0)).unwrap();
        let dir = tmp.path().join("audit");
        let write = |n: usize| {
            for _ in 0..n {
                log.record(entry(now_ms(), "alice", "POST /vms"));
            }
        };
        let written = |n| {
            read_dir(&dir, &all(1000))
                .unwrap()
                .iter()
                .filter(|e| e.action == "POST /vms")
                .count()
                == n
        };
        write(30);
        until("written", || written(30)).await;
        let full = log.check(None, true).await.unwrap().unwrap();
        assert!(!full.broken(), "{full:?}");
        let known = log
            .inner
            .as_ref()
            .unwrap()
            .verifying
            .lock()
            .await
            .as_ref()
            .unwrap()
            .files
            .len();
        assert!(known >= 4);
        write(30);
        until("written", || written(60)).await;
        let next = log.check(None, false).await.unwrap().unwrap();
        let whole = log.verify(None, true).await.unwrap().unwrap();
        assert!(!next.broken(), "{next:?}");
        assert_eq!(
            (next.entries, next.first_seq),
            (whole.entries, whole.first_seq)
        );
        // 이미 확인한 파일을 고침
        let oldest = &audit_chain::log_files(&dir).unwrap()[0];
        let text = std::fs::read_to_string(oldest)
            .unwrap()
            .replace("alice", "mallo");
        std::fs::write(oldest, text).unwrap();
        assert!(log.check(None, false).await.unwrap().unwrap().broken());
    }
}
