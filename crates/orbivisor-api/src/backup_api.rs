//! 공개 백업 API(계획 113 §4~§6): 바깥 백업 소프트웨어가 쓰는 VADP 같은 세션.
//!
//! - **제어 평면**(어느 노드든, 평소 인증): 세션 열기(`POST /vms/{key}/backup-sessions`, `POST /volumes/{key}/restore-sessions`)
//!   → Task `backup-api-session`, 보기·목록(Task와 그 레이블에서), abort(레이블 `backup-api.close=abort` — 세션 Task가 1초마다
//!   본다). 노드 사이 RPC는 없다.
//! - **데이터 평면**(세션 노드만, `X-Backup-Ticket`): 세션 정보·리스 연장·구역·Range 읽기·쓰기·0 쓰기·끝내기. 세션 노드의 메모리
//!   등록부([`BackupApiSessions`])를 쓴다. 미들웨어는 인증하지 않고(`Public`) 핸들러가 티켓을 본다. 다른 노드에 오면 421
//!   `wrong_node`(+ `data_url`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use orbivisor_store::nbd::{BASE_ALLOCATION, NbdClient, NbdError, STATE_DIRTY, STATE_ZERO};
use orbivisor_types::audit::AuditAuth;
use orbivisor_types::authz::Privilege;
use orbivisor_types::backup_api::{
    DataDisk, DataInfo, EXTENT_PAGE, ExtentKind, ExtentPage, FIRMWARE_TPM, FinishSession,
    HASH_CHUNK, HASH_PAGE, HashPage, LABEL_CHECKPOINT, LABEL_CLOSE, LABEL_RESULT, MAX_TRANSFER,
    OpenBackupSession, OpenRestoreSession, SessionMode, SessionOpened, SessionState, SessionView,
    TICKET_HEADER, ZeroRange, check_chain, clip_extents, lease, parse_content_range, parse_range,
    ticket_digest, ticket_matches,
};
use orbivisor_types::node::{BACKUP_API, DR_REPLICATION, NodeSpec};
use orbivisor_types::snapshot::Consistency;
use orbivisor_types::storage::{VolumeSpec, is_shared, pool_usable_on};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::vm::VmSpec;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::resources::lookup;
use crate::state::AppState;
use crate::tasks::{REQUESTED_BY, TARGET_NAME, create_task};

/// 세션 Task의 진행 단계(Raft — 다른 노드의 제어 평면이 읽는다)
pub(crate) const STAGE_READY: &str = "ready";
pub(crate) const STAGE_CLOSING: &str = "closing";

// ---------------------------------------------------------------------------------------------------------------
// 세션 등록부(세션 노드 메모리)
// ---------------------------------------------------------------------------------------------------------------

/// 이 노드의 백업 API 세션. 세션 Task가 넣고 빼며 데이터 평면이 쓴다.
#[derive(Default)]
pub struct BackupApiSessions {
    sessions: Mutex<HashMap<Uuid, Arc<ApiSession>>>,
}

impl BackupApiSessions {
    pub fn get(&self, id: Uuid) -> Option<Arc<ApiSession>> {
        self.sessions.lock().unwrap().get(&id).cloned()
    }

    pub fn insert(&self, s: Arc<ApiSession>) {
        self.sessions.lock().unwrap().insert(s.id, s);
    }

    pub fn remove(&self, id: Uuid) {
        self.sessions.lock().unwrap().remove(&id);
    }

    /// 열린 세션 수(시험)
    pub fn len(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// 세션이 끝나는 까닭
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Close {
    /// 클라이언트가 성공으로 끝냄
    Commit,
    /// 체크포인트 없이 닫음(까닭)
    Abort(String),
    /// 리스·최대 시간이 지남
    Expired(String),
}

/// 데이터 평면이 읽고 쓰는 디스크 하나
#[derive(Debug, Clone)]
pub(crate) struct OpenDisk {
    pub info: DataDisk,
    pub socket: std::path::PathBuf,
    pub export: String,
    /// 체크포인트 뒤 바뀐 곳의 메타 문맥(증분 읽기만)
    pub dirty: Option<String>,
    /// 체크포인트 뒤 바뀐 (시작, 길이) 구역(RBD 스냅샷의 증분 읽기만, 차례대로)
    pub changed: Option<Arc<Vec<(u64, u64)>>>,
}

/// 세션을 열 때 읽은 펌웨어 상태. TPM 상태에 게스트의 비밀이 있으므로 이 노드의 메모리에만 두고, `Debug`에는 이름만 보인다.
/// 내용은 세션이 끝나면(마지막 참조가 없어지면) 지운다.
#[derive(Clone, Default)]
pub(crate) struct SessionFirmware {
    pub blobs: Vec<(&'static str, Bytes)>,
    /// 암호화 VM의 TPM 상태는 이 클러스터의 키로 잠겨 있어 내주지 않는다.
    pub tpm_encrypted: bool,
}

impl std::fmt::Debug for SessionFirmware {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.blobs.iter().map(|(name, _)| name))
            .finish()
    }
}

/// 준비된 세션의 내용(세션 Task가 채운다)
#[derive(Debug, Clone, Default)]
pub(crate) struct Ready {
    pub disks: Vec<OpenDisk>,
    pub incremental: bool,
    pub full_reason: Option<String>,
    pub checkpoint: Option<Uuid>,
    pub warning: Option<String>,
    /// 켜진 VM의 시점의 일관성(꺼진 VM이면 없음)
    pub consistency: Option<Consistency>,
    pub firmware: SessionFirmware,
}

/// 열린 세션 하나
pub struct ApiSession {
    pub id: Uuid,
    pub mode: SessionMode,
    pub since: Option<Uuid>,
    ticket_sha256: String,
    lease: Duration,
    started: Instant,
    last_used: Mutex<Instant>,
    ready: Mutex<Option<Ready>>,
    closing: Mutex<bool>,
    /// 도는 데이터 요청 수
    busy: AtomicUsize,
    close: watch::Sender<Option<Close>>,
    /// 쓰기 세션의 연결 하나(`qemu-nbd --shared=1`) — 요청을 차례로
    pub(crate) writer: tokio::sync::Mutex<Option<NbdClient>>,
}

impl ApiSession {
    pub(crate) fn new(
        id: Uuid,
        mode: SessionMode,
        since: Option<Uuid>,
        ticket_sha256: String,
        lease_s: u32,
    ) -> Self {
        let now = Instant::now();
        ApiSession {
            id,
            mode,
            since,
            ticket_sha256,
            lease: Duration::from_secs(u64::from(lease_s)),
            started: now,
            last_used: Mutex::new(now),
            ready: Mutex::new(None),
            closing: Mutex::new(false),
            busy: AtomicUsize::new(0),
            close: watch::channel(None).0,
            writer: tokio::sync::Mutex::new(None),
        }
    }

