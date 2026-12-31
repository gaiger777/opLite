//! 폴더 할당량의 API 쪽(계획 62 설계 §9): 긴 Task가 일찍 실패하도록 요청 때 로컬 상태로 하는 사전 확인과 사용량
//! 보기. 경쟁에서 지키는 것은 상태 머신(`orbivisor-cluster` `folders.rs`의 `check_quota`)이고, 계산 규칙은 둘 다
//! `orbivisor_types::quota`다.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_types::folder::{FolderQuota, FolderSpec, FolderUsage};
use orbivisor_types::quota::{
    DirectUsage, QuotaDimension, QuotaNode, QuotaTree, ancestors, quota_exceeded, subtree_usage,
};
use orbivisor_types::storage::VolumeSpec;
use orbivisor_types::vm::VmSpec;
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::Principal;
use crate::error::{ApiError, Json};
use crate::folders::folder_path;
use crate::resources::lookup;
use crate::state::AppState;

/// 409 `quota_exceeded`. `details`에 폴더·차원·상한·사용량을 싣는다.
pub(crate) fn exceeded(
    folder: Uuid,
    dimension: QuotaDimension,
    limit: u64,
    used: u64,
    message: String,
) -> ApiError {
    let mut e = ApiError::conflict("quota_exceeded", message);
    e.details = Some(serde_json::json!({
        "folder": folder, "dimension": dimension, "limit": limit, "used": used,
    }));
    e
}

/// 사전 확인할 쓰기
#[derive(Debug, Clone, Copy)]
pub(crate) enum Change<'a> {
    /// VM `replaces`(없으면 새 VM `count`개)를 폴더 `folder`에 사용량 `usage`로 쓴다.
    Vm {
        replaces: Option<Uuid>,
        folder: Option<Uuid>,
        usage: FolderUsage,
        count: u64,
    },
    /// 볼륨 `name`을 `size`바이트로 늘린다.
    Volume { name: &'a str, size: u64 },
    /// 폴더 `id`를 `parent` 아래로 옮긴다.
    Folder { id: Uuid, parent: Option<Uuid> },
}

fn tree(cluster: &Cluster) -> Result<QuotaTree, ApiError> {
    let (_, folders) = cluster.list::<FolderSpec>()?;
    Ok(folders
        .into_iter()
        .map(|f| {
            (
                f.id,
                QuotaNode {
                    parent: f.spec.parent,
                    quota: f.spec.quota,
                },
            )
        })
        .collect())
}

/// 폴더 `folder`나 그 조상에 디스크 할당량이 있는지
pub(crate) fn limits_disk(cluster: &Cluster, folder: Option<Uuid>) -> Result<bool, ApiError> {
    if folder.is_none() {
        return Ok(false);
    }
    let tree = tree(cluster)?;
    let limited = |id: &Uuid| {
        let quota = tree.get(id).and_then(|n| n.quota.as_ref());
        quota.is_some_and(|q| q.disk_bytes.is_some())
    };
    Ok(ancestors(&tree, folder).iter().any(limited))
}

/// 폴더 `inner`가 `outer` 자신이거나 그 아래인지
pub(crate) fn is_inside(
    cluster: &Cluster,
    inner: Option<Uuid>,
    outer: Uuid,
) -> Result<bool, ApiError> {
    Ok(inner.is_some() && ancestors(&tree(cluster)?, inner).contains(&outer))
}

/// 볼륨 이름 → 크기
fn volume_sizes(cluster: &Cluster) -> Result<HashMap<String, u64>, ApiError> {
    let (_, volumes) = cluster.list::<VolumeSpec>()?;
    Ok(volumes
        .into_iter()
        .map(|v| (v.name, v.spec.size_bytes))
        .collect())
}

fn disk_bytes(spec: &VmSpec, sizes: &HashMap<String, u64>) -> u64 {
    spec.disks.iter().fold(0u64, |sum, d| {
        sum.saturating_add(sizes.get(&d.volume).copied().unwrap_or(0))
    })
}

/// VM 스펙 하나의 사용량(디스크는 지금 있는 볼륨의 크기)
pub(crate) fn vm_usage(cluster: &Cluster, spec: &VmSpec) -> Result<FolderUsage, ApiError> {
    vm_usage_with(cluster, spec, &BTreeMap::new())
}

