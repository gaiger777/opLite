//! 인벤토리 폴더 API(계획 62 설계 §5·§13): 종류별 트리(VM·네트워크·스토리지 풀)의 폴더 만들기·이름 바꾸기·옮기기·
//! 지우기와 리소스 옮기기. 부모·순환·깊이·형제 이름·빈 폴더는 상태 머신이 본다(`orbivisor-cluster` `folders.rs`). 쓰기는 모든
//! 노드가 `folders`를 알 때만 받는다(409 `cluster_upgrading`). 계획 83: 세 트리의 리소스를 함께 담는 공간(`workspace`)과
//! 종류 폴더 ↔ 공간 바꾸기(`PATCH {kind}`)는 모든 노드가 `folder-workspaces`를 알 때만.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::folder::{
    Folder, FolderKind, FolderQuota, FolderSpec, FolderStatus, MAX_FOLDERS,
};
use orbivisor_types::host_trust::TrustFolders;
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::node::{FOLDER_HOSTS, FOLDER_WORKSPACES, FOLDERS, NUMA};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::storage::StoragePoolSpec;
use orbivisor_types::vm::VmSpec;
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::authz::{Found, Owned};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::resources::{List, if_match, lookup};
use crate::state::AppState;

/// 폴더의 경로(`/teamA/prod`). 없는 폴더(지워진 부모)에서 멈추고 그 id를 쓴다.
pub(crate) fn folder_path(cluster: &Cluster, id: Uuid) -> String {
    let mut parts = Vec::new();
    let mut next = Some(id);
    while let Some(f) = next {
        if parts.len() > orbivisor_types::folder::MAX_FOLDER_DEPTH {
            break;
        }
        match cluster.get::<FolderSpec>(f).ok().flatten() {
            Some(folder) => {
                parts.push(folder.spec.name);
                next = folder.spec.parent;
            }
            None => {
                parts.push(f.to_string());
                break;
            }
        }
    }
    parts.reverse();
    format!("/{}", parts.join("/"))
}

/// 부모(없으면 그 트리의 루트)라는 대상
pub(crate) fn parent_target(parent: Option<Uuid>) -> AuthzTarget {
    match parent {
        Some(p) => AuthzTarget::Folder(p),
        None => AuthzTarget::Root,
    }
}

/// 폴더 옮기기(리뷰 2 N1): 옮기는 하위 트리 전체를 다른 관리 아래로 넘기므로 옛 부모와 새 부모 **안 모두**에서
/// `inventory.move`가 있어야 한다. 안 모두에 닿는 권한은 그 부모나 조상의 propagate grant뿐이라(grant 위임의
/// `check_delegation`과 같은 셈) 부모 안 객체 층으로 본다. 옛 부모 안이면 옮기는 폴더 안도 덮는다. 그래서 폴더 자체에만
/// 닿는(propagate가 아닌) `inventory.move`로 그 폴더를 자기가 다스리는 폴더 아래로 끌어오지 못한다(403).
fn require_move_inside(
    state: &AppState,
    principal: &Principal,
    folder: &Folder,
    new_parent: Option<Uuid>,
) -> Result<(), ApiError> {
    let kind = folder.spec.kind.member_kinds()[0];
    for parent in [folder.spec.parent, new_parent] {
        let inside = AuthzTarget::Object {
            kind,
            id: Uuid::nil(),
            folder: parent,
        };
        if !state
            .authz
            .allows(principal, Privilege::InventoryMove, inside)
        {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "forbidden",
                format!(
                    "moving a folder needs inventory.move everywhere inside {} (a propagating grant there or above)",
                    parent.map_or_else(|| "/".to_string(), |p| folder_path(&state.cluster, p))
                ),
            ));
        }
    }
    Ok(())
}

/// 대상에서 `privilege`. 볼 수 없는 폴더는 없는 폴더와 같은 404다.
pub(crate) fn require_at(
    state: &AppState,
    principal: &Principal,
    privilege: Privilege,
    target: AuthzTarget,
) -> Result<(), ApiError> {
    match target {
        AuthzTarget::Root => state.authz.require_root(principal, privilege),
        AuthzTarget::Folder(f) => state.authz.require(
            principal,
            privilege,
            &Found {
                owned: Owned::object(target),
                missing: format!("folder {f} not found"),
            },
        ),
        AuthzTarget::Object { .. } | AuthzTarget::Shared { .. } => {
            state.authz.require(principal, privilege, &target)
        }
    }
}

/// 부모 `parent`(없으면 루트)가 종류 `kind`의 폴더를 받을 수 있는지(계획 83: 종류 폴더의 부모는 같은 종류나 공간,
/// 공간의 부모는 공간·루트). 부모를 볼 수 있는지는 부르는 쪽이 먼저 본다. 없는 부모는 상태 머신이 404로 막는다.
fn check_parent_kind(
    state: &AppState,
    parent: Option<Uuid>,
    kind: FolderKind,
) -> Result<(), ApiError> {
    let Some(p) = parent else { return Ok(()) };
    match state.cluster.get::<FolderSpec>(p)? {
        Some(f) if !f.spec.kind.accepts(kind) => Err(ApiError::bad_request(format!(
            "a {} folder cannot go in a {} folder{}",
            kind.as_str(),
            f.spec.kind.as_str(),
            if kind == FolderKind::Workspace {
                " (a workspace goes at the top or in another workspace)"
            } else {
                ""
            }
        ))),
        _ => Ok(()),
    }
}

