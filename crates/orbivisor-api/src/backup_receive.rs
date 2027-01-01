//! 다른 클러스터가 보내는 백업 사본 받기(엔터프라이즈 설계 §6.1). 받기가 `receiving` 백업과 그
//! 디렉터리를 만들고, 파일마다 `PUT`으로 받아 SHA-256을 돌려주고, 완료가 매니페스트를 써서 `ready`로
//! 바꾼다. 파일은 API를 받은 노드가 직접 쓰므로 백업 풀은 이 노드에서 쓸 수 있어야 한다. 모두 백업
//! 쓰기 권한이다.

use std::collections::HashSet;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use futures_util::StreamExt;
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_driver::check_pool_root;
use orbivisor_types::backup::{
    Backup, BackupDisk, BackupManifest, BackupOrigin, BackupPhase, BackupSpec, BackupStatus,
    MANIFEST_VERSION, MANIFEST_VERSION_INCREMENTAL, TPM_STATE_FILE, backup_dir,
    default_backup_name,
};
use orbivisor_types::node::{
    FAST_HA, GUEST_AGENT, GUEST_WATCH_APP, HA_PLACEMENT, HOTPLUG, INSTALL_MEDIA, PLACEMENT,
    TEMPLATES, VTPM,
};
use orbivisor_types::resource::{Resource, validate_name};
use orbivisor_types::storage::{StoragePool, is_shared};
use orbivisor_types::vm::{VmHa, VmSpec};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::Principal;
use crate::backups::{backup_tasks, check_not_deleting, find_pool, node_name, now};
use crate::cluster::{missing_feature, require_current, require_feature};
use crate::error::{ApiError, Json};
use crate::resources::{check_name, lookup};
use crate::state::AppState;
use crate::tasks::backup::{VARS_FILE, sync_path, write_manifest};
use crate::volumes::{check_pool_on, content_length};

/// 받는 동안 이만큼 쓸 때마다 디스크에 내려 써서 끝의 내려 쓰기가 짧게 한다.
const SYNC_EVERY: u64 = 128 << 20;
/// `vars.fd`의 최대 크기. 디스크 파일과 달리 매니페스트에 크기가 없다.
const MAX_VARS_BYTES: u64 = 64 << 20;
/// TPM 상태 파일(`tpm2-00.permall`, 계획 59)의 최대 크기. 노드 사이 RPC의 상한과 같다.
const MAX_TPM_BYTES: u64 = orbivisor_peer::firmware::MAX_TPM_BYTES;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReceiveRequest {
    /// 받는 쪽 백업 이름. 없으면 `{VM 이름}-{만든 시각}`이고, 겹치면 뒤에 `-2`, `-3`…을 붙인다.
    pub name: Option<String>,
    /// 받을 백업 풀. 이 노드에서 쓸 수 있어야 한다. `store`와 둘 중 하나다.
    #[serde(default)]
    pub pool: String,
    /// 받을 백업 저장소(계획 68 §12.4 — 저장소 백업의 사본). 이 노드에서 쓸 수 있어야 한다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub store: Option<String>,
    /// 원본 백업의 매니페스트: 풀이면 `manifest.json`(버전 1·2), 저장소면 `index.json`(버전 3)
    #[schema(value_type = Object)]
    pub manifest: serde_json::Value,
    pub origin: BackupOrigin,
    /// 증분 백업이면 받는 쪽(이 클러스터)에 있는 부모 사본의 id. 전체 백업이면 뺀다.
    #[serde(default)]
    pub parent: Option<Uuid>,
    /// 저장소 사본의 VM 칸(매니페스트 v3에는 없고 암호화된 `config` 블롭에 있다). 저장소면 있어야 한다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub config: Option<StoreCopyConfig>,
}

/// 저장소 사본의 VM 칸(`config` 블롭과 같은 내용)
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StoreCopyConfig {
    pub vm_name: String,
    pub vm_spec: VmSpec,
    #[serde(default)]
    pub uefi_vars: bool,
    #[serde(default)]
    pub tpm_state: bool,
}

/// 받기 시작한 백업
#[derive(Debug, Serialize, ToSchema)]
pub struct ReceivingBackup {
    pub id: Uuid,
    pub name: String,
}

/// 받은 파일
#[derive(Debug, Serialize, ToSchema)]
pub struct ReceivedFile {
    /// 받은 내용의 SHA-256(16진수 소문자)
    pub sha256: String,
    pub size: u64,
}

/// 매니페스트 검사: 이 노드가 읽는 버전, 부모 사본(`parent`)이 없으면 버전 1에 `parent`가 없고 있으면
/// 버전 2에 `parent`가 있음, 디스크 수가 VM 스펙과 같고 디스크 `i`가 `disk{i}` 이름과 `disk{i}.qcow2`
/// 파일, VM 이름과 스펙이 올바름. 아니면 400.
fn check_manifest(m: &BackupManifest, parent: Option<Uuid>) -> Result<(), ApiError> {
    if ![MANIFEST_VERSION, MANIFEST_VERSION_INCREMENTAL].contains(&m.version) {
        return Err(ApiError::bad_request(format!(
            "backup manifest version {} is not supported (this node reads versions {MANIFEST_VERSION} and {MANIFEST_VERSION_INCREMENTAL})",
            m.version
        )));
    }
    if parent.is_some() {
        if m.version != MANIFEST_VERSION_INCREMENTAL || m.parent.is_none() {
            return Err(ApiError::bad_request(format!(
                "an incremental backup (sent with a parent copy) needs manifest version {MANIFEST_VERSION_INCREMENTAL} with a parent"
            )));
        }
    } else if m.version != MANIFEST_VERSION || m.parent.is_some() {
        return Err(ApiError::bad_request(format!(
            "a full backup (sent without a parent copy) needs manifest version {MANIFEST_VERSION} without a parent"
        )));
    }
    validate_name(&m.vm_name)
        .map_err(|e| ApiError::bad_request(format!("invalid VM name in manifest: {e}")))?;
    m.vm_spec
        .validate()
        .map_err(|e| ApiError::bad_request(format!("invalid VM spec in manifest: {e}")))?;
    if m.disks.len() != m.vm_spec.disks.len() {
        return Err(ApiError::bad_request(
            "manifest lists a different number of disks than its VM spec",
        ));
    }
    for (i, disk) in m.disks.iter().enumerate() {
        if disk.name != format!("disk{i}") || disk.file != format!("disk{i}.qcow2") {
            return Err(ApiError::bad_request(format!(
                "disk {i} of the manifest must be disk{i} in file disk{i}.qcow2"
            )));
        }
    }
    Ok(())
}

/// `base`가 쓰이지 않았으면 그것, 아니면 `{base}-2`, `{base}-3`… 가운데 처음 빈 이름. 이름 길이(63자)를
/// 넘지 않게 `base`를 줄인다(끝의 `-`는 뺀다). `base`는 올바른 이름이다.
fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2u32..)
        .map(|n| {
            let suffix = format!("-{n}");
            let prefix = base[..base.len().min(63 - suffix.len())].trim_end_matches('-');
            format!("{prefix}{suffix}")
        })
        .find(|name| !taken(name))
        .expect("some suffix is free")
}

/// 이 노드에서 백업 풀 `pool`의 루트. 풀을 쓸 수 없으면 409 `pool_not_on_node`·`pool_unavailable`.
fn pool_root(state: &AppState, pool: &StoragePool) -> Result<PathBuf, ApiError> {
    check_pool_on(state, pool, state.node, || {
        format!(
            "storage pool {:?} is not available on node {:?} that received the request; register \
             this cluster as a remote with the URL of a node holding the pool, or use a shared \
             (NFS) backup pool",
            pool.name,
            node_name(state, state.node).unwrap_or_else(|_| state.node.to_string())
        )
    })?;
    check_pool_root(pool, &state.mount_root).map_err(|e| {
        ApiError::conflict(
            "pool_unavailable",
            format!("storage pool {:?}: {e}", pool.name),
        )
    })
}

