//! S3 버킷과 접근 키의 API(계획 195 2부): `/buckets`. 버킷은 스토리지 폴더의 객체이고 쓰기는 `storage.allocate`, 접근 키는
//! `bucket.keys`다. 키를 만들 수 있으면 그 버킷의 내용을 읽을 수 있다.
//!
//! 비밀 키는 만들거나 교체한 응답에 한 번만 나간다. Raft·이력·감사·Task·로그에 없다. 키의 제한은 게이트웨이가 버킷 정책으로 지키고, 정책은
//! Task `bucket-apply`가 스펙에서 만든다.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::authz::Privilege;
use orbivisor_types::bucket::{
    BucketKey, BucketLifecycle, BucketSpec, BucketStatus, DEFAULT_OVERLAP_HOURS, KeyAccess,
    MAX_OVERLAP_HOURS, S3Bucket, validate_name,
};
use orbivisor_types::ceph::{
    CEPH_NAME, CephAdminOp, CephAdminReply, CephCluster, CephSpec, S3Keys,
};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::node::{NodeSpec, S3_BUCKETS};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::s3::CephS3;
use orbivisor_types::security_group::Cidr;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus, now_ms};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::backup_jobs::present;
use crate::cluster::require_feature;
use crate::declarative::wait_task;
use crate::error::{ApiError, Json, Query};
use crate::resources::{CreateRequest, List, check_name, if_match, lookup};
use crate::state::AppState;
use crate::tasks::create_task;

/// 키를 만든 요청이 게이트웨이에 맞추기를 기다리는 시간. 넘으면 `applied: false`로 답한다.
const APPLY_WAIT: Duration = Duration::from_secs(20);
/// 키 이름의 글자 수. 교체하면 옛 키의 이름 뒤에 [`OLD`]가 붙는다.
const MAX_KEY_NAME: usize = 63 - OLD.len();
const OLD: &str = "-old";
const NEW: &str = "-new";
const HOUR_MS: u64 = 3600 * 1000;

fn invalid(e: impl std::fmt::Display) -> ApiError {
    ApiError::bad_request(e.to_string()).with_code("invalid_bucket")
}

/// 상태를 바꾼다. `change`가 거짓이면 쓰지 않는다. 지워졌으면 할 일이 없다.
pub(crate) async fn update_status(
    cluster: &Cluster,
    id: Uuid,
    mut change: impl FnMut(&mut BucketStatus) -> bool,
) -> Result<(), ClusterError> {
    loop {
        let Some(bucket) = cluster.get::<BucketSpec>(id)? else {
            return Ok(());
        };
        let mut status = bucket.status;
        if !change(&mut status) {
            return Ok(());
        }
        match cluster
            .update_status_checked::<BucketSpec>(id, bucket.revision, &status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e),
        }
    }
}

