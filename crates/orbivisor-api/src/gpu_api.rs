//! GPU 풀 만들기·바꾸기·지우기와 미리 보기(`?dry_run=true`), 클러스터 GPU 표(`GET /gpus`), 노드 GPU 준비 점검
//! (`GET /nodes/{key}/gpu-check`) — 계획 94-7, 설계 §5·§12. 목록과 조회는 `resources`의 공통 핸들러다.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use orbivisor_types::folder::{FolderKind, FolderSpec};
use orbivisor_types::gpu::pool::owner_on;
use orbivisor_types::gpu::{
    CheckLine, CheckState, GpuBind, GpuCheckReply, GpuDevice, GpuIsolation, GpuList, GpuMode,
    GpuPool, GpuPoolPreview, GpuPoolSpec, GpuPoolStatus, GpuRow, GpuUse, NodeGpuConfig, NodeGroup,
    NodeGroupSpec, PoolDevice, gpu_check, groups_of,
};
use orbivisor_types::metrics::{GpuSample, MetricsQuery, MetricsScope};
use orbivisor_types::node::{GPU, Node, NodeSpec};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::resources::{CreateRequest, UpdateRequest, check_name, if_match, lookup};
use crate::state::AppState;

/// 풀 쓰기의 조건
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct PoolWriteQuery {
    /// 쓰지 않고 이 풀이 가질 장치와 노드가 vfio-pci에 묶을 함수만 돌려준다(200 `GpuPoolPreview`).
    #[serde(default)]
    pub dry_run: bool,
}

/// 풀 검사가 보는 저장소
struct World {
    nodes: Vec<Node>,
    groups: Vec<NodeGroup>,
    pools: Vec<GpuPool>,
    vms: Vec<Vm>,
}

impl World {
    fn load(state: &AppState) -> Result<Self, ApiError> {
        Ok(Self {
            nodes: state.cluster.list::<NodeSpec>()?.1,
            groups: state.cluster.list::<NodeGroupSpec>()?.1,
            pools: state.cluster.list::<GpuPoolSpec>()?.1,
            vms: state.cluster.list::<VmSpec>()?.1,
        })
    }
}

/// 노드 `n`에서 GPU로 쓰지 않는 장치(노드 설정 `gpu.exclude`)
fn excluded(n: &Node) -> &[String] {
    n.spec
        .gpu
        .as_ref()
        .map_or(&[], |g: &NodeGpuConfig| &g.exclude)
}

/// 노드마다(이름 순) 제외하지 않은 장치와 노드가 든 그룹
fn devices<'a>(
    world: &'a World,
) -> impl Iterator<Item = (&'a Node, BTreeSet<String>, &'a GpuDevice)> + 'a {
    let mut nodes: Vec<&Node> = world.nodes.iter().collect();
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    nodes.into_iter().flat_map(move |n| {
        let groups = groups_of(&world.groups, &n.name);
        n.status
            .gpus
            .iter()
            .flat_map(|g| &g.devices)
            .filter(move |d| !excluded(n).contains(&d.address))
            .map(move |d| (n, groups.clone(), d))
    })
}

/// 모양(400), 가리키는 노드·노드 그룹·폴더가 있는지(400), 모든 노드가 `gpu`를 아는지(409 `cluster_upgrading`), 장치를 하나씩
/// 적은 쪽이 다른 풀의 장치와 겹치는지(409 `gpu_device_taken` — 셀렉터끼리 겹치면 먼저 만든 풀이 갖고 상태에 경고), 이 풀을
/// 청한 VM의 프로필이 새 설정에서도 되는지(409 `gpu_pool_in_use`)
fn check(state: &AppState, world: &World, pool: &GpuPool) -> Result<(), ApiError> {
    pool.spec
        .validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let has_node = |name: &str| world.nodes.iter().any(|n| n.name == name);
    if let Some(s) = &pool.spec.select {
        if let Some(g) = &s.node_group
            && !world.groups.iter().any(|x| &x.name == g)
        {
            return Err(ApiError::bad_request(format!("node group {g:?} not found")));
        }
        if let Some(n) = s.nodes.iter().find(|n| !has_node(n)) {
            return Err(ApiError::bad_request(format!("node {n:?} not found")));
        }
    }
    if let Some(d) = pool.spec.devices.iter().find(|d| !has_node(&d.node)) {
        return Err(ApiError::bad_request(format!(
            "node {:?} not found",
            d.node
        )));
    }
    if !pool.spec.allowed_folders.is_empty() {
        let folders = state.cluster.list::<FolderSpec>()?.1;
        for id in &pool.spec.allowed_folders {
            if !folders.iter().any(|f| {
                f.id == *id && matches!(f.spec.kind, FolderKind::Vm | FolderKind::Workspace)
            }) {
                return Err(ApiError::bad_request(format!("VM folder {id} not found")));
            }
        }
    }
    // 옛 노드는 이 종류의 로그 항목을 풀지 못한다.
    require_feature(&state.cluster, GPU)?;
    for other in world.pools.iter().filter(|o| o.id != pool.id) {
        if let Some(d) = pool
            .spec
            .devices
            .iter()
            .find(|d| other.spec.devices.contains(d))
        {
            return Err(taken(&d.node, &d.address, &other.name));
        }
        if pool.spec.devices.is_empty() && other.spec.devices.is_empty() {
            continue;
        }
        if let Some((n, _, d)) = devices(world)
            .find(|(n, g, d)| pool.spec.matches(&n.name, g, d) && other.spec.matches(&n.name, g, d))
        {
            return Err(taken(&n.name, &d.address, &other.name));
        }
    }
    for vm in &world.vms {
        for r in vm.spec.gpus.iter().filter(|r| r.pool == pool.name) {
            if let Err(e) = pool.spec.check_profile(&pool.name, r.profile.as_deref()) {
                return Err(in_use(
                    format!("VM {:?} asks gpu pool {:?} for it: {e}", vm.name, pool.name),
                    vec![vm.name.clone()],
                ));
            }
        }
    }
    Ok(())
}

