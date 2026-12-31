//! 종류에 상관없는 조회 핸들러와 공통 요청 형식, 풀·네트워크·노드 핸들러.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::header::IF_MATCH;
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError, Typed};
use orbivisor_types::alert::silence::{AlertSilenceSpec, AlertSilenceStatus};
use orbivisor_types::alert::{AlertRuleSpec, AlertRuleStatus};
use orbivisor_types::backup_job::{BackupJobSpec, BackupJobStatus};
use orbivisor_types::dr::{RecoveryPlanSpec, RecoveryPlanStatus};
use orbivisor_types::gpu::{GpuPoolSpec, GpuPoolStatus, NodeGroupSpec, NodeGroupStatus};
use orbivisor_types::ha_check::{HaCheckSpec, HaCheckStatus};
use orbivisor_types::key_provider::{KeyProviderSpec, KeyProviderStatus};
use orbivisor_types::network::{Network, NetworkSpec, NetworkStatus, USER_NETWORK};
use orbivisor_types::node::{Node, NodeRole, NodeSpec, NodeStatus};
use orbivisor_types::placement::{
    HaGroupSpec, HaGroupStatus, PlacementRuleSpec, PlacementRuleStatus,
};
use orbivisor_types::ransomware::{RansomwareIncidentSpec, RansomwareIncidentStatus};
use orbivisor_types::resource::{Resource, ResourceSpec, validate_name};
use orbivisor_types::security_group::{SecurityGroupSpec, SecurityGroupStatus};
use orbivisor_types::storage::{
    IscsiChap, NvmeAuth, PoolBackend, StoragePool, StoragePoolSpec, StoragePoolStatus,
    VolumeSnapshotSpec, VolumeSnapshotStatus, VolumeSpec, VolumeStatus, WipeMode,
};
use orbivisor_types::task::{TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::{VmSpec, VmStatus};
use orbivisor_types::vm_export::{VmExportSpec, VmExportStatus};
use orbivisor_types::vm_import::{VmImportSpec, VmImportStatus};
use orbivisor_types::vmware::{VmwareMigrationSpec, VmwareMigrationStatus};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{Action, Principal};
use crate::authz::{AuthzObject, Owned, Owners};
use crate::backups::check_no_backups;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::state::AppState;
use orbivisor_types::authz::Privilege;
use orbivisor_types::node::{CEPH_FS, FOLDERS, ISCSI_CHAP, SAN_CONNECT, VOLUME_WIPE};

/// 목록의 레이블 거르기(계획 88 §7.4) 문서: `?label=k=v`(여러 번 = 그리고), `?label=k`는 그 키가 있는 것. 읽기는
/// [`LabelFilter`]가 한다(같은 이름을 여러 번 받으려고 질의를 직접 읽는다).
#[derive(Debug, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[allow(dead_code)]
pub struct LabelQuery {
    /// `key=value` 또는 `key`(여러 번 줄 수 있다 — 모두 맞아야 한다)
    #[param(style = Form, explode, required = false)]
    pub label: Option<Vec<String>>,
}

/// 목록의 레이블 거르기(계획 88 §7.4): 질의의 `label`마다 (키, 값 — 없으면 키만)
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LabelFilter(Vec<(String, Option<String>)>);

impl LabelFilter {
    /// 질의 문자열에서 읽는다. 빈 키는 400.
    pub(crate) fn parse(query: Option<&str>) -> Result<Self, ApiError> {
        let mut out = Vec::new();
        for pair in query.unwrap_or_default().split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            if key != "label" {
                continue;
            }
            let value = percent_decode(value)
                .ok_or_else(|| ApiError::bad_request("label: invalid percent-encoding"))?;
            let (k, v) = match value.split_once('=') {
                Some((k, v)) => (k.to_string(), Some(v.to_string())),
                None => (value, None),
            };
            if k.is_empty() {
                return Err(ApiError::bad_request("label: give key=value or key"));
            }
            out.push((k, v));
        }
        Ok(Self(out))
    }

    /// 레이블 `labels`가 모든 조건에 맞는지(조건이 없으면 참)
    pub(crate) fn matches(&self, labels: &BTreeMap<String, String>) -> bool {
        self.0.iter().all(|(k, v)| match v {
            Some(v) => labels.get(k) == Some(v),
            None => labels.contains_key(k),
        })
    }
}

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for LabelFilter {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _: &S,
    ) -> Result<Self, ApiError> {
        Self::parse(parts.uri.query())
    }
}

/// 질의 값의 퍼센트 인코딩과 `+`(공백)를 푼다. 깨졌거나 UTF-8이 아니면 None
fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// 만들기의 이전 출처(VM·복구 계획만, 계획 80 리뷰 2). 서버가 `orbivisor.io/migrated-from` 레이블로 단다. 옛 노드는 이
/// 질의를 모르고 지나친다(레이블이 없을 뿐).
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MigratedFromQuery {
    /// 새 이전 마법사가 만든 것: VM은 `disk_image`, 복구 계획은 `orbivisor`
    #[param(inline)]
    pub migrated_from: Option<orbivisor_types::resource::MigratedFrom>,
}

