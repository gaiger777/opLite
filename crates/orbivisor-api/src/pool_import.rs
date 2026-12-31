//! 풀 가져오기 폴더(계획 97 설계 §2.2): 노드가 알린 파일 풀의 `import/` 목록과 그 파일로 볼륨 만들기.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_types::authz::Privilege;
use orbivisor_types::node::{ImportFileFormat, NodeSpec, POOL_IMPORT_FILES};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{
    PoolBackend, SourceFormat, StoragePool, StoragePoolSpec, Volume, VolumeContent, VolumeSpec,
    pool_state_on, pool_usable_on,
};
use orbivisor_types::task::{Task, TaskOp};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;
use crate::tasks::create_task;
use crate::volumes::{ImportQuery, check_import_target_on, find_pool};

/// 가져오기 폴더의 파일 하나(노드들이 알린 것을 이름으로 합침)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ImportFileView {
    pub name: String,
    pub size_bytes: u64,
    /// 고친 시각(유닉스 밀리초)
    pub modified_ms: u64,
    pub format: ImportFileFormat,
    /// 이 파일을 보는 온라인 노드 이름(공유 풀이면 여럿)
    pub nodes: Vec<String>,
}

fn is_file_pool(pool: &StoragePool) -> bool {
    matches!(
        pool.spec.backend,
        PoolBackend::Dir { .. } | PoolBackend::Nfs { .. } | PoolBackend::Cephfs { .. }
    )
}

/// 파일 풀 `pool`의 가져오기 폴더를 온라인 노드들이 알린 대로 모은다(이름 순). 크기·시각이 노드마다 다르면(로컬 디렉터리 풀의
/// 같은 이름) 앞 노드(이름 순)의 것이다.
fn gather(pool: &StoragePool, nodes: &[orbivisor_types::node::Node]) -> Vec<ImportFileView> {
    let mut nodes: Vec<_> = nodes.iter().filter(|n| n.status.online).collect();
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out: BTreeMap<String, ImportFileView> = BTreeMap::new();
    for node in nodes {
        let Some(state) = pool_state_on(pool, node).filter(|s| s.ready) else {
            continue;
        };
        for f in &state.import_files {
            out.entry(f.name.clone())
                .or_insert_with(|| ImportFileView {
                    name: f.name.clone(),
                    size_bytes: f.size_bytes,
                    modified_ms: f.modified_ms,
                    format: f.format,
                    nodes: Vec::new(),
                })
                .nodes
                .push(node.name.clone());
        }
    }
    out.into_values().collect()
}