/// 선언형 미리 확인(계획 94-7): 처리기와 같은 검사
pub(crate) fn precheck(state: &AppState, pool: &GpuPool) -> Result<(), ApiError> {
    check(state, &World::load(state)?, pool)
}

fn taken(node: &str, address: &str, pool: &str) -> ApiError {
    let mut e = ApiError::conflict(
        "gpu_device_taken",
        format!("device {address} on node {node:?} is already in gpu pool {pool:?}"),
    );
    e.details = Some(serde_json::json!({ "pool": pool, "node": node, "address": address }));
    e
}

fn in_use(message: String, vms: Vec<String>) -> ApiError {
    let mut e = ApiError::conflict("gpu_pool_in_use", message);
    e.details = Some(serde_json::json!({ "vms": vms }));
    e
}

/// 풀 `pool`을 쓴 뒤 이 풀이 가질 장치와 노드가 vfio-pci에 묶을 것(노드 `GpuKeeper`와 같은 조건 — passthrough이고 격리됐고
/// 호스트 화면이 아니고 아직 vfio-pci가 아니고 쓰는 VM이 없음)
fn preview(world: &World, pool: &GpuPool) -> GpuPoolPreview {
    let mut pools: Vec<&GpuPool> = world.pools.iter().filter(|p| p.id != pool.id).collect();
    pools.push(pool);
    let mut out = GpuPoolPreview::default();
    for (n, groups, d) in devices(world) {
        let gpus = n.status.gpus.as_ref().expect("devices come from gpus");
        if owner_on(&pools, &n.name, &groups, gpus, d).is_none_or(|o| o.id != pool.id) {
            continue;
        }
        out.devices.push(PoolDevice {
            node: n.name.clone(),
            address: d.address.clone(),
        });
        if pool.spec.mode == GpuMode::Passthrough
            && d.isolation == GpuIsolation::Isolated
            && !d.boot_vga
            && d.driver.as_deref() != Some("vfio-pci")
            && d.in_use_by.is_empty()
        {
            out.bind.push(GpuBind {
                node: n.name.clone(),
                address: d.address.clone(),
                functions: std::iter::once(d.address.clone())
                    .chain(d.functions.iter().cloned())
                    .collect(),
            });
        }
    }
    out
}

/// 감사 설명
fn describe(what: &str, pool: &GpuPool) -> String {
    format!(
        "gpu_pool.{what} {} ({})",
        pool.name,
        pool.spec.mode.as_str()
    )
}