/// 증분 백업의 부모 사본 `parent` 확인: 같은 풀에 `ready`이고, 같은 CA 지문의 원본에서 왔고 그 원본이
/// 매니페스트의 `parent`이고, 공유가 아닌 풀이면 파일이 이 노드에 있고, 지우는 중이 아니어야 한다. 아니면
/// 409 `replica_parent_missing`(`details.parent`가 그 id).
fn check_parent_copy(
    state: &AppState,
    backups: &[Backup],
    pool: &StoragePool,
    parent: Uuid,
    origin: &BackupOrigin,
    manifest_parent: Option<Uuid>,
) -> Result<(), ApiError> {
    let copy = backups.iter().find(|b| b.id == parent);
    let matches = match copy {
        Some(p) => {
            p.spec.pool == pool.name
                && p.status.phase == BackupPhase::Ready
                && p.spec.origin.as_ref().is_some_and(|o| {
                    o.ca_fingerprint == origin.ca_fingerprint && Some(o.backup) == manifest_parent
                })
                && (is_shared(pool) || p.status.node == Some(state.node))
                && !backup_tasks(state, p.id)?.contains(&"being deleted")
        }
        None => false,
    };
    if matches {
        return Ok(());
    }
    Err(parent_missing(parent))
}

/// 409 `replica_parent_missing`: 증분 백업의 부모 사본 `parent`가 없거나 맞지 않는다(`details.parent`).
fn parent_missing(parent: Uuid) -> ApiError {
    let mut e = ApiError::conflict(
        "replica_parent_missing",
        format!(
            "the parent copy {parent} of this incremental backup is missing or does not match; send the parent first"
        ),
    );
    e.details = Some(serde_json::json!({ "parent": parent }));
    e
}

/// 풀에 매니페스트의 디스크 파일을 받을 자리가 없으면 507 `insufficient_storage`
fn check_space(root: &FsPath, manifest: &BackupManifest) -> Result<(), ApiError> {
    let need = manifest
        .disks
        .iter()
        .fold(0u64, |sum, d| sum.saturating_add(d.stored_bytes));
    let available = fs4::available_space(root).map_err(ApiError::internal)?;
    if need > available {
        return Err(ApiError::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "insufficient_storage",
            format!("the backup pool has {available} bytes free; the backup needs {need} bytes"),
        ));
    }
    Ok(())
}

/// 받은 VM 스펙에서 CD-ROM 드라이브·cloud-init을 버린다(옛 노드가 풀지 못함). 디스크에 부팅 순서가 없으면 첫 디스크를
/// 부팅 장치로 둔다(CD가 있을 때 디스크가 받던 순서). 보내는 쪽의 사본 확인도 같은 규칙으로 견준다.
pub(crate) fn drop_install_media(spec: &mut VmSpec) {
    spec.cdroms.clear();
    spec.cloud_init = None;
    if spec.disks.iter().all(|d| d.boot_order.is_none())
        && let Some(first) = spec.disks.first_mut()
    {
        first.boot_order = Some(1);
    }
}

/// 받은 VM 스펙에서 템플릿 표시(계획 58)를 버린다(옛 노드가 풀지 못함). 복원하면 보통 VM이다. 보내는 쪽의 사본 확인도 같은
/// 규칙으로 견준다.
pub(crate) fn drop_templates(spec: &mut VmSpec) {
    spec.template = false;
}

/// 받은 VM 스펙을 이 클러스터의 노드가 풀 수 있게 고친다(옛 노드가 모르는 칸은 버리고, 버리면 안 되는 TPM 상태·Secure
/// Boot·게스트 에이전트는 모든 노드가 알 때만 받는다 — 409 `cluster_upgrading`). 폴더·복제 대상·공유 폴더는 늘 버린다(보낸 클러스터의 것이다).
pub(crate) fn adapt_spec(
    state: &AppState,
    spec: &mut VmSpec,
    tpm_state: bool,
    backup: Uuid,
) -> Result<(), ApiError> {
    // 노드 커널은 이 클러스터가 만든 파일 시스템만 마운트한다(계획 175). 받은 디스크는 보낸 쪽이 무엇이든 담을 수 있다.
    crate::containers::require_containers(&state.cluster, spec)?;
    if spec.shares_kernel() {
        return Err(ApiError::conflict(
            "container_unsupported",
            "backups of containers cannot be received from another cluster; nodes mount only file systems made in their own cluster",
        ));
    }
    // 계획 50 노드는 우선순위·게스트 감시를 풀지 못한다: 그 둘은 기본값으로 둔다.
    if let Some(ha) = spec.ha.as_mut()
        && ha.uses_fast_ha()
        && !missing_feature(&state.cluster, FAST_HA)?.is_empty()
    {
        ha.priority = VmHa::default().priority;
        ha.guest_watch = None;
    }
    // 옛 노드는 게스트 감시의 모드를 풀지 못한다: 에이전트의 답만 본다(계획 158).
    if let Some(ha) = spec.ha.as_mut()
        && ha.watches_app()
        && !missing_feature(&state.cluster, GUEST_WATCH_APP)?.is_empty()
        && let Some(watch) = ha.guest_watch.as_mut()
    {
        watch.mode = Default::default();
    }
    // 옛 노드는 기본이 아닌 HA 정책 객체를 풀지 못한다: HA는 켠 채 정책 세부(그룹·횟수·상태)는 버린다.
    if spec.ha.as_ref().is_some_and(|ha| *ha != VmHa::default())
        && !missing_feature(&state.cluster, HA_PLACEMENT)?.is_empty()
    {
        spec.ha = Some(VmHa::default());
    }
    // 신뢰된 노드 요구(계획 205)는 조용히 버리지 않는다.
    if spec.placement.as_ref().is_some_and(|p| p.trusted_host) {
        require_feature(&state.cluster, orbivisor_types::node::TRUST_PLACEMENT)?;
    }
    // 옛 노드는 예약 스냅샷의 시각을 풀지 못한다: 시각만 버린다(주기대로 만든다).
    if let Some(schedule) = spec.snapshot_schedule.as_mut()
        && schedule.time.is_some()
        && !missing_feature(&state.cluster, orbivisor_types::node::SNAPSHOT_TIME)?.is_empty()
    {
        schedule.time = None;
    }
    // 옛 노드는 VM 최적 배치 옵션을 풀지 못한다: 버린다(균형 조정기가 옮길 수 있다).
    if spec.placement.is_some() && !missing_feature(&state.cluster, PLACEMENT)?.is_empty() {
        spec.placement = None;
    }
    // 옛 노드는 핫플러그 상한을 풀지 못한다: 버린다(지금 크기 그대로 핫플러그만 꺼진다).
    if (spec.cpu.max_vcpus.is_some() || spec.max_memory_mib.is_some())
        && !missing_feature(&state.cluster, HOTPLUG)?.is_empty()
    {
        spec.cpu.max_vcpus = None;
        spec.max_memory_mib = None;
    }
    // 옛 노드는 CD-ROM 드라이브·cloud-init이 든 VM 스펙을 풀지 못한다: 버리고, 디스크에 부팅 순서가 없으면 첫 디스크를
    // 부팅 장치로 둔다(CD가 있을 때 디스크가 받던 순서).
    if (!spec.cdroms.is_empty() || spec.cloud_init.is_some())
        && !missing_feature(&state.cluster, INSTALL_MEDIA)?.is_empty()
    {
        tracing::warn!(
            backup = %backup,
            "a node does not know install media; dropping the CD-ROM drives and cloud-init of the received backup"
        );
        drop_install_media(spec);
    }
    // 옛 노드는 템플릿 표시가 든 VM 스펙을 풀지 못한다: 버린다(복원하면 보통 VM).
    if spec.template && !missing_feature(&state.cluster, TEMPLATES)?.is_empty() {
        tracing::warn!(
            backup = %backup,
            "a node does not know templates; the received backup restores as a plain VM"
        );
        drop_templates(spec);
    }
    // 보낸 클러스터의 폴더 id는 여기서 뜻이 없고 옛 노드는 그 칸을 풀지 못한다: 버린다(복원은 루트나 요청한 폴더, 리뷰 1).
    spec.folder = None;
    // TPM 상태·Secure Boot·게스트 에이전트(계획 59)는 버리지 않는다: TPM 상태를 버리면 봉인한 비밀을 잃는다. 옛 노드는
    // 그 VM 스펙을 풀지 못하므로 모든 노드가 그 기능을 알 때만 받는다(409 `cluster_upgrading`).
    if tpm_state || spec.tpm || spec.secure_boot {
        require_feature(&state.cluster, VTPM)?;
    }
    if spec.guest_agent.is_some() {
        require_feature(&state.cluster, GUEST_AGENT)?;
    }
    // 자동 설치·에이전트 종류(계획 96)는 옛 노드가 풀지 못한다.
    if spec.guest_agent.is_some_and(|g| g.uses_guest_tools()) {
        require_feature(&state.cluster, orbivisor_types::node::GUEST_TOOLS)?;
    }
    // 복제 대상은 원본 클러스터의 노드다: 늘 버린다.
    spec.replication.clear();
    spec.shares.clear();
    spec.ft = None;
    Ok(())
}

