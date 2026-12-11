//! 노드 그룹 만들기·바꾸기·지우기(계획 94-7, 설계 §8). 목록과 조회는 `resources`의 공통 핸들러다. 멤버(`status.members`)는
//! 리더 관리자(`gpu_status`)가 셈해 쓴다.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use std::collections::{BTreeMap, BTreeSet};

use orbivisor_types::folder::{FolderSpec, within};
use orbivisor_types::gpu::group::{GroupNode, dedicated_folder, members};
use orbivisor_types::gpu::{GpuPoolSpec, NodeGroup, NodeGroupSpec, NodeGroupStatus};
use orbivisor_types::node::{FOLDER_HOSTS, GPU, NodeSpec};
use orbivisor_types::placement::{HaGroupSpec, PlacementRuleSpec};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::vm::VmSpec;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{CreateRequest, UpdateRequest, check_name, if_match, lookup};
use crate::state::AppState;

/// 모양(400), 손으로 넣은 노드·자동 멤버의 풀이 있는지(400), 모든 노드가 `gpu`를 아는지(409 `cluster_upgrading`).
/// 계획 101: 폴더·그룹 N+1·공간 전용 예약은 모든 노드가 `folder-hosts`를 알아야 하고, 공간 전용 그룹은 서로 조상·자손이
/// 아닌 폴더의 다른 전용 그룹과 지금 멤버가 겹치면 409 `node_group_overlap`(`details.node`·`details.group`)이다. `id`는
/// 바꾸는 그룹 자신(만들기는 None).
pub(crate) fn check(
    state: &AppState,
    spec: &NodeGroupSpec,
    id: Option<uuid::Uuid>,
) -> Result<(), ApiError> {
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    if let Some(n) = spec
        .nodes
        .iter()
        .find(|n| !nodes.iter().any(|x| &x.name == *n))
    {
        return Err(ApiError::bad_request(format!("node {n:?} not found")));
    }
    if let Some(pool) = spec.auto_gpu.as_ref().and_then(|a| a.pool.as_ref())
        && state.cluster.get_by_name::<GpuPoolSpec>(pool)?.is_none()
    {
        return Err(ApiError::bad_request(format!(
            "gpu pool {pool:?} not found"
        )));
    }
    // 옛 노드는 이 종류의 로그 항목을 풀지 못한다.
    require_feature(&state.cluster, GPU)?;
    let dedicated = dedicated_folder(spec);
    if spec.folder.is_some() || spec.ha_reserve.is_some() || dedicated.is_some() {
        require_feature(&state.cluster, FOLDER_HOSTS)?;
    }
    if let Some(folder) = dedicated {
        check_overlap(state, spec, folder, id, &nodes)?;
    }
    Ok(())
}

/// 공간 전용 그룹 `spec`(폴더 `folder`)의 지금 멤버가 다른 공간의 전용 그룹과 겹치는지(계획 101 §3.3)
fn check_overlap(
    state: &AppState,
    spec: &NodeGroupSpec,
    folder: uuid::Uuid,
    id: Option<uuid::Uuid>,
    nodes: &[orbivisor_types::node::Node],
) -> Result<(), ApiError> {
    let groups = state.cluster.list::<NodeGroupSpec>()?.1;
    let others: Vec<(&str, uuid::Uuid, BTreeSet<String>)> = groups
        .iter()
        .filter(|g| Some(g.id) != id)
        .filter_map(|g| {
            dedicated_folder(&g.spec).map(|f| {
                (
                    g.name.as_str(),
                    f,
                    g.status.members.iter().cloned().collect(),
                )
            })
        })
        .collect();
    if others.is_empty() {
        return Ok(());
    }
    let pools = state.cluster.list::<GpuPoolSpec>()?.1;
    let pool_refs: Vec<&orbivisor_types::gpu::GpuPool> = pools.iter().collect();
    let excludes: Vec<Vec<String>> = nodes
        .iter()
        .map(|n| {
            n.spec
                .gpu
                .as_ref()
                .map(|g| g.exclude.clone())
                .unwrap_or_default()
        })
        .collect();
    let group_nodes: Vec<GroupNode<'_>> = nodes
        .iter()
        .zip(&excludes)
        .map(|(n, ex)| GroupNode {
            name: &n.name,
            labels: &n.labels,
            gpus: n.status.gpus.as_ref(),
            exclude: ex,
        })
        .collect();
    let mine = members(spec, &group_nodes, &pool_refs);
    let parents = folder_parents(state)?;
    let related =
        |a: uuid::Uuid, b: uuid::Uuid| within(&parents, Some(a), b) || within(&parents, Some(b), a);
    for (name, f, theirs) in &others {
        if related(folder, *f) {
            continue;
        }
        if let Some(node) = mine.intersection(theirs).next() {
            let mut e = ApiError::conflict(
                "node_group_overlap",
                format!(
                    "node {node:?} is already dedicated to another folder by node group {name:?}"
                ),
            );
            e.details = Some(serde_json::json!({ "node": node, "group": name }));
            return Err(e);
        }
    }
    Ok(())
}