/// 파일 풀의 가져오기 폴더 `<풀 루트>/import/`에 운영자가 넣은 파일(계획 97). 노드가 풀을 확인할 때(15초마다) 읽어 알린다.
/// 파일 풀이 아니면 빈 목록. 권한은 그 풀의 `storage.allocate`(가져오기와 같음).
#[utoipa::path(get, path = "/storage-pools/{key}/import-files", tag = "storage",
    params(("key" = String, Path, description = "pool id or name")),
    responses((status = 200, body = Vec<ImportFileView>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_import_files(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<Vec<ImportFileView>>, ApiError> {
    let pool = lookup::<StoragePoolSpec>(&state.cluster, &key)?;
    state
        .authz
        .require(&principal, Privilege::StorageAllocate, &pool)?;
    if !is_file_pool(&pool) {
        return Ok(Json(Vec::new()));
    }
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    Ok(Json(gather(&pool, &nodes)))
}

/// `POST /volumes/import/pool-file`
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PoolFileImportRequest {
    /// 만들 볼륨 이름
    pub name: String,
    /// 만들 볼륨의 풀(원본 풀과 같으면 형식을 바꾸지 않을 때 복사 없이 옮긴다)
    pub pool: String,
    /// 파일이 있는 파일 풀(디렉터리·NFS)
    pub source_pool: String,
    /// 그 풀의 `import/` 안 파일 이름
    pub file: String,
    /// 가져오기를 돌릴 노드(이름 또는 id). 생략하면 파일을 보고 대상 풀을 쓸 수 있는 첫 온라인 노드(이름 순).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub node: Option<String>,
    /// 원본 형식. 생략하면 노드가 알아본 형식(`unknown`이면 400 — 적어 주어야 한다, ISO는 raw)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub source_format: Option<SourceFormat>,
    /// 만들 볼륨의 형식(생략하면 풀 종류로). ISO는 늘 raw.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub format: Option<ImageFormat>,
    /// 내용 종류(기본 disk). iso는 dir·nfs 풀에 raw로 둔다.
    #[serde(default)]
    pub content: VolumeContent,
    /// 이미지 라이브러리의 이미지로 표시한다(계획 116 — 디스크만)
    #[serde(default)]
    #[schema(default)]
    pub image: bool,
}

fn not_found(pool: &str, file: &str) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "import_file_not_found",
        format!("no file {file:?} in the import folder of storage pool {pool:?} on an online node"),
    )
}

/// 가져오기 폴더의 파일로 볼륨을 만든다(202 Task `volume-import-pool-file`, 계획 97). 대상이 원본과 같은 파일 풀이고 형식을
/// 바꾸지 않으면(qcow2 → qcow2, raw → raw — ISO 포함) 파일을 볼륨으로 옮기기만 하고, 아니면 변환한 뒤 폴더에서 지운다.
/// 권한은 대상 풀과 원본 풀의 `storage.allocate`. 공간은 미리 보지 않는다(부족하면 Task가 `pool_out_of_space`로 실패).
#[utoipa::path(post, path = "/volumes/import/pool-file", tag = "storage",
    request_body = PoolFileImportRequest,
    responses((status = 202, body = Resource<orbivisor_types::task::TaskSpec, orbivisor_types::task::TaskStatus>),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn import_pool_file(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<PoolFileImportRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, POOL_IMPORT_FILES)?;
    let source = find_pool(&state, &req.source_pool)?;
    if !is_file_pool(&source) {
        return Err(ApiError::bad_request(format!(
            "storage pool {:?} has no import folder: only directory, NFS and CephFS pools do",
            source.name
        )));
    }
    state
        .authz
        .require(&principal, Privilege::StorageAllocate, &source)?;
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let file = gather(&source, &nodes)
        .into_iter()
        .find(|f| f.name == req.file)
        .ok_or_else(|| not_found(&source.name, &req.file))?;
    let target = find_pool(&state, &req.pool)?;
    let mut seeing: Vec<_> = nodes
        .iter()
        .filter(|n| file.nodes.contains(&n.name))
        .collect();
    seeing.sort_by(|a, b| a.name.cmp(&b.name));
    let node = match &req.node {
        Some(key) => *seeing
            .iter()
            .find(|n| n.name == *key || n.id.to_string() == *key)
            .ok_or_else(|| not_found(&source.name, &req.file))?,
        None => seeing
            .iter()
            .find(|n| pool_usable_on(&target, n))
            .or(seeing.first())
            .copied()
            .ok_or_else(|| not_found(&source.name, &req.file))?,
    };
    let source_format = match (req.source_format, file.format) {
        (Some(f), _) => f,
        (None, ImportFileFormat::Qcow2) => SourceFormat::Qcow2,
        (None, ImportFileFormat::Vmdk) => SourceFormat::Vmdk,
        (None, ImportFileFormat::Raw | ImportFileFormat::Iso) => SourceFormat::Raw,
        (None, ImportFileFormat::Unknown) => {
            return Err(ApiError::bad_request(format!(
                "cannot tell the format of {:?}; give source_format (qcow2, raw or vmdk)",
                req.file
            )));
        }
    };
    let q = ImportQuery {
        name: req.name,
        pool: req.pool,
        format: req.format,
        source_format,
        content: req.content,
        image: req.image,
    };
    let node_name = node.name.clone();
    let (pool, format) = check_import_target_on(&state, &principal, &q, node.id, || {
        format!(
            "storage pool {:?} is not available on node {node_name:?}, which sees {:?}",
            q.pool, req.file
        )
    })?;
    let mut volume: Volume = Resource::new(
        q.name.clone(),
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: pool.name.clone(),
            size_bytes: 0,
            format,
            content: q.content,
            base: None,
            replica_of: None,
        },
    );
    orbivisor_types::storage::set_image(&mut volume.labels, q.image && q.content.is_disk());
    volume.status.node = Some(node.id);
    state.cluster.create(&volume).await?;
    let op = TaskOp::VolumeImportPoolFile {
        source_pool: source.id,
        file: req.file.clone(),
        source_format,
    };
    let task = match create_task(&state.cluster, op, volume.id, node.id).await {
        Ok(task) => task,
        Err(e) => {
            let _ = state.cluster.delete::<VolumeSpec>(volume.id, None).await;
            return Err(e);
        }
    };
    audit.detail(format!(
        "volume {} imported from {}/import/{} ({} bytes) to pool {} on node {}",
        q.name, source.name, req.file, file.size_bytes, pool.name, node.name
    ));
    Ok((StatusCode::ACCEPTED, Json(task)))
}