/// 스펙을 바꾼다. 그사이 다른 요청이 바꿨으면 새 스펙에 다시 한다: 접근 키는 여럿이 함께 만들 수 있다.
pub(crate) async fn change<T>(
    cluster: &Cluster,
    id: Uuid,
    mut f: impl FnMut(&mut S3Bucket) -> Result<T, ApiError>,
) -> Result<(S3Bucket, T), ApiError> {
    loop {
        let bucket = cluster.get::<BucketSpec>(id)?;
        let mut bucket =
            bucket.ok_or_else(|| ApiError::not_found("the bucket does not exist any more"))?;
        let out = f(&mut bucket)?;
        bucket.spec.validate().map_err(invalid)?;
        let labels = bucket.labels.clone();
        match cluster
            .update_spec(id, Some(bucket.revision), labels, &bucket.spec)
            .await
        {
            Ok(_) => return Ok((bucket, out)),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

/// S3를 켠 Ceph와 그 설정. 켜지 않았으면 409 `s3_not_enabled`
fn enabled(cluster: &Cluster) -> Result<(CephCluster, CephS3), ApiError> {
    let ceph = cluster.get_by_name::<CephSpec>(CEPH_NAME)?;
    ceph.and_then(|c| c.spec.s3.clone().map(|s3| (c, s3)))
        .ok_or_else(|| {
            ApiError::conflict(
                "s3_not_enabled",
                "S3 is not enabled; a cluster administrator can enable it on the Ceph page",
            )
        })
}

/// 버킷 Task를 돌릴 노드: 켜져 있고 답하는 게이트웨이 노드 가운데 id가 가장 작은 것. 없으면 409 `s3_gateway_offline`
pub(crate) fn gateway_node(cluster: &Cluster) -> Result<Uuid, ApiError> {
    let (ceph, _) = enabled(cluster)?;
    let mut nodes = ceph.status.rgw;
    nodes.retain(|n| !ceph.status.rgw_down.contains(n));
    nodes.sort_unstable();
    for id in nodes {
        let node = cluster.get::<NodeSpec>(id)?;
        if node.is_some_and(|n| n.status.online) {
            return Ok(id);
        }
    }
    Err(ApiError::conflict(
        "s3_gateway_offline",
        "no S3 gateway is answering",
    ))
}

/// 이 버킷을 만들거나 지우는 끝나지 않은 Task가 있으면 409 `bucket_busy`. 맞추기는 끝나기 전에 스펙을 다시 읽으므로 막지 않는다.
fn check_idle(cluster: &Cluster, bucket: &S3Bucket) -> Result<(), ApiError> {
    let (_, tasks) = cluster.list::<TaskSpec>()?;
    let busy = tasks.iter().any(|t| {
        t.spec.target == bucket.id
            && matches!(
                t.spec.op,
                TaskOp::BucketCreate | TaskOp::BucketDelete { .. }
            )
            && !t.status.state.is_finished()
    });
    if busy {
        return Err(ApiError::conflict(
            "bucket_busy",
            format!("bucket {:?} is being created or deleted", bucket.name),
        ));
    }
    Ok(())
}

fn check_kept(bucket: &S3Bucket) -> Result<(), ApiError> {
    if bucket.status.deleting {
        return Err(ApiError::conflict(
            "bucket_gone",
            format!("bucket {:?} is being deleted", bucket.name),
        ));
    }
    Ok(())
}

fn check_ready(bucket: &S3Bucket) -> Result<(), ApiError> {
    check_kept(bucket)?;
    if !bucket.status.ready {
        return Err(ApiError::conflict(
            "bucket_not_ready",
            format!("bucket {:?} is not ready yet", bucket.name),
        ));
    }
    Ok(())
}

/// 디스크 할당량이 있는 폴더 안에서는 크기 제한이 있어야 한다(없으면 할당량을 지킬 길이 없다).
pub(crate) fn check_limit(cluster: &Cluster, spec: &BucketSpec) -> Result<(), ApiError> {
    if spec.quota_bytes.is_none() && crate::quota::limits_disk(cluster, spec.folder)? {
        return Err(ApiError::conflict(
            "bucket_limit_required",
            "the folder has a disk quota; give the bucket a size limit (quota_bytes)",
        ));
    }
    Ok(())
}

/// 폴더 `id`를 `spec`으로 바꾸면 디스크 할당량 안에 들게 되는 버킷에 크기 제한이 모두 있는지([`check_limit`])
pub(crate) fn check_folder(
    cluster: &Cluster,
    id: Uuid,
    spec: &orbivisor_types::folder::FolderSpec,
) -> Result<(), ApiError> {
    let own = spec.quota.as_ref().is_some_and(|q| q.disk_bytes.is_some());
    if !own && !crate::quota::limits_disk(cluster, spec.parent)? {
        return Ok(());
    }
    for bucket in cluster.list::<BucketSpec>()?.1 {
        if bucket.spec.quota_bytes.is_none()
            && crate::quota::is_inside(cluster, bucket.spec.folder, id)?
        {
            return Err(ApiError::conflict(
                "bucket_limit_required",
                "a folder with a disk quota can only contain buckets with a size limit \
                 (quota_bytes)",
            ));
        }
    }
    Ok(())
}

/// 볼 수 있는 버킷들
#[utoipa::path(get, path = "/buckets", tag = "storage",
    responses((status = 200, body = List<Resource<BucketSpec, BucketStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_buckets(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<List<S3Bucket>>, ApiError> {
    let (revision, items) = state.cluster.list::<BucketSpec>()?;
    let mut items = state.authz.filter(&principal, items)?;
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(List { revision, items }))
}

#[utoipa::path(get, path = "/buckets/{key}", tag = "storage",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<BucketSpec, BucketStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_bucket(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<S3Bucket>, ApiError> {
    // 경로표가 이 버킷을 읽을 수 있는지 봤다.
    Ok(Json(lookup(&state.cluster, &key)?))
}

/// S3 클라이언트에 적을 값
#[derive(Debug, Serialize, ToSchema)]
pub struct BucketConnection {
    pub endpoint: String,
    pub region: String,
    /// 클라이언트가 믿어야 할 CA 인증서(PEM). 클러스터 CA가 S3 인증서를 냈을 때만 있다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub ca_pem: Option<String>,
}

/// 이 버킷에 잇는 데 필요한 주소와 CA 인증서. S3를 켜지 않았으면 409 `s3_not_enabled`.
#[utoipa::path(get, path = "/buckets/{key}/connection", tag = "storage",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = BucketConnection), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_bucket_connection(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<BucketConnection>, ApiError> {
    lookup::<BucketSpec>(&state.cluster, &key)?;
    let (_, s3) = enabled(&state.cluster)?;
    let ca_pem = match s3.certificate {
        Some(_) => None,
        None => {
            let (_, info) = state.cluster.list::<ClusterSpec>()?;
            info.into_iter().next().map(|c| c.spec.ca_cert_pem)
        }
    };
    let port = match s3.port {
        443 => String::new(),
        port => format!(":{port}"),
    };
    Ok(Json(BucketConnection {
        endpoint: format!("https://{}{port}", s3.host),
        region: "us-east-1".into(),
        ca_pem,
    }))
}

/// 409 `bucket_lock_at_creation`
pub(crate) fn lock_is_fixed() -> ApiError {
    ApiError::conflict(
        "bucket_lock_at_creation",
        "object lock can only be turned on when the bucket is created, and cannot be turned off",
    )
}

/// 만들 스펙을 다듬고 본다. 만들기와 선언형의 미리 확인이 함께 쓴다.
pub(crate) fn check_new(
    state: &AppState,
    name: &str,
    spec: &mut BucketSpec,
) -> Result<(), ApiError> {
    validate_name(name).map_err(invalid)?;
    // 경로에서 id와 가려야 하므로 UUID 모양의 이름은 받지 않는다.
    crate::resources::check_name(name)?;
    if !spec.keys.is_empty() {
        return Err(invalid(
            "make the access keys after the bucket (POST /buckets/{key}/keys)",
        ));
    }
    // 객체 잠금은 버전 관리 위에서만 된다.
    spec.versioning |= spec.lock_days.is_some();
    spec.validate().map_err(invalid)?;
    check_limit(&state.cluster, spec)
}

/// 버킷을 만드는 Task(202): 폴더의 `storage.allocate`. 객체 잠금(`lock_days`)은 이때만 켤 수 있고 버전 관리가 함께 켜진다. 디스크
/// 할당량이 있는 폴더에서 크기 제한이 없으면 409 `bucket_limit_required`, S3를 켜지 않았으면 409 `s3_not_enabled`. 이름은 클러스터
/// 전체에서 하나다.
#[utoipa::path(post, path = "/buckets", tag = "storage",
    request_body = CreateRequest<BucketSpec>,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_bucket(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(mut req): Json<CreateRequest<BucketSpec>>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, S3_BUCKETS)?;
    let allocate = Privilege::StorageAllocate;
    state
        .authz
        .require_new(&principal, allocate, Kind::S3Bucket, req.spec.folder)?;
    check_new(&state, &req.name, &mut req.spec)?;
    let node = gateway_node(&state.cluster)?;
    let mut bucket: S3Bucket = Resource::new(req.name, req.spec);
    bucket.labels = req.labels;
    state.cluster.create(&bucket).await?;
    match create_task(&state.cluster, TaskOp::BucketCreate, bucket.id, node).await {
        Ok(task) => {
            audit.detail(format!("s3-bucket create {}", bucket.name));
            Ok((StatusCode::ACCEPTED, Json(task)))
        }
        Err(e) => {
            let _ = state.cluster.delete::<BucketSpec>(bucket.id, None).await;
            Err(e)
        }
    }
}

/// 바꿀 값. 적지 않은 값은 그대로 둔다.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BucketPatch {
    /// 크기 제한(바이트). `null`이면 푼다. 쓰는 크기보다 작게 하면 새 쓰기만 막힌다.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<u64>, nullable, default)]
    pub quota_bytes: Option<Option<u64>>,
    /// 객체 수 제한. `null`이면 푼다.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<u64>, nullable, default)]
    pub quota_objects: Option<Option<u64>>,
    /// 버전 관리. 꺼도 있는 버전은 남는다. 객체 잠금이 켜진 버킷에서는 끌 수 없다.
    #[serde(default)]
    pub versioning: Option<bool>,
    /// 객체 잠금의 기본 기간(일). 새로 쓰는 객체부터 듣는다. 잠금을 켜지 않고 만든 버킷에서는 바꿀 수 없다.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<u16>, nullable, default)]
    pub lock_days: Option<Option<u16>>,
    /// 스스로 지우는 규칙. 통째로 바꾼다.
    #[serde(default)]
    pub lifecycle: Option<BucketLifecycle>,
}

/// 버킷의 설정을 바꾸는 Task(202). 만들지 못한 버킷이면 다시 만든다. 객체 잠금을 켜거나 끄려 하면 409 `bucket_lock_at_creation`.
#[utoipa::path(patch, path = "/buckets/{key}", tag = "storage",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = BucketPatch,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_bucket(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<BucketPatch>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let mut bucket = lookup::<BucketSpec>(&state.cluster, &key)?;
    check_kept(&bucket)?;
    let op = if bucket.status.ready {
        TaskOp::BucketApply
    } else {
        check_idle(&state.cluster, &bucket)?;
        TaskOp::BucketCreate
    };
    let spec = &mut bucket.spec;
    if let Some(days) = req.lock_days {
        if days.is_some() != spec.lock_days.is_some() {
            return Err(lock_is_fixed());
        }
        spec.lock_days = days;
    }
    if let Some(quota) = req.quota_bytes {
        spec.quota_bytes = quota;
    }
    if let Some(quota) = req.quota_objects {
        spec.quota_objects = quota;
    }
    if let Some(on) = req.versioning {
        spec.versioning = on;
    }
    if let Some(rules) = req.lifecycle {
        spec.lifecycle = rules;
    }
    spec.validate().map_err(invalid)?;
    if req.quota_bytes.is_some() {
        check_limit(&state.cluster, &bucket.spec)?;
    }
    let node = gateway_node(&state.cluster)?;
    let expected = if_match(&headers)?.unwrap_or(bucket.revision);
    let labels = bucket.labels.clone();
    state
        .cluster
        .update_spec(bucket.id, Some(expected), labels, &bucket.spec)
        .await?;
    let task = create_task(&state.cluster, op, bucket.id, node).await?;
    audit.detail(format!("s3-bucket update {}", bucket.name));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct DeleteBucketQuery {
    /// 안의 객체를 모두 지우고 버킷을 지운다. 아니면 비어 있을 때만 지운다.
    #[serde(default)]
    pub purge: bool,
}

/// 버킷과 그 접근 키를 지우는 Task(202). 비어 있지 않으면 Task가 실패하고 버킷은 그대로 남는다(`purge`면 객체까지 지운다). 객체 잠금이
/// 켜진 버킷은 비어 있을 때만 지울 수 있다(`purge`면 409 `bucket_locked`).
#[utoipa::path(delete, path = "/buckets/{key}", tag = "storage",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header), DeleteBucketQuery),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_bucket(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(query): Query<DeleteBucketQuery>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let bucket = lookup::<BucketSpec>(&state.cluster, &key)?;
    let purge = query.purge;
    if purge && bucket.spec.lock_days.is_some() {
        return Err(ApiError::conflict(
            "bucket_locked",
            "a bucket with object lock can only be deleted when it is empty",
        ));
    }
    check_idle(&state.cluster, &bucket)?;
    let node = gateway_node(&state.cluster)?;
    let expected = if_match(&headers)?.unwrap_or(bucket.revision);
    if !bucket.status.deleting {
        let mut status = bucket.status.clone();
        status.deleting = true;
        status.error = None;
        state
            .cluster
            .update_status_checked::<BucketSpec>(bucket.id, expected, &status)
            .await?;
    }
    let op = TaskOp::BucketDelete { purge };
    match create_task(&state.cluster, op, bucket.id, node).await {
        Ok(task) => {
            let how = if purge { " with its objects" } else { "" };
            audit.detail(format!("s3-bucket delete {}{how}", bucket.name));
            Ok((StatusCode::ACCEPTED, Json(task)))
        }
        Err(e) => {
            // 아직 아무것도 지우지 않았다.
            if !bucket.status.deleting {
                let release = |s: &mut BucketStatus| std::mem::take(&mut s.deleting);
                let _ = update_status(&state.cluster, bucket.id, release).await;
            }
            Err(e)
        }
    }
}

