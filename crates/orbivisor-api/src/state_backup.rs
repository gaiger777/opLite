//! 클러스터 상태 백업(계획 143-2): Raft 상태 전체(`Cluster::export_state`)를 상태 백업 전용 키로 봉인한 `.osb` 파일을 백업
//! 저장소에 `state/<클러스터 id>/<YYYYMMDDTHHMMSSZ>.osb`로 쓴다. 설정은 싱글턴 `StateBackup`(이름 `default`)이고 키는 그
//! 스펙의 비밀이다 — 응답에는 지문만, 복구 키는 키를 만들 때 한 번만 보인다. 리더가 일정을 보고([`tick`]) 저장소를 쓸 수 있는
//! 노드에 Task `state-backup`을 만들며, Task는 쓴 뒤 보관 개수를 넘는 오래된 파일을 지운다(쓰기가 실패하면 지우지 않는다).
//! 모든 API는 `cluster.admin`이고 설정·키·실행·내려받기는 감사에 남는다. 새 종류·Task라 모든 노드가 `state-backup`을 알릴 때만
//! 쓴다(409 `cluster_upgrading`). 저장소가 다른 노드의 로컬(공유가 아닌) 백업 풀에 있으면 파일 목록·내려받기는 그 노드에 노드
//! 사이 RPC로 묻는다([`StateBackupFiles`] — 권한·감사는 API 노드가 본다).

use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::types::{NodeId, Rejection};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_peer::file_restore::{DownloadHead, DownloadPiece, DownloadStream, FileRestoreFault};
use orbivisor_peer::{StateBackupDownloadRequest, StateBackupFilesReply, StateBackupSource};
use orbivisor_store::Backend;
use orbivisor_store::crypto::{MasterKey, StoreKeys};
use orbivisor_store::state_file::{self, StateFileError, StateFileHeader};
use orbivisor_types::authz::Action;
use orbivisor_types::backup_job::next_run;
use orbivisor_types::backup_store::{BackupStore, BackupStoreSpec};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::node::{NodeSpec, STATE_BACKUP};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::secret::Secret;
use orbivisor_types::state_backup::{
    STATE_BACKUP_NAME, StateBackup, StateBackupFile, StateBackupKey, StateBackupSettings,
    StateBackupSpec, StateBackupStatus, StateBackupView, valid_file_name,
};
use orbivisor_types::storage::is_shared;
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use orbivisor_types::version::BUILD;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::backups::{node_name, now};
use crate::cluster::{missing_feature, require_feature};
use crate::error::{ApiError, Json};
use crate::state::AppState;
use crate::stores;
use crate::tasks::create_task;

/// 업그레이드 사전 점검이 보는 기간: 이 안에 성공한 상태 백업이 없으면 경고
pub const RECENT_SECS: u64 = 86_400;

fn stored(cluster: &Cluster) -> Result<Option<StateBackup>, ClusterError> {
    cluster.get_by_name::<StateBackupSpec>(STATE_BACKUP_NAME)
}

/// 이 클러스터의 id와 이름
fn this_cluster(cluster: &Cluster) -> Result<(Uuid, String), String> {
    let info = cluster
        .list::<ClusterSpec>()
        .map_err(|e| e.to_string())?
        .1
        .into_iter()
        .next()
        .ok_or("the cluster has not been initialized")?;
    Ok((info.id, info.shown_name().to_string()))
}

/// 저장소 안 상태 백업 파일의 접두사
fn prefix(cluster_id: Uuid) -> String {
    format!("state/{cluster_id}/")
}