    pub(crate) fn set_ready(&self, ready: Ready) {
        *self.ready.lock().unwrap() = Some(ready);
        self.touch();
    }

    pub(crate) fn set_closing(&self) {
        *self.closing.lock().unwrap() = true;
    }

    fn touch(&self) {
        *self.last_used.lock().unwrap() = Instant::now();
    }

    /// 마지막 사용을 `by`만큼 앞으로 당긴다(시험 — 리스 만료)
    pub fn backdate(&self, by: Duration) {
        let mut last = self.last_used.lock().unwrap();
        *last = last.checked_sub(by).unwrap_or(*last);
    }

    /// 리스가 끝날 때까지
    fn remaining(&self) -> Duration {
        self.lease
            .saturating_sub(self.last_used.lock().unwrap().elapsed())
    }

    /// 리스·최대 시간이 지났으면 그 까닭(도는 요청이 있으면 지나지 않는다)
    pub(crate) fn expired(&self, max: Duration) -> Option<String> {
        if self.started.elapsed() >= max {
            return Some(format!(
                "the session reached its maximum length of {} h",
                max.as_secs() / 3600
            ));
        }
        (self.busy.load(Ordering::SeqCst) == 0 && self.remaining().is_zero()).then(|| {
            format!(
                "the lease expired: no request for {} s",
                self.lease.as_secs()
            )
        })
    }