/// 같은 방식으로 쓰는 같은 종류 GPU의 모음(설계 §5). 장치는 조건(`select`)이나 목록(`devices`) 둘 중 하나로 고른다. 모든
/// 노드가 `gpu`를 알아야 하고(409 `cluster_upgrading`), 목록에 적은 장치가 다른 풀의 것이면 409 `gpu_device_taken`이다.
/// `?dry_run=true`면 쓰지 않고 이 풀이 가질 장치와 노드가 vfio-pci에 묶을 함수(`bind`)를 200으로 돌려준다.
#[utoipa::path(post, path = "/gpu-pools", tag = "gpu",
    params(PoolWriteQuery),
    request_body = CreateRequest<GpuPoolSpec>,
    responses((status = 201, body = Resource<GpuPoolSpec, GpuPoolStatus>),
        (status = 200, description = "dry run", body = GpuPoolPreview),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_gpu_pool(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Query(query): Query<PoolWriteQuery>,
    Json(req): Json<CreateRequest<GpuPoolSpec>>,
) -> Result<Response, ApiError> {
    state.authorize(&principal, Action::Write, GpuPoolSpec::KIND)?;
    check_name(&req.name)?;
    let mut pool = Resource::new(req.name, req.spec);
    pool.labels = req.labels;
    // VM 쓰기와 같은 잠금: 함께 들어온 풀끼리 겹침 검사를 지나 함께 저장되지 않게.
    let _lock = state.vm_lock.lock().await;
    let world = World::load(&state)?;
    check(&state, &world, &pool)?;
    if query.dry_run {
        audit.dry_run();
        return Ok(Json(preview(&world, &pool)).into_response());
    }
    pool.revision = state.cluster.create(&pool).await?;
    audit.detail(describe("create", &pool));
    Ok((StatusCode::CREATED, Json(pool)).into_response())
}

/// 풀을 통째로 바꾼다(이름은 그대로). 이 풀을 청한 VM의 프로필이 새 설정에서 되지 않으면 409 `gpu_pool_in_use`다.
/// `?dry_run=true`는 만들기와 같다.
#[utoipa::path(put, path = "/gpu-pools/{key}", tag = "gpu",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header), PoolWriteQuery),
    request_body = UpdateRequest<GpuPoolSpec>,
    responses((status = 200, body = Resource<GpuPoolSpec, GpuPoolStatus>),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn update_gpu_pool(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(query): Query<PoolWriteQuery>,
    headers: HeaderMap,
    Json(req): Json<UpdateRequest<GpuPoolSpec>>,
) -> Result<Response, ApiError> {
    state.authorize(&principal, Action::Write, GpuPoolSpec::KIND)?;
    let _lock = state.vm_lock.lock().await;
    let mut pool = lookup::<GpuPoolSpec>(&state.cluster, &key)?;
    pool.spec = req.spec;
    pool.labels = req.labels;
    let world = World::load(&state)?;
    check(&state, &world, &pool)?;
    if query.dry_run {
        audit.dry_run();
        return Ok(Json(preview(&world, &pool)).into_response());
    }
    state
        .cluster
        .update_spec(
            pool.id,
            if_match(&headers)?,
            pool.labels.clone(),
            &pool.spec,
        )
        .await?;
    audit.detail(describe("update", &pool));
    Ok(Json(lookup::<GpuPoolSpec>(&state.cluster, &pool.id.to_string())?).into_response())
}

/// 풀을 지운다. 이 풀을 청하거나 쓰는 VM이 있으면 409 `gpu_pool_in_use`(`details.vms`)다. 노드는 묶었던 장치를 원래
/// 드라이버로 되돌린다(MIG는 끄지 않는다).
#[utoipa::path(delete, path = "/gpu-pools/{key}", tag = "gpu",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_gpu_pool(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, GpuPoolSpec::KIND)?;
    let _lock = state.vm_lock.lock().await;
    let pool = lookup::<GpuPoolSpec>(&state.cluster, &key)?;
    let vms: Vec<String> = state
        .cluster
        .list::<VmSpec>()?
        .1
        .into_iter()
        .filter(|v| {
            v.spec.gpus.iter().any(|r| r.pool == pool.name)
                || v.status.gpus.iter().any(|a| a.pool == pool.name)
        })
        .map(|v| v.name)
        .collect();
    if !vms.is_empty() {
        return Err(in_use(
            format!(
                "gpu pool {:?} is used by VMs: {}",
                pool.name,
                vms.join(", ")
            ),
            vms,
        ));
    }
    state
        .cluster
        .delete::<GpuPoolSpec>(pool.id, if_match(&headers)?)
        .await?;
    audit.detail(describe("delete", &pool));
    Ok(StatusCode::NO_CONTENT)
}

/// 가장 최근 GPU 표본을 노드마다 읽을 때 보는 시간(그 노드 시계 기준 ms)
const RECENT_MS: i64 = 60_000;

/// 노드 하나의 최근 GPU 표본(주소 → 표본). 지표를 읽지 못하면 비어 있다.
async fn recent_samples(state: &AppState, node: &Node) -> BTreeMap<String, GpuSample> {
    let Some(addr) = state
        .cluster
        .members()
        .addr(orbivisor_cluster::types::NodeId(node.id))
        .map(str::to_string)
    else {
        return BTreeMap::new();
    };
    if node.id != state.node && !node.status.online {
        return BTreeMap::new();
    }
    let since = orbivisor_types::clock::Clock::now_ms(&orbivisor_types::clock::SystemClock)
        .saturating_sub(RECENT_MS);
    let query = MetricsQuery {
        scope: MetricsScope::Nodes,
        since: Some(since),
    };
    match crate::metrics::read_node(
        state,
        orbivisor_cluster::types::NodeId(node.id),
        &addr,
        query,
    )
    .await
    {
        crate::metrics::NodeRead::Reply(reply) => reply
            .node
            .and_then(|s| s.samples.into_iter().last())
            .map(|s| s.gpus.into_iter().map(|g| (g.address.clone(), g)).collect())
            .unwrap_or_default(),
        _ => BTreeMap::new(),
    }
}

/// 클러스터 GPU 표(노드·주소 차례): 노드가 찾은 장치, 그 장치를 가진 풀, 그 장치에 놓인 VM 할당, 최신 5초 표본(읽은 것만).
#[utoipa::path(get, path = "/gpus", tag = "gpu",
    responses((status = 200, body = GpuList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_gpus(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<GpuList>, ApiError> {
    state.authorize(&principal, Action::Read, NodeSpec::KIND)?;
    let world = World::load(&state)?;
    let pools: Vec<&GpuPool> = world.pools.iter().collect();
    let gpu_nodes: Vec<&Node> = world
        .nodes
        .iter()
        .filter(|n| {
            n.status
                .gpus
                .as_ref()
                .is_some_and(|g| !g.devices.is_empty())
        })
        .collect();
    let samples: BTreeMap<Uuid, BTreeMap<String, GpuSample>> = crate::fan_out::gather(
        gpu_nodes
            .iter()
            .map(|n| {
                let state = &state;
                async move { (n.id, recent_samples(state, n).await) }
            })
            .collect(),
    )
    .await
    .into_iter()
    .collect();
    let mut items = Vec::new();
    let mut nodes = gpu_nodes;
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    for n in nodes {
        let groups = groups_of(&world.groups, &n.name);
        let mut devices: Vec<&GpuDevice> = n.status.gpus.iter().flat_map(|g| &g.devices).collect();
        devices.sort_by(|a, b| a.address.cmp(&b.address));
        for d in devices {
            let pool = (!excluded(n).contains(&d.address))
                .then_some(n.status.gpus.as_ref())
                .flatten()
                .and_then(|g| owner_on(&pools, &n.name, &groups, g, d))
                .map(|p| p.name.clone());
            let uses = world
                .vms
                .iter()
                .flat_map(|v| v.status.gpus.iter().map(move |a| (v, a)))
                .filter(|(_, a)| a.node == n.id && a.address == d.address)
                .map(|(v, a)| GpuUse {
                    vm: v.id,
                    vm_name: v.name.clone(),
                    assignment: a.clone(),
                })
                .collect();
            items.push(GpuRow {
                node: n.id,
                node_name: n.name.clone(),
                device: d.clone(),
                pool,
                uses,
                sample: samples.get(&n.id).and_then(|s| s.get(&d.address)).cloned(),
            });
        }
    }
    Ok(Json(GpuList { items }))
}

/// 노드 GPU 준비 점검(설계 §4.3): IOMMU·인터럽트 재매핑·vfio·NVIDIA·장치마다 격리·드라이버·노드 설정 줄마다 `ok|warn|fail`과
/// 고칠 명령 한 줄. 노드가 GPU를 알리지 않았으면(장치 없음·Linux 아님·옛 노드) 그 한 줄이다.
#[utoipa::path(get, path = "/nodes/{key}/gpu-check", tag = "gpu",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 200, body = GpuCheckReply), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn node_gpu_check(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<GpuCheckReply>, ApiError> {
    state.authorize(&principal, Action::Read, NodeSpec::KIND)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let Some(gpus) = &node.status.gpus else {
        return Ok(Json(GpuCheckReply {
            items: vec![CheckLine {
                item: "gpus".into(),
                state: CheckState::Warn,
                detail: "the node reports no GPUs (none found, not a Linux node, or the node does not know GPUs yet)".into(),
                fix: None,
            }],
        }));
    };
    let groups = state.cluster.list::<NodeGroupSpec>()?.1;
    let pools = state.cluster.list::<GpuPoolSpec>()?.1;
    let pool_refs: Vec<&GpuPool> = pools.iter().collect();
    let config = node.spec.gpu.clone().unwrap_or_default();
    Ok(Json(GpuCheckReply {
        items: gpu_check(
            &node.name,
            &groups_of(&groups, &node.name),
            gpus,
            &config,
            &pool_refs,
        ),
    }))
}