impl MigratedFromQuery {
    /// 이 종류가 받는 값만(`allowed`) — 아니면 400
    pub fn check(
        &self,
        allowed: orbivisor_types::resource::MigratedFrom,
    ) -> Result<Option<orbivisor_types::resource::MigratedFrom>, ApiError> {
        match self.migrated_from {
            Some(from) if from != allowed => Err(ApiError::bad_request(format!(
                "migrated_from must be {} here",
                allowed.as_str()
            ))),
            from => Ok(from),
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateRequest<S> {
    pub name: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    pub spec: S,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateRequest<S> {
    /// 바꾼 뒤의 레이블 전체. 없거나 `null`이면 레이블이 없다(GET은 빈 레이블을 빼므로 읽어 다시 쓰는 클라이언트가
    /// `null`을 보낼 수 있다).
    #[serde(default, deserialize_with = "null_as_empty")]
    pub labels: BTreeMap<String, String>,
    pub spec: S,
}

/// `null`을 빈 레이블로 받는다.
fn null_as_empty<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    Ok(Option::<BTreeMap<String, String>>::deserialize(d)?.unwrap_or_default())
}

/// 목록과 그 목록이 반영하는 revision. `GET /api/v1/watch?since=<revision>`으로 이어서 구독한다.
#[derive(Debug, Serialize, ToSchema)]
pub struct List<T> {
    pub revision: u64,
    pub items: Vec<T>,
}

/// 경로의 `{key}`는 id(UUID)나 이름이다.
pub fn lookup<S: ResourceSpec>(cluster: &Cluster, key: &str) -> Result<Typed<S>, ApiError> {
    let found = match Uuid::try_parse(key) {
        Ok(id) => cluster.get::<S>(id)?,
        Err(_) => cluster.get_by_name::<S>(key)?,
    };
    found.ok_or_else(|| ApiError::not_found(format!("{} {key:?} not found", S::KIND.as_str())))
}

/// `If-Match: <revision>` (따옴표로 감싸도 된다). 없으면 revision을 확인하지 않는다.
pub fn if_match(headers: &HeaderMap) -> Result<Option<u64>, ApiError> {
    let Some(value) = headers.get(IF_MATCH) else {
        return Ok(None);
    };
    value
        .to_str()
        .ok()
        .and_then(|v| v.trim().trim_matches('"').parse().ok())
        .map(Some)
        .ok_or_else(|| ApiError::bad_request("If-Match must be a resource revision"))
}

/// 경로에서 id와 이름을 구분할 수 있도록 UUID 모양의 이름은 받지 않는다.
pub fn check_name(name: &str) -> Result<(), ApiError> {
    validate_name(name).map_err(|e| ApiError::bad_request(e.to_string()))?;
    if Uuid::try_parse(name).is_ok() {
        return Err(ApiError::bad_request(format!(
            "invalid name {name:?}: names must not look like an id"
        )));
    }
    Ok(())
}

/// 응답으로 내기 전에 리소스에서 가릴 것을 가린다(`public` — 묻는 주체와 그 리소스의 주인에 따라 다를 수 있다).
type Public<S> = fn(&AppState, &Principal, &Owned, &mut Typed<S>);

/// 목록과 조회가 권한을 보는 법(계획 62)
pub(crate) trait Visible: ResourceSpec {
    /// 폴더를 따르는 종류면 참: 목록은 항목마다 거르고, 조회는 경로표가 객체를 본다. 거짓이면 루트 종류다(종류 단위
    /// 루트 확인).
    const SCOPED: bool;
    /// 주인 표(`Owners`)가 있어야 주인을 안다(볼륨·백업·Task).
    const NEEDS_OWNERS: bool = false;

    /// 항목의 주인. 루트 종류는 쓰지 않는다.
    fn owned(_owners: &Owners, _item: &Typed<Self>) -> Owned {
        Owned::cluster()
    }

    /// 항목 하나의 주인(조회). 주인 표를 다 뜨지 않아도 되면 바꾼다.
    fn owned_one(state: &AppState, item: &Typed<Self>) -> Result<Owned, ApiError> {
        Ok(Self::owned(&owners_for::<Self>(state)?, item))
    }
}

macro_rules! root_kinds {
    ($($spec:ty),*) => {$(
        impl Visible for $spec {
            const SCOPED: bool = false;
        }
    )*};
}

root_kinds!(
    VmwareMigrationSpec,
    BackupJobSpec,
    HaGroupSpec,
    HaCheckSpec,
    AlertRuleSpec,
    AlertSilenceSpec,
    PlacementRuleSpec,
    RecoveryPlanSpec,
    GpuPoolSpec,
    KeyProviderSpec
);

macro_rules! in_folder {
    ($($spec:ty),*) => {$(
        impl Visible for $spec {
            const SCOPED: bool = true;

            fn owned(_owners: &Owners, item: &Typed<Self>) -> Owned {
                Owned::object(AuthzObject::authz_target(item))
            }
        }
    )*};
}

in_folder!(
    VmSpec,
    NetworkSpec,
    StoragePoolSpec,
    NodeSpec,
    NodeGroupSpec,
    SecurityGroupSpec
);

impl Visible for VolumeSpec {
    const SCOPED: bool = true;
    const NEEDS_OWNERS: bool = true;

    fn owned(owners: &Owners, item: &Typed<Self>) -> Owned {
        Owned::object(owners.volume(
            &item.name,
            &item.spec.pool,
            item.spec.content == orbivisor_types::storage::VolumeContent::Iso,
        ))
    }

    fn owned_one(state: &AppState, item: &Typed<Self>) -> Result<Owned, ApiError> {
        Ok(Owned::object(Owners::around_volume(
            &state.cluster,
            &crate::authz::VolumeSpecRef::of(&item.name, &item.spec),
        )?))
    }
}

/// 볼륨 스냅샷(계획 88)은 그 볼륨의 풀을 따른다.
impl Visible for VolumeSnapshotSpec {
    const SCOPED: bool = true;
    const NEEDS_OWNERS: bool = true;

    fn owned(owners: &Owners, item: &Typed<Self>) -> Owned {
        Owned::object(owners.volume_snapshot(item.id))
    }

    fn owned_one(state: &AppState, item: &Typed<Self>) -> Result<Owned, ApiError> {
        Ok(Owned::object(Owners::around_volume_snapshot(
            &state.cluster,
            item.spec.volume,
        )?))
    }
}

impl Visible for VmImportSpec {
    const SCOPED: bool = true;

    fn owned(_owners: &Owners, item: &Typed<Self>) -> Owned {
        Owned::object(Owners::import(item.id))
    }
}

/// 내보내기(계획 72)는 VM을 따른다(지운 VM이면 루트).
impl Visible for VmExportSpec {
    const SCOPED: bool = true;
    const NEEDS_OWNERS: bool = true;

    fn owned(owners: &Owners, item: &Typed<Self>) -> Owned {
        Owned::object(owners.vm(item.spec.vm))
    }

    fn owned_one(state: &AppState, item: &Typed<Self>) -> Result<Owned, ApiError> {
        Ok(Owned::object(Owners::around_export(
            &state.cluster,
            item.spec.vm,
        )?))
    }
}

/// 랜섬웨어 사건(계획 203)은 그 VM을 볼 수 있는 사람이 본다.
impl Visible for RansomwareIncidentSpec {
    const SCOPED: bool = true;
    const NEEDS_OWNERS: bool = true;

    fn owned(owners: &Owners, item: &Typed<Self>) -> Owned {
        Owned::object(owners.vm(item.spec.vm))
    }
}

impl Visible for TaskSpec {
    const SCOPED: bool = true;
    const NEEDS_OWNERS: bool = true;

    fn owned(owners: &Owners, item: &Typed<Self>) -> Owned {
        owners.task(&item.spec)
    }

    fn owned_one(state: &AppState, item: &Typed<Self>) -> Result<Owned, ApiError> {
        Ok(Owners::around_task(&state.cluster, &item.spec)?.task(&item.spec))
    }
}

/// 주인 표(필요한 종류만 뜬다)
fn owners_for<S: Visible>(state: &AppState) -> Result<Owners, ApiError> {
    if S::NEEDS_OWNERS {
        Owners::load(&state.cluster)
    } else {
        Ok(Owners::default())
    }
}

/// `items` 가운데 `principal`이 볼 수 있는 것(목록과 같은 거르기, 순서 그대로)
pub(crate) fn visible<S: Visible>(
    state: &AppState,
    principal: &Principal,
    items: Vec<Typed<S>>,
) -> Result<Vec<Typed<S>>, ApiError> {
    if !S::SCOPED {
        return match state.authorize(principal, Action::Read, S::KIND) {
            Ok(()) => Ok(items),
            Err(_) => Ok(Vec::new()),
        };
    }
    let owners = owners_for::<S>(state)?;
    state
        .authz
        .filter_by(principal, items, |i| S::owned(&owners, i))
}

fn list<S: Visible>(
    state: &AppState,
    principal: &Principal,
    labels: &LabelFilter,
    public: Public<S>,
) -> Result<Json<List<Typed<S>>>, ApiError> {
    if !S::SCOPED {
        state.authorize(principal, Action::Read, S::KIND)?;
    }
    let (revision, mut items) = state.cluster.list::<S>()?;
    items.retain(|i| labels.matches(&i.labels));
    let owners = owners_for::<S>(state)?;
    let mut items: Vec<(Owned, Typed<S>)> = items
        .into_iter()
        .map(|i| (S::owned(&owners, &i), i))
        .collect();
    if S::SCOPED {
        items = state
            .authz
            .filter_by(principal, items, |(owned, _)| *owned)?;
    }
    let items = items
        .into_iter()
        .map(|(owned, mut item)| {
            public(state, principal, &owned, &mut item);
            item
        })
        .collect();
    Ok(Json(List { revision, items }))
}

fn get<S: Visible>(
    state: &AppState,
    principal: &Principal,
    key: &str,
    public: Public<S>,
) -> Result<Json<Typed<S>>, ApiError> {
    if !S::SCOPED {
        state.authorize(principal, Action::Read, S::KIND)?;
    }
    // 폴더를 따르는 종류는 경로표가 이 객체를 볼 수 있는지 봤다.
    let mut item = lookup::<S>(&state.cluster, key)?;
    let owned = S::owned_one(state, &item)?;
    public(state, principal, &owned, &mut item);
    Ok(Json(item))
}

/// 종류별 목록·조회 핸들러. OpenAPI 문서에 종류마다 경로가 따로 필요해 제네릭 핸들러 대신 쓴다. 마지막 인자는 응답에서
/// 가릴 것을 가리는 함수다(상태·묻는 주체·주인·리소스, 없으면 그대로).
macro_rules! list_and_get {
    ($list:ident, $get:ident, $spec:ident, $status:ident, $path:literal, $item_path:literal, $tag:literal) => {
        list_and_get!($list, $get, $spec, $status, $path, $item_path, $tag, |_, _, _, _| {});
    };
    ($list:ident, $get:ident, $spec:ident, $status:ident, $path:literal, $item_path:literal, $tag:literal, $public:expr) => {
        #[utoipa::path(get, path = $path, tag = $tag, params(LabelQuery), responses(
                                    (status = 200, body = List<Resource<$spec, $status>>),
                                    (status = "4XX", body = crate::error::ErrorBody),
                                ))]
        pub async fn $list(
            State(state): State<Arc<AppState>>,
            principal: Principal,
            labels: LabelFilter,
        ) -> Result<Json<List<Resource<$spec, $status>>>, ApiError> {
            list::<$spec>(&state, &principal, &labels, $public)
        }

        #[utoipa::path(get, path = $item_path, tag = $tag,
                                    params(("key" = String, Path, description = "id or name")),
                                    responses(
                                        (status = 200, body = Resource<$spec, $status>),
                                        (status = "4XX", body = crate::error::ErrorBody),
                                    ))]
        pub async fn $get(
            State(state): State<Arc<AppState>>,
            principal: Principal,
            Path(key): Path<String>,
        ) -> Result<Json<Resource<$spec, $status>>, ApiError> {
            get::<$spec>(&state, &principal, &key, $public)
        }
    };
}