/// [`vm_usage`]에 아직 없는 볼륨(이름 → 만들 크기 — 계획 71 미리 확인의 만들 볼륨)을 더한다.
fn vm_usage_with(
    cluster: &Cluster,
    spec: &VmSpec,
    planned: &BTreeMap<String, u64>,
) -> Result<FolderUsage, ApiError> {
    let mut bytes = 0u64;
    for d in &spec.disks {
        let size = match cluster.get_by_name::<VolumeSpec>(&d.volume)? {
            Some(v) => v.spec.size_bytes,
            None => planned.get(&d.volume).copied().unwrap_or(0),
        };
        bytes = bytes.saturating_add(size);
    }
    Ok(FolderUsage::of_vm(spec, bytes))
}

/// 새 VM의 사전 확인([`precheck_vm`])에 만들 볼륨(이름 → 크기)의 크기를 디스크로 더한다(계획 71 미리 확인).
pub(crate) fn precheck_new_vm(
    cluster: &Cluster,
    spec: &VmSpec,
    planned: &BTreeMap<String, u64>,
) -> Result<(), ApiError> {
    precheck(
        cluster,
        Change::Vm {
            replaces: None,
            folder: spec.folder,
            usage: vm_usage_with(cluster, spec, planned)?,
            count: 1,
        },
    )
}

/// 새 VM 여러 대(계획 124 묶음 — 같은 폴더)를 합계로 한 번 본다: 대마다의 사용량(VM 수 1씩)을 더한다. `planned`는
/// 모든 대의 만들 볼륨(이름 → 크기)이다.
pub(crate) fn precheck_new_vms(
    cluster: &Cluster,
    specs: &[VmSpec],
    planned: &BTreeMap<String, u64>,
) -> Result<(), ApiError> {
    let Some(first) = specs.first() else {
        return Ok(());
    };
    let mut usage = FolderUsage::default();
    for spec in specs {
        usage.add(&vm_usage_with(cluster, spec, planned)?);
    }
    precheck(
        cluster,
        Change::Vm {
            replaces: None,
            folder: first.folder,
            usage,
            count: 1,
        },
    )
}

/// VM 쓰기(`current`는 바꾸기 전 VM의 id와 스펙, 만들기는 None)의 사전 확인. 늘리지 않고 폴더도 그대로인 바꾸기는
/// 보지 않는다.
pub(crate) fn precheck_vm(
    cluster: &Cluster,
    current: Option<(Uuid, &VmSpec)>,
    spec: &VmSpec,
) -> Result<(), ApiError> {
    let usage = vm_usage(cluster, spec)?;
    if let Some((_, old)) = current
        && old.folder == spec.folder
        && usage.within(&vm_usage(cluster, old)?)
    {
        return Ok(());
    }
    precheck(
        cluster,
        Change::Vm {
            replaces: current.map(|(id, _)| id),
            folder: spec.folder,
            usage,
            count: 1,
        },
    )
}

/// 할당량 `backup_bytes`(계획 68 §13)에 드는 백업 바이트: 있는 VM은 VM id → 그 VM 백업의 합(VM 몫이라 VM을 옮기면
/// 따라감), 지운 VM의 백업은 백업한 때의 VM 폴더 → 합. 상태 머신(`orbivisor-cluster` `folders.rs`)과 같은 규칙이다.
#[derive(Default)]
struct BackupBytes {
    by_vm: HashMap<Uuid, u64>,
    orphans: HashMap<Uuid, u64>,
}

fn backup_bytes(
    cluster: &Cluster,
    vms: &[orbivisor_types::vm::Vm],
) -> Result<BackupBytes, ApiError> {
    let (_, backups) = cluster.list::<orbivisor_types::backup::BackupSpec>()?;
    let live: std::collections::HashSet<Uuid> = vms.iter().map(|v| v.id).collect();
    let mut out = BackupBytes::default();
    for b in backups {
        let bytes = b.status.backup_bytes();
        let slot = if live.contains(&b.spec.vm) {
            Some(out.by_vm.entry(b.spec.vm).or_default())
        } else {
            b.spec
                .vm_spec
                .folder
                .map(|f| out.orphans.entry(f).or_default())
        };
        if let Some(sum) = slot {
            *sum = sum.saturating_add(bytes);
        }
    }
    Ok(out)
}

impl BackupBytes {
    fn of(&self, vm: Uuid) -> FolderUsage {
        FolderUsage {
            backup_bytes: self.by_vm.get(&vm).copied().unwrap_or(0),
            ..FolderUsage::default()
        }
    }