/// Ceph의 게이트웨이 사용자를 다룬다. 실패의 자세한 까닭은 이 노드의 로그에 남긴다.
async fn ask(state: &AppState, op: CephAdminOp) -> Result<CephAdminReply, ApiError> {
    let (ceph, _) = enabled(&state.cluster)?;
    let (host, peers) = (state.ceph.as_deref(), state.peers.as_deref());
    let reply = crate::ceph::run_admin(&state.cluster, state.node, host, peers, &ceph, &op).await;
    reply.map_err(|e| {
        tracing::warn!(error = %e, "cannot manage a user of the S3 gateway");
        crate::ceph::unreachable("Ceph did not do what was asked; see the logs of this node")
    })
}

/// 게이트웨이 사용자를 지운다. 없으면 된 것이다.
async fn remove_user(state: &AppState, uid: &str) -> Result<(), ApiError> {
    let uid = uid.to_string();
    ask(state, CephAdminOp::S3UserRemove { uid })
        .await
        .map(drop)
}

fn check_key_name(name: &str) -> Result<(), ApiError> {
    check_name(name)?;
    if name.len() > MAX_KEY_NAME {
        return Err(invalid(format!(
            "an access key name can have at most {MAX_KEY_NAME} characters"
        )));
    }
    Ok(())
}