list_and_get!(
    list_nodes,
    get_node,
    NodeSpec,
    NodeStatus,
    "/nodes",
    "/nodes/{key}",
    "nodes"
);
list_and_get!(
    list_pools,
    get_pool,
    StoragePoolSpec,
    StoragePoolStatus,
    "/storage-pools",
    "/storage-pools/{key}",
    "storage",
    // iSCSI CHAP 비밀은 쓰기만(계획 91)
    |_, _, _, pool| crate::pools::redact(&mut pool.spec)
);
list_and_get!(
    list_volumes,
    get_volume,
    VolumeSpec,
    VolumeStatus,
    "/volumes",
    "/volumes/{key}",
    "storage",
    // 감싼 DEK는 보이지 않는다(계획 103)
    |_, _, _, v| if let Some(e) = v.spec.encryption.as_mut() {
        e.redact()
    }
);
list_and_get!(
    list_key_providers,
    get_key_provider,
    KeyProviderSpec,
    KeyProviderStatus,
    "/key-providers",
    "/key-providers/{key}",
    "key-providers",
    // KMIP 클라이언트 키는 쓰기만(계획 103)
    |_, _, _, p| p.spec.redact()
);
list_and_get!(
    list_volume_snapshots,
    get_volume_snapshot,
    VolumeSnapshotSpec,
    VolumeSnapshotStatus,
    "/volume-snapshots",
    "/volume-snapshots/{key}",
    "storage"
);
list_and_get!(
    list_vms,
    get_vm,
    VmSpec,
    VmStatus,
    "/vms",
    "/vms/{key}",
    "vms",
    |state, principal, owned, vm| crate::vms::mask_spec(
        state,
        principal,
        owned.target,
        &mut vm.spec
    )
);
list_and_get!(
    list_networks,
    get_network,
    NetworkSpec,
    NetworkStatus,
    "/networks",
    "/networks/{key}",
    "networks"
);
list_and_get!(
    list_security_groups,
    get_security_group,
    SecurityGroupSpec,
    SecurityGroupStatus,
    "/security-groups",
    "/security-groups/{key}",
    "security-groups",
    |state, _, _, group| crate::security_groups::count_nics(state, group)
);
list_and_get!(
    list_backup_jobs,
    get_backup_job,
    BackupJobSpec,
    BackupJobStatus,
    "/backup-jobs",
    "/backup-jobs/{key}",
    "backups"
);
list_and_get!(
    list_vm_imports,
    get_vm_import,
    VmImportSpec,
    VmImportStatus,
    "/vm-imports",
    "/vm-imports/{key}",
    "vm-imports"
);
list_and_get!(
    list_vm_exports,
    get_vm_export,
    VmExportSpec,
    VmExportStatus,
    "/vm-exports",
    "/vm-exports/{key}",
    "vm-exports"
);
list_and_get!(
    list_ransomware_incidents,
    get_ransomware_incident,
    RansomwareIncidentSpec,
    RansomwareIncidentStatus,
    "/ransomware-incidents",
    "/ransomware-incidents/{key}",
    "backups"
);
// VMware 이전 계획(계획 72 — 루트 종류, `system.read`)
list_and_get!(
    list_vmware_migrations,
    get_vmware_migration,
    VmwareMigrationSpec,
    VmwareMigrationStatus,
    "/vmware-migrations",
    "/vmware-migrations/{key}",
    "vmware"
);
// DR 복구 계획(계획 76 — 루트 종류, `cluster.read`)
list_and_get!(
    list_dr_plans,
    get_dr_plan,
    RecoveryPlanSpec,
    RecoveryPlanStatus,
    "/dr-plans",
    "/dr-plans/{key}",
    "dr"
);
list_and_get!(
    list_ha_groups,
    get_ha_group,
    HaGroupSpec,
    HaGroupStatus,
    "/ha-groups",
    "/ha-groups/{key}",
    "ha"
);
list_and_get!(
    list_ha_checks,
    get_ha_check,
    HaCheckSpec,
    HaCheckStatus,
    "/ha-checks",
    "/ha-checks/{key}",
    "ha"
);
list_and_get!(
    list_alert_rules,
    get_alert_rule,
    AlertRuleSpec,
    AlertRuleStatus,
    "/alert-rules",
    "/alert-rules/{key}",
    "alerts",
    // 응답에만 평가 자리와 식 한 줄(계획 82)
    |_, _, _, rule| rule.status.describe(&rule.spec)
);
// 경보 무음(계획 111-2 — 루트, `alert.read`)
list_and_get!(
    list_alert_silences,
    get_alert_silence,
    AlertSilenceSpec,
    AlertSilenceStatus,
    "/alert-silences",
    "/alert-silences/{key}",
    "alerts"
);
list_and_get!(
    list_placement_rules,
    get_placement_rule,
    PlacementRuleSpec,
    PlacementRuleStatus,
    "/placement-rules",
    "/placement-rules/{key}",
    "ha"
);
// GPU 풀·노드 그룹(계획 94-7 — 루트 종류, `cluster.read`)
list_and_get!(
    list_gpu_pools,
    get_gpu_pool,
    GpuPoolSpec,
    GpuPoolStatus,
    "/gpu-pools",
    "/gpu-pools/{key}",
    "gpu"
);
list_and_get!(
    list_node_groups,
    get_node_group,
    NodeGroupSpec,
    NodeGroupStatus,
    "/node-groups",
    "/node-groups/{key}",
    "gpu"
);
list_and_get!(
    list_tasks,
    get_task,
    TaskSpec,
    TaskStatus,
    "/tasks",
    "/tasks/{key}",
    "tasks",
    |state, principal, owned, task| crate::volumes::public_task(
        task,
        crate::vms::writes_vm(state, principal, owned.target)
    )
);

