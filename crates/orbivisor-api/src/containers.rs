//! 시스템 컨테이너(계획 175 §3)의 API 규칙: 스펙 검사, 권한, 루트 볼륨, 하지 못하는 작업.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_cluster::Cluster;
use orbivisor_types::authz::Privilege;
use orbivisor_types::backup::BackupSpec;
use orbivisor_types::cloud_init::{CloudInit, PASSWORD_MASK, is_crypt_hash};
use orbivisor_types::container::{ContainerDraft, container_allows};
use orbivisor_types::image_catalog::{CatalogImage, Checksum, find};
use orbivisor_types::node::{CONTAINER_VM, CONTAINERS, FOLDERS, Node};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{
    PoolBackend, StoragePool, Volume, VolumeContent, VolumePhase, VolumeSpec, pool_usable_on,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::{DiskBus, DiskSpec, PowerState, Vm, VmSpec};
use serde::Deserialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::images::{arch_name, catalog};
use crate::placement::Assign;
use crate::resources::check_name;
use crate::scheduler::{Inventory, no_container};
use crate::state::AppState;
use crate::tasks::{create_task, volume_name};
use crate::vms::{
    Planned, check_attachments, crypt_password, fill_machine, hide_node_reasons, is_stopped,
    parse_spec, prepare_with, vm_uses_volume,
};
use crate::volumes::{find_pool, public_task};

/// 컨테이너를 만들거나(`current` 없음) 격리를 푸는 것(`nesting` 바꾸기)은 `vm.container`가 든다.
pub(crate) fn check_privilege(
    state: &AppState,
    principal: &Principal,
    spec: &VmSpec,
    current: Option<&Vm>,
) -> Result<(), ApiError> {
    // 자기 커널을 쓰면(계획 176) 노드 커널을 나눠 쓰는 위험이 없다.
    if !spec.shares_kernel() {
        return Ok(());
    }
    let allowed = match (spec.container, current) {
        (None, _) => return Ok(()),
        (Some(new), Some(vm)) if vm.spec.container.is_none_or(|old| old == new) => return Ok(()),
        (Some(_), Some(vm)) => state.authz.require(principal, Privilege::VmContainer, vm),
        (Some(_), None) => {
            state
                .authz
                .require_in_folder(principal, Privilege::VmContainer, Kind::Vm, spec.folder)
        }
    };
    allowed.map_err(|e| {
        if e.status != StatusCode::FORBIDDEN {
            return e;
        }
        ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "a container shares the kernel of its node; creating one or changing its nesting needs the privilege vm.container",
        )
    })
}

/// 옛 노드는 컨테이너가 든 VM을 풀지 못한다(409 `cluster_upgrading`, 검증보다 먼저).
pub(crate) fn require_containers(cluster: &Cluster, spec: &VmSpec) -> Result<(), ApiError> {
    if spec.container.is_some() {
        require_feature(cluster, CONTAINERS)?;
        if !spec.shares_kernel() {
            require_feature(cluster, CONTAINER_VM)?;
        }
    }
    Ok(())
}