/// 다른 클러스터의 백업 사본을 받기 시작한다(201): 매니페스트의 VM·스펙·디스크로 `receiving` 백업을
/// 만들고 백업 풀에 그 디렉터리를 만든다. 풀이 없거나 백업 풀이 아니거나 매니페스트가 올바르지 않으면
/// 400, 풀을 이 노드에서 쓸 수 없으면 409 `pool_not_on_node`·`pool_unavailable`, 같은 원본(CA 지문과
/// 원본 id)의 사본이 같은 풀에 있으면 409 `replica_exists`(`details.backup`이 그 id), 풀에 디스크 파일을
/// 받을 자리가 없으면 507 `insufficient_storage`, 옛 노드가 있으면 409 `cluster_upgrading`. 증분 백업은
/// `parent`로 이 클러스터의 부모 사본을 함께 보낸다: 맞는 부모 사본이 없으면 409
/// `replica_parent_missing`, 증분 받기(`incremental-replication`)를 모르는 노드가 있으면 409
/// `cluster_upgrading`.
#[utoipa::path(post, path = "/backups/receive", tag = "backups",
    request_body = ReceiveRequest,
    responses((status = 201, body = ReceivingBackup), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn receive_backup(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<ReceiveRequest>,
) -> Result<(StatusCode, Json<ReceivingBackup>), ApiError> {
    // 다른 클러스터의 사본은 루트에 둔다(폴더 id는 이 클러스터의 것이 아니다).
    state
        .authz
        .require_root(&principal, orbivisor_types::authz::Privilege::BackupCreate)?;
    if let Some(name) = &req.name {
        check_name(name)?;
    }
    // 옛 노드는 받는 중인 백업과 출처를 모른다.
    require_current(&state.cluster)?;
    // 계획 40 노드는 증분 백업을 알아도 `parent`가 있는 받기 요청을 모른다.
    if req.parent.is_some() {
        require_feature(&state.cluster, "incremental-replication")?;
    }
    if let Some(store) = req.store.clone() {
        return receive_store(&state, req, &store).await;
    }
    let pool = find_pool(&state, &req.pool)?;
    if !pool.spec.backups {
        return Err(ApiError::bad_request(format!(
            "storage pool {:?} does not store backups; turn on its backups setting",
            pool.name
        )));
    }
    let root = pool_root(&state, &pool)?;
    let mut manifest: BackupManifest = serde_json::from_value(req.manifest)
        .map_err(|e| ApiError::bad_request(format!("invalid backup manifest: {e}")))?;
    check_manifest(&manifest, req.parent)?;
    adapt_spec(
        &state,
        &mut manifest.vm_spec,
        manifest.tpm_state,
        manifest.backup,
    )?;
    let (_, backups) = state.cluster.list::<BackupSpec>()?;
    if let Some(copy) = backups.iter().find(|b| {
        // 같은 원본이라도 다른 풀에 받은 것은 다른 사본이다.
        b.spec.pool == pool.name
            && b.spec.origin.as_ref().is_some_and(|o| {
                o.ca_fingerprint == req.origin.ca_fingerprint && o.backup == req.origin.backup
            })
    }) {
        let mut e = ApiError::conflict(
            "replica_exists",
            format!(
                "backup {:?} is already a copy of backup {} of cluster {:?}",
                copy.name, req.origin.backup, req.origin.cluster
            ),
        );
        e.details = Some(serde_json::json!({ "backup": copy.id }));
        return Err(e);
    }
    if let Some(parent) = req.parent {
        check_parent_copy(
            &state,
            &backups,
            &pool,
            parent,
            &req.origin,
            manifest.parent,
        )?;
    }
    check_space(&root, &manifest)?;
    let taken: HashSet<&str> = backups.iter().map(|b| b.name.as_str()).collect();
    let base = req
        .name
        .unwrap_or_else(|| default_backup_name(&manifest.vm_name, manifest.created_at));
    let name = free_name(&base, |n| taken.contains(n));

    let mut backup: Backup = Resource::new(
        name,
        BackupSpec {
            vm: manifest.vm,
            vm_name: manifest.vm_name,
            pool: pool.name.clone(),
            vm_spec: manifest.vm_spec,
            job: None,
            origin: Some(req.origin),
            incremental: false,
            max_chain: None,
            source: None,
            store: None,
        },
    );
    backup.status = BackupStatus {
        phase: BackupPhase::Receiving,
        created_at: Some(manifest.created_at),
        // 해시는 이 클러스터가 받은 파일의 것이다.
        disks: manifest
            .disks
            .into_iter()
            .map(|d| BackupDisk { sha256: None, ..d })
            .collect(),
        uefi_vars: manifest.uefi_vars,
        error: None,
        // 공유가 아닌 풀의 파일은 이 노드에만 있다.
        node: (!is_shared(&pool)).then_some(state.node),
        replicas: Vec::new(),
        received_at: None,
        parent: req.parent,
        full_reason: None,
        tpm_state: manifest.tpm_state,
        base: None,
        store_stats: None,
        verify: None,
        lock_reason: None,
        locked_until: None,
        suspicion: None,
        boot_check: None,
        consistency: None,
    };
    // 그사이 같은 이름이 생겼으면 저장소가 거부한다(409 name_taken).
    state.cluster.create(&backup).await?;
    let dir = backup_dir(&root, backup.id);
    if let Err(e) = create_dir(&root, &dir).await {
        if let Err(d) = state.cluster.delete::<BackupSpec>(backup.id, None).await {
            tracing::warn!(backup = %backup.id, error = %d, "cannot remove backup without a directory");
        }
        return Err(ApiError::internal(format!(
            "cannot create backup directory: {e}"
        )));
    }
    Ok((
        StatusCode::CREATED,
        Json(ReceivingBackup {
            id: backup.id,
            name: backup.name,
        }),
    ))
}

/// 백업 디렉터리를 만들고, 새 이름이 남게 `backups`와 풀 루트도 내려 쓴다.
async fn create_dir(root: &FsPath, dir: &FsPath) -> std::io::Result<()> {
    tokio::fs::create_dir_all(dir).await?;
    for parent in [root.join("backups"), root.to_path_buf()] {
        sync_path(&parent).await?;
    }
    Ok(())
}

/// 받는 중인 백업의 디렉터리. 받는 중이 아니면 409 `backup_not_receiving`, 파일이 다른 노드에 있으면
/// 409 `backup_on_other_node`, 풀을 이 노드에서 쓸 수 없으면 409.
fn receiving_dir(state: &AppState, backup: &Backup) -> Result<PathBuf, ApiError> {
    if backup.status.phase != BackupPhase::Receiving {
        return Err(ApiError::conflict(
            "backup_not_receiving",
            format!("backup {:?} is not receiving files", backup.name),
        ));
    }
    if let Some(node) = backup.status.node.filter(|n| *n != state.node) {
        return Err(ApiError::conflict(
            "backup_on_other_node",
            format!(
                "backup {:?} is received by node {:?}; send its files there",
                backup.name,
                node_name(state, node)?
            ),
        ));
    }
    let pool = find_pool(state, &backup.spec.pool)?;
    Ok(backup_dir(&pool_root(state, &pool)?, backup.id))
}

/// 백업이 받는 파일 이름과 크기(UEFI 변수·TPM 상태는 크기를 모른다)
fn expected_files(backup: &Backup) -> Vec<(&str, Option<u64>)> {
    let mut files: Vec<(&str, Option<u64>)> = backup
        .status
        .disks
        .iter()
        .map(|d| (d.file.as_str(), Some(d.stored_bytes)))
        .collect();
    if backup.status.uefi_vars {
        files.push((VARS_FILE, None));
    }
    if backup.status.tpm_state {
        files.push((TPM_STATE_FILE, None));
    }
    files
}

/// 본문을 `part`에 `length`바이트까지 받으며 SHA-256을 계산하고 디스크에 내려 쓴다(긴 파일은
/// [`SYNC_EVERY`]마다). 그보다 길거나 짧으면 400, 조각이 `idle` 넘게 오지 않으면 400(멈춘 업로드).
async fn receive_file(
    part: &FsPath,
    body: Body,
    length: u64,
    idle: std::time::Duration,
) -> Result<String, ApiError> {
    let mut file = match tokio::fs::File::create(part).await {
        Ok(f) => f,
        // 디렉터리가 없다: 그사이 지웠다.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ApiError::conflict(
                "backup_not_receiving",
                "the backup directory is gone; the backup was deleted",
            ));
        }
        Err(e) => return Err(ApiError::internal(e)),
    };
    let mut hash = Sha256::new();
    let mut received = 0u64;
    let mut synced = 0u64;
    let mut stream = body.into_data_stream();
    while let Some(chunk) = tokio::time::timeout(idle, stream.next())
        .await
        .map_err(|_| ApiError::bad_request("the upload stalled"))?
    {
        let chunk = chunk.map_err(|e| ApiError::bad_request(format!("upload failed: {e}")))?;
        received += chunk.len() as u64;
        if received > length {
            return Err(ApiError::bad_request(
                "upload is longer than Content-Length",
            ));
        }
        hash.update(&chunk);
        file.write_all(&chunk).await.map_err(ApiError::internal)?;
        if received - synced >= SYNC_EVERY {
            file.sync_data().await.map_err(ApiError::internal)?;
            synced = received;
        }
    }
    if received != length {
        return Err(ApiError::bad_request("upload ended early"));
    }
    file.sync_all().await.map_err(ApiError::internal)?;
    Ok(hex::encode(hash.finalize()))
}