    fn add_orphans(&self, direct: &mut DirectUsage) {
        for (f, bytes) in &self.orphans {
            direct.entry(*f).or_default().add(&FolderUsage {
                backup_bytes: *bytes,
                ..FolderUsage::default()
            });
        }
    }
}

/// 공유 폴더와 S3 버킷의 크기 제한을 디스크 몫으로 더한다(상태 머신의 `FolderUsage::of_member_value`와 같다).
fn add_limits(
    cluster: &Cluster,
    at: impl Fn(Uuid, Option<Uuid>) -> Option<Uuid>,
    direct: &mut DirectUsage,
) -> Result<(), ApiError> {
    let shares = cluster.list::<orbivisor_types::share::ShareSpec>()?.1;
    let buckets = cluster.list::<orbivisor_types::bucket::BucketSpec>()?.1;
    let limits = shares
        .iter()
        .map(|s| (at(s.id, s.spec.folder), s.spec.quota_bytes))
        .chain(
            buckets
                .iter()
                .map(|b| (at(b.id, b.spec.folder), b.spec.quota_bytes)),
        );
    for (folder, limit) in limits {
        if let (Some(f), Some(disk_bytes)) = (folder, limit) {
            direct.entry(f).or_default().add(&FolderUsage {
                disk_bytes,
                ..FolderUsage::default()
            });
        }
    }
    Ok(())
}

/// 폴더마다 바로 든 VM의 사용량과(네트워크 폴더) 라우터·유동 IP 수(계획 66), 네트워크·부하 분산기 수와 바깥 VIP(계획 67)
fn direct_usage(cluster: &Cluster) -> Result<DirectUsage, ApiError> {
    direct_usage_moved(cluster, &HashMap::new())
}

/// [`direct_usage`]에서 리소스 id → 새 폴더(`moved`)로 옮긴 셈(계획 83 옮기기 미리 보기)
fn direct_usage_moved(
    cluster: &Cluster,
    moved: &HashMap<Uuid, Option<Uuid>>,
) -> Result<DirectUsage, ApiError> {
    use orbivisor_types::resource::Kind;
    let at = |id: Uuid, folder: Option<Uuid>| moved.get(&id).copied().unwrap_or(folder);
    let sizes = volume_sizes(cluster)?;
    let (_, vms) = cluster.list::<VmSpec>()?;
    let backups = backup_bytes(cluster, &vms)?;
    let mut direct = DirectUsage::new();
    for vm in &vms {
        if let Some(f) = at(vm.id, vm.spec.folder) {
            let mut usage = FolderUsage::of_vm(&vm.spec, disk_bytes(&vm.spec, &sizes));
            usage.add(&backups.of(vm.id));
            direct.entry(f).or_default().add(&usage);
        }
    }
    backups.add_orphans(&mut direct);
    add_limits(cluster, at, &mut direct)?;
    let networks = cluster.list::<orbivisor_types::network::NetworkSpec>()?.1;
    let routers = cluster.list::<orbivisor_types::router::RouterSpec>()?.1;
    let fips = cluster
        .list::<orbivisor_types::floating_ip::FloatingIpSpec>()?
        .1;
    let lbs = cluster
        .list::<orbivisor_types::load_balancer::LoadBalancerSpec>()?
        .1;
    let members = networks
        .iter()
        .map(|n| (at(n.id, n.spec.folder), Kind::Network, false))
        .chain(
            routers
                .iter()
                .map(|r| (at(r.id, r.spec.folder), Kind::Router, false)),
        )
        .chain(
            fips.iter()
                .map(|f| (at(f.id, f.spec.folder), Kind::FloatingIp, false)),
        )
        .chain(lbs.iter().map(|l| {
            (
                at(l.id, l.spec.folder),
                Kind::LoadBalancer,
                l.spec.external.is_some(),
            )
        }));
    for (folder, kind, external) in members {
        if let Some(f) = folder {
            direct
                .entry(f)
                .or_default()
                .add(&FolderUsage::of_network_member(kind, external));
        }
    }
    Ok(direct)
}