/// 시각(unix 초)의 파일 이름 `YYYYMMDDTHHMMSSZ.osb`. 이미 있으면 [`free_name`]이 `-N`을 붙인다.
fn file_name(at: u64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp(at as i64)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z.osb",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// 스펙의 봉인 키
fn master_key(spec: &StateBackupSpec) -> Result<Option<MasterKey>, String> {
    spec.key
        .as_ref()
        .map(|k| {
            hex::decode(k.expose())
                .ok()
                .map(Zeroizing::new)
                .and_then(|v| <[u8; 32]>::try_from(v.as_slice()).ok().map(Zeroizing::new))
                .map(|b| MasterKey::from_bytes(*b))
                .ok_or_else(|| "the state backup key is not valid".to_string())
        })
        .transpose()
}

fn view(r: Option<&StateBackup>) -> StateBackupView {
    match r {
        Some(r) => r.into(),
        None => (&Resource::new(STATE_BACKUP_NAME, StateBackupSpec::default())).into(),
    }
}

/// 설정을 다시 읽어 status를 고쳐 쓴다(그사이 바뀌었으면 다시).
async fn update_status(
    cluster: &Cluster,
    f: impl Fn(&mut StateBackupStatus),
) -> Result<(), ClusterError> {
    for _ in 0..10 {
        let Some(r) = stored(cluster)? else {
            return Ok(());
        };
        let mut status = r.status.clone();
        f(&mut status);
        if status == r.status {
            return Ok(());
        }
        match cluster
            .update_status_checked::<StateBackupSpec>(r.id, r.revision, &status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(e),
        }
    }
    Err(ClusterError::Raft(
        "the state backup settings kept changing".into(),
    ))
}

/// 설정을 다시 읽어 `f`로 고친 spec을 리비전을 걸고 쓴다(그사이 바뀌었으면 다시 — 동시에 온 설정·키 요청이 서로를 되돌리지
/// 않게). 고치기 전 spec(없었으면 None)과 쓴 spec을 돌려준다. 같으면 쓰지 않는다.
async fn change_spec(
    cluster: &Cluster,
    f: impl Fn(&mut StateBackupSpec) -> Result<(), ApiError>,
) -> Result<(Option<StateBackupSpec>, StateBackupSpec), ApiError> {
    for _ in 0..10 {
        let old = stored(cluster)?;
        let mut spec = old.as_ref().map(|o| o.spec.clone()).unwrap_or_default();
        f(&mut spec)?;
        let written = match &old {
            Some(o) if o.spec == spec => Ok(0),
            Some(o) => {
                cluster
                    .update_spec(o.id, Some(o.revision), o.labels.clone(), &spec)
                    .await
            }
            None => {
                let created: StateBackup = Resource::new(STATE_BACKUP_NAME, spec.clone());
                cluster.create(&created).await
            }
        };
        match written {
            Ok(_) => return Ok((old.map(|o| o.spec), spec)),
            Err(ClusterError::Rejected(
                Rejection::RevisionMismatch { .. }
                | Rejection::NameTaken { .. }
                | Rejection::AlreadyExists { .. },
            )) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(ApiError::conflict(
        "state_backup_busy",
        "the state backup settings kept changing; try again",
    ))
}

fn store_of(cluster: &Cluster, spec: &StateBackupSpec) -> Result<BackupStore, ApiError> {
    let name = spec.store.as_deref().ok_or_else(|| {
        ApiError::conflict(
            "state_backup_no_store",
            "choose a backup store for the state backup first",
        )
    })?;
    cluster
        .get_by_name::<BackupStoreSpec>(name)?
        .ok_or_else(|| {
            ApiError::conflict(
                "state_backup_no_store",
                format!("backup store {name:?} of the state backup not found"),
            )
        })
}

/// 상태 백업 설정과 지난 결과(키는 지문만). 둔 적이 없으면 기본값(매일 02:30 UTC, 14개, 저장소·키 없음)이다.
#[utoipa::path(get, path = "/cluster/state-backup", tag = "cluster",
    responses((status = 200, body = StateBackupView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_state_backup(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<StateBackupView>, ApiError> {
    state.authorize(&principal, Action::Read, StateBackupSpec::KIND)?;
    Ok(Json(view(stored(&state.cluster)?.as_ref())))
}

/// 저장소·일정·보관 개수를 둔다(키는 받지 않는다 — `POST …/state-backup/key`). 저장소는 이 클러스터의 백업 저장소여야
/// 하고(400) 클러스터 밖 저장소(NFS·S3)를 권한다. 보관 개수는 1–365(400).
#[utoipa::path(put, path = "/cluster/state-backup", tag = "cluster",
    request_body = StateBackupSettings,
    responses((status = 200, body = StateBackupView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn put_state_backup(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<StateBackupSettings>,
) -> Result<Json<StateBackupView>, ApiError> {
    state.authorize(&principal, Action::Write, StateBackupSpec::KIND)?;
    require_feature(&state.cluster, STATE_BACKUP)?;
    if let Some(name) = &req.store
        && state
            .cluster
            .get_by_name::<BackupStoreSpec>(name)?
            .is_none()
    {
        return Err(ApiError::bad_request(format!(
            "backup store {name:?} not found"
        )));
    }
    let (old, spec) = change_spec(&state.cluster, |spec| {
        spec.store = req.store.clone();
        spec.schedule = req.schedule.clone();
        spec.keep = req.keep;
        spec.validate()
            .map_err(|e| ApiError::bad_request(e.to_string()))
    })
    .await?;
    audit.detail(format!(
        "state-backup set store={} at={} keep={}",
        spec.store.as_deref().unwrap_or("-"),
        spec.schedule.at,
        spec.keep
    ));
    // 일정을 바꾸면 다음 실행을 리더가 새로 셈한다.
    if old.is_some_and(|o| o.schedule != spec.schedule) {
        update_status(&state.cluster, |s| s.next_run = None).await?;
    }
    Ok(Json(view(stored(&state.cluster)?.as_ref())))
}

/// 봉인 키를 새로 만든다(처음 켜기와 돌리기). 응답의 복구 키는 이때 한 번만 보인다 — 서버에는 남지 않는다. 키를 돌리면 옛
/// 파일은 옛 복구 키로만 풀린다.
#[utoipa::path(post, path = "/cluster/state-backup/key", tag = "cluster",
    responses((status = 200, body = StateBackupKey), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_state_backup_key(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<Json<StateBackupKey>, ApiError> {
    state.authorize(&principal, Action::Write, StateBackupSpec::KIND)?;
    require_feature(&state.cluster, STATE_BACKUP)?;
    let mk = MasterKey::generate();
    let fingerprint = StoreKeys::new(&mk).fingerprint().to_string();
    let (old, _) = change_spec(&state.cluster, |spec| {
        spec.key = Some(Secret::new(hex::encode(mk.as_bytes())));
        spec.key_fingerprint = Some(fingerprint.clone());
        Ok(())
    })
    .await?;
    let rotated = old.is_some_and(|o| o.key.is_some());
    audit.detail(format!(
        "state-backup key {} {fingerprint}",
        if rotated { "rotate" } else { "create" }
    ));
    Ok(Json(StateBackupKey {
        recovery_key: mk.recovery_key(),
        key_fingerprint: fingerprint,
    }))
}

/// 끝나지 않은 상태 백업 Task
fn running_task(cluster: &Cluster) -> Result<Option<Task>, ClusterError> {
    Ok(cluster
        .list::<TaskSpec>()?
        .1
        .into_iter()
        .find(|t| t.spec.op == TaskOp::StateBackup && !t.status.state.is_finished()))
}

/// 지금 백업한다(202 Task). 키(409 `state_backup_no_key`)·저장소(409 `state_backup_no_store`)가 있어야 하고, 저장소를 쓸 수
/// 있는 온라인 노드가 없으면 409 `store_unavailable`, 이미 도는 상태 백업이 있으면 409 `state_backup_running`.
#[utoipa::path(post, path = "/cluster/state-backup/run", tag = "cluster",
    responses((status = 202, body = Resource<TaskSpec, orbivisor_types::task::TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn run_state_backup(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Operate, StateBackupSpec::KIND)?;
    let (store, task) = start(&state).await?;
    audit.detail(format!("state-backup run to {store}"));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 지금 백업하는 Task를 만든다. 저장소 이름과 Task
pub(crate) async fn start(state: &AppState) -> Result<(String, Task), ApiError> {
    require_feature(&state.cluster, STATE_BACKUP)?;
    let sb = stored(&state.cluster)?
        .filter(|s| s.spec.key.is_some())
        .ok_or_else(|| {
            ApiError::conflict(
                "state_backup_no_key",
                "create the state backup key first (POST /cluster/state-backup/key)",
            )
        })?;
    let store = store_of(&state.cluster, &sb.spec)?;
    if let Some(t) = running_task(&state.cluster)? {
        return Err(ApiError::conflict(
            "state_backup_running",
            format!("state backup task {} has not finished", t.id),
        ));
    }
    let node = stores::task_node(&state.cluster, &store, Some(state.node))
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            ApiError::conflict(
                "store_unavailable",
                format!("no online node can use backup store {:?}", store.name),
            )
        })?;
    let task = create_task(&state.cluster, TaskOp::StateBackup, sb.id, node).await?;
    Ok((store.name, task))
}

/// 다른 노드에 묻는 목록·내려받기가 답(내려받기는 머리)을 기다리는 시간
const PEER_TIMEOUT: Duration = Duration::from_secs(30);
/// 다른 노드가 내려받기에 보내는 조각의 크기
const CHUNK: usize = 1 << 20;
/// 다른 노드에서 받아 옮기는 상태 백업 파일의 상한(클러스터 상태뿐이라 넉넉하다)
const MAX_RELAY: u64 = 1 << 30;
/// 다른 노드에서 파일 하나를 다 받을 시간
const RELAY_DEADLINE: Duration = Duration::from_secs(300);

/// 다른 노드가 보낸 조각을 모은다. 알린 크기(`size`)나 [`MAX_RELAY`]를 넘거나, 끝에 크기가 다르면 오류 글.
async fn relay_bytes(size: Option<u64>, mut rx: DownloadStream) -> Result<Vec<u8>, String> {
    if size.is_some_and(|n| n > MAX_RELAY) {
        return Err(format!("the file is larger than {MAX_RELAY} bytes"));
    }
    let limit = size.unwrap_or(MAX_RELAY);
    let mut bytes = Vec::new();
    loop {
        match rx.recv().await {
            Some(Ok(DownloadPiece::Data(d))) => {
                if bytes.len() as u64 + d.len() as u64 > limit {
                    return Err("the node sent more bytes than it announced".into());
                }
                bytes.extend_from_slice(&d);
            }
            Some(Ok(DownloadPiece::Done { .. })) => break,
            Some(Err(e)) => return Err(e),
            None => return Err("the download ended early".into()),
        }
    }
    if size.is_some_and(|n| n != bytes.len() as u64) {
        return Err("the download ended early".into());
    }
    Ok(bytes)
}

/// 상태 백업 저장소를 읽을 곳
enum Located {
    /// 이 노드가 연다: 백엔드와 이 클러스터 id
    Here(Arc<dyn Backend>, Uuid),
    /// 저장소가 이 노드의 로컬 백업 풀이 아닌 노드 `node`(공유가 아닌 풀을 가진 노드)에 있다.
    Owner { node: Uuid, store: String },
}

/// 노드 `node`에서 저장소의 백엔드(쓸 수 없으면 409 `store_not_on_node`)
fn open_here(
    cluster: &Cluster,
    store: &BackupStore,
    node: Uuid,
    mount_root: &FsPath,
) -> Result<(Arc<dyn Backend>, Uuid), ApiError> {
    let backend = stores::open_backend(cluster, store, node, mount_root)
        .map_err(|e| ApiError::conflict("store_not_on_node", e))?;
    let (id, _) = this_cluster(cluster).map_err(ApiError::internal)?;
    Ok((backend, id))
}

fn configured_store(cluster: &Cluster) -> Result<BackupStore, ApiError> {
    let sb = stored(cluster)?
        .unwrap_or_else(|| Resource::new(STATE_BACKUP_NAME, StateBackupSpec::default()));
    store_of(cluster, &sb.spec)
}

/// 저장소가 공유가 아닌 백업 풀 안에 있고 그 저장소를 만든 노드가 `node`가 아니면 그 노드
fn owner_elsewhere(
    cluster: &Cluster,
    store: &BackupStore,
    node: Uuid,
) -> Result<Option<Uuid>, ApiError> {
    let Some(owner) = store.status.node.filter(|n| *n != node) else {
        return Ok(None);
    };
    // 풀이 없으면(S3 포함) 이 노드에서 열어 보고 그 까닭을 알린다.
    let Ok(Some(pool)) = stores::backend_pool(cluster, store) else {
        return Ok(None);
    };
    Ok((!is_shared(&pool)).then_some(owner))
}

/// API 노드에서 상태 백업 저장소를 읽을 곳
fn locate(state: &AppState) -> Result<Located, ApiError> {
    let store = configured_store(&state.cluster)?;
    if let Some(node) = owner_elsewhere(&state.cluster, &store, state.node)? {
        return Ok(Located::Owner {
            node,
            store: store.name,
        });
    }
    let (backend, id) = open_here(&state.cluster, &store, state.node, &state.mount_root)?;
    Ok(Located::Here(backend, id))
}

/// 저장소를 가진 노드에 닿지 못했다(503 `node_unreachable`, `details.node`는 노드 이름).
fn owner_unreachable(state: &AppState, node: Uuid, store: &str, why: &str) -> ApiError {
    let name = node_name(state, node).unwrap_or_else(|_| node.to_string());
    let mut e = ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "node_unreachable",
        format!("node {name:?} that holds backup store {store:?} did not answer: {why}"),
    );
    e.details = Some(serde_json::json!({ "node": name }));
    e
}

/// 다른 노드가 낼 수 있는 오류 코드(문자열을 API 오류 코드로 되돌린다)
const CODES: &[&str] = &[
    "not_found",
    "invalid_request",
    "store_unavailable",
    "store_not_on_node",
    "state_backup_no_store",
    "cluster_upgrading",
    "internal",
];

/// 다른 노드의 오류. 닿지 못함은 노드 이름을 넣어 다시 쓴다.
fn from_fault(state: &AppState, node: Uuid, store: &str, f: FileRestoreFault) -> ApiError {
    if f.code == "node_unreachable" {
        let why = f
            .message
            .strip_prefix("the node holding the state backup store did not answer: ")
            .unwrap_or(&f.message);
        return owner_unreachable(state, node, store, why);
    }
    // 다른 노드가 알린 상태는 오류(400~599)만 믿는다.
    let status = StatusCode::from_u16(f.status)
        .ok()
        .filter(|s| s.is_client_error() || s.is_server_error())
        .unwrap_or(StatusCode::BAD_GATEWAY);
    let code = CODES
        .iter()
        .find(|c| **c == f.code)
        .copied()
        .unwrap_or("store_unavailable");
    ApiError::new(status, code, f.message)
}

fn fault(e: ApiError) -> FileRestoreFault {
    FileRestoreFault::new(e.status.as_u16(), e.code, e.message)
}

/// 노드 `node`의 첫 링크와 노드 사이 연결. 꺼진 것으로 기록된 노드는 묻지 않는다.
fn owner_link(
    state: &AppState,
    node: Uuid,
    store: &str,
) -> Result<(Arc<orbivisor_peer::Peers>, String), ApiError> {
    let unreachable = |why: &str| owner_unreachable(state, node, store, why);
    if state
        .cluster
        .get::<NodeSpec>(node)?
        .is_some_and(|n| !n.status.online)
    {
        return Err(unreachable("the node is offline"));
    }
    let peers = state
        .peers
        .clone()
        .ok_or_else(|| unreachable("no node-to-node connection"))?;
    let addr = state
        .cluster
        .members()
        .addr(NodeId(node))
        .map(str::to_string)
        .ok_or_else(|| unreachable("not a cluster member"))?;
    Ok((peers, addr))
}

fn store_failed(e: orbivisor_store::StoreError) -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "store_unavailable",
        format!("state backup store: {e}"),
    )
}

/// 머리를 읽으려 먼저 받는 바이트(머리 JSON은 보통 1 KiB 안쪽이다)
const HEAD_GUESS: usize = 4096;

/// 파일의 머리만 읽는다(앞부분만 받는다 — 본문은 받지 않는다). 머리가 길면 상한까지 한 번 더 받는다. 바깥 `Err`는 저장소
/// 오류, 안쪽 `Err`는 머리를 읽지 못함이다.
async fn read_head(
    backend: &dyn Backend,
    key: &str,
) -> Result<Result<StateFileHeader, StateFileError>, orbivisor_store::StoreError> {
    let bytes = backend.get_prefix(key, HEAD_GUESS).await?;
    match state_file::read_header(&bytes) {
        Err(StateFileError::BadHeader(_)) if bytes.len() == HEAD_GUESS => {
            let max = state_file::MAGIC.len() + 4 + state_file::MAX_HEADER;
            Ok(state_file::read_header(
                &backend.get_prefix(key, max).await?,
            ))
        }
        r => Ok(r),
    }
}

/// 저장소의 상태 백업 파일 이름(이름 차례 — 시각은 쓴 노드의 시계라 차례를 믿으려면 머리를 본다)
async fn list_names(backend: &dyn Backend, cluster_id: Uuid) -> Result<Vec<(String, u64)>, String> {
    let prefix = prefix(cluster_id);
    let mut out = Vec::new();
    let mut token = None;
    loop {
        let page = backend
            .list(&prefix, token)
            .await
            .map_err(|e| e.to_string())?;
        for o in page.objects {
            if let Some(name) = o.key.strip_prefix(&prefix)
                && valid_file_name(name)
            {
                out.push((name.to_string(), o.size));
            }
        }
        match page.next {
            Some(t) => token = Some(t),
            None => break,
        }
    }
    out.sort();
    Ok(out)
}

/// 저장소의 상태 백업 파일(새것 — 마지막 로그 위치가 큰 것부터). 파일마다 머리만 읽는다(키 없이).
async fn files_in(
    backend: &dyn Backend,
    cluster_id: Uuid,
) -> Result<Vec<StateBackupFile>, ApiError> {
    let names = list_names(backend, cluster_id)
        .await
        .map_err(|e| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "store_unavailable", e))?;
    let mut files = Vec::new();
    for (name, size) in names.into_iter().rev() {
        let head = read_head(backend, &format!("{}{name}", prefix(cluster_id)))
            .await
            .map_err(store_failed)?;
        // 머리를 읽지 못하는 파일은 목록에서 뺀다(지우지 않는다).
        let Ok(h) = head else {
            continue;
        };
        files.push(StateBackupFile {
            name,
            size,
            created_at: h.created_at,
            last_log_index: h.last_log_index,
            orbivisord_version: h.orbivisord_version,
        });
    }
    files.sort_by(|a, b| {
        (b.last_log_index, b.created_at, &b.name).cmp(&(a.last_log_index, a.created_at, &a.name))
    });
    Ok(files)
}

/// 저장소의 파일 하나(`name`은 [`valid_file_name`]을 거쳤다). 없으면 404.
async fn read_file(
    backend: &dyn Backend,
    cluster_id: Uuid,
    name: &str,
) -> Result<Vec<u8>, ApiError> {
    match backend.get(&format!("{}{name}", prefix(cluster_id))).await {
        Ok(b) => Ok(b),
        Err(orbivisor_store::StoreError::NotFound(_)) => Err(ApiError::not_found(format!(
            "state backup file {name:?} not found"
        ))),
        Err(e) => Err(store_failed(e)),
    }
}

/// 저장소의 상태 백업 파일(새것 — 마지막 로그 위치가 큰 것부터). 파일마다 머리만 읽는다(키 없이). 저장소가 다른 노드의 로컬
/// 백업 풀에 있으면 그 노드에 묻는다(닿지 않으면 503 `node_unreachable`, 옛 노드면 409 `cluster_upgrading`).
#[utoipa::path(get, path = "/cluster/state-backup/files", tag = "cluster",
    responses((status = 200, body = Vec<StateBackupFile>), (status = "4XX", body = crate::error::ErrorBody),
        (status = "5XX", body = crate::error::ErrorBody)))]
pub async fn list_state_backup_files(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<Vec<StateBackupFile>>, ApiError> {
    state.authorize(&principal, Action::Read, StateBackupSpec::KIND)?;
    match locate(&state)? {
        Located::Here(backend, cluster_id) => {
            Ok(Json(files_in(backend.as_ref(), cluster_id).await?))
        }
        Located::Owner { node, store } => {
            let (peers, addr) = owner_link(&state, node, &store)?;
            peers
                .state_backup_files(NodeId(node), &addr, PEER_TIMEOUT)
                .await
                .map(Json)
                .map_err(|f| from_fault(&state, node, &store, f))
        }
    }
}

/// 상태 백업 파일을 암호화된 그대로 내려받는다(감사에 남음). 이름은 `YYYYMMDDTHHMMSSZ.osb`만(400).
#[utoipa::path(get, path = "/cluster/state-backup/files/{name}", tag = "cluster",
    params(("name" = String, Path, description = "file name (YYYYMMDDTHHMMSSZ.osb)")),
    responses((status = 200, content_type = "application/octet-stream", description = "the encrypted file"),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn download_state_backup_file(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    state.authorize(&principal, Action::Read, StateBackupSpec::KIND)?;
    if !valid_file_name(&name) {
        return Err(ApiError::bad_request(format!(
            "{name:?} is not a state backup file name (YYYYMMDDTHHMMSSZ.osb)"
        )));
    }
    let located = locate(&state)?;
    match &located {
        Located::Owner { node, .. } => audit.detail(format!(
            "state-backup download {name} via {}",
            node_name(&state, *node).unwrap_or_else(|_| node.to_string())
        )),
        Located::Here(..) => audit.detail(format!("state-backup download {name}")),
    }
    let bytes = match located {
        Located::Here(backend, cluster_id) => {
            read_file(backend.as_ref(), cluster_id, &name).await?
        }
        Located::Owner { node, store } => {
            let (peers, addr) = owner_link(&state, node, &store)?;
            let req = StateBackupDownloadRequest { name: name.clone() };
            let (head, rx) = peers
                .state_backup_download(NodeId(node), &addr, req, PEER_TIMEOUT)
                .await
                .map_err(|f| from_fault(&state, node, &store, f))?;
            // 파일은 작다(클러스터 상태뿐) — 다 받은 뒤 보낸다(도중에 끊기면 잘린 파일 대신 503). 받는 양과 시간에
            // 상한을 둔다(멈춘 노드나 큰 값을 알리는 노드가 이 노드의 요청·메모리를 붙잡지 않게).
            match tokio::time::timeout(RELAY_DEADLINE, relay_bytes(head.size, rx)).await {
                Ok(Ok(bytes)) => bytes,
                Ok(Err(why)) => return Err(owner_unreachable(&state, node, &store, &why)),
                Err(_) => {
                    return Err(owner_unreachable(
                        &state,
                        node,
                        &store,
                        "the download did not finish in time",
                    ));
                }
            }
        }
    };
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

/// 노드 사이 RPC `StateBackupFiles`·`StateBackupDownload`의 처리(이 노드에서 여는 상태 백업 저장소). 저장소와 접두사는
/// 요청이 아니라 이 노드의 Raft 설정과 이 클러스터 id로 정한다 — 이 노드에서 열 수 없으면(다른 노드의 로컬 풀) 409
/// `store_not_on_node`이고 다시 넘기지 않는다.
pub struct StateBackupFiles {
    pub cluster: Arc<Cluster>,
    pub mount_root: PathBuf,
}

impl StateBackupFiles {
    fn open(&self) -> Result<(Arc<dyn Backend>, Uuid), ApiError> {
        let store = configured_store(&self.cluster)?;
        open_here(&self.cluster, &store, self.cluster.id().0, &self.mount_root)
    }
}

#[async_trait]
impl StateBackupSource for StateBackupFiles {
    async fn files(&self) -> StateBackupFilesReply {
        let (backend, cluster_id) = self.open().map_err(fault)?;
        files_in(backend.as_ref(), cluster_id).await.map_err(fault)
    }

    async fn download(
        &self,
        req: StateBackupDownloadRequest,
    ) -> Result<(DownloadHead, DownloadStream), FileRestoreFault> {
        // 디코드가 이미 보았지만 이 처리만 불려도 접두사 밖을 읽지 않게 다시 본다.
        if !valid_file_name(&req.name) {
            return Err(fault(ApiError::bad_request(format!(
                "{:?} is not a state backup file name",
                req.name
            ))));
        }
        let (backend, cluster_id) = self.open().map_err(fault)?;
        let bytes = read_file(backend.as_ref(), cluster_id, &req.name)
            .await
            .map_err(fault)?;
        let head = DownloadHead {
            name: req.name.clone(),
            content_type: "application/octet-stream".into(),
            size: Some(bytes.len() as u64),
            format: "osb".into(),
            describe: req.name,
        };
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        tokio::spawn(async move {
            for piece in bytes.chunks(CHUNK) {
                let data = bytes::Bytes::copy_from_slice(piece);
                if tx.send(Ok(DownloadPiece::Data(data))).await.is_err() {
                    return;
                }
            }
            let _ = tx.send(Ok(DownloadPiece::Done { entries: 1 })).await;
        });
        Ok((head, rx))
    }
}

// ---- Task ----

/// Task `state-backup`(저장소를 쓸 수 있는 노드에서): 장벽 뒤 상태를 떠서 봉인해 쓰고, 보관 개수를 넘는 오래된 파일을
/// 지운다. 실패하면 `status.last_error`에 까닭을 남기고 지우지 않는다. 지우기만 실패하면 경고다.
pub(crate) async fn run_task(
    cluster: &Arc<Cluster>,
    node: Uuid,
    mount_root: &FsPath,
) -> Result<Option<String>, String> {
    match write_backup(cluster, node, mount_root).await {
        Ok((name, secret_keys, warning)) => {
            let now = now();
            update_status(cluster, |s| {
                s.last_ok = Some(now);
                s.last_error = None;
                s.last_file = Some(name.clone());
                s.secret_keys = secret_keys.clone();
            })
            .await
            .map_err(|e| e.to_string())?;
            Ok(warning)
        }
        Err(e) => {
            if let Err(w) = update_status(cluster, |s| s.last_error = Some(e.clone())).await {
                tracing::warn!(error = %w, "cannot record the state backup failure");
            }
            Err(e)
        }
    }
}

async fn write_backup(
    cluster: &Arc<Cluster>,
    node: Uuid,
    mount_root: &FsPath,
) -> Result<(String, Vec<String>, Option<String>), String> {
    let sb = stored(cluster)
        .map_err(|e| e.to_string())?
        .ok_or("the state backup is not set up")?;
    let key = master_key(&sb.spec)?.ok_or("the state backup has no key")?;
    let store_name = sb
        .spec
        .store
        .clone()
        .ok_or("the state backup has no store")?;
    let store = stores::get(cluster, &store_name)?;
    let backend = stores::open_backend(cluster, &store, node, mount_root)?;
    let (cluster_id, cluster_name) = this_cluster(cluster)?;
    // 이 노드가 리더의 커밋까지 적용한 뒤 뜬다.
    cluster.read_barrier().await.map_err(|e| e.to_string())?;
    let c = cluster.clone();
    let (meta, plain) = tokio::task::spawn_blocking(move || c.export_state())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let plain = Zeroizing::new(plain);
    // 저장된 비밀(계획 172)을 푸는 키. 상태를 뜬 뒤에 모은다: 그새 교체됐어도 옛 키는 물러난 키로 남아 있다.
    let in_use = cluster.secret_keys_in_use().map_err(|e| e.to_string())?;
    let secret_keys: Vec<_> = in_use
        .iter()
        .map(|k| Zeroizing::new(*k.as_bytes()))
        .collect();
    let created_at = now();
    let header = StateFileHeader {
        format: state_file::FORMAT,
        cluster_id,
        cluster_name,
        created_at,
        last_log_index: meta.last_log_id.map_or(0, |l| l.index),
        last_log_term: meta.last_log_id.map_or(0, |l| l.leader_id.term),
        schema_version: orbivisor_cluster::store::SCHEMA_VERSION,
        orbivisord_version: BUILD.into(),
        sha256: String::new(),
        key_fingerprint: String::new(),
    };
    let bytes = if secret_keys.is_empty() {
        state_file::encode(&header, &plain, &key)
    } else {
        state_file::encode_with_keys(&header, &plain, &secret_keys, &key)
    };
    drop(plain);
    let name = free_name(backend.as_ref(), cluster_id, created_at)
        .await
        .map_err(|e| stores::store_error(&store.name, e))?;
    backend
        .put(&format!("{}{name}", prefix(cluster_id)), bytes)
        .await
        .map_err(|e| stores::store_error(&store.name, e))?;
    let warning = prune(backend.as_ref(), cluster_id, sb.spec.keep, &name)
        .await
        .err()
        .map(|e| format!("cannot remove old state backups: {e}"));
    Ok((name, in_use.iter().map(|k| k.id()).collect(), warning))
}

/// 시각의 파일 이름 중 저장소에 아직 없는 것(같은 초에 또 쓰면 `-1`, `-2` …를 붙인다 — 덮어쓰지 않게).
async fn free_name(
    backend: &dyn Backend,
    cluster_id: Uuid,
    at: u64,
) -> Result<String, orbivisor_store::StoreError> {
    let base = file_name(at);
    let stem = base.trim_end_matches(".osb");
    for n in 0..1000 {
        let name = if n == 0 {
            base.clone()
        } else {
            format!("{stem}-{n}.osb")
        };
        if backend
            .head(&format!("{}{name}", prefix(cluster_id)))
            .await?
            .is_none()
        {
            return Ok(name);
        }
    }
    Err(orbivisor_store::StoreError::Invalid(format!(
        "too many state backups named {base}"
    )))
}

/// 보관 개수를 넘는 오래된 파일을 지운다. 차례는 이름(쓴 노드의 시계)이 아니라 머리의 마지막 로그 위치다 — Task 노드의
/// 시계가 어긋나도 가장 새 백업을 지우지 않는다. 방금 쓴 `written`은 지우지 않고, 머리를 읽지 못하는 파일은 세지도 지우지도
/// 않는다. 넘지 않으면 머리를 읽지 않는다.
async fn prune(
    backend: &dyn Backend,
    cluster_id: Uuid,
    keep: u32,
    written: &str,
) -> Result<(), String> {
    let names = list_names(backend, cluster_id).await?;
    if names.len() <= keep as usize {
        return Ok(());
    }
    let mut files = Vec::new();
    for (name, _) in names {
        let head = read_head(backend, &format!("{}{name}", prefix(cluster_id)))
            .await
            .map_err(|e| e.to_string())?;
        if let Ok(h) = head {
            files.push(((name == written, h.last_log_index, h.created_at), name));
        }
    }
    files.sort();
    let over = files.len().saturating_sub(keep as usize);
    for (_, name) in &files[..over] {
        backend
            .delete(&format!("{}{name}", prefix(cluster_id)))
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ---- 일정 ----

/// 리더의 일정(백업 작업 스케줄러의 회차마다): 저장소와 키가 있으면 다음 실행을 적고, 지났으면 저장소를 쓸 수 있는 노드에
/// Task를 만든 뒤 다음 시각으로 옮긴다. 끝나지 않은 상태 백업 Task가 있으면 만들지 않는다. 돌릴 노드가 없으면 다음 회차에
/// 다시 본다.
pub async fn tick(state: &AppState, now: u64) {
    if let Err(e) = schedule(state, now).await {
        tracing::warn!(error = %e.message, "cannot schedule the state backup");
    }
}

async fn schedule(state: &AppState, now: u64) -> Result<(), ApiError> {
    let cluster = &state.cluster;
    if cluster.members().leader != Some(cluster.id()) {
        return Ok(());
    }
    if !missing_feature(cluster, STATE_BACKUP)?.is_empty() {
        return Ok(());
    }
    // 복구 보류(계획 143-3) 중에는 예약 상태 백업을 하지 않는다(되살린 옛 상태로 보관 파일을 밀어내지 않게).
    if crate::restore_hold::active(cluster) {
        return Ok(());
    }
    let Some(sb) = stored(cluster)? else {
        return Ok(());
    };
    let mut next = sb.status.next_run;
    if sb.spec.key.is_none() || sb.spec.store.is_none() {
        next = None;
    } else {
        match next {
            None => next = Some(next_run(&sb.spec.schedule, now)),
            Some(t) if t <= now => {
                let store = store_of(cluster, &sb.spec)?;
                let Some(node) =
                    stores::task_node(cluster, &store, None).map_err(ApiError::internal)?
                else {
                    return Ok(());
                };
                if running_task(cluster)?.is_none() {
                    let task = create_task(cluster, TaskOp::StateBackup, sb.id, node).await?;
                    tracing::info!(task = %task.id, "scheduled the state backup");
                }
                next = Some(next_run(&sb.spec.schedule, now));
            }
            Some(_) => {}
        }
    }
    if next != sb.status.next_run {
        update_status(cluster, |s| s.next_run = next).await?;
    }
    Ok(())
}

/// 업그레이드 사전 점검(계획 143-1): 최근 `within`초 안에 성공한 상태 백업이 없다.
pub(crate) fn no_recent_backup(
    cluster: &Cluster,
    now: u64,
    within: u64,
) -> Result<bool, ClusterError> {
    Ok(stored(cluster)?
        .and_then(|s| s.status.last_ok)
        .is_none_or(|t| t + within <= now))
}

#[cfg(test)]
mod relay_tests {
    use super::*;

    async fn relay(size: Option<u64>, pieces: Vec<DownloadPiece>) -> Result<Vec<u8>, String> {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        for p in pieces {
            tx.send(Ok(p)).await.unwrap();
        }
        drop(tx);
        relay_bytes(size, rx).await
    }

    fn data(b: &'static [u8]) -> DownloadPiece {
        DownloadPiece::Data(b.into())
    }

    #[tokio::test]
    async fn the_relay_keeps_to_the_announced_size() {
        let done = DownloadPiece::Done { entries: 1 };
        assert_eq!(
            relay(Some(4), vec![data(b"ab"), data(b"cd"), done.clone()]).await,
            Ok(b"abcd".to_vec())
        );
        assert!(
            relay(Some(3), vec![data(b"ab"), data(b"cd"), done.clone()])
                .await
                .is_err()
        );
        assert!(
            relay(Some(5), vec![data(b"ab"), data(b"cd"), done.clone()])
                .await
                .is_err()
        );
        assert!(
            relay(Some(MAX_RELAY + 1), vec![done.clone()])
                .await
                .is_err()
        );
        assert!(relay(Some(4), vec![data(b"ab")]).await.is_err());
    }
}