/// 업로드 본문의 문서용 스키마: 바이너리 파일
#[derive(ToSchema)]
#[schema(value_type = String, format = Binary)]
pub struct BackupFile(#[allow(dead_code)] Vec<u8>);

/// 받는 중인 백업의 파일 하나를 받는다(200): `{file}.part`에 쓰고 디스크에 내려 쓴 뒤 이름을 바꾸고,
/// 받은 내용의 SHA-256과 크기를 돌려주며, 디스크 파일의 해시와 받은 시각(`received_at`)을 백업 상태에
/// 적는다. 같은 파일을 다시 보내면 덮는다. `file`은 매니페스트의 디스크 파일이나(UEFI 변수가 있으면)
/// `vars.fd`, (TPM 상태가 있으면) `tpm2-00.permall`이어야 하고, `Content-Length`는 디스크 파일이면 매니페스트의
/// 크기, `vars.fd`면 64 MiB, `tpm2-00.permall`이면 4 MiB까지다(400). 본문 조각이 60초 넘게 오지 않으면 받은 것을 버리고 400(멈춘 업로드). `Content-Length`가 없으면
/// 411, 받는 중이 아니면 409 `backup_not_receiving`, 파일이 다른 노드에 있으면 409 `backup_on_other_node`,
/// 같은 파일을 받고 있으면 409 `backup_busy`.
#[utoipa::path(put, path = "/backups/{key}/files/{file}", tag = "backups",
    params(
        ("key" = String, Path, description = "id or name"),
        ("file" = String, Path, description = "disk file of the manifest, vars.fd or tpm2-00.permall"),
    ),
    request_body(content = BackupFile, content_type = "application/octet-stream"),
    responses((status = 200, body = ReceivedFile), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn put_backup_file(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path((key, file)): Path<(String, String)>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<ReceivedFile>, ApiError> {
    // 다른 클러스터의 사본은 루트에 둔다(폴더 id는 이 클러스터의 것이 아니다).
    state
        .authz
        .require_root(&principal, orbivisor_types::authz::Privilege::BackupCreate)?;
    let length = content_length(&headers)?;
    let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
    if backup.spec.store.is_some() {
        return put_store_file(&state, &backup, &file, length, body).await;
    }
    let dir = receiving_dir(&state, &backup)?;
    // 이름은 정해진 몇 개뿐이므로 경로 문자를 따로 볼 필요가 없다.
    let Some((_, size)) = expected_files(&backup)
        .into_iter()
        .find(|(f, _)| *f == file)
    else {
        return Err(ApiError::bad_request(format!(
            "backup {:?} has no file {file:?}",
            backup.name
        )));
    };
    match size {
        Some(size) if length != size => {
            return Err(ApiError::bad_request(format!(
                "{file} of backup {:?} is {size} bytes, not {length}",
                backup.name
            )));
        }
        None if file == TPM_STATE_FILE && length > MAX_TPM_BYTES => {
            return Err(ApiError::bad_request(format!(
                "{file} must not be larger than {MAX_TPM_BYTES} bytes"
            )));
        }
        None if length > MAX_VARS_BYTES => {
            return Err(ApiError::bad_request(format!(
                "{file} must not be larger than {MAX_VARS_BYTES} bytes"
            )));
        }
        _ => {}
    }
    let _receiving = ReceivingFile::take(&state, &backup, &file)?;
    let part = dir.join(format!("{file}.part"));
    let sha256 = match receive_file(&part, body, length, state.receive_idle_timeout).await {
        Ok(hash) => hash,
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e);
        }
    };
    tokio::fs::rename(&part, dir.join(&file))
        .await
        .map_err(ApiError::internal)?;
    sync_path(&dir).await.map_err(ApiError::internal)?;
    record_file(&state, backup.id, &file, &sha256).await?;
    Ok(Json(ReceivedFile {
        sha256,
        size: length,
    }))
}

/// 이 노드가 받고 있는 (백업, 파일)의 표시. 놓으면 지운다.
struct ReceivingFile<'a> {
    state: &'a AppState,
    key: (Uuid, String),
}