/// 쓰기 `change`가 할당량을 넘기면 409 `quota_exceeded` `"folder /teamA would use 34 of 32 vCPUs"`. 상태 머신과 같은
/// 규칙(늘리는 쓰기만, 할당량 있는 모든 조상)을 이 노드의 상태로 셈한다. 할당량이 하나도 없으면 바로 끝난다.
pub(crate) fn precheck(cluster: &Cluster, change: Change) -> Result<(), ApiError> {
    let before_tree = tree(cluster)?;
    if !before_tree
        .values()
        .any(|n| n.quota.as_ref().is_some_and(|q| !q.is_empty()))
    {
        return Ok(());
    }
    let sizes = volume_sizes(cluster)?;
    let (_, vms) = cluster.list::<VmSpec>()?;
    let mut grown = None;
    if let Change::Volume { name, size } = change {
        let mut sizes = sizes.clone();
        if let Some(s) = sizes.get_mut(name) {
            *s = (*s).max(size);
        }
        grown = Some((name, sizes));
    }
    let mut after_tree = before_tree.clone();
    let (mut before, mut after) = (DirectUsage::new(), DirectUsage::new());
    // 백업 바이트(계획 68)는 그 할당량이 있을 때만 센다.
    let backups = if before_tree
        .values()
        .any(|n| n.quota.as_ref().is_some_and(|q| q.backup_bytes.is_some()))
    {
        backup_bytes(cluster, &vms)?
    } else {
        BackupBytes::default()
    };
    backups.add_orphans(&mut before);
    backups.add_orphans(&mut after);
    add_limits(cluster, |_, folder| folder, &mut before)?;
    add_limits(cluster, |_, folder| folder, &mut after)?;
    for vm in &vms {
        let Some(f) = vm.spec.folder else { continue };
        let mut usage = FolderUsage::of_vm(&vm.spec, disk_bytes(&vm.spec, &sizes));
        usage.add(&backups.of(vm.id));
        before.entry(f).or_default().add(&usage);
        let next = match change {
            Change::Vm {
                replaces: Some(id), ..
            } if id == vm.id => continue,
            _ => match &grown {
                Some((name, sizes)) if vm.spec.disks.iter().any(|d| d.volume == *name) => {
                    let mut grown = FolderUsage::of_vm(&vm.spec, disk_bytes(&vm.spec, sizes));
                    grown.add(&backups.of(vm.id));
                    grown
                }
                _ => usage,
            },
        };
        after.entry(f).or_default().add(&next);
    }
    match change {
        Change::Vm {
            replaces,
            folder: Some(f),
            usage,
            count,
        } => {
            let mut usage = usage.times(count);
            // 바꾸는 VM의 백업은 VM을 따라간다.
            if let Some(id) = replaces {
                usage.add(&backups.of(id));
            }
            after.entry(f).or_default().add(&usage)
        }
        Change::Folder { id, parent } => {
            if let Some(node) = after_tree.get_mut(&id) {
                node.parent = parent;
            }
        }
        _ => {}
    }
    match quota_exceeded((&before_tree, &before), (&after_tree, &after)) {
        Some(e) => Err(exceeded(
            e.folder,
            e.dimension,
            e.limit,
            e.used,
            format!(
                "folder {} would use {} of {} {}",
                folder_path(cluster, e.folder),
                e.used,
                e.limit,
                e.dimension.unit()
            ),
        )),
        None => Ok(()),
    }
}

/// VM의 GPU 단위(풀 이름 → 청구 `count` 합 — passthrough 장치·vGPU·MIG 인스턴스 하나 = 1)
fn gpu_units(spec: &VmSpec) -> BTreeMap<&str, u64> {
    let mut out = BTreeMap::new();
    for r in &spec.gpus {
        *out.entry(r.pool.as_str()).or_insert(0u64) += u64::from(r.count);
    }
    out
}