#[utoipa::path(post, path = "/storage-pools", tag = "storage",
    request_body = CreateRequest<StoragePoolSpec>,
    responses((status = 201, body = Resource<StoragePoolSpec, StoragePoolStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_pool(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<CreateRequest<serde_json::Value>>,
) -> Result<(StatusCode, Json<StoragePool>), ApiError> {
    check_name(&req.name)?;
    // `shared`를 적었는지 알아야 하므로 spec은 JSON 값으로 받아 읽는다.
    let shared_given = req.spec.get("shared").is_some();
    let mut spec: StoragePoolSpec = serde_json::from_value(req.spec)
        .map_err(|e| ApiError::bad_request(format!("spec: {e}")))?;
    // 폴더는 모든 노드가 알아야 쓴다(기능 검사가 권한 검사보다 먼저다).
    if spec.folder.is_some() {
        require_feature(&state.cluster, FOLDERS)?;
    }
    // iSCSI CHAP·추가 포털은 모든 노드가 알아야 받는다(계획 91 — 옛 노드는 새 칸이 든 풀을 풀지 못한다).
    if let PoolBackend::LvmShared { iscsi: Some(t), .. } = &spec.backend
        && t.extended()
    {
        require_feature(&state.cluster, ISCSI_CHAP)?;
    }
    // NVMe 접속(계획 181)도 옛 노드는 풀지 못한다.
    if matches!(&spec.backend, PoolBackend::LvmShared { nvme: Some(_), .. }) {
        require_feature(&state.cluster, SAN_CONNECT)?;
    }
    // CephFS(계획 194)도 옛 노드는 풀지 못한다.
    if matches!(&spec.backend, PoolBackend::Cephfs { .. }) {
        require_feature(&state.cluster, CEPH_FS)?;
    }
    // 지울 때 지우기는 모든 노드가 알아야 받는다(계획 127-5 — 옛 노드는 풀의 새 칸을 풀지 못한다).
    if !spec.wipe_on_delete.is_none() {
        require_feature(&state.cluster, VOLUME_WIPE)?;
    }
    // 백업 잠금 정책은 모든 노드가 알아야 받는다(계획 78).
    crate::backup_locks::check_policy(&state, &principal, "", None, spec.backup_lock_days)?;
    state.authz.require_new(
        &principal,
        Privilege::StorageConfig,
        StoragePoolSpec::KIND,
        spec.folder,
    )?;
    // 풀의 백엔드는 노드의 경로·VG·데이터셋·Ceph·NFS를 가리킨다: 만들기는 루트 `cluster.admin`이다(폴더의
    // `storage.config`는 있는 풀의 바꾸기·지우기만, 리뷰 1).
    require_host_admin(&state, &principal, "creating a storage pool")?;
    check_pool_spec(&state.cluster, &mut spec, shared_given)?;
    let mut pool = Resource::new(req.name, spec);
    pool.labels = req.labels;
    pool.revision = state.cluster.create(&pool).await?;
    crate::pools::redact(&mut pool.spec);
    Ok((StatusCode::CREATED, Json(pool)))
}

/// 노드의 자원(경로·장치·브리지)을 가리키는 쓰기: 루트 `cluster.admin`이 없으면 403.
pub(crate) fn require_host_admin(
    state: &AppState,
    principal: &Principal,
    what: &str,
) -> Result<(), ApiError> {
    if state.authz.allows(
        principal,
        Privilege::ClusterAdmin,
        orbivisor_types::authz_eval::AuthzTarget::Root,
    ) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "forbidden",
        format!("{what} needs cluster.admin: it points at host paths, devices or bridges"),
    ))
}

/// 풀 spec의 값을 검사하고 늘 공유인 백엔드(NFS·CephFS·RBD·공유 LVM)의 `shared`를 채운다. `shared_given`은 요청이
/// `shared`를 적었는지다. 풀 만들기 API와 Ceph 풀 등록 Task가 함께 쓴다.
pub(crate) fn check_pool_spec(
    cluster: &Cluster,
    spec: &mut StoragePoolSpec,
    shared_given: bool,
) -> Result<(), ApiError> {
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    // NFS·CephFS·RBD·공유 LVM 풀은 늘 공유다. `shared`가 없으면 true로 두고 false면 거절한다.
    let always_shared = match spec.backend {
        PoolBackend::Nfs { .. } => Some("nfs"),
        PoolBackend::Cephfs { .. } => Some("cephfs"),
        PoolBackend::Rbd { .. } => Some("rbd"),
        PoolBackend::LvmShared { .. } => Some("lvm-shared"),
        PoolBackend::Dir { .. } | PoolBackend::LvmThin { .. } | PoolBackend::Zfs { .. } => None,
    };
    if let Some(kind) = always_shared {
        if shared_given && !spec.shared {
            return Err(ApiError::bad_request(format!(
                "{kind} pools are always shared"
            )));
        }
        spec.shared = true;
    }
    // LVM-thin·ZFS 풀은 노드 로컬이다.
    if matches!(spec.backend, PoolBackend::LvmThin { .. }) && spec.shared {
        return Err(ApiError::bad_request(
            "lvm-thin pools are node-local; shared must be false",
        ));
    }
    if matches!(spec.backend, PoolBackend::Zfs { .. }) && spec.shared {
        return Err(ApiError::bad_request(
            "zfs pools are node-local; shared must be false",
        ));
    }
    for node in &spec.nodes {
        if cluster.get::<NodeSpec>(*node)?.is_none() {
            return Err(ApiError::bad_request(format!("node {node} not found")));
        }
    }
    Ok(())
}

/// 볼륨이나 공유 폴더, 백업이 남아 있으면 409 `pool_in_use`
#[utoipa::path(delete, path = "/storage-pools/{key}", tag = "storage",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_pool(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let pool = lookup::<StoragePoolSpec>(&state.cluster, &key)?;
    let (_, volumes) = state.cluster.list::<VolumeSpec>()?;
    if let Some(v) = volumes.iter().find(|v| v.spec.pool == pool.name) {
        return Err(ApiError::conflict(
            "pool_in_use",
            format!("pool {:?} still has volume {:?}", pool.name, v.name),
        ));
    }
    let (_, shares) = state.cluster.list::<orbivisor_types::share::ShareSpec>()?;
    if let Some(s) = shares.iter().find(|s| s.spec.pool == pool.name) {
        return Err(ApiError::conflict(
            "pool_in_use",
            format!("pool {:?} still has shared folder {:?}", pool.name, s.name),
        ));
    }
    check_no_backups(&state, &pool)?;
    crate::vm_exports::check_no_exports(&state, &pool)?;
    state
        .cluster
        .delete::<StoragePoolSpec>(pool.id, if_match(&headers)?)
        .await?;
    crate::permissions::drop_orphans(&state.cluster).await;
    Ok(StatusCode::NO_CONTENT)
}

