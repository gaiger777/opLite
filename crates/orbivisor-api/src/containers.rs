//! 시스템 컨테이너(계획 175 §3)의 API 규칙: 스펙 검사, 권한, 루트 볼륨, 하지 못하는 작업.

use axum::http::StatusCode;
use orbivisor_cluster::Cluster;
use orbivisor_types::authz::Privilege;
use orbivisor_types::backup::BackupSpec;
use orbivisor_types::container::container_allows;
use orbivisor_types::node::CONTAINERS;
use orbivisor_types::resource::Kind;
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{Volume, VolumeContent, VolumeSpec};
use orbivisor_types::task::TaskOp;
use orbivisor_types::vm::{Vm, VmSpec};
use uuid::Uuid;

use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::ApiError;
use crate::state::AppState;
use crate::vms::{is_stopped, vm_uses_volume};

/// 컨테이너를 만들거나(`current` 없음) 격리를 푸는 것(`nesting` 바꾸기)은 `vm.container`가 든다.
pub(crate) fn check_privilege(
    state: &AppState,
    principal: &Principal,
    spec: &VmSpec,
    current: Option<&Vm>,
) -> Result<(), ApiError> {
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
    if let Some(vm) = current
        && vm.spec.container != spec.container
        && !is_stopped(vm)
    {
        return Err(ApiError::conflict(
            "vm_running",
            format!("stop container {:?} to change its nesting", vm.name),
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
    let root = volume.spec.content == VolumeContent::Rootfs;
    match spec.container.is_some() {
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

/// 사용자가 올리거나 받거나 비워 만드는 볼륨은 컨테이너 루트가 될 수 없다.
pub(crate) fn check_new_content(content: VolumeContent) -> Result<(), ApiError> {
    if content == VolumeContent::Rootfs {
        return Err(rootfs_volume(
            "root volumes are made only by creating a container from an image",
        ));
    }
    Ok(())
}

fn rootfs_volume(message: &str) -> ApiError {
    ApiError::bad_request(message).with_code("rootfs_volume")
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