fn check_expiry(at: Option<u64>) -> Result<(), ApiError> {
    if at.is_some_and(|t| t <= now_ms()) {
        return Err(invalid("expires_at must be in the future"));
    }
    Ok(())
}

fn find_key<'a>(bucket: &'a mut S3Bucket, name: &str) -> Result<&'a mut BucketKey, ApiError> {
    let missing = || {
        ApiError::not_found(format!(
            "bucket {:?} has no access key {name:?}",
            bucket.name
        ))
    };
    // 아직 만드는 중인 키는 없는 것으로 본다.
    let at = bucket.spec.keys.iter().position(|k| k.name == name);
    let at = at.filter(|i| bucket.spec.keys[*i].access_key.is_some());
    let at = at.ok_or_else(missing)?;
    Ok(&mut bucket.spec.keys[at])
}

/// 이름만 있는 `key`를 버킷에 적고 그 게이트웨이 사용자를 만든다. 사용자의 이름을 먼저 적으므로, 도중에 멈춰도 되돌리는 에이전트가 찾아 지운다.
/// 실패하면 적은 것을 지운다.
async fn make_user(state: &AppState, bucket: Uuid, key: BucketKey) -> Result<S3Keys, ApiError> {
    let uid = key.uid.clone();
    change(&state.cluster, bucket, |b| {
        check_ready(b)?;
        if b.spec.keys.iter().any(|k| k.name == key.name) {
            return Err(ApiError::conflict(
                "bucket_key_exists",
                format!(
                    "bucket {:?} already has an access key {:?}",
                    b.name, key.name
                ),
            ));
        }
        b.spec.keys.push(key.clone());
        Ok(())
    })
    .await?;
    let mut made = ask(state, CephAdminOp::S3UserCreate { uid: uid.clone() }).await;
    if made.is_err() {
        // 만들고 답만 잃었을 수 있다.
        made = ask(state, CephAdminOp::S3UserKey { uid: uid.clone() }).await;
    }
    let keys = made.and_then(|r| {
        let none = || crate::ceph::unreachable("Ceph did not make the access key");
        r.keys.ok_or_else(none)
    });
    if keys.is_err() {
        discard(state, bucket, &uid).await;
    }
    keys
}