impl<'a> ReceivingFile<'a> {
    /// 같은 파일을 받고 있으면 409 `backup_busy`
    fn take(state: &'a AppState, backup: &Backup, file: &str) -> Result<Self, ApiError> {
        let key = (backup.id, file.to_string());
        if !state
            .receiving_files
            .lock()
            .expect("receiving lock")
            .insert(key.clone())
        {
            return Err(ApiError::conflict(
                "backup_busy",
                format!(
                    "{file} of backup {:?} is being received; try again when that upload has finished",
                    backup.name
                ),
            ));
        }
        Ok(Self { state, key })
    }
}

impl Drop for ReceivingFile<'_> {
    fn drop(&mut self) {
        self.state
            .receiving_files
            .lock()
            .expect("receiving lock")
            .remove(&self.key);
    }
}

/// 받은 파일의 해시(디스크 파일이면)와 받은 시각을 백업 상태에 적는다. 다른 요청이 그사이 쓴 상태를
/// 덮지 않게 읽은 revision에서만 쓰고, 어긋나면 다시 한다. 받는 중이 아니게 됐으면 적지 않는다.
async fn record_file(state: &AppState, id: Uuid, file: &str, sha256: &str) -> Result<(), ApiError> {
    loop {
        let Some(backup) = state.cluster.get::<BackupSpec>(id)? else {
            return Ok(());
        };
        if backup.status.phase != BackupPhase::Receiving {
            return Ok(());
        }
        let mut status = backup.status.clone();
        for disk in status.disks.iter_mut().filter(|d| d.file == file) {
            disk.sha256 = Some(sha256.to_string());
        }
        status.received_at = Some(now());
        match state
            .cluster
            .update_status_checked::<BackupSpec>(id, backup.revision, &status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// `path`가 일반 파일이면 그 크기
async fn file_size(path: &FsPath) -> Option<u64> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(m) if m.file_type().is_file() => Some(m.len()),
        _ => None,
    }
}

/// 받기를 끝낸다(200, 백업): 모든 파일이 있고 디스크 파일 크기가 매니페스트와 같으면 매니페스트를
/// (`backup`은 이 클러스터의 백업 id로, 증분이면 버전 2에 `parent`는 부모 사본 id로) 쓰고 `ready`로
/// 바꾼다. 빠지거나 크기가 다른 파일이 있으면 409 `backup_incomplete`(`details.files`가 그 파일들), 받는
/// 중이 아니면 409 `backup_not_receiving`, 지우는 Task가 걸려 있으면 409 `backup_busy`, 증분 사본의 부모
/// 사본이 없어졌거나 `ready`가 아니거나 지우는 중이면 409 `replica_parent_missing`.
#[utoipa::path(post, path = "/backups/{key}/actions/complete", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses(
        (status = 200, body = Resource<BackupSpec, BackupStatus>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn complete_backup(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<Backup>, ApiError> {
    // 다른 클러스터의 사본은 루트에 둔다(폴더 id는 이 클러스터의 것이 아니다).
    state
        .authz
        .require_root(&principal, orbivisor_types::authz::Privilege::BackupCreate)?;
    let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
    if backup.spec.store.is_some() {
        complete_store(&state, &backup).await?;
        let mut backup = lookup::<BackupSpec>(&state.cluster, &backup.id.to_string())?;
        crate::backups::mask_backup(&state, &principal, &mut backup);
        return Ok(Json(backup));
    }
    let dir = receiving_dir(&state, &backup)?;
    check_not_deleting(&state, &backup)?;
    let mut missing = vec![];
    for (file, size) in expected_files(&backup) {
        let found = file_size(&dir.join(file)).await;
        if found.is_none() || size.is_some_and(|s| found != Some(s)) {
            missing.push(file.to_string());
        }
    }
    if !missing.is_empty() {
        let mut e = ApiError::conflict(
            "backup_incomplete",
            format!(
                "backup {:?} is missing files or has files of the wrong size: {}",
                backup.name,
                missing.join(", ")
            ),
        );
        e.details = Some(serde_json::json!({ "files": missing }));
        return Err(e);
    }
    // 받는 사이 부모 사본이 바뀌었을 수 있다(받기의 확인 뒤).
    if let Some(parent) = backup.status.parent {
        let usable = match state.cluster.get::<BackupSpec>(parent)? {
            Some(p) => {
                p.status.phase == BackupPhase::Ready
                    && !backup_tasks(&state, p.id)?.contains(&"being deleted")
            }
            None => false,
        };
        if !usable {
            return Err(parent_missing(parent));
        }
    }
    // 그사이 받은 파일의 기록을 덮지 않게 읽은 revision에서만 쓰고, 어긋나면 다시 읽은 상태로
    // 매니페스트부터 다시 쓴다.
    let mut current = backup;
    loop {
        // 복원은 매니페스트의 백업 id(증분이면 부모 id도)가 이 클러스터의 것인지 확인한다.
        let manifest = BackupManifest {
            version: if current.status.parent.is_some() {
                MANIFEST_VERSION_INCREMENTAL
            } else {
                MANIFEST_VERSION
            },
            backup: current.id,
            parent: current.status.parent,
            vm: current.spec.vm,
            vm_name: current.spec.vm_name.clone(),
            vm_spec: current.spec.vm_spec.clone(),
            disks: current.status.disks.clone(),
            uefi_vars: current.status.uefi_vars,
            created_at: current.status.created_at.unwrap_or_default(),
            tpm_state: current.status.tpm_state,
        };
        write_manifest(&dir, &manifest)
            .await
            .map_err(|e| ApiError::internal(format!("cannot write manifest: {e}")))?;
        let status = BackupStatus {
            phase: BackupPhase::Ready,
            error: None,
            ..current.status.clone()
        };
        match state
            .cluster
            .update_status_checked::<BackupSpec>(current.id, current.revision, &status)
            .await
        {
            Ok(_) => break,
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(e.into()),
        }
        current = lookup::<BackupSpec>(&state.cluster, &current.id.to_string())?;
        receiving_dir(&state, &current)?;
        check_not_deleting(&state, &current)?;
    }
    let mut backup = lookup::<BackupSpec>(&state.cluster, &current.id.to_string())?;
    crate::backups::mask_backup(&state, &principal, &mut backup);
    Ok(Json(backup))
}

// ---- 저장소 사본 받기(계획 68 §12.4) ----

/// `chunks/missing` 한 번에 묻는 청크 수의 상한
pub const MISSING_BATCH: usize = 4096;
/// 받는 청크 객체의 최대 크기(4 MiB 청크 + 머리 12 + nonce 12 + 태그 16)
const MAX_CHUNK_OBJECT: u64 = (4 << 20) + 64;
/// 받는 블롭(UEFI 변수·TPM 상태·config)의 최대 크기
const MAX_BLOB_OBJECT: u64 = (64 << 20) + 64;
/// 가상 크기 `virtual_bytes`인 디스크 인덱스(`disk{i}.fidx`)의 최대 크기: 청크마다 id 32바이트에 머리·꼬리 몫 4 KiB
/// (블롭 한도보다 작지 않게). `virtual_bytes`는 보내는 쪽 매니페스트의 값이므로 S3 백엔드가 한 객체로 읽는 한도
/// [`MAX_INDEX_OBJECT`]를 넘지 않는다(리뷰 2 N5 — 터무니없는 크기로 본문을 메모리에 끝없이 받지 않는다).
fn index_limit(virtual_bytes: u64) -> u64 {
    let chunks = orbivisor_types::backup_store::chunk_count(
        virtual_bytes,
        orbivisor_types::backup_store::CHUNK_BYTES,
    );
    MAX_BLOB_OBJECT
        .max(4096u64.saturating_add(chunks.saturating_mul(32)))
        .min(MAX_INDEX_OBJECT)
}
/// 받는 인덱스의 최대 크기(1 GiB — S3 백엔드가 읽는 객체 한도, 4 MiB 청크로 128 TiB 디스크)
const MAX_INDEX_OBJECT: u64 = 1 << 30;

/// 커밋 구간에 들어가려고 GC 쓸기(또는 검증의 옮기기)가 끝나기를 기다리는 시간
const COMMIT_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// 이 노드에서 저장소를 연다. 이 노드가 쓸 수 없으면 409 `store_not_on_node`, 닿지 않으면 503 `store_unavailable`.
async fn open_store_here(
    state: &AppState,
    store: &orbivisor_types::backup_store::BackupStore,
) -> Result<orbivisor_store::Store, ApiError> {
    crate::stores::usable_on_node(&state.cluster, store, state.node).map_err(|e| {
        ApiError::conflict(
            "store_not_on_node",
            format!(
                "{e}; register this cluster as a remote with the URL of a node using the store"
            ),
        )
    })?;
    crate::stores::open(&state.cluster, store, state.node, &state.mount_root)
        .await
        .map_err(|e| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "store_unavailable", e))
}

/// 받는 중인 저장소 사본과 그 저장소(이 노드에서 연 것). 받는 중이 아니면 409 `backup_not_receiving`.
async fn receiving_store(
    state: &AppState,
    backup: &Backup,
) -> Result<orbivisor_store::Store, ApiError> {
    if backup.status.phase != BackupPhase::Receiving {
        return Err(ApiError::conflict(
            "backup_not_receiving",
            format!("backup {:?} is not receiving files", backup.name),
        ));
    }
    let name = backup.spec.store.as_deref().unwrap_or_default();
    let store = crate::backups::find_store(state, name)?;
    open_store_here(state, &store).await
}

fn store_err(name: &str, e: orbivisor_store::StoreError) -> ApiError {
    match e {
        orbivisor_store::StoreError::Unavailable(_) | orbivisor_store::StoreError::Io(_) => {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "store_unavailable",
                crate::stores::store_error(name, e),
            )
        }
        _ => ApiError::bad_request(crate::stores::store_error(name, e)),
    }
}

/// 저장소 사본 받기 시작(201): 받는 저장소가 준비돼 있고 쓰기 저장소이며 이 노드에서 쓸 수 있고, 같은 키(지문)이거나 둘 다
/// 평문이어야 한다(409 `store_key_mismatch`). 같은 원본의 사본이 그 저장소에 있으면 409 `replica_exists`.
async fn receive_store(
    state: &AppState,
    req: ReceiveRequest,
    store_name: &str,
) -> Result<(StatusCode, Json<ReceivingBackup>), ApiError> {
    require_feature(&state.cluster, orbivisor_types::node::BACKUP_STORE)?;
    if !req.pool.is_empty() || req.parent.is_some() {
        return Err(ApiError::bad_request(
            "a copy for a backup store takes store without pool or parent",
        ));
    }
    let mut config = req
        .config
        .ok_or_else(|| ApiError::bad_request("a copy for a backup store needs config"))?;
    let m: orbivisor_store::format::manifest::Manifest = serde_json::from_value(req.manifest)
        .map_err(|e| ApiError::bad_request(format!("invalid backup store manifest: {e}")))?;
    if m.version != orbivisor_store::format::manifest::VERSION {
        return Err(ApiError::bad_request(format!(
            "backup store manifest version {} is not supported (this node reads version {})",
            m.version,
            orbivisor_store::format::manifest::VERSION
        )));
    }
    validate_name(&config.vm_name)
        .map_err(|e| ApiError::bad_request(format!("invalid VM name: {e}")))?;
    config
        .vm_spec
        .validate()
        .map_err(|e| ApiError::bad_request(format!("invalid VM spec: {e}")))?;
    if m.disks.len() != config.vm_spec.disks.len()
        || m.disks
            .iter()
            .enumerate()
            .any(|(i, d)| d.name != format!("disk{i}") || d.index != format!("disk{i}.fidx"))
    {
        return Err(ApiError::bad_request(
            "the manifest disks must be disk0.. with indexes disk0.fidx.., one per disk of the VM spec",
        ));
    }
    let store = crate::backups::find_store(state, store_name)?;
    crate::backups::check_store(&store, true)?;
    let theirs = m.encryption.as_ref().map(|e| e.fingerprint.as_str());
    let ours = store
        .spec
        .encryption
        .as_ref()
        .map(|e| e.fingerprint.as_str());
    if theirs != ours {
        return Err(ApiError::conflict(
            "store_key_mismatch",
            format!(
                "backup store {store_name:?} uses {} but the backup uses {}; import the same key into the receiving store",
                ours.map_or("no encryption".to_string(), |f| format!("key {f}")),
                theirs.map_or("no encryption".to_string(), |f| format!("key {f}")),
            ),
        ));
    }
    open_store_here(state, &store).await?;
    adapt_spec(state, &mut config.vm_spec, config.tpm_state, m.backup)?;
    let (_, backups) = state.cluster.list::<BackupSpec>()?;
    if let Some(copy) = backups.iter().find(|b| {
        b.spec.store.as_deref() == Some(store_name)
            && b.spec.origin.as_ref().is_some_and(|o| {
                o.ca_fingerprint == req.origin.ca_fingerprint && o.backup == req.origin.backup
            })
    }) {
        let mut e = ApiError::conflict(
            "replica_exists",
            format!(
                "backup {:?} is already a copy of backup {} of cluster {:?}",
                copy.name, req.origin.backup, req.origin.cluster
            ),
        );
        e.details = Some(serde_json::json!({ "backup": copy.id }));
        return Err(e);
    }
    let taken: HashSet<&str> = backups.iter().map(|b| b.name.as_str()).collect();
    let base = req
        .name
        .unwrap_or_else(|| default_backup_name(&config.vm_name, m.created_at));
    let name = free_name(&base, |n| taken.contains(n));
    let mut backup: Backup = Resource::new(
        name,
        BackupSpec {
            vm: m.vm,
            vm_name: config.vm_name,
            pool: String::new(),
            vm_spec: config.vm_spec,
            job: None,
            origin: Some(req.origin),
            incremental: false,
            max_chain: None,
            source: None,
            store: Some(store_name.to_string()),
        },
    );
    backup.status = BackupStatus {
        phase: BackupPhase::Receiving,
        created_at: Some(m.created_at),
        disks: m
            .disks
            .iter()
            .map(|d| BackupDisk {
                name: d.name.clone(),
                file: d.index.clone(),
                virtual_bytes: d.virtual_bytes,
                stored_bytes: 0,
                sha256: None,
                encryption: None,
            })
            .collect(),
        uefi_vars: config.uefi_vars,
        tpm_state: config.tpm_state,
        received_at: Some(now()),
        ..Default::default()
    };
    state.cluster.create(&backup).await?;
    Ok((
        StatusCode::CREATED,
        Json(ReceivingBackup {
            id: backup.id,
            name: backup.name,
        }),
    ))
}

/// 저장소 사본이 받는 파일: 인덱스마다 `disk{i}.fidx`, `config`, UEFI 변수·TPM 상태 블롭
fn expected_store_files(backup: &Backup) -> Vec<String> {
    let mut files: Vec<String> = backup.status.disks.iter().map(|d| d.file.clone()).collect();
    files.push(orbivisor_store::format::manifest::CONFIG_BLOB.to_string());
    if backup.status.uefi_vars {
        files.push(orbivisor_store::format::manifest::VARS_BLOB.to_string());
    }
    if backup.status.tpm_state {
        files.push(orbivisor_store::format::manifest::TPM_BLOB.to_string());
    }
    files
}

/// 본문을 `limit` 바이트까지 메모리로 받는다(`length`는 `Content-Length`).
async fn read_body(
    body: Body,
    length: u64,
    limit: u64,
    idle: std::time::Duration,
) -> Result<Vec<u8>, ApiError> {
    if length > limit {
        return Err(ApiError::bad_request(format!(
            "the upload must not be larger than {limit} bytes"
        )));
    }
    let mut out = Vec::with_capacity(length as usize);
    let mut stream = body.into_data_stream();
    while let Some(chunk) = tokio::time::timeout(idle, stream.next())
        .await
        .map_err(|_| ApiError::bad_request("the upload stalled"))?
    {
        let chunk = chunk.map_err(|e| ApiError::bad_request(format!("upload failed: {e}")))?;
        if out.len() as u64 + chunk.len() as u64 > length {
            return Err(ApiError::bad_request(
                "upload is longer than Content-Length",
            ));
        }
        out.extend_from_slice(&chunk);
    }
    if out.len() as u64 != length {
        return Err(ApiError::bad_request("upload ended early"));
    }
    Ok(out)
}

/// 저장소 사본의 인덱스·블롭 하나를 받는다: 인덱스는 이 사본의 백업 id로 다시 써 넣고(청크 id는 그대로), 블롭은 풀어
/// 맞춰 본 뒤 그대로 쓴다. 받은 내용의 SHA-256과 크기를 돌려준다.
async fn put_store_file(
    state: &AppState,
    backup: &Backup,
    file: &str,
    length: u64,
    body: Body,
) -> Result<Json<ReceivedFile>, ApiError> {
    let name = backup.spec.store.as_deref().unwrap_or_default();
    if !expected_store_files(backup).iter().any(|f| f == file) {
        return Err(ApiError::bad_request(format!(
            "backup {:?} has no file {file:?}",
            backup.name
        )));
    }
    let store = receiving_store(state, backup).await?;
    let _receiving = ReceivingFile::take(state, backup, file)?;
    // 인덱스는 청크마다 32바이트라 8 TiB 넘는 디스크면 블롭 한도를 넘는다: 디스크 크기에서 한도를 잡는다(리뷰 1 M1).
    let limit = match file.strip_suffix(".fidx") {
        Some(_) => backup
            .status
            .disks
            .iter()
            .find(|d| d.file == file)
            .map_or(MAX_BLOB_OBJECT, |d| index_limit(d.virtual_bytes)),
        None => MAX_BLOB_OBJECT,
    };
    let bytes = read_body(body, length, limit, state.receive_idle_timeout).await?;
    let sha256 = hex::encode(Sha256::digest(&bytes));
    if let Some(disk) = file.strip_suffix(".fidx") {
        let mut ix = orbivisor_store::format::index::FixedIndex::from_bytes(&bytes)
            .map_err(|e| ApiError::bad_request(format!("{file}: {e}")))?;
        let expected = backup
            .status
            .disks
            .iter()
            .find(|d| d.file == file)
            .map(|d| d.virtual_bytes);
        if Some(ix.virtual_bytes) != expected || ix.keyed != store.encrypted() {
            return Err(ApiError::bad_request(format!(
                "{file} does not match the manifest of backup {:?}",
                backup.name
            )));
        }
        ix.backup = backup.id;
        store
            .put_index(backup.spec.vm, backup.id, disk, &ix)
            .await
            .map_err(|e| store_err(name, e))?;
    } else {
        store
            .put_blob_object(backup.spec.vm, backup.id, file, bytes)
            .await
            .map_err(|e| store_err(name, e))?;
    }
    record_received(state, backup.id).await?;
    Ok(Json(ReceivedFile {
        sha256,
        size: length,
    }))
}

/// 받은 시각(`received_at`)을 적는다(janitor가 오래 멈춘 받기의 커밋 잠금을 풀 때 본다).
async fn record_received(state: &AppState, id: Uuid) -> Result<(), ApiError> {
    record_file(state, id, "", "").await
}

/// 받을 청크를 묻는 본문
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChunkIds {
    /// 청크 id(16진 64자), 4096개까지
    pub ids: Vec<String>,
}

/// 받는 쪽 저장소에 없는 청크
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct MissingChunks {
    pub missing: Vec<String>,
}

fn parse_chunk_id(s: &str) -> Result<orbivisor_types::backup_store::ChunkId, ApiError> {
    let mut id = [0u8; 32];
    hex::decode_to_slice(s, &mut id)
        .map_err(|_| ApiError::bad_request(format!("{s:?} is not a chunk id (64 hex digits)")))?;
    Ok(id)
}

/// 받는 중인 저장소 사본에 보낼 청크 가운데 받는 쪽 저장소에 없는 것(200). 4096개까지 묻는다(400).
#[utoipa::path(post, path = "/backups/{key}/chunks/missing", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    request_body = ChunkIds,
    responses((status = 200, body = MissingChunks), (status = "4XX", body = crate::error::ErrorBody),
              (status = 503, body = crate::error::ErrorBody)))]