    pub(crate) fn request_close(&self, how: Close) {
        self.close.send_if_modified(|c| {
            if c.is_none() {
                *c = Some(how);
                true
            } else {
                false
            }
        });
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Option<Close>> {
        self.close.subscribe()
    }

    /// 도는 요청이 끝나기를 `limit`까지 기다린다.
    pub(crate) async fn drain(&self, limit: Duration) {
        let until = Instant::now() + limit;
        while self.busy.load(Ordering::SeqCst) > 0 && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn state(&self) -> SessionState {
        if *self.closing.lock().unwrap() || self.close.borrow().is_some() {
            SessionState::Closing
        } else if self.ready.lock().unwrap().is_some() {
            SessionState::Ready
        } else {
            SessionState::Starting
        }
    }

    fn info(&self) -> DataInfo {
        let ready = self.ready.lock().unwrap().clone().unwrap_or_default();
        DataInfo {
            id: self.id,
            mode: self.mode,
            state: self.state(),
            incremental: ready.incremental,
            full_reason: ready.full_reason,
            since: self.since,
            checkpoint: ready.checkpoint,
            warning: ready.warning,
            consistency: ready.consistency,
            disks: ready.disks.iter().map(|d| d.info.clone()).collect(),
            firmware: ready
                .firmware
                .blobs
                .iter()
                .map(|(name, _)| name.to_string())
                .collect(),
            expires_in_s: self.remaining().as_secs(),
        }
    }

    /// 준비된 내용에서 `get`을 얻는다(아직이거나 닫는 중이면 409).
    fn ready<T>(&self, get: impl FnOnce(&Ready) -> T) -> Result<T, ApiError> {
        match self.state() {
            SessionState::Ready => {}
            SessionState::Starting => {
                return Err(ApiError::conflict(
                    "session_not_ready",
                    "the session is still opening the disks; try again shortly",
                ));
            }
            _ => return Err(closed()),
        }
        self.ready
            .lock()
            .unwrap()
            .as_ref()
            .map(get)
            .ok_or_else(closed)
    }

    fn disk(&self, index: usize) -> Result<OpenDisk, ApiError> {
        self.ready(|r| r.disks.get(index).cloned())?
            .ok_or_else(|| ApiError::not_found(format!("disk {index} not found")))
    }
}

/// 도는 데이터 요청 하나(버리면 줄고 리스를 다시 센다)
struct Busy(Arc<ApiSession>);

impl Busy {
    fn new(s: Arc<ApiSession>) -> Self {
        s.busy.fetch_add(1, Ordering::SeqCst);
        s.touch();
        Busy(s)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.touch();
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

fn closed() -> ApiError {
    ApiError::conflict("session_closed", "the session is closing or closed")
}

// ---------------------------------------------------------------------------------------------------------------
// 제어 평면
// ---------------------------------------------------------------------------------------------------------------

fn session_tasks(state: &AppState) -> Result<Vec<Task>, ApiError> {
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    Ok(tasks
        .into_iter()
        .filter(|t| matches!(t.spec.op, TaskOp::BackupApiSession { .. }))
        .collect())
}

fn mode_of(task: &Task) -> SessionMode {
    match &task.spec.op {
        TaskOp::BackupApiSession { mode, .. } => *mode,
        _ => SessionMode::Read,
    }
}

fn owner_of(task: &Task) -> Option<Uuid> {
    task.labels.get(REQUESTED_BY).and_then(|s| s.parse().ok())
}

fn is_admin(state: &AppState, principal: &Principal) -> bool {
    state
        .authz
        .require_root(principal, Privilege::ClusterAdmin)
        .is_ok()
}

fn data_url(state: &AppState, node: Uuid, id: Uuid) -> String {
    let address = state
        .cluster
        .get::<NodeSpec>(node)
        .ok()
        .flatten()
        .map(|n| n.spec.address)
        .unwrap_or_default();
    format!("https://{address}/api/v1/backup-data/{id}")
}

/// Task에서 세션 상태를 셈한다(§5)
pub(crate) fn state_of(task: &Task) -> SessionState {
    match task.status.state {
        TaskState::Succeeded => match task.labels.get(LABEL_RESULT).map(String::as_str) {
            Some("aborted") => SessionState::Aborted,
            _ => SessionState::Committed,
        },
        TaskState::Failed => SessionState::Failed,
        _ => match task.status.progress.as_ref().map(|p| p.stage.as_str()) {
            Some(STAGE_READY) => SessionState::Ready,
            Some(STAGE_CLOSING) => SessionState::Closing,
            _ => SessionState::Starting,
        },
    }
}

fn view_of(state: &AppState, task: &Task) -> SessionView {
    SessionView {
        id: task.id,
        mode: mode_of(task),
        target: task.spec.target,
        target_name: task.labels.get(TARGET_NAME).cloned().unwrap_or_default(),
        node: task.spec.node,
        data_url: data_url(state, task.spec.node, task.id),
        state: state_of(task),
        checkpoint: task
            .labels
            .get(LABEL_CHECKPOINT)
            .and_then(|s| s.parse().ok()),
        error: task.status.error.clone(),
        chain: match &task.spec.op {
            TaskOp::BackupApiSession { chain, .. } => chain.clone(),
            _ => None,
        },
        opened_by: owner_of(task),
    }
}

/// 자기 세션이나(루트 `cluster.admin`은 모두) 404
fn find_session(state: &AppState, principal: &Principal, id: Uuid) -> Result<Task, ApiError> {
    let missing = || {
        ApiError::not_found(format!("backup session {id} not found")).with_code("session_not_found")
    };
    let task = state
        .cluster
        .get::<TaskSpec>(id)?
        .filter(|t| matches!(t.spec.op, TaskOp::BackupApiSession { .. }))
        .ok_or_else(missing)?;
    if owner_of(&task) != Some(principal.user) && !is_admin(state, principal) {
        return Err(missing());
    }
    Ok(task)
}

/// 노드 하나를 고른다: `placed`가 있으면 그 노드, 아니면 디스크를 모두 쓸 수 있는 온라인 노드 가운데 이름이 앞선 것
fn choose_node(
    state: &AppState,
    placed: Option<Uuid>,
    disks: &[(
        orbivisor_types::storage::Volume,
        orbivisor_types::storage::StoragePool,
    )],
    what: &str,
) -> Result<Uuid, ApiError> {
    if let Some(node) = placed {
        crate::backups::check_online(state, node)?;
        return Ok(node);
    }
    let (_, mut nodes) = state.cluster.list::<NodeSpec>()?;
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    nodes
        .iter()
        .find(|n| {
            n.status.online
                && disks.iter().all(|(v, p)| {
                    pool_usable_on(p, n) && (is_shared(p) || v.status.node == Some(n.id))
                })
        })
        .map(|n| n.id)
        .ok_or_else(|| ApiError::conflict("no_node", format!("no online node can open {what}")))
}

fn opened(state: &AppState, task: &Task, ticket: String, lease_s: u32) -> SessionOpened {
    SessionOpened {
        id: task.id,
        mode: mode_of(task),
        target: task.spec.target,
        node: task.spec.node,
        data_url: data_url(state, task.spec.node, task.id),
        ticket,
        lease_s,
        distrust_after: crate::ransomware::distrust_after(&state.cluster, task.spec.target)
            .unwrap_or_default(),
    }
}

/// 읽기(백업) 세션을 연다(§5). 실행 중인 VM은 그 노드에서 fleecing으로, 꺼진 VM은 읽기 전용으로 디스크를 연다. `since`가
/// 그 VM의(사슬 `chain`의) 마지막 체크포인트면 증분이다. 답의 `ticket`은 다시 보이지 않는다. 기능 `backup-api`가 없는 노드가 있으면 409
/// `cluster_upgrading`, 시작·정지·이주 중이면 409 `vm_busy`.
#[utoipa::path(post, path = "/vms/{key}/backup-sessions", tag = "backup-api",
    params(("key" = String, Path, description = "VM id or name")),
    request_body = OpenBackupSession,
    responses((status = 202, body = SessionOpened), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn open_backup_session(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<OpenBackupSession>,
) -> Result<(StatusCode, Json<SessionOpened>), ApiError> {
    require_feature(&state.cluster, BACKUP_API)?;
    if let Some(chain) = &req.chain {
        check_chain(chain).map_err(ApiError::bad_request)?;
    }
    if req.chain.is_some() || req.firmware {
        require_feature(&state.cluster, DR_REPLICATION)?;
    }
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    crate::containers::refuse(&vm, "backup API sessions")?;
    let lease_s = lease(req.lease_s).map_err(ApiError::bad_request)?;
    crate::snapshots::check_not_busy(&state, &vm)?;
    let disks = crate::backups::vm_disks(&state, &vm)?;
    if disks.is_empty() {
        return Err(ApiError::conflict(
            "no_disks",
            format!("VM {:?} has no disks to back up", vm.name),
        ));
    }
    let placed = if crate::vms::is_stopped(&vm) {
        vm.spec.node
    } else {
        vm.spec.node.or(vm.status.node)
    };
    let node = choose_node(
        &state,
        placed,
        &disks,
        &format!("the disks of VM {:?}", vm.name),
    )?;
    let ticket = crate::auth::random_hex(32);
    audit.detail(format!(
        "backup-session open {}{}{}{}",
        vm.name,
        req.since
            .map_or_else(String::new, |s| format!(" since {s}")),
        req.chain
            .as_ref()
            .map_or_else(String::new, |c| format!(" chain {c}")),
        if req.firmware { " firmware" } else { "" }
    ));
    let task = create_task(
        &state.cluster,
        TaskOp::BackupApiSession {
            mode: SessionMode::Read,
            since: req.since,
            quiesce: req.quiesce.unwrap_or(true),
            lease_s,
            ticket_sha256: ticket_digest(&ticket),
            chain: req.chain,
            firmware: req.firmware,
        },
        vm.id,
        node,
    )
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(opened(&state, &task, ticket, lease_s)),
    ))
}

/// 복원(쓰기) 세션을 연다(§5): 볼륨을 쓰기로 열어 데이터 평면 `PUT`·`zero`로 채운다. 볼륨을 쓰는 VM이 꺼져 있어야 한다(409
/// `volume_in_use`).
#[utoipa::path(post, path = "/volumes/{key}/restore-sessions", tag = "backup-api",
    params(("key" = String, Path, description = "volume id or name")),
    request_body = OpenRestoreSession,
    responses((status = 202, body = SessionOpened), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn open_restore_session(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<OpenRestoreSession>,
) -> Result<(StatusCode, Json<SessionOpened>), ApiError> {
    require_feature(&state.cluster, BACKUP_API)?;
    let volume = lookup::<VolumeSpec>(&state.cluster, &key)?;
    // 공유 볼륨(계획 121)의 주인은 풀이라 쓰는 VM들의 디스크 권한도 본다.
    state.authz.require_shared_users(&principal, &volume.name)?;
    let lease_s = lease(req.lease_s).map_err(ApiError::bad_request)?;
    check_volume_free(&state, &volume)?;
    let pool = crate::backups::find_pool(&state, &volume.spec.pool)?;
    let node = choose_node(
        &state,
        None,
        &[(volume.clone(), pool)],
        &format!("volume {:?}", volume.name),
    )?;
    let ticket = crate::auth::random_hex(32);
    audit.detail(format!("restore-session open {}", volume.name));
    let task = create_task(
        &state.cluster,
        TaskOp::BackupApiSession {
            mode: SessionMode::Write,
            since: None,
            quiesce: false,
            lease_s,
            ticket_sha256: ticket_digest(&ticket),
            chain: None,
            firmware: false,
        },
        volume.id,
        node,
    )
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(opened(&state, &task, ticket, lease_s)),
    ))
}

/// 볼륨을 쓰는 VM이 모두 꺼져 있고 지우는 중이 아닌지(아니면 409 `volume_in_use`)
pub(crate) fn check_volume_free(
    state: &AppState,
    volume: &orbivisor_types::storage::Volume,
) -> Result<(), ApiError> {
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    if let Some(vm) = vms
        .iter()
        .find(|vm| crate::vms::vm_uses_volume(vm, &volume.name) && !crate::vms::is_stopped(vm))
    {
        return Err(ApiError::conflict(
            "volume_in_use",
            format!(
                "volume {:?} is used by VM {:?}, which is not stopped",
                volume.name, vm.name
            ),
        ));
    }
    for vm in &vms {
        if crate::vms::vm_uses_volume(vm, &volume.name) {
            crate::snapshots::check_no_inject_task(state, vm)?;
        }
    }
    crate::volumes::check_not_injecting(state, volume)?;
    crate::volumes::check_not_deleting(state, volume)
}

/// 세션 목록의 조건
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct SessionListParams {
    /// 이 대상(VM·볼륨 id)의 세션만
    pub target: Option<Uuid>,
    /// 모든 사용자의 세션(루트 `cluster.admin`)
    #[serde(default)]
    pub all: bool,
    /// 끝나지 않은 세션만
    #[serde(default)]
    pub open: bool,
}

/// 백업 API 세션(자기 것, `all`이면 모두 — 루트 `cluster.admin`), 새것부터
#[utoipa::path(get, path = "/backup-sessions", tag = "backup-api",
    params(SessionListParams),
    responses((status = 200, body = Vec<SessionView>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_backup_sessions(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(params): Query<SessionListParams>,
) -> Result<Json<Vec<SessionView>>, ApiError> {
    let admin = is_admin(&state, &principal);
    if params.all && !admin {
        return Err(ApiError::forbidden());
    }
    let mut out: Vec<SessionView> = session_tasks(&state)?
        .into_iter()
        .filter(|t| params.all || owner_of(t) == Some(principal.user))
        .filter(|t| params.target.is_none_or(|x| x == t.spec.target))
        .filter(|t| !(params.open && t.status.state.is_finished()))
        .map(|t| view_of(&state, &t))
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.id));
    Ok(Json(out))
}

#[utoipa::path(get, path = "/backup-sessions/{id}", tag = "backup-api",
    params(("id" = Uuid, Path, description = "session id")),
    responses((status = 200, body = SessionView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_backup_session(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(id): Path<Uuid>,
) -> Result<Json<SessionView>, ApiError> {
    let task = find_session(&state, &principal, id)?;
    Ok(Json(view_of(&state, &task)))
}

/// 세션을 체크포인트 없이 닫는다(204). 세션 Task가 1초 안에 보고 닫는다. 끝난 세션도 204.
#[utoipa::path(delete, path = "/backup-sessions/{id}", tag = "backup-api",
    params(("id" = Uuid, Path, description = "session id")),
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn abort_backup_session(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let task = find_session(&state, &principal, id)?;
    audit.detail(format!("backup-session abort {id}"));
    if task.status.state.is_finished() {
        return Ok(StatusCode::NO_CONTENT);
    }
    // 이 노드가 세션 노드면 곧바로
    if let Some(s) = state.backup_api.get(id) {
        s.request_close(Close::Abort("aborted by the client".into()));
    }
    set_label(&state, id, LABEL_CLOSE, "abort").await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Task 레이블 하나를 적는다(revision이 엇갈리면 다시)
pub(crate) async fn set_label(
    state: &AppState,
    id: Uuid,
    key: &str,
    value: &str,
) -> Result<(), ApiError> {
    set_task_label(&state.cluster, id, key, value)
        .await
        .map_err(ApiError::internal)
}

/// [`set_label`]의 클러스터만 쓰는 것(세션 Task도 쓴다)
pub(crate) async fn set_task_label(
    cluster: &orbivisor_cluster::Cluster,
    id: Uuid,
    key: &str,
    value: &str,
) -> Result<(), String> {
    for _ in 0..10 {
        let Some(task) = cluster.get::<TaskSpec>(id).map_err(|e| e.to_string())? else {
            return Ok(());
        };
        if task.labels.get(key).map(String::as_str) == Some(value) {
            return Ok(());
        }
        let mut labels = task.labels.clone();
        labels.insert(key.to_string(), value.to_string());
        match cluster
            .update_spec(id, Some(task.revision), labels, &task.spec)
            .await
        {
            Ok(_) => return Ok(()),
            Err(orbivisor_cluster::ClusterError::Rejected(
                orbivisor_cluster::types::Rejection::RevisionMismatch { .. },
            )) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("the task kept changing; try again".into())
}

// ---------------------------------------------------------------------------------------------------------------
// 데이터 평면
// ---------------------------------------------------------------------------------------------------------------

/// 티켓을 보고 이 노드의 세션을 찾는다. 세션이 다른 노드에서 돌면 421 `wrong_node`, 없거나 티켓이 틀리면 404.
fn data_session(
    state: &AppState,
    id: Uuid,
    headers: &HeaderMap,
) -> Result<Arc<ApiSession>, ApiError> {
    let missing = || {
        ApiError::not_found(format!("backup session {id} not found")).with_code("session_not_found")
    };
    let ticket = headers
        .get(TICKET_HEADER)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(missing)?;
    if let Some(s) = state.backup_api.get(id) {
        return if ticket_matches(ticket, &s.ticket_sha256) {
            Ok(s)
        } else {
            Err(missing())
        };
    }
    let task = state.cluster.get::<TaskSpec>(id)?.ok_or_else(missing)?;
    let TaskOp::BackupApiSession { ticket_sha256, .. } = &task.spec.op else {
        return Err(missing());
    };
    if !ticket_matches(ticket, ticket_sha256) {
        return Err(missing());
    }
    if task.spec.node != state.node {
        let url = data_url(state, task.spec.node, id);
        let mut e = ApiError::new(
            StatusCode::MISDIRECTED_REQUEST,
            "wrong_node",
            format!("this session runs on another node; use {url}"),
        );
        e.details = Some(serde_json::json!({ "data_url": url }));
        return Err(e);
    }
    Err(match state_of(&task) {
        SessionState::Starting => ApiError::conflict(
            "session_not_ready",
            "the session is still opening the disks; try again shortly",
        ),
        _ => closed(),
    })
}

/// 세션 정보
#[utoipa::path(get, path = "/backup-data/{id}", tag = "backup-api",
    params(("id" = Uuid, Path, description = "session id"),
        ("x-backup-ticket" = String, Header, description = "the ticket from opening the session")),
    responses((status = 200, body = DataInfo), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn data_info(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<DataInfo>, ApiError> {
    let s = data_session(&state, id, &headers)?;
    s.touch();
    Ok(Json(s.info()))
}

/// 리스를 늘린다(204)
#[utoipa::path(post, path = "/backup-data/{id}/keepalive", tag = "backup-api",
    params(("id" = Uuid, Path, description = "session id"),
        ("x-backup-ticket" = String, Header, description = "the ticket from opening the session")),
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn data_keepalive(
    audit: AuditNote,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    // 데이터 블록 요청마다 감사 항목을 남기지 않는다(세션 열기·닫기·끝내기만 남는다).
    audit.quiet();
    let s = data_session(&state, id, &headers)?;
    if s.state() == SessionState::Closing {
        return Err(closed());
    }
    s.touch();
    Ok(StatusCode::NO_CONTENT)
}

/// 구역 질의 조건
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ExtentParams {
    /// `changed`(체크포인트 뒤 바뀐 곳 — 증분 세션만) 또는 `allocated`(데이터가 있는 곳)
    #[param(inline)]
    pub kind: ExtentKind,
    /// 시작(바이트, 기본 0)
    #[serde(default)]
    pub offset: u64,
    /// 길이(기본·최대 1 GiB)
    pub length: Option<u64>,
}

fn nbd_failed(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "disk_unavailable",
        format!("cannot read the disk: {e}"),
    )
}

/// `[offset, offset+len)`에서 문맥 `context`의 표시 `flag`가 `want`인 구역
async fn ranges(
    c: &mut NbdClient,
    context: &str,
    flag: u32,
    want: bool,
    offset: u64,
    len: u64,
) -> Result<Vec<(u64, u64)>, NbdError> {
    let mut at = offset;
    let mut out = Vec::new();
    for e in c.extents(context, offset, len).await? {
        if (e.flags & flag != 0) == want {
            out.push((at, e.length));
        }
        at += e.length;
    }
    Ok(out)
}

/// `[offset, offset+length)` 안의 구역(차례대로, 붙은 것은 합침). 다 덮지 못했으면 `next`.
#[utoipa::path(get, path = "/backup-data/{id}/disks/{disk}/extents", tag = "backup-api",
    params(("id" = Uuid, Path, description = "session id"), ("disk" = usize, Path, description = "disk index"),
        ("x-backup-ticket" = String, Header, description = "the ticket from opening the session"), ExtentParams),
    responses((status = 200, body = ExtentPage), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn data_extents(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((id, disk)): Path<(Uuid, usize)>,
    Query(q): Query<ExtentParams>,
) -> Result<Json<ExtentPage>, ApiError> {
    let s = data_session(&state, id, &headers)?;
    let _busy = Busy::new(s.clone());
    check_readable(&s)?;
    let d = s.disk(disk)?;
    let size = d.info.size;
    if q.offset >= size {
        return Ok(Json(ExtentPage {
            extents: vec![],
            next: None,
        }));
    }
    let len = q
        .length
        .unwrap_or(EXTENT_PAGE)
        .clamp(1, EXTENT_PAGE)
        .min(size - q.offset);
    let page = |ranges: &[(u64, u64)]| {
        let end = q.offset + len;
        Json(ExtentPage {
            extents: clip_extents(ranges, q.offset, len),
            next: (end < size).then_some(end),
        })
    };
    if let (ExtentKind::Changed, Some(changed)) = (q.kind, &d.changed) {
        let from = changed.partition_point(|(at, n)| at + n <= q.offset);
        let to = changed.partition_point(|(at, _)| *at < q.offset + len);
        return Ok(page(&changed[from..to.max(from)]));
    }
    let (context, flag, want) = match q.kind {
        ExtentKind::Changed => {
            let ctx = d.dirty.clone().ok_or_else(|| {
                ApiError::conflict(
                    "not_incremental",
                    "this session is a full backup; read the allocated extents",
                )
            })?;
            (ctx, STATE_DIRTY, true)
        }
        // base:allocation의 0 표시(STATE_ZERO)가 아닌 곳이 데이터다.
        ExtentKind::Allocated => (BASE_ALLOCATION.to_string(), STATE_ZERO, false),
    };
    let mut c = NbdClient::connect(&d.socket, &d.export, &[context.as_str()])
        .await
        .map_err(nbd_failed)?;
    let ranges = if c.has_context(&context) {
        ranges(&mut c, &context, flag, want, q.offset, len)
            .await
            .map_err(nbd_failed)?
    } else if q.kind == ExtentKind::Allocated {
        // 할당 정보가 없는 내보내기는 모두 데이터로 본다.
        vec![(q.offset, len)]
    } else {
        return Err(nbd_failed("the changed-block context is missing"));
    };
    let _ = c.disconnect().await;
    Ok(page(&ranges))
}

/// 디스크의 바이트(`Range: bytes=a-b` 필수, 한 번에 64 MiB까지) — 206
#[utoipa::path(get, path = "/backup-data/{id}/disks/{disk}", tag = "backup-api",
    params(("id" = Uuid, Path, description = "session id"), ("disk" = usize, Path, description = "disk index"),
        ("x-backup-ticket" = String, Header, description = "the ticket from opening the session"),
        ("range" = String, Header, description = "bytes=start-end")),
    responses((status = 206, content_type = "application/octet-stream", description = "the bytes"),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn data_read(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((id, disk)): Path<(Uuid, usize)>,
) -> Result<Response, ApiError> {
    let s = data_session(&state, id, &headers)?;
    let _busy = Busy::new(s.clone());
    check_readable(&s)?;
    let d = s.disk(disk)?;
    let size = d.info.size;
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::RANGE_NOT_SATISFIABLE,
                "range_not_satisfiable",
                "send a Range header (bytes=start-end)",
            )
        })?;
    let (start, len) = parse_range(range, size).ok_or_else(|| {
        ApiError::new(
            StatusCode::RANGE_NOT_SATISFIABLE,
            "range_not_satisfiable",
            format!("range {range:?} is not inside the disk of {size} bytes"),
        )
    })?;
    if len > MAX_TRANSFER {
        return Err(
            ApiError::bad_request(format!("read at most {MAX_TRANSFER} bytes at a time"))
                .with_code("range_too_large"),
        );
    }
    let mut c = NbdClient::connect(&d.socket, &d.export, &[])
        .await
        .map_err(nbd_failed)?;
    let mut data = Vec::with_capacity(len as usize);
    let mut at = start;
    while at < start + len {
        let n = (start + len - at).min(u64::from(orbivisor_store::nbd::MAX_REQUEST)) as u32;
        data.extend(c.read(at, n).await.map_err(nbd_failed)?);
        at += u64::from(n);
    }
    let _ = c.disconnect().await;
    Ok((
        StatusCode::PARTIAL_CONTENT,
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_RANGE,
                format!("bytes {start}-{}/{size}", start + len - 1),
            ),
        ],
        data,
    )
        .into_response())
}

/// 해시 질의 조건
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct HashParams {
    /// 시작(바이트, 1 MiB의 배수, 기본 0)
    #[serde(default)]
    pub offset: u64,
    /// 길이(기본·최대 256 MiB, 1 MiB의 배수로 올림)
    pub length: Option<u64>,
}

/// 디스크를 1 MiB씩 셈한 SHA-256(계획 196): 이미 가진 사본과 견주어 다른 조각만 받을 때 쓴다. 할당하지 않은 조각은 읽지 않고
/// 0의 해시를 준다.
#[utoipa::path(get, path = "/backup-data/{id}/disks/{disk}/hashes", tag = "backup-api",
    params(("id" = Uuid, Path, description = "session id"), ("disk" = usize, Path, description = "disk index"),
        ("x-backup-ticket" = String, Header, description = "the ticket from opening the session"), HashParams),
    responses((status = 200, body = HashPage), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn data_hashes(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((id, disk)): Path<(Uuid, usize)>,
    Query(q): Query<HashParams>,
) -> Result<Json<HashPage>, ApiError> {
    let s = data_session(&state, id, &headers)?;
    let _busy = Busy::new(s.clone());
    check_readable(&s)?;
    let d = s.disk(disk)?;
    let chunk = u64::from(HASH_CHUNK);
    if q.offset % chunk != 0 {
        return Err(
            ApiError::bad_request(format!("offset must be a multiple of {chunk}"))
                .with_code("unaligned"),
        );
    }
    let size = d.info.size;
    let mut page = HashPage {
        offset: q.offset,
        chunk: HASH_CHUNK,
        sha256: vec![],
        next: None,
    };
    if q.offset >= size {
        return Ok(Json(page));
    }
    let len = q
        .length
        .unwrap_or(HASH_PAGE)
        .clamp(1, HASH_PAGE)
        .next_multiple_of(chunk)
        .min(size - q.offset);
    let end = q.offset + len;
    let mut c = NbdClient::connect(&d.socket, &d.export, &[BASE_ALLOCATION])
        .await
        .map_err(nbd_failed)?;
    let data = if c.has_context(BASE_ALLOCATION) {
        ranges(&mut c, BASE_ALLOCATION, STATE_ZERO, false, q.offset, len)
            .await
            .map_err(nbd_failed)?
    } else {
        vec![(q.offset, len)]
    };
    let digest = |bytes: &[u8]| hex::encode(Sha256::digest(bytes));
    let zero = digest(&vec![0; HASH_CHUNK as usize]);
    let mut data = data.into_iter().peekable();
    for at in (q.offset..end).step_by(HASH_CHUNK as usize) {
        let n = chunk.min(end - at);
        while data.next_if(|(start, len)| start + len <= at).is_some() {}
        let hash = if data.peek().is_some_and(|(start, _)| *start < at + n) {
            digest(&c.read(at, n as u32).await.map_err(nbd_failed)?)
        } else if n == chunk {
            zero.clone()
        } else {
            digest(&vec![0; n as usize])
        };
        page.sha256.push(hash);
    }
    let _ = c.disconnect().await;
    page.next = (end < size).then_some(end);
    Ok(Json(page))
}

/// 세션을 열 때 읽은 펌웨어 상태(`uefi-vars`·`tpm`)와 VM 설정(`vm-spec`, JSON — 계획 196) — 200. 열 때 `firmware`를 달라고 하지 않았거나 VM에 없으면 404
/// `no_firmware`, 암호화 VM의 TPM이면 409 `tpm_encrypted`. 읽을 때마다 감사에 남는다.
#[utoipa::path(get, path = "/backup-data/{id}/firmware/{kind}", tag = "backup-api",
    params(("id" = Uuid, Path, description = "session id"), ("kind" = String, Path, description = "uefi-vars, tpm or vm-spec"),
        ("x-backup-ticket" = String, Header, description = "the ticket from opening the session")),
    responses((status = 200, content_type = "application/octet-stream", description = "the bytes"),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn data_firmware(
    audit: AuditNote,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((id, kind)): Path<(Uuid, String)>,
) -> Result<Response, ApiError> {
    let s = data_session(&state, id, &headers)?;
    let _busy = Busy::new(s.clone());
    check_readable(&s)?;
    let firmware = s.ready(|r| r.firmware.clone())?;
    if firmware.tpm_encrypted && kind == FIRMWARE_TPM {
        return Err(ApiError::conflict(
            "tpm_encrypted",
            "the TPM state of an encrypted VM is locked with a key of this cluster and cannot be used elsewhere",
        ));
    }
    let (name, bytes) = firmware
        .blobs
        .into_iter()
        .find(|(name, _)| *name == kind)
        .ok_or_else(|| {
            ApiError::not_found("this session has no such firmware state").with_code("no_firmware")
        })?;
    let task = state.cluster.get::<TaskSpec>(id)?;
    let label = |t: &Task| t.labels.get(TARGET_NAME).cloned();
    let vm = task.as_ref().and_then(label).unwrap_or_default();
    // 이름 없는 항목은 IP마다 수를 막으므로, 세션을 연 사용자의 이름으로 남긴다.
    if let Some(user) = task.as_ref().and_then(owner_of)
        && let Some(principal) = state.principal_for(user)?
    {
        audit.principal(principal, AuditAuth::None);
    }
    audit.detail(format!("backup-session firmware {name} {vm}"));
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

fn check_readable(s: &ApiSession) -> Result<(), ApiError> {
    if s.mode == SessionMode::Read {
        return Ok(());
    }
    Err(ApiError::conflict(
        "write_only_session",
        "a restore session cannot be read",
    ))
}

async fn write_session(s: &Arc<ApiSession>, disk: usize) -> Result<OpenDisk, ApiError> {
    if s.mode != SessionMode::Write {
        return Err(ApiError::conflict(
            "read_only_session",
            "a backup session cannot be written",
        ));
    }
    s.disk(disk)
}

/// 쓰기 세션의 연결(없으면 연다)로 `f`를 한다.
async fn with_writer<T>(
    s: &Arc<ApiSession>,
    d: &OpenDisk,
    f: impl AsyncFnOnce(&mut NbdClient) -> Result<T, orbivisor_store::nbd::NbdError>,
) -> Result<T, ApiError> {
    let mut w = s.writer.lock().await;
    if w.is_none() {
        *w = Some(
            NbdClient::connect(&d.socket, &d.export, &[])
                .await
                .map_err(nbd_failed)?,
        );
    }
    let c = w.as_mut().expect("just opened");
    match f(c).await {
        Ok(v) => Ok(v),
        Err(e) => {
            // 연결이 깨졌을 수 있다 — 다음 요청이 새로 연다.
            *w = None;
            Err(nbd_failed(e))
        }
    }
}

/// 볼륨에 쓴다(`Content-Range: bytes a-b/*`, 본문 길이 = b-a+1, 64 MiB까지) — 204
#[utoipa::path(put, path = "/backup-data/{id}/disks/{disk}", tag = "backup-api",
    params(("id" = Uuid, Path, description = "session id"), ("disk" = usize, Path, description = "disk index"),
        ("x-backup-ticket" = String, Header, description = "the ticket from opening the session"),
        ("content-range" = String, Header, description = "bytes start-end/*")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn data_write(
    audit: AuditNote,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((id, disk)): Path<(Uuid, usize)>,
    body: Body,
) -> Result<StatusCode, ApiError> {
    // 데이터 블록 요청마다 감사 항목을 남기지 않는다(세션 열기·닫기·끝내기만 남는다).
    audit.quiet();
    let s = data_session(&state, id, &headers)?;
    let _busy = Busy::new(s.clone());
    let d = write_session(&s, disk).await?;
    let (start, len) = headers
        .get(header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range)
        .ok_or_else(|| ApiError::bad_request("send a Content-Range header (bytes start-end/*)"))?;
    if len > MAX_TRANSFER {
        return Err(
            ApiError::bad_request(format!("write at most {MAX_TRANSFER} bytes at a time"))
                .with_code("range_too_large"),
        );
    }
    if start.saturating_add(len) > d.info.size {
        return Err(ApiError::new(
            StatusCode::RANGE_NOT_SATISFIABLE,
            "range_not_satisfiable",
            format!("the range ends past the volume size {}", d.info.size),
        ));
    }
    let data = axum::body::to_bytes(body, MAX_TRANSFER as usize + 1)
        .await
        .map_err(|e| ApiError::bad_request(format!("cannot read the body: {e}")))?;
    if data.len() as u64 != len {
        return Err(ApiError::bad_request(format!(
            "the body has {} bytes but Content-Range says {len}",
            data.len()
        )));
    }
    with_writer(&s, &d, async |c| {
        let mut at = 0usize;
        while at < data.len() {
            let n = (data.len() - at).min(orbivisor_store::nbd::MAX_REQUEST as usize);
            c.write(start + at as u64, &data[at..at + n]).await?;
            at += n;
        }
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 볼륨의 한 구역을 0으로(얇은 볼륨이면 비운다) — 204
#[utoipa::path(post, path = "/backup-data/{id}/disks/{disk}/zero", tag = "backup-api",
    params(("id" = Uuid, Path, description = "session id"), ("disk" = usize, Path, description = "disk index"),
        ("x-backup-ticket" = String, Header, description = "the ticket from opening the session")),
    request_body = ZeroRange,
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn data_zero(
    audit: AuditNote,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((id, disk)): Path<(Uuid, usize)>,
    Json(req): Json<ZeroRange>,
) -> Result<StatusCode, ApiError> {
    // 데이터 블록 요청마다 감사 항목을 남기지 않는다(세션 열기·닫기·끝내기만 남는다).
    audit.quiet();
    let s = data_session(&state, id, &headers)?;
    let _busy = Busy::new(s.clone());
    let d = write_session(&s, disk).await?;
    if req.offset.saturating_add(req.length) > d.info.size {
        return Err(ApiError::new(
            StatusCode::RANGE_NOT_SATISFIABLE,
            "range_not_satisfiable",
            format!("the range ends past the volume size {}", d.info.size),
        ));
    }
    // 서버가 WRITE_ZEROES를 받지 않으면 클라이언트가 0 바이트를 써 보낸다.
    with_writer(&s, &d, async |c| {
        c.write_zeroes(req.offset, req.length).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 세션을 끝낸다(202): `commit`이면 읽기는 체크포인트를 남기고 쓰기는 flush한다. 세션 Task가 닫고, 제어 평면 보기가
/// `committed`·`aborted`가 되면 끝.
#[utoipa::path(post, path = "/backup-data/{id}/finish", tag = "backup-api",
    params(("id" = Uuid, Path, description = "session id"),
        ("x-backup-ticket" = String, Header, description = "the ticket from opening the session")),
    request_body = FinishSession,
    responses((status = 202), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn data_finish(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(req): Json<FinishSession>,
) -> Result<StatusCode, ApiError> {
    let s = data_session(&state, id, &headers)?;
    if s.state() == SessionState::Starting {
        return Err(ApiError::conflict(
            "session_not_ready",
            "the session is still opening the disks; try again shortly",
        ));
    }
    s.request_close(if req.commit {
        Close::Commit
    } else {
        Close::Abort("finished without commit".into())
    });
    Ok(StatusCode::ACCEPTED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firmware_never_shows_in_debug() {
        let ready = Ready {
            firmware: SessionFirmware {
                blobs: vec![(FIRMWARE_TPM, Bytes::from_static(b"guest-secret"))],
                tpm_encrypted: false,
            },
            ..Ready::default()
        };
        let text = format!("{ready:?}");
        assert!(
            text.contains("tpm") && !text.contains("guest-secret"),
            "{text}"
        );
    }
}