/// 쓰지 못한 키를 지운다. 사용자를 지우지 못하면 적은 것을 남겨 에이전트가 다시 하게 한다.
async fn discard(state: &AppState, bucket: Uuid, uid: &str) {
    if remove_user(state, uid).await.is_err() {
        return;
    }
    let dropped = change(&state.cluster, bucket, |b| {
        b.spec.keys.retain(|k| k.uid != uid);
        Ok(())
    });
    if let Err(e) = dropped.await {
        tracing::warn!(error = %e.message, "cannot remove an unfinished access key");
    }
}

async fn apply(state: &AppState, bucket: Uuid) -> Result<Task, ApiError> {
    let node = gateway_node(&state.cluster)?;
    create_task(&state.cluster, TaskOp::BucketApply, bucket, node).await
}

/// 만든 접근 키. 비밀은 이 응답에만 있다.
#[derive(Serialize, ToSchema)]
pub struct BucketKeyCreated {
    pub name: String,
    /// 접근 키 ID
    pub access_key: String,
    /// 비밀 키. 다시 볼 수 없다. 잃으면 키를 교체한다.
    pub secret_key: String,
    /// 게이트웨이가 이 키를 받아들이는지. 거짓이면 `task`가 끝난 뒤에 쓸 수 있고, `task`도 없으면 10분 안에 저절로 맞춘다.
    pub applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub task: Option<Uuid>,
    /// 교체했으면 옛 키(이름 뒤에 `-old`가 붙는다)를 쓸 수 있는 마지막 때(유닉스 ms). 옛 키의 만료가 겹치는 시간보다 이르면 그 만료다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub old_expires_at: Option<u64>,
}