/// 폴더 id → 부모
pub(crate) fn folder_parents(
    state: &AppState,
) -> Result<BTreeMap<uuid::Uuid, Option<uuid::Uuid>>, ApiError> {
    Ok(state
        .cluster
        .list::<FolderSpec>()?
        .1
        .into_iter()
        .map(|f| (f.id, f.spec.parent))
        .collect())
}

/// 노드를 이름 있는 묶음에 담는다(손 목록 `nodes` ∪ 레이블 `selector` ∪ GPU 자동 `auto_gpu`). 배치 규칙·HA 그룹·GPU 풀
/// 셀렉터·VM `placement`가 그룹을 가리키고, `reserve`는 GPU를 청하지 않는 VM을 그룹 노드에서 밀어낸다. 모든 노드가 `gpu`를
/// 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(post, path = "/node-groups", tag = "gpu",
    request_body = CreateRequest<NodeGroupSpec>,
    responses((status = 201, body = Resource<NodeGroupSpec, NodeGroupStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_node_group(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateRequest<NodeGroupSpec>>,
) -> Result<(StatusCode, Json<NodeGroup>), ApiError> {
    state.authorize(&principal, Action::Write, NodeGroupSpec::KIND)?;
    check_name(&req.name)?;
    check(&state, &req.spec, None)?;
    let mut group = Resource::new(req.name, req.spec);
    group.labels = req.labels;
    group.revision = state.cluster.create(&group).await?;
    audit.detail(format!("node_group.create {}", group.name));
    Ok((StatusCode::CREATED, Json(group)))
}

/// 그룹을 통째로 바꾼다(이름은 그대로). 이미 놓인 VM은 옮기지 않는다.
#[utoipa::path(put, path = "/node-groups/{key}", tag = "gpu",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = UpdateRequest<NodeGroupSpec>,
    responses((status = 200, body = Resource<NodeGroupSpec, NodeGroupStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn update_node_group(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateRequest<NodeGroupSpec>>,
) -> Result<Json<NodeGroup>, ApiError> {
    state.authorize(&principal, Action::Write, NodeGroupSpec::KIND)?;
    let group = lookup::<NodeGroupSpec>(&state.cluster, &key)?;
    let mut spec = req.spec;
    // 폴더(계획 101)는 `POST /folders/{id}/members`로만 바꾼다. 칸이 없으면 그대로다.
    match spec.folder {
        None => spec.folder = group.spec.folder,
        Some(f) if Some(f) != group.spec.folder => {
            return Err(ApiError::bad_request(
                "move a node group between folders with POST /folders/{id}/members",
            ));
        }
        Some(_) => {}
    }
    check(&state, &spec, Some(group.id))?;
    state
        .cluster
        .update_spec(group.id, if_match(&headers)?, req.labels, &spec)
        .await?;
    audit.detail(format!("node_group.update {}", group.name));
    Ok(Json(lookup::<NodeGroupSpec>(
        &state.cluster,
        &group.id.to_string(),
    )?))
}

/// 그룹을 지운다. VM `placement`·배치 규칙·HA 그룹·GPU 풀 셀렉터가 이 그룹을 가리키면 409 `node_group_in_use`
/// (`details.users` — `kind/name`)다.
#[utoipa::path(delete, path = "/node-groups/{key}", tag = "gpu",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_node_group(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, NodeGroupSpec::KIND)?;
    let group = lookup::<NodeGroupSpec>(&state.cluster, &key)?;
    let name = Some(&group.name);
    let mut users: Vec<String> = Vec::new();
    users.extend(
        state
            .cluster
            .list::<VmSpec>()?
            .1
            .into_iter()
            .filter(|v| {
                v.spec
                    .placement
                    .as_ref()
                    .and_then(|p| p.node_group.as_ref())
                    == name
            })
            .map(|v| format!("vm/{}", v.name)),
    );
    users.extend(
        state
            .cluster
            .list::<PlacementRuleSpec>()?
            .1
            .into_iter()
            .filter(|r| r.spec.node_group.as_ref() == name)
            .map(|r| format!("placement_rule/{}", r.name)),
    );
    users.extend(
        state
            .cluster
            .list::<HaGroupSpec>()?
            .1
            .into_iter()
            .filter(|g| g.spec.node_group.as_ref() == name)
            .map(|g| format!("ha_group/{}", g.name)),
    );
    users.extend(
        state
            .cluster
            .list::<GpuPoolSpec>()?
            .1
            .into_iter()
            .filter(|p| p.spec.select.as_ref().and_then(|s| s.node_group.as_ref()) == name)
            .map(|p| format!("gpu_pool/{}", p.name)),
    );
    if !users.is_empty() {
        let mut e = ApiError::conflict(
            "node_group_in_use",
            format!(
                "node group {:?} is used by {}",
                group.name,
                users.join(", ")
            ),
        );
        e.details = Some(serde_json::json!({ "users": users }));
        return Err(e);
    }
    state
        .cluster
        .delete::<NodeGroupSpec>(group.id, if_match(&headers)?)
        .await?;
    audit.detail(format!("node_group.delete {}", group.name));
    Ok(StatusCode::NO_CONTENT)
}