/// GPU 할당량(`FolderQuota.gpus`, 계획 94 §11)은 켤 때 센다: VM `id`를 스펙 `spec`(켤 것)으로 켜면, VM 폴더와 그 조상 가운데
/// 그 풀에 상한이 있는 폴더마다 하위 트리에서 켜기로 된 다른 VM(`spec.power` running, 템플릿 빼고)의 그 풀 단위 + 이 VM의
/// 단위가 상한을 넘으면 409 `quota_exceeded`(`details.dimension` = `gpus:<풀>`)다. 상태 머신은 이 칸을 세지 않는다(API 사전
/// 확인뿐 — 동시에 켜는 두 요청은 같은 `vm_lock` 아래에서 차례로 본다).
pub(crate) fn check_gpu_start(cluster: &Cluster, id: Uuid, spec: &VmSpec) -> Result<(), ApiError> {
    if spec.gpus.is_empty() || spec.template {
        return Ok(());
    }
    let tree = tree(cluster)?;
    let limited: Vec<Uuid> = ancestors(&tree, spec.folder)
        .into_iter()
        .filter(|f| tree[f].quota.as_ref().is_some_and(|q| !q.gpus.is_empty()))
        .collect();
    if limited.is_empty() {
        return Ok(());
    }
    let mine = gpu_units(spec);
    let (_, vms) = cluster.list::<VmSpec>()?;
    for folder in limited {
        let quota = &tree[&folder].quota.as_ref().expect("filtered above").gpus;
        for (pool, want) in &mine {
            let Some(limit) = quota.get(*pool).map(|l| u64::from(*l)) else {
                continue;
            };
            let used: u64 = vms
                .iter()
                .filter(|v| {
                    v.id != id
                        && !v.spec.template
                        && v.spec.power == orbivisor_types::vm::PowerState::Running
                        && ancestors(&tree, v.spec.folder).contains(&folder)
                })
                .map(|v| gpu_units(&v.spec).get(pool).copied().unwrap_or(0))
                .sum();
            let after = used + want;
            if after > limit {
                let mut e = ApiError::conflict(
                    "quota_exceeded",
                    format!(
                        "folder {} would use {after} of {limit} GPUs of gpu pool {pool:?}",
                        folder_path(cluster, folder)
                    ),
                );
                e.details = Some(serde_json::json!({
                    "folder": folder, "dimension": format!("gpus:{pool}"), "limit": limit, "used": after,
                }));
                return Err(e);
            }
        }
    }
    Ok(())
}

/// 새 백업(계획 68 §13): VM 폴더나 그 조상의 `backup_bytes` 할당량을 **이미** 다 썼으면 409 `quota_exceeded`. 백업 크기는
/// 미리 알 수 없으므로 진행 중 백업 하나는 넘길 수 있다. 그 할당량이 없으면 바로 끝난다.
pub(crate) fn check_backup_room(cluster: &Cluster, folder: Option<Uuid>) -> Result<(), ApiError> {
    let tree = tree(cluster)?;
    let limited: Vec<(Uuid, u64)> = ancestors(&tree, folder)
        .into_iter()
        .filter_map(|f| Some((f, tree.get(&f)?.quota.as_ref()?.backup_bytes?)))
        .collect();
    if limited.is_empty() {
        return Ok(());
    }
    let direct = direct_usage(cluster)?;
    for (f, limit) in limited {
        let used = subtree_usage(&tree, &direct, f).backup_bytes;
        if used >= limit {
            return Err(exceeded(
                f,
                QuotaDimension::BackupBytes,
                limit,
                used,
                format!(
                    "folder {} already uses {used} of {limit} {}",
                    folder_path(cluster, f),
                    QuotaDimension::BackupBytes.unit()
                ),
            ));
        }
    }
    Ok(())
}

/// 옮기기 미리 보기에서 할당량 있는 폴더 하나(계획 83)
#[derive(Debug, Serialize, ToSchema)]
pub struct QuotaLimitChange {
    pub folder: Uuid,
    /// `/team-a/prod`
    pub path: String,
    pub quota: FolderQuota,
    /// 옮기기 전 하위 트리 사용량
    pub before: FolderUsage,
    /// 옮긴 뒤 하위 트리 사용량
    pub after: FolderUsage,
}

/// 옮기기 미리 보기의 할당량(계획 83 `dry_run`): 대상 폴더 하위 트리의 전·후 사용량과, 대상과 그 조상 가운데 할당량
/// 있는 폴더(볼 수 있는 것, 가까운 것부터)의 전·후
#[derive(Debug, Serialize, ToSchema)]
pub struct MoveQuotaPreview {
    pub folder: Uuid,
    pub before: FolderUsage,
    pub after: FolderUsage,
    pub limits: Vec<QuotaLimitChange>,
}