type Created = (StatusCode, HeaderMap, Json<BucketKeyCreated>);

/// 게이트웨이에 맞추고 잠시 기다린 뒤 비밀을 돌려준다. 맞추지 못해도 비밀은 돌려준다: 키는 이미 있고 비밀은 다시 볼 수 없다.
async fn hand_over(
    state: &AppState,
    bucket: Uuid,
    name: String,
    keys: S3Keys,
    old_expires_at: Option<u64>,
) -> Created {
    let task = match apply(state, bucket).await {
        Ok(task) => Some(task.id),
        Err(e) => {
            tracing::warn!(error = %e.message, "cannot start applying an access key");
            None
        }
    };
    let applied = match task {
        Some(id) => {
            let done = tokio::time::timeout(APPLY_WAIT, wait_task(&state.cluster, id)).await;
            matches!(done, Ok(Ok(())))
        }
        None => false,
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    let created = BucketKeyCreated {
        name,
        access_key: keys.access_key,
        secret_key: keys.secret_key.expose().to_string(),
        applied,
        task,
        old_expires_at,
    };
    (StatusCode::CREATED, headers, Json(created))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BucketKeyRequest {
    pub name: String,
    #[serde(default)]
    #[schema(default)]
    pub access: KeyAccess,
    /// 이때부터 쓸 수 없다(유닉스 ms)
    #[serde(default)]
    pub expires_at: Option<u64>,
    /// 이 주소에서만 쓸 수 있다(8개까지). 비면 어디서나
    #[serde(default)]
    #[schema(default, value_type = Vec<String>)]
    pub sources: Vec<Cidr>,
}

/// 접근 키를 만든다(201): 버킷의 `bucket.keys`. 비밀 키는 이 응답에만 있다. 키는 버킷 하나에 50개까지다.
#[utoipa::path(post, path = "/buckets/{key}/keys", tag = "storage",
    params(("key" = String, Path, description = "id or name")),
    request_body = BucketKeyRequest,
    responses((status = 201, body = BucketKeyCreated), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn create_bucket_key(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<BucketKeyRequest>,
) -> Result<Created, ApiError> {
    check_key_name(&req.name)?;
    check_expiry(req.expires_at)?;
    let bucket = lookup::<BucketSpec>(&state.cluster, &key)?;
    let made = BucketKey {
        name: req.name,
        uid: BucketKey::new_uid(),
        access_key: None,
        access: req.access,
        expires_at: req.expires_at,
        sources: req.sources,
        disabled: false,
        replaced: false,
        created_by: principal.name,
        created_at: now_ms(),
    };
    let (uid, name) = (made.uid.clone(), made.name.clone());
    let keys = make_user(&state, bucket.id, made).await?;
    finish(&state, bucket.id, &uid, |b, at| {
        b.spec.keys[at].access_key = Some(keys.access_key.clone());
        Ok(())
    })
    .await?;
    audit.detail(format!("s3-bucket key-create {} {name}", bucket.name));
    Ok(hand_over(&state, bucket.id, name, keys, None).await)
}

fn removed() -> ApiError {
    ApiError::conflict("conflict", "the access key was removed meanwhile")
}

/// 사용자를 만든 키 `uid`를 마무리한다. `f`는 버킷과 그 키의 자리를 받는다. 그사이 버킷이나 키가 지워졌으면 사용자를 지운다.
async fn finish(
    state: &AppState,
    bucket: Uuid,
    uid: &str,
    f: impl Fn(&mut S3Bucket, usize) -> Result<(), ApiError>,
) -> Result<(), ApiError> {
    let done = change(&state.cluster, bucket, |b| {
        check_kept(b)?;
        let at = b.spec.keys.iter().position(|k| k.uid == uid);
        f(b, at.ok_or_else(removed)?)
    })
    .await;
    if done.is_err() {
        discard(state, bucket, uid).await;
    }
    done.map(drop)
}

/// 바꿀 값. 적지 않은 값은 그대로 둔다.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BucketKeyPatch {
    #[serde(default)]
    pub access: Option<KeyAccess>,
    /// 이때부터 쓸 수 없다(유닉스 ms). `null`이면 기한을 없앤다.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<u64>, nullable, default)]
    pub expires_at: Option<Option<u64>>,
    /// 허용 주소. 통째로 바꾼다(비면 어디서나).
    #[serde(default)]
    #[schema(value_type = Option<Vec<String>>)]
    pub sources: Option<Vec<Cidr>>,
    #[serde(default)]
    pub disabled: Option<bool>,
}

/// 접근 키의 권한·기한·허용 주소를 바꾸거나 켜고 끄는 Task(202)
#[utoipa::path(patch, path = "/buckets/{key}/keys/{name}", tag = "storage",
    params(("key" = String, Path, description = "id or name"), ("name" = String, Path)),
    request_body = BucketKeyPatch,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn patch_bucket_key(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path((key, name)): Path<(String, String)>,
    Json(req): Json<BucketKeyPatch>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    check_expiry(req.expires_at.flatten())?;
    let bucket = lookup::<BucketSpec>(&state.cluster, &key)?;
    let (bucket, changed) = change(&state.cluster, bucket.id, |b| {
        check_ready(b)?;
        let k = find_key(b, &name)?;
        // 교체로 물러난 키는 끝이 있어야 한다. 없으면 저절로 지워지지 않아 다음 교체도 막는다.
        let latest = now_ms() + u64::from(MAX_OVERLAP_HOURS) * HOUR_MS;
        if k.replaced && req.expires_at.is_some_and(|t| t.is_none_or(|t| t > latest)) {
            return Err(ApiError::conflict(
                "bucket_key_replaced",
                "a replaced access key must expire within 7 days",
            ));
        }
        k.access = req.access.unwrap_or(k.access);
        k.expires_at = req.expires_at.unwrap_or(k.expires_at);
        k.disabled = req.disabled.unwrap_or(k.disabled);
        if let Some(sources) = &req.sources {
            k.sources.clone_from(sources);
        }
        Ok(k.clone())
    })
    .await?;
    audit.detail(format!("s3-bucket key-update {} {name}", bucket.name));
    // 멈춰 둔 키가 다시 살아났을 수 있다. 켜지 못해도 좁힌 권한은 맞춘다.
    let woken = match changed.live(now_ms()) {
        true => {
            let (uid, on) = (changed.uid, true);
            ask(&state, CephAdminOp::S3UserEnable { uid, on }).await
        }
        false => Ok(CephAdminReply::default()),
    };
    let task = apply(&state, bucket.id).await?;
    woken?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 접근 키를 지우는 Task(202). 그 키는 곧바로 듣지 않는다. 키로 올린 객체는 남는다.
#[utoipa::path(delete, path = "/buckets/{key}/keys/{name}", tag = "storage",
    params(("key" = String, Path, description = "id or name"), ("name" = String, Path)),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn delete_bucket_key(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path((key, name)): Path<(String, String)>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let mut bucket = lookup::<BucketSpec>(&state.cluster, &key)?;
    check_kept(&bucket)?;
    let uid = find_key(&mut bucket, &name)?.uid.clone();
    // 사용자를 먼저 지운다. 여기서 멈춰도 이름이 남아 다시 지울 수 있다.
    remove_user(&state, &uid).await?;
    change(&state.cluster, bucket.id, |b| {
        b.spec.keys.retain(|k| k.uid != uid);
        Ok(())
    })
    .await?;
    audit.detail(format!("s3-bucket key-delete {} {name}", bucket.name));
    let task = apply(&state, bucket.id).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RotateRequest {
    /// 옛 키를 이만큼 더 쓸 수 있다(시간, 0~168). 없으면 24
    #[serde(default)]
    pub overlap_hours: Option<u16>,
}

/// 접근 키를 교체한다(201): 같은 권한의 새 키가 이 이름을 갖고, 옛 키는 이름 뒤에 `-old`가 붙어 겹침 동안만 듣는다. 기한이 있던 키면 새 키의
/// 기한은 만든 때부터 같은 길이다. 비밀 키는 이 응답에만 있다. 앞의 교체가 끝나지 않았으면 409 `bucket_key_replacing`.
#[utoipa::path(post, path = "/buckets/{key}/keys/{name}/rotate", tag = "storage",
    params(("key" = String, Path, description = "id or name"), ("name" = String, Path)),
    request_body = RotateRequest,
    responses((status = 201, body = BucketKeyCreated), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn rotate_bucket_key(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path((key, name)): Path<(String, String)>,
    Json(req): Json<RotateRequest>,
) -> Result<Created, ApiError> {
    let overlap = req.overlap_hours.unwrap_or(DEFAULT_OVERLAP_HOURS);
    if overlap > MAX_OVERLAP_HOURS {
        return Err(invalid(format!(
            "overlap_hours must be 0-{MAX_OVERLAP_HOURS}"
        )));
    }
    let mut bucket = lookup::<BucketSpec>(&state.cluster, &key)?;
    let old = find_key(&mut bucket, &name)?.clone();
    let (old_name, now) = (format!("{name}{OLD}"), now_ms());
    if old.replaced || bucket.spec.keys.iter().any(|k| k.name == old_name) {
        return Err(ApiError::conflict(
            "bucket_key_replacing",
            format!("access key {name:?} was just replaced; delete the old one first"),
        ));
    }
    let made = BucketKey {
        name: format!("{name}{NEW}"),
        uid: BucketKey::new_uid(),
        access_key: None,
        created_by: principal.name,
        created_at: now,
        ..old.clone()
    };
    let (new_uid, old_uid) = (made.uid.clone(), old.uid);
    let keys = make_user(&state, bucket.id, made.clone()).await?;
    let until = now + u64::from(overlap) * HOUR_MS;
    finish(&state, bucket.id, &new_uid, |b, at| {
        // 사용자를 만드는 동안 옛 키를 막거나 좁혔을 수 있다. 새 키는 지금의 옛 키를 따른다.
        let old = b.spec.keys.iter_mut().find(|k| k.uid == old_uid);
        let old = old.ok_or_else(removed)?;
        let new = BucketKey {
            name: name.clone(),
            uid: made.uid.clone(),
            access_key: Some(keys.access_key.clone()),
            created_by: made.created_by.clone(),
            created_at: now,
            expires_at: old
                .expires_at
                .map(|at| now + at.saturating_sub(old.created_at)),
            ..old.clone()
        };
        old.name.clone_from(&old_name);
        old.replaced = true;
        old.expires_at = Some(old.expires_at.map_or(until, |t| t.min(until)));
        b.spec.keys[at] = new;
        Ok(())
    })
    .await?;
    audit.detail(format!(
        "s3-bucket key-rotate {} {name} overlap {overlap}h",
        bucket.name
    ));
    let old_until = (state.cluster.get::<BucketSpec>(bucket.id).ok().flatten())
        .and_then(|b| b.spec.keys.into_iter().find(|k| k.uid == old_uid))
        .and_then(|k| k.expires_at);
    Ok(hand_over(&state, bucket.id, name, keys, old_until).await)
}