/// 풀에서 바꿀 수 있는 값: 디렉터리 풀의 `shared`, dir·NFS 풀의 `backups`, 백업 풀의 잠금 정책 `backup_lock_days`, iSCSI 공유
/// LVM 풀의 CHAP·추가 포털(계획 91), 지울 때 지우기 `wipe_on_delete`(계획 127-5). 적지 않은 값은 그대로 둔다.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PoolPatch {
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub shared: Option<bool>,
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub backups: Option<bool>,
    /// 백업 잠금 정책 날 수(계획 78, 1~3650, 백업 풀만). 늘리기만 된다 — 줄이거나 `null`로 끄면 409 `lock_policy_decrease`.
    #[serde(default, deserialize_with = "crate::backup_jobs::present")]
    #[schema(value_type = Option<u32>, nullable, minimum = 1, maximum = 3650)]
    pub backup_lock_days: Option<Option<u32>>,
    /// iSCSI CHAP 자격 통째(계획 91 — 비밀 포함, `null`이면 끔). 노드는 다음 확인에서 노드 기록의 인증을 바꾸지만 있는 세션은
    /// 끊지 않는다(다음 다시 로그인부터 새 자격). 루트 `cluster.admin`, 기능 `iscsi-chap`.
    #[serde(default, deserialize_with = "crate::backup_jobs::present")]
    #[schema(value_type = Option<IscsiChap>, nullable)]
    pub iscsi_chap: Option<Option<IscsiChap>>,
    /// 더 로그인할 iSCSI 포털 목록 통째(계획 91 — 빈 목록이면 `portal` 하나만). 목록에서 뺀 포털의 세션은 끊지 않는다.
    /// 루트 `cluster.admin`, 기능 `iscsi-chap`.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub iscsi_portals: Option<Vec<String>>,
    /// NVMe 인증 키 통째(계획 181 — `null`이면 끔). 붙어 있는 연결은 끊지 않고 다음에 붙을 때부터 새 키를 쓴다. 루트
    /// `cluster.admin`, 기능 `san-connect`.
    #[serde(default, deserialize_with = "crate::backup_jobs::present")]
    #[schema(value_type = Option<NvmeAuth>, nullable)]
    pub nvme_auth: Option<Option<NvmeAuth>>,
    /// 붙을 NVMe 포털 목록 통째(계획 181). 목록에서 뺀 포털의 연결은 끊지 않는다. 루트 `cluster.admin`, 기능 `san-connect`.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub nvme_portals: Option<Vec<String>>,
    /// 볼륨을 지울 때 남은 데이터를 지우는 방법(계획 127-5). `none`이 아닌 값은 모든 노드가 `volume-wipe`를 알아야 한다.
    /// 낮추기(`zero` → `discard` → `none`)는 루트 `cluster.admin`만 한다(403).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub wipe_on_delete: Option<WipeMode>,
}

/// 지우기 방법의 세기: 낮추기에는 루트 `cluster.admin`이 든다.
pub(crate) fn wipe_strength(mode: WipeMode) -> u8 {
    match mode {
        WipeMode::None => 0,
        WipeMode::Discard => 1,
        WipeMode::Zero => 2,
    }
}

/// 디렉터리 풀의 `shared`(다른 백엔드는 400, 루트 `cluster.admin`)와 백업 풀 표시 `backups`(dir·NFS 풀만 켤 수
/// 있다)를 바꾼다. 둘 다 없으면 400이다. 로컬 → 공유는 언제나 된다. 공유 → 로컬은 풀의 볼륨을 쓰는 VM이 그
/// 볼륨을 만든 노드가 아닌 노드에 있거나 끝나지 않은 마이그레이션 Task가 있으면 409 `pool_in_use`다.
/// 백업이 남은 풀의 `backups`를 끄거나 `shared`를 바꾸면 409 `pool_in_use`다. 같은 값이면 쓰지 않고
/// 그대로 200이다. 백업 잠금 정책(`backup_lock_days`, 계획 78)은 늘리기·켜기만 되고(줄이기·끄기 409 `lock_policy_decrease`)
/// 모든 노드가 `backup-locks`를 알아야 한다(409 `cluster_upgrading`). iSCSI 공유 LVM 풀의 CHAP(`iscsi_chap` 통째·`null`)·추가 포털
/// (`iscsi_portals`, 계획 91)은 루트 `cluster.admin`이고 모든 노드가 `iscsi-chap`을 알아야 한다. NVMe의 `nvme_auth`·`nvme_portals`
/// (계획 181)도 같고 기능은 `san-connect`다. 응답에 비밀은 없다.
#[utoipa::path(patch, path = "/storage-pools/{key}", tag = "storage",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = PoolPatch,
    responses((status = 200, body = Resource<StoragePoolSpec, StoragePoolStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_pool(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: crate::audit::AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<PoolPatch>,
) -> Result<Json<StoragePool>, ApiError> {
    let iscsi_change = req.iscsi_chap.is_some() || req.iscsi_portals.is_some();
    let nvme_change = req.nvme_auth.is_some() || req.nvme_portals.is_some();
    if req.shared.is_none()
        && req.backups.is_none()
        && req.backup_lock_days.is_none()
        && req.wipe_on_delete.is_none()
        && !iscsi_change
        && !nvme_change
    {
        return Err(ApiError::bad_request(
            "give shared, backups, backup_lock_days, iscsi_chap, iscsi_portals, nvme_auth, nvme_portals or wipe_on_delete",
        ));
    }
    if req.wipe_on_delete.is_some_and(|m| !m.is_none()) {
        require_feature(&state.cluster, VOLUME_WIPE)?;
    }
    // iSCSI 칸(계획 91): 모든 노드가 알아야 하고(기능 검사가 권한 검사보다 먼저다), 노드가 그 자격으로 외부 장치에 붙으므로 풀
    // 만들기와 같은 루트 `cluster.admin`이다.
    if iscsi_change {
        require_feature(&state.cluster, ISCSI_CHAP)?;
        require_host_admin(
            &state,
            &principal,
            "changing the iscsi login of a storage pool",
        )?;
    }
    if nvme_change {
        require_feature(&state.cluster, SAN_CONNECT)?;
        require_host_admin(
            &state,
            &principal,
            "changing the nvme connection of a storage pool",
        )?;
    }
    let expected = if_match(&headers)?;
    // VM 옮기기·마이그레이션 요청의 검사와 엇갈리지 않게 한다.
    let _lock = state.vm_lock.lock().await;
    for _ in 0..10 {
        let pool = lookup::<StoragePoolSpec>(&state.cluster, &key)?;
        if let Some(expected) = expected
            && expected != pool.revision
        {
            return Err(ClusterError::Rejected(Rejection::RevisionMismatch {
                expected,
                actual: pool.revision,
            })
            .into());
        }
        let fixed = match pool.spec.backend {
            PoolBackend::Dir { .. } => None,
            PoolBackend::Nfs { .. } => Some("nfs pools are always shared"),
            PoolBackend::Cephfs { .. } => Some("cephfs pools are always shared"),
            PoolBackend::Rbd { .. } => Some("rbd pools are always shared"),
            PoolBackend::LvmShared { .. } => Some("lvm-shared pools are always shared"),
            PoolBackend::LvmThin { .. } => Some("lvm-thin pools are always node-local"),
            PoolBackend::Zfs { .. } => Some("zfs pools are always node-local"),
        };
        if let Some(why) = fixed.filter(|_| req.shared.is_some()) {
            return Err(ApiError::bad_request(format!(
                "only dir pools can change shared; {why}"
            )));
        }
        let mut spec = pool.spec.clone();
        if iscsi_change {
            let PoolBackend::LvmShared {
                iscsi: Some(target),
                ..
            } = &mut spec.backend
            else {
                return Err(ApiError::bad_request(
                    "only lvm-shared pools with iscsi can change iscsi_chap or iscsi_portals",
                ));
            };
            if let Some(chap) = &req.iscsi_chap {
                target.chap = chap.clone();
            }
            if let Some(portals) = &req.iscsi_portals {
                target.portals = portals.clone();
            }
        }
        if nvme_change {
            let PoolBackend::LvmShared {
                nvme: Some(target), ..
            } = &mut spec.backend
            else {
                return Err(ApiError::bad_request(
                    "only lvm-shared pools with nvme can change nvme_auth or nvme_portals",
                ));
            };
            if let Some(auth) = &req.nvme_auth {
                target.auth = auth.clone();
            }
            if let Some(portals) = &req.nvme_portals {
                target.portals = portals.clone();
            }
        }
        spec.shared = req.shared.unwrap_or(spec.shared);
        spec.backups = req.backups.unwrap_or(spec.backups);
        if let Some(days) = req.backup_lock_days {
            spec.backup_lock_days = days;
        }
        if let Some(mode) = req.wipe_on_delete {
            spec.wipe_on_delete = mode;
        }
        crate::backup_locks::check_policy(
            &state,
            &principal,
            &format!("storage pool {:?}", pool.name),
            pool.spec.backup_lock_days,
            spec.backup_lock_days,
        )?;
        // `shared`는 모든 노드가 같은 파일을 본다는 호스트 구성의 주장이라(마이그레이션·HA가 믿는다) 풀 만들기처럼
        // 루트 `cluster.admin`이다(리뷰 2 N11). `backups`는 그 풀의 `storage.config`(경로표)로 충분하다.
        if spec.shared != pool.spec.shared {
            state
                .authz
                .require_root(&principal, Privilege::ClusterAdmin)?;
        }
        // 지우기(계획 127-5)는 풀의 `storage.config`로 올리기만(`none` → `discard` → `zero`) 된다. 낮추기는 지운 볼륨의
        // 데이터를 남기는 일이라 루트 `cluster.admin`이다(백업 잠금 정책이 늘리기만 되는 것과 같은 생각).
        if wipe_strength(spec.wipe_on_delete) < wipe_strength(pool.spec.wipe_on_delete) {
            state
                .authz
                .require_root(&principal, Privilege::ClusterAdmin)?;
        }
        spec.validate()
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        if spec == pool.spec {
            let mut pool = pool;
            crate::pools::redact(&mut pool.spec);
            return Ok(Json(pool));
        }
        // 공유가 아닌 풀의 백업은 쓴 노드에만 있다(`status.node`). 공유 여부를 바꾸면 그 기록이 틀린다.
        if (pool.spec.backups && !spec.backups) || pool.spec.shared != spec.shared {
            check_no_backups(&state, &pool)?;
        }
        let to_local = pool.spec.shared && !spec.shared;
        if to_local {
            check_pool_local(&state, &pool)?;
        }
        match state
            .cluster
            .update_spec(pool.id, Some(pool.revision), pool.labels.clone(), &spec)
            .await
        {
            Ok(_) => {}
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. }))
                if expected.is_none() =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        }
        if spec.wipe_on_delete != pool.spec.wipe_on_delete {
            audit.detail(format!(
                "wipe_on_delete {} -> {}",
                pool.spec.wipe_on_delete.as_str(),
                spec.wipe_on_delete.as_str()
            ));
        }
        let written = lookup::<StoragePoolSpec>(&state.cluster, &pool.id.to_string())?;
        // `vm_lock`은 이 노드의 요청만 막는다. 검사와 쓰기 사이에 다른 노드가 VM을 옮기거나
        // 마이그레이션을 시작했을 수 있으니 다시 보고, 이제 안 되면 공유로 되돌린다(그 사이 누가 풀을
        // 바꿨으면 그 값을 둔다).
        if to_local && let Err(e) = check_pool_local(&state, &written) {
            let mut spec = written.spec.clone();
            spec.shared = true;
            if let Err(revert) = state
                .cluster
                .update_spec(
                    written.id,
                    Some(written.revision),
                    written.labels.clone(),
                    &spec,
                )
                .await
            {
                tracing::warn!(pool = %written.name, error = %revert, "cannot make the pool shared again");
            }
            return Err(e);
        }
        let mut written = written;
        crate::pools::redact(&mut written.spec);
        return Ok(Json(written));
    }
    Err(ApiError::conflict(
        "busy",
        "the pool kept changing while being updated; try again",
    ))
}