/// 리소스(id → 새 폴더)를 옮기면 대상 폴더 `dest`와 할당량 있는 조상의 사용량이 어떻게 되는지(쓰지 않는다)
pub(crate) fn preview_moves(
    state: &AppState,
    principal: &Principal,
    dest: Uuid,
    moved: &HashMap<Uuid, Option<Uuid>>,
) -> Result<MoveQuotaPreview, ApiError> {
    let tree = tree(&state.cluster)?;
    let before = direct_usage(&state.cluster)?;
    let after = direct_usage_moved(&state.cluster, moved)?;
    let mut limits = Vec::new();
    for f in ancestors(&tree, Some(dest)) {
        let Some(quota) = tree[&f].quota.clone().filter(|q| !q.is_empty()) else {
            continue;
        };
        if !state.authz.allows(
            principal,
            orbivisor_types::authz::Privilege::SystemRead,
            orbivisor_types::authz_eval::AuthzTarget::Folder(f),
        ) {
            continue;
        }
        limits.push(QuotaLimitChange {
            folder: f,
            path: folder_path(&state.cluster, f),
            quota,
            before: subtree_usage(&tree, &before, f),
            after: subtree_usage(&tree, &after, f),
        });
    }
    Ok(MoveQuotaPreview {
        folder: dest,
        before: subtree_usage(&tree, &before, dest),
        after: subtree_usage(&tree, &after, dest),
        limits,
    })
}

/// 할당량 있는 폴더 하나의 상한과 하위 트리 사용량
#[derive(Debug, Serialize, ToSchema)]
pub struct QuotaLimit {
    pub folder: Uuid,
    /// `/teamA/prod`
    pub path: String,
    pub quota: FolderQuota,
    pub usage: FolderUsage,
}

/// 폴더의 사용량과 그 폴더를 묶는 할당량
#[derive(Debug, Serialize, ToSchema)]
pub struct FolderUsageView {
    pub folder: Uuid,
    pub path: String,
    /// 하위 트리 사용량(할당 기준, 전원과 무관). 템플릿은 디스크만 센다.
    pub usage: FolderUsage,
    /// 이 폴더와 조상 가운데 할당량이 있는 폴더(가까운 것부터). 쓰기는 이 모두를 지켜야 한다.
    pub limits: Vec<QuotaLimit>,
    /// 차원마다 남은 몫이 가장 적은(묶는) 폴더. 상한이 없는 차원은 없다.
    #[schema(value_type = BTreeMap<String, Uuid>)]
    pub binding: BTreeMap<QuotaDimension, Uuid>,
}

/// 폴더의 하위 트리 사용량(vCPU·메모리·붙은 디스크·VM 수)과 그 폴더·조상의 할당량, 차원마다 묶는 폴더. 볼 수 없는
/// 조상(폴더 자체를 읽지 못함)은 `limits`·`binding`에서 뺀다.
#[utoipa::path(get, path = "/folders/{id}/usage", tag = "folders",
    params(("id" = String, Path, description = "folder id")),
    responses((status = 200, body = FolderUsageView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn folder_usage(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(id): Path<String>,
) -> Result<Json<FolderUsageView>, ApiError> {
    let folder = lookup::<FolderSpec>(&state.cluster, &id)?;
    let tree = tree(&state.cluster)?;
    let direct = direct_usage(&state.cluster)?;
    let mut limits = Vec::new();
    let mut binding: BTreeMap<QuotaDimension, (u64, Uuid)> = BTreeMap::new();
    for f in ancestors(&tree, Some(folder.id)) {
        let Some(quota) = tree[&f].quota.clone().filter(|q| !q.is_empty()) else {
            continue;
        };
        // 볼 수 없는 조상의 경로·사용량은 보이지 않는다(리뷰 1). 그 상한에 걸린 쓰기는 409가 알린다.
        if !state.authz.allows(
            &principal,
            orbivisor_types::authz::Privilege::SystemRead,
            orbivisor_types::authz_eval::AuthzTarget::Folder(f),
        ) {
            continue;
        }
        let usage = subtree_usage(&tree, &direct, f);
        for d in QuotaDimension::ALL {
            if let Some(limit) = d.limit(&quota) {
                let left = limit.saturating_sub(d.used(&usage));
                // 남은 몫이 같으면 가까운 폴더
                if binding.get(&d).is_none_or(|(l, _)| left < *l) {
                    binding.insert(d, (left, f));
                }
            }
        }
        limits.push(QuotaLimit {
            folder: f,
            path: folder_path(&state.cluster, f),
            quota,
            usage,
        });
    }
    Ok(Json(FolderUsageView {
        folder: folder.id,
        path: folder_path(&state.cluster, folder.id),
        usage: subtree_usage(&tree, &direct, folder.id),
        limits,
        binding: binding.into_iter().map(|(d, (_, f))| (d, f)).collect(),
    }))
}