/// 만든 뒤 VM과 컨테이너를 오가지 못하고(400 `container_immutable`), 함께 쓸 수 없는 칸이 없어야 하며(400 `container_conflicts`,
/// `details.conflicts`에 모두), 루트 볼륨이 있어야 한다(400 `rootfs_volume`).
pub(crate) fn check_spec(spec: &VmSpec, current: Option<&Vm>) -> Result<(), ApiError> {
    if let Some(vm) = current
        && vm.spec.container.is_some() != spec.container.is_some()
    {
        return Err(ApiError::bad_request(format!(
            "{:?} cannot be changed between a VM and a container",
            vm.name
        ))
        .with_code("container_immutable"));
    }
    if spec.container.is_none() {
        return Ok(());
    }
    // 손님의 커널이 고친 루트를 노드 커널이 마운트하게 된다.
    if let Some(vm) = current
        && !vm.spec.shares_kernel()
        && spec.shares_kernel()
    {
        return Err(ApiError::bad_request(format!(
            "container {:?} has run with strong isolation and cannot share the kernel of its node again",
            vm.name
        ))
        .with_code("container_isolation"));
    }
    if let Some(vm) = current
        && vm.spec.container != spec.container
        && !is_stopped(vm)
    {
        return Err(ApiError::conflict(
            "vm_running",
            format!("stop container {:?} to change its isolation", vm.name),
        ));
    }
    let conflicts = spec.container_conflicts();
    if !conflicts.is_empty() {
        let mut e = ApiError::bad_request(format!(
            "a container has one root volume and uses the CPU and kernel of its node; remove {}",
            conflicts.join(", ")
        ))
        .with_code("container_conflicts");
        e.details = Some(serde_json::json!({ "conflicts": conflicts }));
        return Err(e);
    }
    if spec.disks.is_empty() {
        return Err(rootfs_volume("a container needs a root volume"));
    }
    Ok(())
}

/// 노드 커널은 Orbivisor가 만든 파일 시스템만 마운트한다: 컨테이너에는 루트 볼륨만, VM에는 루트가 아닌 볼륨만 붙인다.
pub(crate) fn check_volume(spec: &VmSpec, volume: &Volume) -> Result<(), ApiError> {
    let root = volume.spec.content.is_root();
    match spec.container.is_some() {
        // 거꾸로(`rootfs`를 강한 격리에)는 된다. 쓰기 전에 [`mark_root`]가 종류를 바꾼다.
        true if spec.shares_kernel() && volume.spec.content == VolumeContent::GuestRootfs => {
            Err(rootfs_volume(&format!(
                "volume {:?} was used with strong isolation; nodes do not mount it, so the container needs strong isolation",
                volume.name
            )))
        }
        true if !root => Err(rootfs_volume(&format!(
            "volume {:?} is not the root of a container",
            volume.name
        ))),
        false if root => Err(rootfs_volume(&format!(
            "volume {:?} is the root of a container and cannot be attached to a VM",
            volume.name
        ))),
        _ => Ok(()),
    }
}

/// 강한 격리로 쓸 루트에 표시를 남긴다(되돌리지 않는다). 스펙보다 먼저 쓴다: 그 사이에 끊기면 컨테이너가 켜지지 않을 뿐, 손님이 고친
/// 루트를 노드 커널이 마운트하는 일은 없다.
pub(crate) async fn mark_root(cluster: &Cluster, spec: &VmSpec) -> Result<(), ApiError> {
    if spec.root_content() != Some(VolumeContent::GuestRootfs) {
        return Ok(());
    }
    for disk in &spec.disks {
        if let Some(volume) = cluster.get_by_name::<VolumeSpec>(&disk.volume)?
            && volume.spec.content == VolumeContent::Rootfs
        {
            let marked = VolumeSpec {
                content: VolumeContent::GuestRootfs,
                ..volume.spec.clone()
            };
            cluster
                .update_spec(volume.id, Some(volume.revision), volume.labels, &marked)
                .await?;
        }
    }
    Ok(())
}

/// 사용자가 올리거나 받거나 비워 만드는 볼륨은 컨테이너 루트가 될 수 없다.
pub(crate) fn check_new_content(content: VolumeContent) -> Result<(), ApiError> {
    if content.is_root() {
        return Err(rootfs_volume(
            "root volumes are made only by creating a container from an image",
        ));
    }
    Ok(())
}

fn rootfs_volume(message: &str) -> ApiError {
    ApiError::bad_request(message).with_code("rootfs_volume")
}