/// 루트의 이름 하나 규칙(리뷰 1 S-M5): 루트에서 공간과 종류 폴더는 같은 이름(대소문자 무시)을 함께 갖지 못한다 —
/// 경로 `/team-a`가 공간인지 VM 폴더인지 모호해진다(선언형·DR·Terraform 경로 풀기). 종류 폴더끼리는 트리가 달라 된다.
/// 상태 머신의 형제 이름 키는 종류마다라 여기(API)에서 본다(섞인 판의 상태 머신 판단을 바꾸지 않게).
/// 모든 노드가 `spaces-only`를 안다(계획 102: 종류 폴더 없음).
pub(crate) fn spaces_only(state: &AppState) -> Result<bool, ApiError> {
    Ok(
        crate::cluster::missing_feature(&state.cluster, orbivisor_types::node::SPACES_ONLY)?
            .is_empty(),
    )
}

fn check_root_name(state: &AppState, id: Uuid, spec: &FolderSpec) -> Result<(), ApiError> {
    if spec.parent.is_some() {
        return Ok(());
    }
    let clash = state.cluster.list::<FolderSpec>()?.1.into_iter().find(|f| {
        f.id != id
            && f.spec.parent.is_none()
            && (f.spec.kind == FolderKind::Workspace) != (spec.kind == FolderKind::Workspace)
            && f.spec.name.to_lowercase() == spec.name.to_lowercase()
    });
    match clash {
        Some(f) => Err(ApiError::conflict(
            "name_taken",
            format!(
                "a {} folder named {:?} is already at the top; a workspace and a folder at the top cannot share a name",
                f.spec.kind.as_str(),
                f.spec.name
            ),
        )),
        None => Ok(()),
    }
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct FolderQuery {
    /// 이 종류를 담을 수 있는 폴더만(`vm`, `network`, `storage`, `host` — 공간도 든다, `workspace`는 공간만)
    #[param(inline)]
    pub kind: Option<FolderKind>,
}

/// 볼 수 있는 폴더의 평면 목록(부모 id로 트리를 이룬다). 부모를 볼 수 없는 폴더는 보는 사람에게 맨 위 폴더다.
/// 할당량 `dedicated_vcpus`(계획 64)는 옛 노드가 풀지 못한다.
fn require_quota_feature(state: &AppState, quota: Option<&FolderQuota>) -> Result<(), ApiError> {
    if quota.is_some_and(|q| q.dedicated_vcpus.is_some()) {
        require_feature(&state.cluster, NUMA)?;
    }
    // 네트워크 폴더의 라우터·유동 IP 수(계획 66)도 옛 노드가 풀지 못한다.
    if quota.is_some_and(|q| q.routers.is_some() || q.floating_ips.is_some()) {
        require_feature(&state.cluster, orbivisor_types::node::SDN_ROUTING)?;
    }
    // 네트워크·부하 분산기 수(계획 67)도 옛 노드가 풀지 못한다.
    if quota.is_some_and(|q| q.networks.is_some() || q.load_balancers.is_some()) {
        require_feature(&state.cluster, orbivisor_types::node::SDN_SERVICES)?;
    }
    // 백업 바이트(계획 68)도 옛 노드가 풀지 못한다.
    if quota.is_some_and(|q| q.backup_bytes.is_some()) {
        require_feature(&state.cluster, orbivisor_types::node::BACKUP_STORE)?;
    }
    // GPU 풀마다 GPU 단위(계획 94 §11)도 옛 노드가 풀지 못한다. 풀 이름 꼴만 보고(없는 풀도 미리 적을 수 있다) 0은 그 풀을
    // 막는다.
    if let Some(q) = quota.filter(|q| !q.gpus.is_empty()) {
        if let Some(bad) = q
            .gpus
            .keys()
            .find(|p| orbivisor_types::resource::validate_name(p).is_err())
        {
            return Err(ApiError::bad_request(format!(
                "quota gpus: {bad:?} is not a gpu pool name"
            )));
        }
        require_feature(&state.cluster, orbivisor_types::node::GPU)?;
    }
    Ok(())
}

#[utoipa::path(get, path = "/folders", tag = "folders",
    params(FolderQuery),
    responses((status = 200, body = List<Resource<FolderSpec, FolderStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_folders(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(q): Query<FolderQuery>,
) -> Result<Json<List<Folder>>, ApiError> {
    let (revision, folders) = state.cluster.list::<FolderSpec>()?;
    let folders = folders
        .into_iter()
        // 공간은 모든 종류를 담으므로 종류 거르기에도 든다(계획 102 — 종류 폴더를 바꾼 뒤에도 옛 거르기가 같은 것을 준다).
        .filter(|f| q.kind.is_none_or(|k| f.spec.kind.accepts(k)));
    let items = state.authz.filter(&principal, folders)?;
    Ok(Json(List { revision, items }))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateFolderRequest {
    /// 화면 이름(1~64자, `/` 없음). 형제 사이에서 대소문자 무시로 겹치면 409 `name_taken`
    pub name: String,
    pub kind: FolderKind,
    /// 부모 폴더 id. 없으면 그 트리의 루트 바로 아래다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub parent: Option<Uuid>,
    /// 하위 트리 할당량(VM·네트워크 폴더와 공간). 부모(없으면 루트)의 `inventory.quota`가 있어야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub quota: Option<FolderQuota>,
    /// 하위의 모든 VM을 신뢰된 노드에서만 켠다(계획 205). 호스트 신뢰가 켜져 있어야 한다(409 `host_trust_off`).
    #[serde(default)]
    #[schema(default)]
    pub trusted_hosts: bool,
}

/// 폴더를 만든다. 부모(없으면 루트)의 `inventory.folder`가 있어야 한다. 부모가 없으면 404, 이 종류를 받지 못하는
/// 부모(다른 트리, 종류 폴더 아래의 공간)면 400, 깊이 16을 넘으면 409 `folder_too_deep`, 형제 이름이 겹치면 409
/// `name_taken`. 공간(`workspace`)은 모든 노드가 `folder-workspaces`를 알 때만(409 `cluster_upgrading`). 모든 노드가
/// `spaces-only`를 알면(계획 102) 종류 폴더(`vm`·`network`·`storage`·`host`)도 공간으로 만들고 응답에 `Deprecation`
/// 머리를 단다.
#[utoipa::path(post, path = "/folders", tag = "folders",
    request_body = CreateFolderRequest,
    responses((status = 201, body = Resource<FolderSpec, FolderStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_folder(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateFolderRequest>,
) -> Result<(StatusCode, HeaderMap, Json<Folder>), ApiError> {
    require_feature(&state.cluster, FOLDERS)?;
    let mut headers = HeaderMap::new();
    let kind = if req.kind != FolderKind::Workspace && spaces_only(&state)? {
        headers.insert("deprecation", axum::http::HeaderValue::from_static("true"));
        FolderKind::Workspace
    } else {
        req.kind
    };
    if kind == FolderKind::Workspace {
        require_feature(&state.cluster, FOLDER_WORKSPACES)?;
    }
    if kind == FolderKind::Host {
        require_feature(&state.cluster, FOLDER_HOSTS)?;
    }
    let id = Uuid::now_v7();
    let spec = FolderSpec {
        name: req.name,
        kind,
        parent: req.parent,
        quota: req.quota.filter(|q| !q.is_empty()),
        trusted_hosts: req.trusted_hosts,
    };
    if spec.trusted_hosts {
        crate::trust_placement::require_host_trust(&state.cluster)?;
    }
    require_quota_feature(&state, spec.quota.as_ref())?;
    spec.validate(id)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    require_at(
        &state,
        &principal,
        Privilege::InventoryFolder,
        parent_target(spec.parent),
    )?;
    if spec.quota.is_some() {
        require_at(
            &state,
            &principal,
            Privilege::InventoryQuota,
            parent_target(spec.parent),
        )?;
    }
    check_parent_kind(&state, spec.parent, spec.kind)?;
    check_root_name(&state, id, &spec)?;
    if state.cluster.list::<FolderSpec>()?.1.len() >= MAX_FOLDERS {
        return Err(ApiError::conflict(
            "too_many_folders",
            format!("a cluster can have at most {MAX_FOLDERS} folders"),
        ));
    }
    let mut folder: Folder = Resource::new(id.to_string(), spec);
    folder.id = id;
    folder.revision = state.cluster.create(&folder).await?;
    // 공간은 종류를 적는다(`folder create workspace /team-a`, 계획 83 설계 §7). 종류 폴더는 지금 형식 그대로.
    let kind = if folder.spec.kind == FolderKind::Workspace {
        "workspace "
    } else {
        ""
    };
    audit.detail(format!(
        "folder create {kind}{}",
        folder_path(&state.cluster, folder.id)
    ));
    audit.folders([Some(folder.id), folder.spec.parent]);
    Ok((StatusCode::CREATED, headers, Json(folder)))
}

#[utoipa::path(get, path = "/folders/{id}", tag = "folders",
    params(("id" = String, Path, description = "folder id")),
    responses((status = 200, body = Resource<FolderSpec, FolderStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_folder(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(id): Path<String>,
) -> Result<Json<Folder>, ApiError> {
    Ok(Json(lookup::<FolderSpec>(&state.cluster, &id)?))
}

/// 없는 칸은 그대로, `null`은 지우기(할당량)
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FolderPatch {
    /// 새 이름(그 폴더의 `inventory.folder`)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub name: Option<String>,
    /// 새 부모 폴더 id, `null`은 트리의 루트(그 폴더와 새 부모 쪽의 `inventory.move`)
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>, format = Uuid)]
    pub parent: Option<Option<Uuid>>,
    /// 새 할당량, `null`은 지우기(부모 쪽의 `inventory.quota`)
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<FolderQuota>)]
    pub quota: Option<Option<FolderQuota>>,
    /// 종류 바꾸기(계획 83, 그 폴더의 `inventory.folder`): 종류 폴더 → `workspace`(부모가 루트·공간일 때, 담긴 것·grant·
    /// 할당량은 그대로)나 공간 → 종류 폴더(담긴 리소스와 자식 폴더를 그 종류가 다 받을 때만 — 아니면 409
    /// `folder_not_empty`). 한쪽은 공간이어야 한다. 모든 노드가 `spaces-only`를 알면(계획 102) 종류 폴더로는 400.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub kind: Option<FolderKind>,
    /// 하위의 모든 VM을 신뢰된 노드에서만 켤지(계획 205). 위에서 정하는 규칙이므로 할당량처럼 부모(없으면 루트) 쪽의
    /// `inventory.folder`가 있어야 한다. 켜려면 호스트 신뢰가 켜져 있어야 한다(409 `host_trust_off`).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub trusted_hosts: Option<bool>,
}

/// 폴더의 이름·부모·할당량·종류를 바꾼다. 이름·종류는 그 폴더의 `inventory.folder`, 부모는 그 폴더와 새 부모(없으면
/// 루트)의 `inventory.move`, 할당량은 부모(없으면 루트)의 `inventory.quota`(팀 관리자가 자기 상한을 올리지 못하게)가
/// 있어야 한다. 순환은 409 `folder_cycle`, 깊이 16을 넘으면 409 `folder_too_deep`, 형제 이름이 겹치면 409 `name_taken`.
/// 종류 바꾸기는 모든 노드가 `folder-workspaces`를 알 때만(409 `cluster_upgrading`), 새 종류가 담긴 것을 다 받지
/// 못하면 409 `folder_not_empty`.
#[utoipa::path(patch, path = "/folders/{id}", tag = "folders",
    params(("id" = String, Path, description = "folder id"), ("If-Match" = Option<u64>, Header)),
    request_body = FolderPatch,
    responses((status = 200, body = Resource<FolderSpec, FolderStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_folder(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<FolderPatch>,
) -> Result<Json<Folder>, ApiError> {
    require_feature(&state.cluster, FOLDERS)?;
    let folder = lookup::<FolderSpec>(&state.cluster, &id)?;
    let mut spec = folder.spec.clone();
    let mut changes = Vec::new();
    if let Some(name) = req.name.filter(|n| *n != folder.spec.name) {
        require_at(
            &state,
            &principal,
            Privilege::InventoryFolder,
            AuthzTarget::Folder(folder.id),
        )?;
        changes.push(format!("rename {:?}", name));
        spec.name = name;
    }
    let mut converted = false;
    if let Some(kind) = req.kind.filter(|k| *k != folder.spec.kind) {
        require_feature(&state.cluster, FOLDER_WORKSPACES)?;
        // 계획 102: 종류 폴더가 없어졌다(리더가 공간으로 바꾸므로 되돌려도 다시 바뀐다).
        if kind != FolderKind::Workspace && spaces_only(&state)? {
            return Err(ApiError::bad_request(format!(
                "{} folders are no longer used; every folder is a workspace",
                kind.as_str()
            )));
        }
        if kind == FolderKind::Host || folder.spec.kind == FolderKind::Host {
            require_feature(&state.cluster, FOLDER_HOSTS)?;
        }
        if kind != FolderKind::Workspace && folder.spec.kind != FolderKind::Workspace {
            return Err(ApiError::bad_request(format!(
                "a {} folder can only be converted to a workspace",
                folder.spec.kind.as_str()
            )));
        }
        require_at(
            &state,
            &principal,
            Privilege::InventoryFolder,
            AuthzTarget::Folder(folder.id),
        )?;
        converted = true;
        spec.kind = kind;
    }
    if let Some(parent) = req.parent.filter(|p| *p != folder.spec.parent) {
        require_at(
            &state,
            &principal,
            Privilege::InventoryMove,
            AuthzTarget::Folder(folder.id),
        )?;
        require_at(
            &state,
            &principal,
            Privilege::InventoryMove,
            parent_target(parent),
        )?;
        require_move_inside(&state, &principal, &folder, parent)?;
        changes.push(format!(
            "move -> {}",
            parent.map_or_else(|| "/".to_string(), |p| folder_path(&state.cluster, p))
        ));
        spec.parent = parent;
    }
    // 리뷰 1 S-M1: 종류 폴더 → 공간은 세 트리를 담는 새 공간을 만드는 것과 같아(폴더 안 grant가 다른 종류에도 닿게
    // 된다) 부모(없으면 루트)의 `inventory.folder`도 본다 — 공간 만들기와 같은 수준. 리뷰 2: 옮기면서 바꾸면 새 부모 쪽에서 본다.
    if converted && spec.kind == FolderKind::Workspace {
        require_at(
            &state,
            &principal,
            Privilege::InventoryFolder,
            parent_target(spec.parent),
        )?;
    }
    if let Some(quota) = req.quota {
        let quota = quota.filter(|q| !q.is_empty());
        if quota != folder.spec.quota {
            require_quota_feature(&state, quota.as_ref())?;
            // 옮기면서 바꾸면 새 부모 쪽에서 본다.
            require_at(
                &state,
                &principal,
                Privilege::InventoryQuota,
                parent_target(spec.parent),
            )?;
            changes.push("quota".into());
            spec.quota = quota;
        }
    }
    if let Some(on) = req
        .trusted_hosts
        .filter(|on| *on != folder.spec.trusted_hosts)
    {
        if on {
            crate::trust_placement::require_host_trust(&state.cluster)?;
        }
        // 옮기면서 바꾸면 옛 부모와 새 부모 모두에서 본다(옮겨서 규칙을 벗지 못하게).
        for parent in [folder.spec.parent, spec.parent] {
            let at = parent_target(parent);
            require_at(&state, &principal, Privilege::InventoryFolder, at)?;
        }
        changes.push(format!("trusted-hosts={on}"));
        spec.trusted_hosts = on;
    }
    if spec == folder.spec {
        return Ok(Json(folder));
    }
    // 상위 폴더의 신뢰된 노드 요구(계획 205)에서 벗어나면 감사에 남긴다.
    if spec.parent != folder.spec.parent && !spec.trusted_hosts {
        let trust = TrustFolders::new(&state.cluster.list::<FolderSpec>()?.1);
        if trust.folder(folder.spec.parent).is_some() && trust.folder(spec.parent).is_none() {
            changes.push("trusted-hosts requirement dropped".into());
        }
    }
    if converted || spec.parent != folder.spec.parent {
        check_parent_kind(&state, spec.parent, spec.kind)?;
    }
    if converted || spec.parent != folder.spec.parent || spec.name != folder.spec.name {
        check_root_name(&state, folder.id, &spec)?;
    }
    // 하위 트리를 할당량 있는 폴더 아래로 옮기면 그 사용량이 더해진다.
    if spec.parent != folder.spec.parent {
        crate::quota::precheck(
            &state.cluster,
            crate::quota::Change::Folder {
                id: folder.id,
                parent: spec.parent,
            },
        )?;
    }
    crate::shares::check_folder(&state.cluster, folder.id, &spec)?;
    crate::buckets::check_folder(&state.cluster, folder.id, &spec)?;
    spec.validate(folder.id)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    state
        .cluster
        .update_spec(folder.id, if_match(&headers)?, folder.labels.clone(), &spec)
        .await?;
    let path = folder_path(&state.cluster, folder.id);
    // 종류 바꾸기는 `folder convert /team-a -> workspace`(계획 83 설계 §7), 다른 바꾸기가 함께면 뒤에 붙인다.
    let mut detail = Vec::new();
    if converted {
        detail.push(format!("folder convert {path} -> {}", spec.kind.as_str()));
    }
    if !changes.is_empty() {
        detail.push(format!("folder {} {path}", changes.join(", ")));
    }
    audit.detail(detail.join("; "));
    audit.folders([Some(folder.id), folder.spec.parent, spec.parent]);
    Ok(Json(lookup::<FolderSpec>(
        &state.cluster,
        &folder.id.to_string(),
    )?))
}

/// 빈 폴더를 지운다(그 폴더의 `inventory.folder`). 자식 폴더나 리소스가 있으면 409 `folder_not_empty`.
#[utoipa::path(delete, path = "/folders/{id}", tag = "folders",
    params(("id" = String, Path, description = "folder id"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_folder(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    require_feature(&state.cluster, FOLDERS)?;
    let folder = lookup::<FolderSpec>(&state.cluster, &id)?;
    let path = folder_path(&state.cluster, folder.id);
    state
        .cluster
        .delete::<FolderSpec>(folder.id, if_match(&headers)?)
        .await?;
    crate::permissions::drop_orphans(&state.cluster).await;
    audit.detail(format!("folder delete {path}"));
    audit.folders([Some(folder.id), folder.spec.parent]);
    Ok(StatusCode::NO_CONTENT)
}

/// 옮길 리소스 하나
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MemberRef {
    /// `vm`(템플릿 포함), `network`, `storage-pool`, `node`·`node-group`(계획 101)
    #[schema(value_type = String)]
    pub kind: Kind,
    /// 이름이나 id
    pub key: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveMembersRequest {
    pub items: Vec<MemberRef>,
}

/// 항목 하나의 결과
#[derive(Debug, Serialize, ToSchema)]
pub struct MoveResult {
    #[schema(value_type = String)]
    pub kind: Kind,
    pub key: String,
    /// 옮겼거나 이미 그 폴더에 있었다.
    pub ok: bool,
    /// 실패한 이유(`code`·`message`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub error: Option<crate::error::ErrorBody>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MoveMembersResponse {
    pub items: Vec<MoveResult>,
    /// `dry_run`이고 대상이 폴더일 때(계획 83): 대상과 할당량 있는 조상의 전·후 사용량
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub quota: Option<crate::quota::MoveQuotaPreview>,
    /// `dry_run`일 때(계획 83): 옮기면 그 항목에 더는 닿지 않는 grant의 주체(옮길 수 있는 항목 가운데 잃는 것이 있는 것만)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub access: Option<Vec<AccessLoss>>,
}

/// 주체 하나(사용자·그룹)
#[derive(Debug, Serialize, ToSchema)]
pub struct PrincipalName {
    /// `user`·`group`
    #[serde(rename = "type")]
    pub kind: String,
    pub id: Uuid,
    pub name: String,
}

/// 옮기면 항목 하나에서 권한을 잃는 주체(계획 83 이동 확인)
#[derive(Debug, Serialize, ToSchema)]
pub struct AccessLoss {
    #[schema(value_type = String)]
    pub kind: Kind,
    pub key: String,
    /// 원본 쪽 grant가 닿던 주체 가운데 대상 자리에서 권한이 빠지는 것(부르는 사람이 그 grant를 볼 수 있는 것만)
    pub loses: Vec<LostAccess>,
    /// 부르는 사람이 그 grant를 볼 수 없는 그런 주체의 수
    pub hidden: usize,
}

/// 옮기면 권한이 빠지는 주체 하나(리뷰 1 S-M4)
#[derive(Debug, Serialize, ToSchema)]
pub struct LostAccess {
    /// `user`·`group`
    #[serde(rename = "type")]
    pub kind: String,
    pub id: Uuid,
    pub name: String,
    /// 원본 자리에 있고 대상 자리에 없는 권한(사용자는 유효 권한, 그룹은 그 그룹 grant의 권한) 가운데 부르는 사람이
    /// 볼 수 있는 원본 쪽 grant가 주는 것만(볼 수 없는 grant의 권한은 드러내지 않는다)
    #[schema(value_type = Vec<String>)]
    pub lost_privileges: Vec<Privilege>,
}

/// 옮긴(또는 옮길) 항목: 이름, id, 옮기기 전 폴더
struct Moved {
    name: String,
    id: Uuid,
    from: Option<Uuid>,
    /// 미리 보기에서 할당량·전용 CPU 검사가 막은 까닭(옮길 수 없지만 할당량 전·후에는 넣는다)
    refused: Option<ApiError>,
}

/// 리소스 `kind`의 `key`를 폴더 `dest`로 옮긴다(그 리소스의 `inventory.move`). 같은 트리의 폴더나 공간이 아니면 400.
async fn move_one(
    state: &AppState,
    principal: &Principal,
    dest: Option<&Folder>,
    item: &MemberRef,
    dry: bool,
) -> Result<Moved, ApiError> {
    let tree = FolderKind::of(item.kind).ok_or_else(|| {
        ApiError::bad_request(format!("{} cannot be put in folders", item.kind.as_str()))
    })?;
    if let Some(dest) = dest
        && !dest.spec.kind.accepts(tree)
    {
        return Err(ApiError::bad_request(format!(
            "{} cannot go in a {} folder",
            item.kind.as_str(),
            dest.spec.kind.as_str()
        )));
    }
    let to = dest.map(|f| f.id);
    macro_rules! move_resource {
        ($spec:ty, $check:expr) => {{
            for _ in 0..10 {
                let r = lookup::<$spec>(&state.cluster, &item.key)?;
                state
                    .authz
                    .require(principal, Privilege::InventoryMove, &r)?;
                let mut moved = Moved {
                    name: r.name.clone(),
                    id: r.id,
                    from: r.spec.folder,
                    refused: None,
                };
                if r.spec.folder == to {
                    return Ok(moved);
                }
                let mut spec = r.spec.clone();
                spec.folder = to;
                let checked = $check(&r, &spec);
                if dry {
                    moved.refused = checked.err();
                    return Ok(moved);
                }
                checked?;
                match state
                    .cluster
                    .update_spec(r.id, Some(r.revision), r.labels.clone(), &spec)
                    .await
                {
                    Ok(_) => return Ok(moved),
                    Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
                    Err(e) => return Err(e.into()),
                }
            }
            Err(ApiError::conflict(
                "busy",
                format!(
                    "{} {:?} kept changing; try again",
                    item.kind.as_str(),
                    item.key
                ),
            ))
        }};
    }
    match item.kind {
        Kind::Vm => {
            // VM 스펙 쓰기와 엇갈리지 않게 한다(이 노드의 검사·쓰기 잠금).
            let _lock = state.vm_lock.lock().await;
            // 할당량 있는 폴더로 옮기면 그 VM의 몫이 더해진다. 전용 CPU·hugepages VM은 복제·배포처럼 옮길 폴더에
            // `vm.dedicated`가 있어야 한다(계획 64 리뷰 2 N6).
            move_resource!(VmSpec, |r: &orbivisor_types::vm::Vm, spec: &VmSpec| {
                crate::lb_proxy::refuse_managed(r)?;
                crate::numa::require_privilege(
                    state,
                    principal,
                    orbivisor_types::numa::uses_host_resources(spec),
                    spec.folder,
                )?;
                crate::containers::check_privilege(state, principal, spec, None)?;
                crate::quota::precheck_vm(&state.cluster, Some((r.id, &r.spec)), spec)
            })
        }
        Kind::Network => {
            move_resource!(NetworkSpec, |_: &_, _: &NetworkSpec| Ok::<_, ApiError>(()))
        }
        Kind::StoragePool => {
            move_resource!(StoragePoolSpec, |_: &_, _: &StoragePoolSpec| Ok::<
                _,
                ApiError,
            >(
                ()
            ))
        }
        // 할당량 있는 폴더로 옮기면 Raft가 그 폴더의 라우터·유동 IP 수를 센다(409 `quota_exceeded`).
        Kind::Router => {
            move_resource!(orbivisor_types::router::RouterSpec, |_: &_, _: &_| Ok::<
                _,
                ApiError,
            >(
                ()
            ))
        }
        Kind::FloatingIp => {
            move_resource!(
                orbivisor_types::floating_ip::FloatingIpSpec,
                |_: &_, _: &_| Ok::<_, ApiError>(())
            )
        }
        // 할당량 있는 폴더로 옮기면 Raft가 그 폴더의 부하 분산기 수(바깥 VIP는 유동 IP 수도)를 센다(계획 67).
        Kind::LoadBalancer => {
            move_resource!(
                orbivisor_types::load_balancer::LoadBalancerSpec,
                |_: &_, _: &_| { Ok::<_, ApiError>(()) }
            )
        }
        Kind::NetworkMigration => {
            move_resource!(
                orbivisor_types::network_migration::NetworkMigrationSpec,
                |_: &_, _: &_| Ok::<_, ApiError>(())
            )
        }
        Kind::TlsCertificate => {
            move_resource!(
                orbivisor_types::tls_certificate::TlsCertificateSpec,
                |_: &_, _: &_| Ok::<_, ApiError>(())
            )
        }
        // 디스크 할당량이 있는 폴더로 옮기려면 크기 제한이 있어야 한다(계획 194 2부).
        Kind::SharedFolder => {
            move_resource!(orbivisor_types::share::ShareSpec, |_: &_, spec: &_| {
                crate::shares::check_limit(&state.cluster, spec)
            })
        }
        Kind::S3Bucket => {
            move_resource!(orbivisor_types::bucket::BucketSpec, |_: &_, spec: &_| {
                crate::buckets::check_limit(&state.cluster, spec)
            })
        }
        // 계획 102-3: 보안 그룹. 옛 노드는 그 `folder` 칸을 풀지 못한다.
        Kind::SecurityGroup => {
            require_feature(&state.cluster, orbivisor_types::node::SPACES_ONLY)?;
            move_resource!(
                orbivisor_types::security_group::SecurityGroupSpec,
                |_: &_, _: &_| Ok::<_, ApiError>(())
            )
        }
        // 계획 101: 호스트 폴더. 옛 노드는 노드·그룹의 `folder` 칸을 풀지 못한다. 공간 전용 그룹을 옮기면 새 폴더에서
        // 다른 전용 그룹과 겹치는지 다시 본다.
        Kind::Node => {
            require_feature(&state.cluster, FOLDER_HOSTS)?;
            move_resource!(orbivisor_types::node::NodeSpec, |_: &_, _: &_| Ok::<
                _,
                ApiError,
            >(
                ()
            ))
        }
        Kind::NodeGroup => {
            require_feature(&state.cluster, FOLDER_HOSTS)?;
            move_resource!(
                orbivisor_types::gpu::NodeGroupSpec,
                |r: &orbivisor_types::gpu::NodeGroup,
                 spec: &orbivisor_types::gpu::NodeGroupSpec| {
                    crate::node_groups::check(state, spec, Some(r.id))
                }
            )
        }
        _ => unreachable!("FolderKind::of"),
    }
}

/// 리소스를 이 폴더로 옮긴다(일괄, 항목마다 결과). 대상 폴더의 `inventory.move`와 항목마다 그 리소스(원본 쪽)의
/// `inventory.move`가 있어야 한다. 폴더 id 대신 `root`면 그 트리의 루트로 옮긴다(루트의 `inventory.move`). 항목의
/// 실패(볼 수 없으면 404, 권한 403, 다른 트리 400 — 공간은 모든 트리를 받는다)는 그 항목의 `error`에 담고 응답은 200이다.
/// `dry_run`이면(계획 83) 같은 검사만 하고 쓰지 않으며, 대상과 할당량 있는 조상의 전·후 사용량(`quota`, 대상이 폴더일
/// 때)과 옮기면 권한을 잃는 주체(`access`)를 붙인다.
#[utoipa::path(post, path = "/folders/{id}/members", tag = "folders",
    params(("id" = String, Path, description = "folder id, or root"), crate::network_migrations::DryRunQuery),
    request_body = MoveMembersRequest,
    responses((status = 200, body = MoveMembersResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn move_members(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(id): Path<String>,
    Query(query): Query<crate::network_migrations::DryRunQuery>,
    Json(req): Json<MoveMembersRequest>,
) -> Result<Json<MoveMembersResponse>, ApiError> {
    let dry = query.dry_run;
    require_feature(&state.cluster, FOLDERS)?;
    let dest = if id == "root" {
        state
            .authz
            .require_root(&principal, Privilege::InventoryMove)?;
        None
    } else {
        // 대상 폴더의 `inventory.move`는 경로표가 봤다.
        Some(lookup::<FolderSpec>(&state.cluster, &id)?)
    };
    let to = dest
        .as_ref()
        .map_or_else(|| "/".to_string(), |f| folder_path(&state.cluster, f.id));
    let mut items = Vec::with_capacity(req.items.len());
    let mut moved = Vec::new();
    let mut froms = Vec::new();
    // 미리 보기에 쓰는 옮길 항목: (종류, 열쇠, id, 옮기기 전 폴더)
    let mut planned: Vec<(Kind, String, Uuid, Option<Uuid>)> = Vec::new();
    let trust = TrustFolders::new(&state.cluster.list::<FolderSpec>()?.1);
    let to_trusted = trust.folder(dest.as_ref().map(|f| f.id)).is_some();
    for item in req.items {
        match move_one(&state, &principal, dest.as_ref(), &item, dry).await {
            Ok(m) => {
                if m.from != dest.as_ref().map(|f| f.id) {
                    planned.push((item.kind, item.key.clone(), m.id, m.from));
                }
                if let Some(e) = m.refused {
                    items.push(MoveResult {
                        kind: item.kind,
                        key: item.key,
                        ok: false,
                        error: Some(crate::error::ErrorBody {
                            code: e.code.to_string(),
                            message: e.message,
                            details: e.details,
                        }),
                    });
                    continue;
                }
                // 원본 폴더도 적는다(리뷰 1 S-M3 — `folder move vm web /F -> /G`).
                let from = m
                    .from
                    .map_or_else(|| "/".to_string(), |f| folder_path(&state.cluster, f));
                let dropped =
                    item.kind == Kind::Vm && !to_trusted && trust.folder(m.from).is_some();
                let note = if dropped {
                    " (trusted-hosts requirement dropped)"
                } else {
                    ""
                };
                moved.push(format!("{} {} {from}{note}", item.kind.as_str(), m.name));
                froms.push(m.from);
                items.push(MoveResult {
                    kind: item.kind,
                    key: item.key,
                    ok: true,
                    error: None,
                });
            }
            Err(e) => items.push(MoveResult {
                kind: item.kind,
                key: item.key,
                ok: false,
                error: Some(crate::error::ErrorBody {
                    code: e.code.to_string(),
                    message: e.message,
                    details: e.details,
                }),
            }),
        }
    }
    if !moved.is_empty() {
        audit.detail(format!("folder move {} -> {to}", moved.join(", ")));
        audit.folders(std::iter::once(dest.as_ref().map(|f| f.id)).chain(froms));
    }
    if !dry {
        return Ok(Json(MoveMembersResponse {
            items,
            quota: None,
            access: None,
        }));
    }
    audit.dry_run();
    let to_id = dest.as_ref().map(|f| f.id);
    let quota = match to_id {
        Some(d) => Some(crate::quota::preview_moves(
            &state,
            &principal,
            d,
            &planned.iter().map(|(_, _, id, _)| (*id, to_id)).collect(),
        )?),
        None => None,
    };
    let access = access_losses(&state, &principal, to_id, &planned)?;
    Ok(Json(MoveMembersResponse {
        items,
        quota,
        access: Some(access),
    }))
}

/// 옮기면 권한을 잃는 주체(계획 83 설계 §8, 리뷰 1 S-M4): 원본 자리에서 그 항목에 grant가 닿던 주체마다 원본과 대상
/// 자리의 권한을 견줘 빠지는 것이 있는 주체. 사용자는 유효 권한(전역 역할·그룹 grant 포함 — 대상 쪽에 그룹 grant가 있으면
/// 잃지 않는다), 그룹은 그 그룹 grant들의 권한 합이다. 알리는 권한은 그 가운데 부르는 사람이 볼 수 있는 원본 쪽 grant가
/// 주는 것만이고, 그것이 비면(그 주체의 원본 쪽 grant를 볼 수 없거나 잃는 것이 다 볼 수 없는 grant에서 오면) 수만
/// 센다. 전역 역할은 자리와 관계없어 잃지 않는다.
fn access_losses(
    state: &AppState,
    principal: &Principal,
    to: Option<Uuid>,
    planned: &[(Kind, String, Uuid, Option<Uuid>)],
) -> Result<Vec<AccessLoss>, ApiError> {
    use orbivisor_types::authz::{GrantSpec, PrincipalRef, PrivSet};
    use orbivisor_types::authz_eval::{chain_of, effective, reaches, role_privileges};
    // 항목마다 (주체, 빠지는 권한, 원본 쪽에서 닿던 그 주체의 grant와 그 권한)
    type Lost = Vec<(PrincipalRef, PrivSet, Vec<(GrantSpec, PrivSet)>)>;
    let lost: Vec<(usize, Lost)> = state.authz.with_snapshot(|snap| {
        planned
            .iter()
            .enumerate()
            .map(|(i, (kind, _, id, from))| {
                let at = |folder| AuthzTarget::Object {
                    kind: *kind,
                    id: *id,
                    folder,
                };
                let (src, dst) = (at(*from), at(to));
                let (cs, cd) = (chain_of(snap, &src), chain_of(snap, &dst));
                // 그룹 grant들이 자리에서 주는 권한
                let group_set = |g: Uuid, t: &AuthzTarget, chain: &[Uuid]| {
                    snap.grants
                        .iter()
                        .filter(|x| x.principal == PrincipalRef::Group { id: g })
                        .filter(|x| reaches(&x.target, x.propagate, t, chain))
                        .fold(PrivSet::EMPTY, |acc, x| {
                            acc | role_privileges(snap, &x.role)
                        })
                        .with_implied()
                };
                let mut out: Lost = Vec::new();
                for g in snap
                    .grants
                    .iter()
                    .filter(|g| reaches(&g.target, g.propagate, &src, &cs))
                {
                    let gave = role_privileges(snap, &g.role);
                    if let Some(row) = out.iter_mut().find(|(p, _, _)| *p == g.principal) {
                        row.2.push((g.clone(), gave));
                        continue;
                    }
                    let (before, after) = match g.principal {
                        PrincipalRef::User { id } => {
                            (effective(snap, id, &src), effective(snap, id, &dst))
                        }
                        PrincipalRef::Group { id } => {
                            (group_set(id, &src, &cs), group_set(id, &dst, &cd))
                        }
                    };
                    out.push((
                        g.principal,
                        before.difference(after),
                        vec![(g.clone(), gave)],
                    ));
                }
                out.retain(|(_, lost, _)| !lost.is_empty());
                (i, out)
            })
            .collect()
    })?;
    let index = state.authz.index(crate::authz::Subject::from(principal))?;
    let groups = crate::permissions::my_groups(state, principal.user)?;
    let mut out = Vec::new();
    for (i, rows) in lost {
        if rows.is_empty() {
            continue;
        }
        let (kind, key, _, _) = &planned[i];
        let mut loses = Vec::new();
        let mut hidden = 0;
        for (who, lost, grants) in rows {
            let seen = grants
                .iter()
                .filter(|(g, _)| {
                    crate::permissions::grant_visible(state, &index, principal.user, &groups, g)
                })
                .fold(PrivSet::EMPTY, |acc, (_, gave)| acc | *gave)
                .with_implied();
            let lost = lost & seen;
            if lost.is_empty() {
                hidden += 1;
                continue;
            }
            let name = match who {
                PrincipalRef::User { id } => state
                    .cluster
                    .get::<orbivisor_types::auth::UserSpec>(id)?
                    .map(|u| ("user", id, u.name)),
                PrincipalRef::Group { id } => state
                    .cluster
                    .get::<orbivisor_types::authz::GroupSpec>(id)?
                    .map(|g| ("group", id, g.name)),
            };
            if let Some((kind, id, name)) = name {
                loses.push(LostAccess {
                    kind: kind.into(),
                    id,
                    name,
                    lost_privileges: lost.iter().collect(),
                });
            }
        }
        out.push(AccessLoss {
            kind: *kind,
            key: key.clone(),
            loses,
            hidden,
        });
    }
    Ok(out)
}