pub async fn missing_chunks(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Json(req): Json<ChunkIds>,
) -> Result<Json<MissingChunks>, ApiError> {
    state
        .authz
        .require_root(&principal, orbivisor_types::authz::Privilege::BackupCreate)?;
    if req.ids.len() > MISSING_BATCH {
        return Err(ApiError::bad_request(format!(
            "ask for at most {MISSING_BATCH} chunks at a time"
        )));
    }
    let ids = req
        .ids
        .iter()
        .map(|s| parse_chunk_id(s))
        .collect::<Result<Vec<_>, _>>()?;
    let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
    let store = receiving_store(&state, &backup).await?;
    let missing = store
        .missing_chunks(&ids)
        .await
        .map_err(|e| store_err(backup.spec.store.as_deref().unwrap_or_default(), e))?;
    Ok(Json(MissingChunks {
        missing: missing.iter().map(hex::encode).collect(),
    }))
}

/// 저장소 사본의 청크 객체 하나를 받는다(204): 받는 쪽 키로 풀어 id·인증 태그를 맞춰 본 뒤 그대로 쓴다. 맞지 않으면 400.
/// 크기 상한은 4 MiB 청크와 머리·태그다.
#[utoipa::path(put, path = "/backups/{key}/chunks/{id}", tag = "backups",
    params(
        ("key" = String, Path, description = "id or name"),
        ("id" = String, Path, description = "chunk id (64 hex digits)"),
    ),
    request_body(content = BackupFile, content_type = "application/octet-stream"),
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody), (status = 503, body = crate::error::ErrorBody)))]
pub async fn put_chunk(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path((key, id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Body,
) -> Result<StatusCode, ApiError> {
    state
        .authz
        .require_root(&principal, orbivisor_types::authz::Privilege::BackupCreate)?;
    let length = content_length(&headers)?;
    let id = parse_chunk_id(&id)?;
    let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
    if backup.spec.store.is_none() {
        return Err(ApiError::bad_request(format!(
            "backup {:?} is not a copy for a backup store",
            backup.name
        )));
    }
    let store = receiving_store(&state, &backup).await?;
    let bytes = read_body(body, length, MAX_CHUNK_OBJECT, state.receive_idle_timeout).await?;
    store
        .put_chunk_object(&id, bytes)
        .await
        .map_err(|e| store_err(backup.spec.store.as_deref().unwrap_or_default(), e))?;
    Ok(StatusCode::NO_CONTENT)
}

/// 저장소 상태를 읽은 revision에서 바꾼다(`f`가 `None`이면 쓰지 않음).
async fn update_store_status(
    state: &AppState,
    id: Uuid,
    mut f: impl FnMut(&mut orbivisor_types::backup_store::BackupStoreStatus) -> Option<()>,
) -> Result<orbivisor_types::backup_store::BackupStoreStatus, ApiError> {
    loop {
        let store = state
            .cluster
            .get::<orbivisor_types::backup_store::BackupStoreSpec>(id)?
            .ok_or_else(|| ApiError::conflict("store_not_ready", "the backup store was deleted"))?;
        let mut status = store.status.clone();
        if f(&mut status).is_none() {
            return Ok(store.status);
        }
        match state
            .cluster
            .update_status_checked::<orbivisor_types::backup_store::BackupStoreSpec>(
                id,
                store.revision,
                &status,
            )
            .await
        {
            Ok(_) => return Ok(status),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// 저장소 사본 받기를 끝낸다: 모든 인덱스·블롭이 있고, 커밋 구간(GC 쓸기와 겹치지 않음 — §10.3) 안에서 인덱스가 가리키는
/// 모든 청크가 저장소에 있으면 이 사본의 매니페스트를 써서 `ready`로. 빠진 파일은 409 `backup_incomplete`(`details.files`),
/// 빠진 청크는 409 `backup_incomplete`(`details.chunks` — 보내는 쪽이 다시 보내고 완료를 다시 청한다).
async fn complete_store(state: &AppState, backup: &Backup) -> Result<(), ApiError> {
    let name = backup.spec.store.clone().unwrap_or_default();
    let store = receiving_store(state, backup).await?;
    check_not_deleting(state, backup)?;
    let res = crate::backups::find_store(state, &name)?;
    let (vm, id) = (backup.spec.vm, backup.id);
    let mut missing_files = Vec::new();
    let mut disks = Vec::new();
    let mut ids: HashSet<orbivisor_types::backup_store::ChunkId> = HashSet::new();
    let (mut logical, mut zero) = (0u64, 0u64);
    for (i, _) in backup.status.disks.iter().enumerate() {
        match store.index_entry(vm, id, &format!("disk{i}")).await {
            Ok((entry, ix)) => {
                logical += ix.virtual_bytes;
                zero += entry.zero_chunks;
                ids.extend(
                    ix.ids
                        .iter()
                        .filter(|c| **c != orbivisor_types::backup_store::ZERO_CHUNK),
                );
                disks.push(entry);
            }
            Err(orbivisor_store::StoreError::NotFound(_)) => {
                missing_files.push(format!("disk{i}.fidx"))
            }
            Err(e) => return Err(store_err(&name, e)),
        }
    }
    let mut blobs = Vec::new();
    for file in expected_store_files(backup)
        .into_iter()
        .filter(|f| !f.ends_with(".fidx"))
    {
        match store.blob_entry(vm, id, &file).await {
            Ok(b) => blobs.push(b),
            Err(orbivisor_store::StoreError::NotFound(_)) => missing_files.push(file),
            Err(e) => return Err(store_err(&name, e)),
        }
    }
    if !missing_files.is_empty() {
        let mut e = ApiError::conflict(
            "backup_incomplete",
            format!(
                "backup {:?} is missing files: {}",
                backup.name,
                missing_files.join(", ")
            ),
        );
        e.details = Some(serde_json::json!({ "files": missing_files }));
        return Err(e);
    }
    record_received(state, id).await?;
    // 커밋 구간: 쓸기 중이거나 검증이 깨진 청크를 옮기는 중이면 기다린다(리뷰 2 N2 — 옮기는 사이에 "있음"으로 본 청크를
    // 가리키는 매니페스트를 쓰지 않는다. 옮긴 뒤면 없는 청크로 보여 보내는 쪽이 다시 보낸다).
    let deadline = tokio::time::Instant::now() + COMMIT_WAIT;
    loop {
        let mut entered = false;
        update_store_status(state, res.id, |s| {
            if s.committing.contains(&id) {
                entered = true;
                return None;
            }
            if s.sweeping || s.quarantining.is_some() {
                return None;
            }
            s.committing.push(id);
            entered = true;
            Some(())
        })
        .await?;
        if entered {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(ApiError::conflict(
                "store_busy",
                format!(
                    "backup store {name:?} is busy (garbage collection or verification); try again"
                ),
            ));
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    let committed = async {
        let ids: Vec<_> = ids.into_iter().collect();
        let missing = store
            .missing_chunks(&ids)
            .await
            .map_err(|e| store_err(&name, e))?;
        if !missing.is_empty() {
            let mut e = ApiError::conflict(
                "backup_incomplete",
                format!(
                    "backup {:?} is missing {} chunk(s) in the store",
                    backup.name,
                    missing.len()
                ),
            );
            e.details = Some(serde_json::json!({
                "chunks": missing.iter().map(hex::encode).collect::<Vec<_>>()
            }));
            return Err(e);
        }
        let mut m = store.new_manifest(
            vm,
            id,
            backup.status.created_at.unwrap_or_default(),
            disks,
            blobs,
        );
        store
            .put_manifest(&mut m)
            .await
            .map_err(|e| store_err(&name, e))
    }
    .await;
    let left = update_store_status(state, res.id, |s| {
        if !s.committing.contains(&id) {
            return None;
        }
        s.committing.retain(|b| *b != id);
        Some(())
    })
    .await;
    if let Err(e) = left {
        tracing::warn!(backup = %id, error = %e.message, "cannot leave the commit section; the janitor will");
    }
    committed?;
    loop {
        let current = lookup::<BackupSpec>(&state.cluster, &id.to_string())?;
        if current.status.phase != BackupPhase::Receiving {
            return Err(ApiError::conflict(
                "backup_not_receiving",
                format!("backup {:?} is not receiving files", backup.name),
            ));
        }
        // 정책 잠금은 받은 때부터다 — 받기를 마친 지금으로 적는다(리뷰 2, 만들 때 적은 것은 받기 시작한 시각).
        let status = BackupStatus {
            phase: BackupPhase::Ready,
            error: None,
            received_at: Some(now()),
            store_stats: Some(orbivisor_types::backup::StoreBackupStats {
                logical_bytes: logical,
                zero_chunks: zero,
                ..Default::default()
            }),
            ..current.status.clone()
        };
        match state
            .cluster
            .update_status_checked::<BackupSpec>(id, current.revision, &status)
            .await
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 인덱스 한도는 디스크 크기를 따른다(리뷰 1 M1): 16 TiB 디스크의 인덱스(128 MiB 남짓)도 받는다.
    #[test]
    fn index_limits_follow_the_disk_size() {
        assert_eq!(index_limit(1 << 30), MAX_BLOB_OBJECT);
        let big = 16u64 << 40;
        let ix = 32 * (big / orbivisor_types::backup_store::CHUNK_BYTES);
        assert!(index_limit(big) > ix && ix > MAX_BLOB_OBJECT);
        // 보내는 쪽이 터무니없는 크기를 대도 1 GiB를 넘지 않는다(리뷰 2 N5)
        assert_eq!(index_limit(u64::MAX), MAX_INDEX_OBJECT);
        assert_eq!(index_limit(1 << 60), MAX_INDEX_OBJECT);
    }

    #[test]
    fn free_names_get_a_number_and_stay_short() {
        assert_eq!(free_name("web", |_| false), "web");
        assert_eq!(free_name("web", |n| n == "web"), "web-2");
        assert_eq!(free_name("web", |n| n == "web" || n == "web-2"), "web-3");
        let long = "a".repeat(63);
        let name = free_name(&long, |n| n == long);
        assert_eq!(name, format!("{}-2", "a".repeat(61)));
        assert_eq!(validate_name(&name), Ok(()));
        // 줄여서 끝이 `-`이면 뺀다.
        let dash = format!("{}-b", "a".repeat(60));
        assert_eq!(
            free_name(&dash, |n| n == dash),
            format!("{}-2", "a".repeat(60))
        );
    }
}