/// 공유 풀을 로컬로 바꿔도 되는지. 볼륨은 만든 노드에 있는 것으로 돌아가므로, 그 볼륨을 쓰는 VM이
/// 다른 노드에 있거나 옮겨 가는 중이면 409 `pool_in_use`다.
fn check_pool_local(state: &AppState, pool: &StoragePool) -> Result<(), ApiError> {
    let (_, volumes) = state.cluster.list::<VolumeSpec>()?;
    let volumes: Vec<_> = volumes
        .iter()
        .filter(|v| v.spec.pool == pool.name)
        .collect();
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    for vm in &vms {
        for disk in &vm.spec.disks {
            let Some(volume) = volumes.iter().find(|v| v.name == disk.volume) else {
                continue;
            };
            if let (Some(node), Some(home)) = (vm.spec.node, volume.status.node)
                && node != home
            {
                return Err(ApiError::conflict(
                    "pool_in_use",
                    format!(
                        "VM {:?} is on a different node from its volume {:?}; move it back before making pool {:?} local",
                        vm.name, volume.name, pool.name
                    ),
                ));
            }
            let migrating = tasks.iter().any(|t| {
                t.spec.target == vm.id
                    && !t.status.state.is_finished()
                    && matches!(t.spec.op, TaskOp::VmMigrate { .. })
            });
            if migrating {
                return Err(ApiError::conflict(
                    "pool_in_use",
                    format!(
                        "VM {:?} with a disk on pool {:?} is migrating; try again when the migration has finished",
                        vm.name, pool.name
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// 노드에 미리 만든 Linux 브리지를 가리키거나 orbivisord가 만드는 VXLAN 네트워크, 또는 OVN 논리 스위치인 SDN
/// 네트워크(`sdn`, 서브넷 `subnets` — 계획 65). 이름 `user`와 브리지 `br-int`는 예약되어 있다. SDN 네트워크는 폴더의
/// `network.config`로 만들고, SDN(OVN)이 세워지지 않았으면 409 `sdn_not_ready`, 서브넷 검증은 400 `invalid_subnet`.
/// VNI가 다른 네트워크와 겹치면 409 `vni_in_use`(동시에 만드는 두 요청은 Raft 겹침 키 `vni`가 막는다 — 계획 107. 옛 노드가
/// 남은 섞인 판에서는 옛 노드가 쓰기를 적용할 때 키를 모르므로 그 경쟁만 남는다).
///
/// 공급자(외부) 네트워크(`sdn.provider {physnet, vlan}` — 계획 66 §8)는 노드의 물리 망에 붙으므로 루트 `cluster.admin`이고,
/// 같은 physnet·VLAN의 공급자 네트워크가 있으면 409 `physnet_conflict`다. 공급자 네트워크와 서브넷의 `floating_pools`·
/// `ipv6_mode`는 모든 노드가 `sdn-routing`을 알아야 한다(409 `cluster_upgrading`, 검증보다 먼저). physnet이 준비된 노드가
/// 없어도 만들고 `orbivisor-warning`으로 알린다.
///
/// 영역 꼴(계획 107 §3, 기능 `network-zones`): 본문 `zone`(영역 이름)과 `tag`(bridge·physnet은 VLAN — 없으면 태그 없음,
/// vxlan은 VNI — 없으면 영역 범위의 빈 VNI, overlay는 없음)를 주면 `spec`에는 `subnets`·`folder`·`mtu`만 준다(뒷받침 칸을
/// 함께 주면 400 `zone_with_backing`). 서버가 지금 꼴로 펼쳐 저장한다(영역 칸은 저장하지 않는다). 없는 영역은 404
/// `zone_not_found`, 쓸 수 없는 영역은 409 `zone_unusable`(`details.reason`). 커널 네트워크(bridge·vxlan)의 `subnets`는
/// 모든 노드가 `kernel-ipam`을 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(post, path = "/networks", tag = "networks",
    request_body = NetworkCreateRequest,
    responses((status = 201, body = Resource<NetworkSpec, NetworkStatus>,
        headers(("orbivisor-warning" = String, description = "no node has the provider network's physnet ready (only then)"))),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_network(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<NetworkCreateRequest>,
) -> Result<(StatusCode, HeaderMap, Json<Network>), ApiError> {
    check_name(&req.name)?;
    let spec = match (req.zone, req.spec) {
        (Some(zone), spec) => crate::network_zones::expand(
            &state,
            &zone,
            req.tag,
            spec.unwrap_or_else(empty_network_spec),
        )?,
        (None, _) if req.tag.is_some() => {
            return Err(ApiError::bad_request("tag is given only with zone"));
        }
        (None, Some(spec)) => spec,
        (None, None) => return Err(ApiError::bad_request("give spec or zone")),
    };
    let req = CreateRequest {
        name: req.name,
        labels: req.labels,
        spec,
    };
    if req.spec.folder.is_some() {
        require_feature(&state.cluster, FOLDERS)?;
    }
    // SDN 네트워크와 서브넷(계획 65)은 옛 노드가 풀지 못한다(검증보다 먼저).
    if req.spec.is_sdn() {
        require_feature(&state.cluster, orbivisor_types::node::SDN)?;
    }
    // 커널 네트워크의 서브넷(계획 107 §4)은 옛 노드가 뜻을 모른다.
    if !req.spec.is_sdn() && !req.spec.subnets.is_empty() {
        require_feature(&state.cluster, orbivisor_types::node::KERNEL_IPAM)?;
    }
    // 공급자 네트워크와 서브넷의 유동 IP 풀·IPv6 모드(계획 66)도 옛 노드가 풀지 못한다.
    if req.spec.is_provider() || req.spec.subnets.iter().any(crate::sdn::subnet_uses_routing) {
        require_feature(&state.cluster, orbivisor_types::node::SDN_ROUTING)?;
    }
    state.authz.require_new(
        &principal,
        Privilege::NetworkConfig,
        NetworkSpec::KIND,
        req.spec.folder,
    )?;
    // 브리지 네트워크는 노드의 브리지·NIC·VLAN에 VM을 붙인다: 루트 `cluster.admin`이다. 폴더의 `network.config`로는
    // orbivisord가 만드는 VXLAN 네트워크만 만든다(리뷰 1). 공급자 네트워크도 노드의 물리 망이다(계획 66 §8).
    if req.spec.bridge.is_some() {
        require_host_admin(&state, &principal, "creating a bridge network")?;
    }
    if req.spec.is_provider() {
        require_host_admin(&state, &principal, "creating a provider network")?;
    }
    if req.name == USER_NETWORK {
        return Err(ApiError::bad_request(format!(
            "network name {USER_NETWORK:?} is reserved for user-mode NAT"
        )));
    }
    req.spec.validate().map_err(|e| {
        let e2 = ApiError::bad_request(e.to_string());
        if matches!(e, orbivisor_types::network::NetworkError::Subnet(..)) {
            e2.with_code("invalid_subnet")
        } else {
            e2
        }
    })?;
    // SDN 네트워크는 OVN이 세워진 뒤에만(409 `sdn_not_ready` — 계획 65 §13)
    if req.spec.is_sdn() {
        crate::sdn::require_ready(&state.cluster)?;
    }
    crate::network_zones::check_evpn_network(&state.cluster, &req.spec)?;
    if let Some(vni) = req.spec.vni() {
        let (_, networks) = state.cluster.list::<NetworkSpec>()?;
        if let Some(other) = networks.iter().find(|n| n.spec.vni() == Some(vni)) {
            return Err(ApiError::conflict(
                "vni_in_use",
                format!("VNI {vni} is used by network {:?}", other.name),
            ));
        }
    }
    crate::routing::check_name_unreferenced(&state, &principal, &req.name)?;
    let mut warnings = Vec::new();
    if let Some(provider) = req.spec.provider() {
        let (_, networks) = state.cluster.list::<NetworkSpec>()?;
        if let Some(other) = networks
            .iter()
            .find(|n| n.spec.provider().is_some_and(|p| p.key() == provider.key()))
        {
            return Err(ApiError::conflict(
                "physnet_conflict",
                format!(
                    "provider network {:?} already uses physnet {} ({})",
                    other.name,
                    provider.physnet,
                    provider
                        .vlan
                        .map_or_else(|| "flat".to_string(), |v| format!("VLAN {v}"))
                ),
            ));
        }
        let (_, nodes) = state.cluster.list::<NodeSpec>()?;
        if !nodes.iter().any(|n| {
            n.status
                .sdn
                .as_ref()
                .is_some_and(|s| s.physnet_ready(&provider.physnet))
        }) {
            warnings.push(format!(
                "no node has physnet {} ready yet; VMs on this network cannot start until one has \
                 (`orbivisorctl node sdn NODE --physnet {}=BRIDGE`)",
                provider.physnet, provider.physnet
            ));
        }
    }
    let mut network = Resource::new(req.name, req.spec);
    network.labels = req.labels;
    network.revision = state.cluster.create(&network).await?;
    let mut headers = HeaderMap::new();
    if let Some(v) = warnings
        .first()
        .and_then(|w| axum::http::HeaderValue::from_str(w).ok())
    {
        headers.insert(crate::revision::WARNING, v);
    }
    Ok((StatusCode::CREATED, headers, Json(network)))
}

/// `POST /networks`의 본문: 지금 꼴(`spec`에 뒷받침 칸)이거나 영역 꼴(`zone`·`tag`, `spec`에는 `subnets`·`folder`·`mtu`만 —
/// 계획 107 §3)
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NetworkCreateRequest {
    pub name: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// 네트워크 스펙. 영역 꼴이면 뒷받침 칸(`bridge`·`vlan`·`vxlan`·`sdn`) 없이 `subnets`·`folder`·`mtu`만(없어도 된다).
    #[serde(default)]
    #[schema(nullable = false)]
    pub spec: Option<NetworkSpec>,
    /// 네트워크 영역 이름(계획 107). 주면 서버가 영역의 뒷받침과 `tag`로 스펙을 펼친다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub zone: Option<String>,
    /// 영역 꼴의 태그: bridge·physnet 영역은 VLAN(1~4094, 없으면 태그 없음), vxlan 영역은 VNI(1~16777215, 없으면 영역
    /// 범위에서 비어 있는 가장 작은 VNI), overlay 영역은 받지 않는다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub tag: Option<u32>,
}

/// 뒷받침 칸 없는 빈 네트워크 스펙(영역 꼴의 `spec`이 없을 때)
fn empty_network_spec() -> NetworkSpec {
    NetworkSpec {
        bridge: None,
        vlan: None,
        vxlan: None,
        sdn: None,
        mtu: None,
        subnets: Vec::new(),
        folder: None,
    }
}

/// VM이 쓰거나, 라우터의 인터페이스·외부이거나, 유동 IP가 있으면 409 `network_in_use`. 공급자 네트워크는 루트
/// `cluster.admin`이다.
#[utoipa::path(delete, path = "/networks/{key}", tag = "networks",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_network(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let network = lookup::<NetworkSpec>(&state.cluster, &key)?;
    if network.spec.is_provider() {
        require_host_admin(&state, &principal, "deleting a provider network")?;
    }
    crate::routing::check_network_unused(&state, &principal, &network)?;
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    if let Some(vm) = vms
        .iter()
        .find(|vm| vm.spec.nics.iter().any(|n| n.network == network.name))
    {
        return Err(ApiError::conflict(
            "network_in_use",
            format!("network {:?} is used by VM {:?}", network.name, vm.name),
        ));
    }
    state
        .cluster
        .delete::<NetworkSpec>(network.id, if_match(&headers)?)
        .await?;
    crate::permissions::drop_orphans(&state.cluster).await;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /nodes/{key}`의 쿼리
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct UpdateNodeQuery {
    /// `host_resources`의 409 `host_cpus_in_use`·`hugepages_in_use`와 유지보수 들어가기의 409 `ceph_not_ok_to_stop`(계획 130-3)을
    /// 넘기고 쓴다(응답 헤더 `orbivisor-warning`).
    #[serde(default)]
    pub force: bool,
}

/// 노드의 주소, 유지보수 모드, 역할(`roles`), 호스트 자원 설정(`host_resources`)을 바꾼다. 노드 리소스는 orbivisord가
/// 시작할 때 스스로 만든다. 위트니스 여부(`witness`)는 합류할 때 정해지므로 요청의 값을 무시하고 그대로 둔다. 위트니스는
/// API가 없으므로 `api` 역할을 줄 수 없다. `roles`를 적으려면 모든 노드가 그 필드를 알아야 한다(`node-roles`).
///
/// `sdn`(계획 66 §7: physnet → Linux 브리지, 게이트웨이 우선순위)도 칸이 없으면 저장된 값을 그대로 두고 `{}`면 지운다.
/// 바꾸려면 모든 노드가 `sdn-routing`을 알고(409 `cluster_upgrading`) SDN이 세워졌어야 하며(409 `sdn_not_ready`, 지우기는
/// 빼고) 위트니스·macOS 노드는 400, 검증은 400 `invalid_node_sdn`, 빠지는 physnet을 쓰는 VM이 이 노드에서 돌면 409
/// `physnet_in_use`(`details.vms`)다.
///
/// `gpu`(계획 94 §5.4: SR-IOV VF 수 `vfs`·GPU로 쓰지 않을 장치 `exclude`)도 칸이 없으면 저장된 값을 그대로 두고 `{}`면
/// 지운다. 바꾸려면 모든 노드가 `gpu`를 알아야 하고(409 `cluster_upgrading`) 주소 꼴이 틀리면 400이다.
///
/// `host_resources`(계획 64: 예약·전용 CPU, 실행 중 hugepages 예약)는 칸이 없으면 저장된 값을 그대로 두고(이 칸을
/// 모르는 클라이언트의 PUT이 지우지 않게) `{}`면 지운다. 바꾸려면 모든 노드가 `numa`를 알아야 하고(409
/// `cluster_upgrading`), 노드가 알린 토폴로지에 맞아야 한다(온라인 CPU, 예약·전용이 겹치지 않음, 공유 CPU가 남음, 있는
/// 호스트 NUMA 노드 — 400 `invalid_host_resources`). 도는 VM이 고정된 pCPU가 새 전용 CPU 밖이면 409
/// `host_cpus_in_use`(`details.vms`), Orbivisor VM이 쓰는 hugepages보다 적게 예약하면 409 `hugepages_in_use`이고
/// `?force=true`면 쓰고 경고를 `orbivisor-warning`으로 준다.
#[utoipa::path(put, path = "/nodes/{key}", tag = "nodes",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header), UpdateNodeQuery),
    request_body = UpdateRequest<NodeSpec>,
    responses((status = 200, body = Resource<NodeSpec, NodeStatus>, headers(
            ("orbivisor-warning" = String, description = "what `force` let through (only when there is something)"),
        )), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn update_node(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: crate::audit::AuditNote,
    Path(key): Path<String>,
    crate::error::Query(query): crate::error::Query<UpdateNodeQuery>,
    headers: HeaderMap,
    Json(req): Json<UpdateRequest<NodeSpec>>,
) -> Result<(HeaderMap, Json<Node>), ApiError> {
    state.authorize(&principal, Action::Write, NodeSpec::KIND)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let mut spec = NodeSpec {
        witness: node.spec.witness,
        ..req.spec
    };
    // 폴더(계획 101)는 `POST /folders/{id}/members`로만 바꾼다. 칸이 없으면 그대로다.
    match spec.folder {
        None => spec.folder = node.spec.folder,
        Some(f) if Some(f) != node.spec.folder => {
            return Err(ApiError::bad_request(
                "move a node between folders with POST /folders/{id}/members",
            ));
        }
        Some(_) => {}
    }
    if let Some(roles) = &mut spec.roles {
        roles.sort();
        roles.dedup();
        if spec.witness && roles.contains(&NodeRole::Api) {
            return Err(ApiError::bad_request(
                "a witness has no API; it cannot have the api role",
            ));
        }
        // 옛 노드는 `roles`가 든 Node를 풀지 못한다.
        require_feature(&state.cluster, "node-roles")?;
    }
    // 노드 SDN 설정(계획 66 physnet·게이트웨이): 칸이 없으면 저장된 값 그대로, `{}`면 지움, 바꾸면 검사
    let sdn_note = match spec.sdn.take() {
        None => {
            spec.sdn = node.spec.sdn.clone();
            None
        }
        Some(asked) => {
            let asked = (asked != orbivisor_types::sdn::NodeSdnConfig::default()).then_some(asked);
            if asked == node.spec.sdn {
                spec.sdn = asked;
                None
            } else {
                let note = crate::sdn::check_node_sdn(&state, &node, asked.as_ref())?;
                spec.sdn = asked;
                Some(note)
            }
        }
    };
    // 노드 GPU 설정(계획 94 §5.4 — VF 수·제외 장치): 칸이 없으면 저장된 값 그대로, `{}`면 지움, 바꾸면 검사하고 모든 노드가
    // `gpu`를 알아야 한다(옛 노드는 이 칸이 든 Node를 풀지 못한다).
    let gpu_note = match spec.gpu.take() {
        None => {
            spec.gpu = node.spec.gpu.clone();
            None
        }
        Some(asked) => {
            let asked = (!asked.is_empty()).then_some(asked);
            if asked != node.spec.gpu {
                if let Some(c) = &asked {
                    c.validate()
                        .map_err(|e| ApiError::bad_request(e.to_string()))?;
                }
                require_feature(&state.cluster, orbivisor_types::node::GPU)?;
            }
            let note = (asked != node.spec.gpu).then(|| {
                let c = asked.clone().unwrap_or_default();
                format!("node.gpu vfs={:?} exclude={:?}", c.vfs, c.exclude)
            });
            spec.gpu = asked;
            note
        }
    };
    // 유지보수에 들어가면 Ceph 데몬 노드는 Ceph가 지금 멈춰도 된다고 해야 한다(계획 130-3 — `force`면 넘긴다).
    let entering = spec.maintenance && !node.spec.maintenance;
    let _stop = if entering && !query.force {
        Some(crate::ceph::check_ok_to_stop(&state, &node).await?)
    } else {
        None
    };
    // `force`는 호스트 자원 확인과 함께 Ceph 확인도 넘긴다 — 감사 기록에 남긴다.
    let ceph_note = (entering && query.force)
        .then(|| "node.maintenance on (force: Ceph ok-to-stop skipped)".to_string());
    // 호스트 자원 설정(계획 64): 없으면 그대로, `{}`면 지움, 바꾸면 검증과 쓰기 전 확인
    let change =
        crate::numa::host_resources_change(&state, &node, spec.host_resources.take(), query.force)?;
    spec.host_resources = change.value;
    state
        .cluster
        .update_spec(node.id, if_match(&headers)?, req.labels, &spec)
        .await?;
    let notes: Vec<String> = change
        .audit
        .into_iter()
        .chain(sdn_note)
        .chain(gpu_note)
        .chain(ceph_note)
        .collect();
    if !notes.is_empty() {
        audit.detail(notes.join(", "));
    }
    let mut out = HeaderMap::new();
    if !change.warnings.is_empty()
        && let Ok(v) = axum::http::HeaderValue::from_str(&change.warnings.join("; "))
    {
        out.insert(crate::revision::WARNING, v);
    }
    Ok((out, Json(lookup::<NodeSpec>(&state.cluster, &key)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 읽어 다시 쓰는 클라이언트가 보낸 `labels: null`은 레이블 없음이다(없는 칸과 같다).
    #[test]
    fn null_labels_mean_no_labels() {
        let r: UpdateRequest<serde_json::Value> =
            serde_json::from_str(r#"{"labels": null, "spec": {}}"#).unwrap();
        assert!(r.labels.is_empty());
        let r: UpdateRequest<serde_json::Value> =
            serde_json::from_str(r#"{"labels": {"a": "b"}, "spec": {}}"#).unwrap();
        assert_eq!(r.labels["a"], "b");
        let r: UpdateRequest<serde_json::Value> = serde_json::from_str(r#"{"spec": {}}"#).unwrap();
        assert!(r.labels.is_empty());
    }
}