/// 컨테이너의 루트를 담을 수 있는 풀인지
pub(crate) fn check_root_pool(pool: &StoragePool) -> Result<(), ApiError> {
    if matches!(pool.spec.backend, PoolBackend::Rbd { .. }) {
        return Err(ApiError::bad_request(format!(
            "pool {:?} is Ceph RBD; a container root needs a pool whose volumes nodes can mount",
            pool.name
        )));
    }
    Ok(())
}

fn unsupported(name: &str, what: &str) -> ApiError {
    ApiError::conflict(
        "container_unsupported",
        format!("{name:?} is a container, which does not support {what}"),
    )
}

/// 컨테이너면 409 `container_unsupported`. Task를 만드는 곳([`check_op`])도 같은 규칙을 본다. 이것은 다른 검사보다 먼저 알린다.
pub(crate) fn refuse(vm: &Vm, what: &str) -> Result<(), ApiError> {
    match vm.spec.container {
        Some(_) => Err(unsupported(&vm.name, what)),
        None => Ok(()),
    }
}

/// 컨테이너가 하지 못하는 Task를 만들지 않는다([`container_allows`]). 경로마다 빠뜨리지 않게 Task를 만드는 곳에서 본다.
pub(crate) fn check_op(cluster: &Cluster, op: &TaskOp, target: Uuid) -> Result<(), ApiError> {
    match op {
        TaskOp::BackupLiveRestore { backup, .. } => {
            if let Some(b) = cluster.get::<BackupSpec>(*backup)?
                && b.spec.vm_spec.container.is_some()
            {
                return Err(unsupported(&b.spec.vm_name, "live restore"));
            }
        }
        TaskOp::SnapshotCreate { snapshot } => {
            if let Some(s) = cluster.get::<SnapshotSpec>(*snapshot)?
                && s.spec.memory
                && s.spec.vm_spec.container.is_some()
            {
                return Err(unsupported(&s.spec.name, "snapshots with memory"));
            }
        }
        TaskOp::VolumeMove { .. } => {
            if let Some(v) = cluster.get::<VolumeSpec>(target)?
                && v.spec.content == VolumeContent::Rootfs
                && let Some(vm) = cluster
                    .list::<VmSpec>()?
                    .1
                    .iter()
                    .find(|vm| vm_uses_volume(vm, &v.name) && !is_stopped(vm))
            {
                return Err(unsupported(
                    &vm.name,
                    "moving its volume while it runs; stop it first",
                ));
            }
        }
        // 자기 커널을 쓰면 VM처럼 켜진 채 옮긴다(계획 176).
        TaskOp::VmMigrate { .. } => {
            if let Some(vm) = cluster.get::<VmSpec>(target)?
                && vm.spec.shares_kernel()
            {
                refuse(&vm, "live migration")?;
            }
        }
        op if !container_allows(op) => {
            // 백업 API의 복원 세션은 밖의 도구가 볼륨에 쓴다. 노드 커널이 마운트할 파일 시스템이 될 수 없다.
            if let Some(v) = cluster.get::<VolumeSpec>(target)? {
                check_new_content(v.spec.content)?;
            }
            if let Some(vm) = cluster.get::<VmSpec>(target)? {
                refuse(&vm, "this action")?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// 컨테이너를 `nodes`(위트니스 빼고) 어디에서도 켤 수 없으면 409 `container_unavailable`(`details.nodes`에 노드마다 까닭).
/// 컨테이너가 아니거나 다른 까닭으로 막힌 노드가 있으면 None.
pub(crate) fn unavailable<'a>(
    vm: &Vm,
    inv: &Inventory,
    nodes: impl IntoIterator<Item = &'a Node>,
) -> Option<ApiError> {
    vm.spec.container?;
    let reasons: BTreeMap<String, String> = nodes
        .into_iter()
        .filter(|n| !n.spec.witness)
        .map(|n| {
            no_container(&vm.spec, inv, n, vm.id, &Assign::default())
                .map(|why| (n.name.clone(), why))
        })
        .collect::<Option<_>>()?;
    let list: Vec<&str> = reasons.values().map(String::as_str).collect();
    let mut e = ApiError::conflict(
        "container_unavailable",
        format!("no node can run the container: {}", list.join("; ")),
    );
    e.details = Some(serde_json::json!({ "nodes": reasons }));
    Some(e)
}

/// `POST /containers`
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ContainerCreateRequest {
    pub name: String,
    #[serde(default)]
    #[schema(default)]
    pub labels: BTreeMap<String, String>,
    /// 컨테이너의 스펙. `container`가 있어야 하고 `disks`는 비운다(루트 볼륨 `{name}-root`를 만들어 단다). `machine`을 빼면 `POST /vms`와
    /// 같이 채운다.
    #[schema(value_type = VmSpec)]
    pub spec: serde_json::Value,
    /// 종류가 `rootfs`인 카탈로그 이미지의 id
    pub image: String,
    /// 루트 볼륨을 둘 풀
    pub pool: String,
    /// 루트 볼륨의 크기(바이트, 512의 배수, 이미지의 `min_size_bytes` 이상)
    pub size_bytes: u64,
    /// 루트에 한 번 적는 값: `hostname`(없으면 이름), root의 `password`와 `ssh_keys`, `networks`, `dns`. 다른 칸은 400이다.
    #[serde(default)]
    #[schema(default)]
    pub cloud_init: CloudInit,
}

/// 이미지를 받아 루트 볼륨을 만들고 그것으로 컨테이너를 만드는 Task(`container-create`, 대상은 새 컨테이너의 id)를 돌려준다(202).
/// `POST /vms`와 같은 검사를 먼저 하고, 실패하면 아무것도 남기지 않는다. 컨테이너를 켤 수 있는 노드가 없으면 409
/// `container_unavailable`, 이미지가 루트 묶음이 아니면 400 `rootfs_image`다. 권한 `vm.create`와 `vm.container`, 풀을 쓸 권한이 든다.
#[utoipa::path(post, path = "/containers", tag = "vms",
    request_body = ContainerCreateRequest,
    responses((status = 202, body = orbivisor_types::resource::Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_container(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<ContainerCreateRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, CONTAINERS)?;
    check_name(&req.name)?;
    let mut spec = req.spec;
    fill_machine(&state, &mut spec)?;
    let spec = parse_spec(spec)?;
    if spec.container.is_none() || !spec.disks.is_empty() {
        return Err(ApiError::bad_request(
            "spec must have container and no disks; the root volume is made from the image",
        ));
    }
    if spec.folder.is_some() {
        require_feature(&state.cluster, FOLDERS)?;
    }
    state
        .authz
        .require_new(&principal, Privilege::VmCreate, Kind::Vm, spec.folder)?;
    check_privilege(&state, &principal, &spec, None)?;
    check_attachments(&state, &principal, &spec, None)?;
    crate::numa::check_privilege(&state, &principal, &spec, None)?;
    let pool = find_pool(&state, &req.pool)?;
    state.authz.require_vm_disk_pool(&principal, &pool)?;
    check_root_pool(&pool)?;

    let arch = spec.machine.arch();
    let images: Vec<CatalogImage> = catalog(&state)?.into_iter().map(|(i, _)| i).collect();
    let image = find(&images, &req.image, arch).ok_or_else(|| {
        ApiError::not_found(format!(
            "image {:?} ({}) not found in the catalog",
            req.image,
            arch_name(arch)
        ))
    })?;
    if image.kind.is_disk() {
        return Err(ApiError::bad_request(format!(
            "image {:?} is a VM disk, not a root file system archive",
            req.image
        ))
        .with_code("rootfs_image"));
    }
    if req.size_bytes % 512 != 0 || req.size_bytes < image.min_size_bytes.max(1) {
        return Err(ApiError::bad_request(format!(
            "size_bytes must be a multiple of 512 and at least {} (the size of image {:?})",
            image.min_size_bytes, image.id
        )));
    }
    let cloud_init = guest_values(req.cloud_init, spec.nics.len())?;
    let held_start =
        spec.power == PowerState::Running && crate::restore_hold::check_start(&state, &principal)?;

    let mut vm: Vm = Resource::new(req.name, spec);
    vm.labels = req.labels;
    crate::fence::label_new(
        crate::fence::of(&state, &principal)?.as_ref(),
        &mut vm.labels,
    )?;
    orbivisor_types::recovery_check::drop_test_labels(&Default::default(), &mut vm.labels);
    let start = vm.spec.power == PowerState::Running;
    let scoring = crate::score::scorer(&state, start && vm.spec.node.is_none()).await;
    let _lock = state.vm_lock.lock().await;
    // 만들고 있는 컨테이너의 이름, 볼륨, 주소도 쓰인 것으로 본다.
    let pending = pending(&state.cluster)?;
    let used = |name: &str| pending.iter().any(|(vm, _)| vm.name == name);
    if used(&vm.name) || state.cluster.get_by_name::<VmSpec>(&vm.name)?.is_some() {
        return Err(ApiError::conflict(
            "name_taken",
            format!("VM {:?} already exists", vm.name),
        ));
    }
    let (_, volumes) = state.cluster.list::<VolumeSpec>()?;
    let root = volume_name(&vm.name, "root", |n| {
        volumes.iter().any(|v| v.name == n) || pending.iter().any(|(_, v)| v.name == n)
    });
    vm.spec.disks = vec![DiskSpec {
        volume: root.clone(),
        bus: DiskBus::VirtioBlk,
        boot_order: None,
        serial: None,
        wwn: None,
        read_only: false,
        shared: false,
    }];
    let mut planned = Planned::default();
    for (vm, volume) in pending {
        planned.vms.push(vm);
        planned.volumes.push(volume);
    }
    let content = vm.spec.root_content().unwrap_or(VolumeContent::Rootfs);
    let mut volume = root_volume(root, &pool.name, req.size_bytes, content);
    volume.status.node = vm.spec.node;
    let sizes = [(volume.name.clone(), req.size_bytes)].into();
    crate::quota::precheck_new_vm(&state.cluster, &vm.spec, &sizes)?;
    if volume.status.node.is_none() {
        planned.unplaced.insert(volume.id);
    }
    planned.volumes.push(volume);
    prepare_with(&state, &mut vm, &scoring.scorer(), &planned)
        .map_err(|e| hide_node_reasons(&state, &principal, e))?;
    let node = match vm.spec.node.filter(|_| start) {
        Some(node) => node,
        None => {
            build_node(&state, &vm, &pool).map_err(|e| hide_node_reasons(&state, &principal, e))?
        }
    };

    let mut detail = format!(
        "container create {} from image {} in pool {}",
        vm.name, image.id, pool.name
    );
    if vm.spec.container.is_some_and(|c| c.nesting) {
        detail.push_str(" with nesting");
    }
    let mut draft = ContainerDraft {
        name: vm.name,
        labels: vm.labels,
        spec: vm.spec,
        pool: pool.name,
        size_bytes: req.size_bytes,
        url: image.url.clone(),
        sha256: None,
        sha512: None,
        checksum_url: None,
        cloud_init,
    };
    match image.checksum.clone() {
        Checksum::Sha256 { value } => draft.sha256 = Some(value),
        Checksum::Sha512 { value } => draft.sha512 = Some(value),
        Checksum::Sums { url } => draft.checksum_url = Some(url),
    }
    let op = TaskOp::ContainerCreate {
        draft: Box::new(draft),
    };
    let mut task = create_task(&state.cluster, op, vm.id, node).await?;
    if held_start {
        crate::restore_hold::allow_start(&state.cluster, vm.id).await?;
    }
    audit.detail(detail);
    public_task(&mut task, true);
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 루트에 적을 값을 검사하고 비밀번호를 해시한다. 컨테이너에는 cloud-init이 돌지 않으므로 스크립트와 사용자는 받지 않는다.
fn guest_values(mut ci: CloudInit, nics: usize) -> Result<CloudInit, ApiError> {
    if ci.user.is_some()
        || ci.user_data.is_some()
        || ci.vendor_data.is_some()
        || !ci.instance_id.is_content()
    {
        return Err(ApiError::bad_request(
            "cloud_init of a container can have only hostname, password, ssh_keys, networks and dns",
        ));
    }
    ci.validate(nics)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    if let Some(password) = &mut ci.password {
        if password == PASSWORD_MASK {
            return Err(ApiError::bad_request(
                "cloud_init.password: give a new password",
            ));
        }
        if !is_crypt_hash(password) {
            *password = crypt_password(password);
        }
    }
    Ok(ci)
}

fn root_volume(name: String, pool: &str, size_bytes: u64, content: VolumeContent) -> Volume {
    let mut volume: Volume = Resource::new(
        name,
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: pool.into(),
            size_bytes,
            format: ImageFormat::Raw,
            content,
            base: None,
            replica_of: None,
        },
    );
    volume.status.phase = VolumePhase::Ready;
    volume
}

/// 끝나지 않은 만들기 Task가 만들 컨테이너와 그 볼륨
fn pending(cluster: &Cluster) -> Result<Vec<(Vm, Volume)>, ApiError> {
    let (_, tasks) = cluster.list::<TaskSpec>()?;
    Ok(tasks
        .into_iter()
        .filter(|t| !t.status.state.is_finished())
        .filter_map(|t| {
            let TaskOp::ContainerCreate { draft } = t.spec.op else {
                return None;
            };
            let root = draft.spec.disks.first()?.volume.clone();
            let content = draft.spec.root_content()?;
            let mut volume = root_volume(root, &draft.pool, draft.size_bytes, content);
            volume.status.node = Some(t.spec.node);
            let mut vm: Vm = Resource::new(draft.name, draft.spec);
            vm.id = t.spec.target;
            Some((vm, volume))
        })
        // 이미 만들어 끝나 가는 것은 저장된 것으로 본다.
        .filter(|(vm, _)| !matches!(cluster.get::<VmSpec>(vm.id), Ok(Some(_))))
        .collect())
}

/// 꺼진 채 만들 컨테이너의 루트를 만들 노드: 요청이 준 노드, 아니면 풀을 쓸 수 있고 컨테이너가 준비된 노드(이 노드 먼저)
fn build_node(state: &AppState, vm: &Vm, pool: &StoragePool) -> Result<Uuid, ApiError> {
    let inv = Inventory::load(&state.cluster)?;
    let mut nodes: Vec<&Node> = inv
        .nodes
        .iter()
        .filter(|n| vm.spec.node.is_none_or(|id| n.id == id))
        .collect();
    if let Some(e) = unavailable(vm, &inv, nodes.iter().copied()) {
        return Err(e);
    }
    nodes.sort_by_key(|n| n.id != state.node);
    nodes
        .into_iter()
        .find(|n| {
            n.status.online
                && n.status.arch == Some(vm.spec.machine.arch())
                && pool_usable_on(pool, n)
                && no_container(&vm.spec, &inv, n, vm.id, &Assign::default()).is_none()
        })
        .map(|n| n.id)
        .ok_or_else(|| {
            ApiError::conflict(
                "no_node",
                format!(
                    "no online node can both run containers and use pool {:?}",
                    pool.name
                ),
            )
        })
}

#[cfg(test)]
mod tests {
    use orbivisor_types::resource::Resource;
    use serde_json::json;

    use super::*;
    use crate::tasks::tests::one_node_cluster;

    /// 되지 않는 Task는 어느 길로 와도 만들지 않는다.
    #[tokio::test]
    async fn tasks_that_a_container_cannot_do_are_not_created() {
        let dir = tempfile::tempdir().unwrap();
        let cluster = one_node_cluster(dir.path()).await;
        let spec = |container: bool| -> VmSpec {
            let mut spec = json!({
                "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt", "power": "running",
                "disks": [{ "volume": if container { "root" } else { "disk" }, "bus": "virtio-blk" }],
            });
            if container {
                spec["container"] = json!({});
            }
            serde_json::from_value(spec).unwrap()
        };
        let ct: Vm = Resource::new("ct", spec(true));
        let vm: Vm = Resource::new("vm", spec(false));
        let volume = |name: &str, content: &str| -> Volume {
            let v = json!({ "pool": "p", "size_bytes": 1, "format": "raw", "content": content });
            Resource::new(name, serde_json::from_value(v).unwrap())
        };
        let (root, disk) = (volume("root", "rootfs"), volume("disk", "disk"));
        let backup = |vm: &Vm| -> orbivisor_types::backup::Backup {
            let b = json!({ "vm": vm.id, "vm_name": vm.name, "pool": "p", "vm_spec": vm.spec });
            Resource::new(format!("b-{}", vm.name), serde_json::from_value(b).unwrap())
        };
        let (b_ct, b_vm) = (backup(&ct), backup(&vm));
        for v in [&ct, &vm] {
            cluster.create(v).await.unwrap();
        }
        for v in [&root, &disk] {
            cluster.create(v).await.unwrap();
        }
        for b in [&b_ct, &b_vm] {
            cluster.create(b).await.unwrap();
        }
        let node = Uuid::now_v7();
        for op in [
            TaskOp::VmMigrate {
                node,
                pool: None,
                pools: Default::default(),
            },
            TaskOp::VmReplicate { node },
            TaskOp::VmTemplateTools,
            TaskOp::VmGuestAgentUpdate,
            TaskOp::VmOsPatchCheck { source: None },
            TaskOp::VmFtProtect,
            TaskOp::VmFirmwareReset {
                uefi_vars: true,
                tpm: false,
                secure_boot: None,
            },
            TaskOp::VmEncrypt {
                provider: "p".into(),
            },
            TaskOp::VmDecrypt,
            TaskOp::VmExport { export: node },
        ] {
            let e = check_op(&cluster, &op, ct.id).unwrap_err();
            assert_eq!(e.code, "container_unsupported", "{op:?}");
            assert!(check_op(&cluster, &op, vm.id).is_ok(), "{op:?}");
        }
        let restore = |backup| TaskOp::BackupLiveRestore {
            backup,
            name: "n".into(),
            pool: "p".into(),
            folder: None,
            remap: None,
        };
        assert!(check_op(&cluster, &restore(b_ct.id), node).is_err());
        assert!(check_op(&cluster, &restore(b_vm.id), node).is_ok());
        let mv = TaskOp::VolumeMove { pool: "p2".into() };
        assert!(check_op(&cluster, &mv, root.id).is_err());
        assert!(check_op(&cluster, &mv, disk.id).is_ok());
        let session = TaskOp::BackupApiSession {
            mode: orbivisor_types::backup_api::SessionMode::Write,
            since: None,
            quiesce: false,
            lease_s: 60,
            ticket_sha256: String::new(),
            chain: None,
            firmware: false,
        };
        let e = check_op(&cluster, &session, root.id).unwrap_err();
        assert_eq!(e.code, "rootfs_volume");
        assert!(check_op(&cluster, &session, disk.id).is_ok());
        assert!(check_op(&cluster, &session, ct.id).is_err());
        for op in [TaskOp::VmStart, TaskOp::VmStop, TaskOp::VmMoveCold { node }] {
            assert!(check_op(&cluster, &op, ct.id).is_ok(), "{op:?}");
        }
        cluster.shutdown().await.unwrap();
    }
}
