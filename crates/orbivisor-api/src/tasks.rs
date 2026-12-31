//! Task 실행기. 이 노드에 배정된 Task를 저장소에서 받아 실행하고 결과를 기록한다.
//!
//! API는 Task를 저장소에 만들기만 한다. 실행기는 reconciler처럼 목록을 읽고 그 revision부터
//! 구독하므로, 어느 노드의 API가 만든 Task든 대상 노드에서 실행된다.

mod agent_inject;
pub(crate) mod backup;
mod backup_api;
pub(crate) mod backup_store;
pub(crate) mod bucket;
mod ceph;
mod clone;
mod clone_snapshot;
mod container;
pub(crate) use clone_snapshot::left_snapshot;
mod download;
pub(crate) mod drain;
mod encrypt;
mod export;
pub(crate) mod failure;
pub(crate) mod file_restore;
mod firmware;
mod fleet_migrate;
pub(crate) mod fleet_move;
pub(crate) mod fleet_receive;
pub(crate) mod ft_protect;
mod guest_patch;
mod hotplug;
mod import;
pub(crate) mod live_restore;
mod migrate;
mod move_cold;
pub(crate) mod network_migrate;
mod pool_file;
// DPM 대기·깨우기(계획 93-5)
mod power;
mod replica_recover;
mod replicate;
pub mod restart;
mod san;
pub(crate) mod sdn;
mod share;
mod snapshot;
mod store_recover;
mod store_tasks;
mod template;
mod vm_replicate;
pub(crate) mod vmware;
mod volume_move;
mod volume_reclaim;
mod volume_snapshot;

pub(crate) use ceph::update_ceph as update_ceph_status;
pub(crate) use clone::{LINKED_ONLY_FROM_TEMPLATES, unlinkable, volume_name};
pub(crate) use migrate::addr_host;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::watch::WatchEvent;
use orbivisor_cluster::{ChangeContext, Cluster, ClusterError};
use orbivisor_driver::ceph::CephHost;
use orbivisor_driver::ovn::OvnHost;
use orbivisor_driver::{DriverError, Hypervisor, ISO_HEADER_LEN, Storage, is_iso_image};
use orbivisor_peer::Peers;
use orbivisor_reconciler::{FirewallGate, FirmwareFetcher, ReconcilerHandle};
use orbivisor_types::backup::{BackupPhase, BackupSpec};
use orbivisor_types::folder::FolderSpec;
use orbivisor_types::history::{Actor, ActorAuth, ChangeMeta, ChangeSource};
use orbivisor_types::host_trust::TrustFolders;
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::snapshot::{SnapshotPhase, SnapshotSpec};
use orbivisor_types::storage::{
    SourceFormat, StoragePool, StoragePoolSpec, Volume, VolumePhase, VolumeSpec, VolumeStatus,
    is_shared, pool_listed_on,
};
use orbivisor_types::task::{Task, TaskFailure, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::{oneshot, watch};
use tokio::task::{AbortHandle, JoinHandle};
use uuid::Uuid;

use crate::error::ApiError;
use crate::schedule::task_failed;
use crate::snapshots::{uses_block_snapshots, vm_placement};
use crate::state::AppState;
use crate::tasks::failure::coded;
use crate::updates::Updates;
use crate::vm_imports::ImportCredentials;
use crate::vms::{is_stopped, vm_uses_volume};
use crate::volumes::usable_node;
use orbivisor_types::task_failure::code;

/// Task를 만든 API 요청의 사용자 id를 담는 레이블(요청 밖에서 만든 Task — 스케줄러·HA·정리 작업 — 에는 없다)
pub const REQUESTED_BY: &str = "requested-by";

/// 요청한 사용자의 이름(계획 77 — 만들 때의 스냅숏, 웹이 사용자 목록 없이 보인다)
pub const REQUESTED_BY_NAME: &str = "requested-by-name";
/// 대상의 이름과 종류(계획 77 — 만들 때의 스냅숏, 대상을 지운 뒤에도 이름이 남는다)
pub const TARGET_NAME: &str = "target-name";
pub const TARGET_KIND: &str = "target-kind";

/// Task 대상이 될 수 있는 종류(id가 종류를 넘어 고유하므로 처음 찾은 것이 대상이다)
const TARGET_KINDS: [Kind; 28] = [
    Kind::Vm,
    Kind::Volume,
    Kind::VolumeSnapshot,
    Kind::SharedFolder,
    Kind::S3Bucket,
    Kind::Backup,
    Kind::VmImport,
    Kind::Node,
    Kind::BackupStore,
    Kind::VmwareMigration,
    Kind::VmwareVm,
    Kind::VmExport,
    Kind::ApplySet,
    Kind::Certificate,
    Kind::Network,
    Kind::StoragePool,
    Kind::Snapshot,
    Kind::BackupJob,
    Kind::Router,
    Kind::LoadBalancer,
    Kind::NetworkMigration,
    Kind::RecoveryPlan,
    Kind::DrRun,
    Kind::Remote,
    Kind::HaGroup,
    Kind::Ceph,
    Kind::Sdn,
    Kind::FlowSuggestion,
];

/// 요청자(id [`REQUESTED_BY`]·이름)와 대상 이름 레이블을 단다(계획 77). 레이블이라 옛 노드도 그대로 읽고, 실행기가
/// status를 다시 써도 남는다. Task를 저장하기 바로 전에(대상이 정해진 뒤) 부른다.
pub(crate) fn label_task(cluster: &Cluster, task: &mut Task) {
    // 요청한 사용자(리뷰 2 N7). 레이블이라 옛 노드도 그대로 읽는다(`TaskSpec`은 모르는 칸을 거절한다).
    if let Some(user) = crate::audit::requester() {
        task.labels
            .insert(REQUESTED_BY.to_string(), user.to_string());
    }
    if let Some(p) = crate::audit::principal() {
        task.labels.insert(REQUESTED_BY_NAME.to_string(), p.name);
    }
    if task.spec.target.is_nil() {
        return;
    }
    for kind in TARGET_KINDS {
        if let Ok(Some(raw)) = cluster.get_raw(kind, task.spec.target) {
            task.labels.insert(TARGET_NAME.to_string(), raw.name);
            task.labels
                .insert(TARGET_KIND.to_string(), kind.as_str().to_string());
            return;
        }
    }
}

/// 공유 디스크(계획 121 §5.5)가 있는 VM·공유 볼륨에는 한 시점을 잡거나 디스크를 바꿔 쓰는 Task를 만들지 않는다: VM 스냅샷·
/// 백업·복제·내보내기·암호화와 볼륨 스냅샷·복사는 409 `shared_disk`. 여러 VM이 함께 쓰는 디스크의 일관된 시점을 잡을 수
/// 없고, 스냅샷을 되돌리면 다른 VM의 디스크도 바뀐다. 경로마다 따로 보지 않게 Task를 만드는 곳 하나에서 본다.
fn check_shared_disks(cluster: &Cluster, op: &TaskOp, target: Uuid) -> Result<(), ApiError> {
    let refuse = |what: String| {
        Err(ApiError::conflict(
            "shared_disk",
            format!(
                "{what}; snapshots, backups, clones, exports, encryption and adding guest tools do not support shared disks"
            ),
        ))
    };
    match op {
        TaskOp::SnapshotCreate { .. }
        | TaskOp::VmBackup { .. }
        | TaskOp::VmClone { .. }
        | TaskOp::VmExport { .. }
        | TaskOp::VmTemplateTools
        | TaskOp::VmEncrypt { .. } => {
            if let Some(vm) = cluster.get::<VmSpec>(target)?
                && let Some(d) = vm.spec.disks.iter().find(|d| d.shared)
            {
                return refuse(format!("VM {:?} has shared disk {:?}", vm.name, d.volume));
            }
        }
        TaskOp::VolumeSnapshot | TaskOp::VolumeCopy { .. } => {
            let volume = match op {
                TaskOp::VolumeCopy { source, .. } => Some(*source),
                _ => cluster
                    .get::<orbivisor_types::storage::VolumeSnapshotSpec>(target)?
                    .map(|s| s.spec.volume),
            };
            if let Some(v) = volume
                .map(|id| cluster.get::<VolumeSpec>(id))
                .transpose()?
                .flatten()
                && v.spec.shared
            {
                return refuse(format!("volume {:?} is shared", v.name));
            }
        }
        _ => {}
    }
    Ok(())
}

/// 새 Task를 저장소에 만든다. 이름은 id 문자열이다. API 요청 안이면 요청한 사용자를 [`REQUESTED_BY`] 레이블에 둔다.
pub(crate) async fn create_task(
    cluster: &Cluster,
    op: TaskOp,
    target: Uuid,
    node: Uuid,
) -> Result<Task, ApiError> {
    create_task_with_id(cluster, Uuid::now_v7(), op, target, node).await
}

/// [`create_task`]와 같되 Task id를 미리 정한다(대상에 먼저 적어 두는 Task — VMware 되돌림 다시 하기).
pub(crate) async fn create_task_with_id(
    cluster: &Cluster,
    id: Uuid,
    op: TaskOp,
    target: Uuid,
    node: Uuid,
) -> Result<Task, ApiError> {
    check_shared_disks(cluster, &op, target)?;
    crate::containers::check_op(cluster, &op, target)?;
    crate::ft_api::check_op(cluster, &op, target)?;
    crate::dr::replica::check_op(cluster, &op, target)?;
    crate::lb_proxy::check_op(cluster, &op, target)?;
    // 템플릿 Task와 새 칸은 옛 노드가 풀지 못한다(계획 58). 경로마다 검증 전에 보지만, 빠뜨린 길이 없게 여기서도 본다.
    if op.needs_templates() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::TEMPLATES)?;
    }
    // 임시 스냅샷에서 복제하는 새 칸도 옛 노드가 풀지 못한다(계획 157).
    if op.needs_clone_snapshot() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::CLONE_SNAPSHOT)?;
    }
    if op.needs_clone_many() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::CLONE_MANY)?;
    }
    // 펌웨어 초기화 Task는 옛 노드가 풀지 못한다(계획 59).
    if op.needs_vtpm() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::VTPM)?;
    }
    // 잠금·옮기기 Task도 옛 노드가 풀지 못한다(계획 67).
    if op.needs_sdn_services() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::SDN_SERVICES)?;
    }
    // 파일 복원 Task도 옛 노드가 풀지 못한다(계획 69).
    if op.needs_file_restore() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::FILE_RESTORE)?;
    }
    // 공개 백업 API 세션 Task도 옛 노드가 풀지 못한다(계획 113).
    if op.needs_backup_api() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::BACKUP_API)?;
    }
    // VMware 이전·VM 내보내기 Task도 옛 노드가 풀지 못한다(계획 72).
    if op.needs_vmware_migrate() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::VMWARE_MIGRATE)?;
    }
    if op.needs_vm_export() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::VM_EXPORT)?;
    }
    // 업데이트 묶음 Task도 옛 노드가 풀지 못한다(계획 152).
    if op.needs_update_bundles() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::UPDATE_BUNDLES)?;
    }
    // 앞 판 확인 Task도 옛 노드가 풀지 못한다(계획 179).
    if op.needs_upgrade_rollback() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::UPGRADE_ROLLBACK)?;
    }
    if op.needs_os_patching() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::OS_PATCHING)?;
    }
    // 볼륨 스냅샷·복사 Task도 옛 노드가 풀지 못한다(계획 88).
    if op.needs_volume_snapshots() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::VOLUME_SNAPSHOTS)?;
    }
    // 저장소 되돌리기 Task도 옛 노드가 풀지 못한다(계획 78).
    if op.needs_store_recover() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::STORE_RECOVER)?;
    }
    // 선언형 적용·ACME 주문 Task도 옛 노드가 풀지 못한다(계획 73).
    if op.needs_declarative() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::DECLARATIVE)?;
    }
    if op.needs_acme() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::ACME)?;
    }
    // 흐름 제안 셈 Task도 옛 노드가 풀지 못한다(계획 89-6).
    if op.needs_flow_suggestions() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::FLOW_SUGGESTIONS)?;
    }
    // 클러스터 사이 옮기기 Task도 옛 노드가 풀지 못한다(계획 90).
    if op.needs_fleet_migrate() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::FLEET_MIGRATE)?;
    }
    // 꺼서 옮기기 Task도 옛 노드가 풀지 못한다(계획 94-5).
    if op.needs_disk_move() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::DISK_MOVE)?;
    }
    if op.needs_gpu() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::GPU)?;
    }
    // 공유 폴더 Task도 옛 노드가 풀지 못한다(계획 194 2부).
    if op.is_share() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::SHARED_FOLDERS)?;
    }
    // S3 버킷 Task도 옛 노드가 풀지 못한다(계획 195 2부).
    if op.is_bucket() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::S3_BUCKETS)?;
    }
    // Ceph 수명 관리 Task도 옛 노드가 풀지 못한다(계획 130-2).
    if op.needs_ceph_pool_policy() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::CEPH_POOL_POLICY)?;
    }
    if op.needs_ceph_pool_change() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::CEPH_POOL_CHANGE)?;
    }
    if op.needs_ceph_crush_topology() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::CEPH_CRUSH_TOPOLOGY)?;
    }
    if op.needs_ceph_key_rotation() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::CEPH_KEY_ROTATION)?;
    }
    if op.needs_ceph_fs() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::CEPH_FS)?;
    }
    if op.needs_ceph_s3() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::CEPH_S3)?;
    }
    if op.needs_ceph_maintenance() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::CEPH_MAINTENANCE)?;
    }
    if op.needs_ceph_lifecycle() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::CEPH_LIFECYCLE)?;
    }
    // 묶음 만들기 Task도 옛 노드가 풀지 못한다(계획 124).
    if op.needs_vm_batch() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::VM_BATCH)?;
    }
    // 에이전트 업데이트 Task도 옛 노드가 풀지 못한다(계획 140).
    if op.needs_guest_agent_update() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::GUEST_AGENT_UPDATE)?;
    }
    // 에이전트를 넣는 Task·초안 칸도 옛 노드가 풀지 못한다(계획 96-8).
    if op.needs_guest_tools_inject() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::GUEST_TOOLS_INJECT)?;
    }
    if op.needs_containers() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::CONTAINERS)?;
    }
    if op.needs_ft() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::VM_FT)?;
    }
    if op.needs_san_connect() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::SAN_CONNECT)?;
    }
    if op.needs_fc_san() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::FC_SAN)?;
    }
    if op.needs_volume_reclaim() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::VOLUME_RECLAIM)?;
    }
    // 상태 백업 Task도 옛 노드가 풀지 못한다(계획 143).
    if op.needs_state_backup() {
        crate::cluster::require_feature(cluster, orbivisor_types::node::STATE_BACKUP)?;
    }
    let mut task: Task = Resource::new("", TaskSpec { op, target, node });
    task.id = id;
    task.name = task.id.to_string();
    label_task(cluster, &mut task);
    task.revision = cluster.create(&task).await?;
    crate::audit::note_task(task.id);
    Ok(task)
}

#[derive(Clone)]
pub struct TaskRunnerConfig {
    /// 이 노드의 id. `spec.node`가 이 값인 Task만 실행한다.
    pub node: Uuid,
    /// Task 하나가 이보다 오래 걸리면 실패로 끝낸다.
    pub timeout: Duration,
    /// 저장소 쓰기가 실패했을 때 다시 시도하는 간격, VM 상태를 다시 확인하는 간격
    pub poll_interval: Duration,
    /// API가 올린 이미지를 받아 두는 디렉터리. 시작할 때 Task가 없는 파일을 지운다.
    pub upload_dir: Option<PathBuf>,
    /// VM별 상태 디렉터리의 뿌리(`QemuConfig::state_dir`). 스냅샷의 UEFI 변수 사본을 둔다.
    /// 없으면 변수를 복사하거나 되돌리지 않는다.
    pub state_dir: Option<PathBuf>,
    /// NFS 풀을 마운트하는 디렉터리(opld의 `{data_dir}/pools`). 백업 Task가 백업 풀의 파일 경로를 정한다.
    pub mount_root: PathBuf,
    /// 풀이 마운트되지 않아 시작할 때 지우지 못한 고아 볼륨, 시간을 넘긴 블록 스냅샷이 남긴 태그를
    /// 다시 지워 보는 간격
    pub orphan_retry: Duration,
    /// 블록 스냅샷이 남긴 태그, 이 노드에서 켜진 채 남은 볼륨을 다시 찾아 정리하는 간격(시작할 때
    /// 한 번 찾고 그 뒤로). 확정되지 않았거나 확정 뒤 남은 마이그레이션 QEMU도 이 간격으로 정리한다.
    pub tag_sweep: Duration,
    /// 라이브 마이그레이션을 보낼 때 대상 노드를 부르는 노드 간 클라이언트. 없으면 마이그레이션 Task는
    /// 실패한다.
    pub peers: Option<Arc<Peers>>,
    /// 이 노드의 무중단 이중화 관리자(계획 177). 없으면 이중화 Task는 실패한다.
    pub ft: Option<Arc<crate::ft::FtManager>>,
    /// 마이그레이션을 보내는 대역폭 상한(바이트/초). `None`이면 QEMU 기본값
    pub migration_bandwidth: Option<u64>,
    /// 마이그레이션이 이 시간 안에 끝나지 않으면 취소한다. 마이그레이션 Task는 `timeout` 대신 이것을 쓴다.
    pub migration_timeout: Duration,
    /// 로컬 디스크를 복사하는 마이그레이션에서 디스크 미러가 모두 따라잡기(`ready`)까지의 한도
    /// (`[migration] disk_timeout`). 메모리 단계는 `migration_timeout`이다.
    pub migration_disk_timeout: Duration,
    /// 마이그레이션 디스크 기록 파일의 디렉터리(opld의 `{data_dir}/migration-disks`). 받는 쪽
    /// (`IncomingConfig::migration_disks`)과 같다. 없으면 로컬 디스크를 복사하는 마이그레이션은 실패한다.
    pub migration_disks: Option<PathBuf>,
    /// 클러스터 사이 옮기기 통로의 대역폭(바이트/초, `[fleet] bandwidth_mib` — 없으면 제한 없음, 계획 90-7). 요청의
    /// `bandwidth_mib`가 이긴다.
    pub fleet_bandwidth: Option<u64>,
    /// 클러스터 사이 옮기기의 commit 응답이 모호할 때 대상에 묻는 동안(`[fleet] commit_timeout`, 기본 10분 — 계획 90-7).
    /// 지나면 `in_doubt`.
    pub fleet_commit_timeout: Duration,
    /// 스냅샷·복제가 UEFI 변수를 복사하기 전에, 변수 파일이 다른 노드에 있으면 받아 온다. 없으면
    /// 이 노드의 파일을 그대로 쓴다.
    pub firmware: Option<Arc<dyn FirmwareFetcher>>,
    /// 이 노드가 받은 ESXi 가져오기의 자격 증명. 가져오기 Task가 쓰고, 끝나거나 지우면 지운다. API
    /// (`AppState::import_credentials`)와 같은 것을 넘긴다.
    pub import_credentials: Arc<ImportCredentials>,
    /// 이 노드의 업데이트 확인. 없으면(업데이트가 꺼진 노드) 업데이트 확인 Task는 실패한다.
    pub updates: Option<Arc<Updates>>,
    /// 이 노드의 API 상태. 노드 비우기 Task가 마이그레이션 API와 같은 확인으로 Task를 만들 때 쓴다
    /// (이 노드의 API와 `vm_lock`을 함께 쓴다). 없으면 비우기 Task는 실패한다.
    pub api: Option<Arc<AppState>>,
    /// 핫플러그 Task가 떼기·줄이기에서 게스트가 내려 주기를 기다리는 한도(기본 60초)
    pub hotplug_timeout: Duration,
    /// 핫플러그 Task가 보안 그룹을 건 NIC를 붙이기 전에 이 노드의 방화벽 규칙을 넣는다(reconciler가 켤 때와 같음).
    /// 없으면 그런 NIC는 붙이지 않는다.
    pub firewall: Option<Arc<dyn FirewallGate>>,
    /// 복제 Task가 보내는 대역폭 상한(바이트/초, 디스크 수로 나눈다). `None`이면 제한 없음(`[replication] bandwidth_mib`)
    pub replication_bandwidth: Option<u64>,
    /// 복제 Task가 보낸 양의 합이 이 시간 동안 늘지 않으면 실패한다(끊긴 링크). 복제 Task는 시간 제한이 없다.
    pub replication_stall: Duration,
    /// 복제본 기록 파일의 디렉터리(opld의 `{data_dir}/replicas`, 받는 쪽·reconciler와 같다). 없으면 복제 Task는
    /// 실패한다.
    pub replica_dir: Option<PathBuf>,
    /// 이 노드에서 Ceph를 세우는 단계들(opld `[ceph]`). 없으면 Ceph Task는 실패한다.
    pub ceph: Option<Arc<CephHost>>,
    /// 이 노드의 S3 게이트웨이(계획 195). 없으면 게이트웨이 Task는 실패한다.
    pub s3: Option<Arc<crate::s3_agent::S3Gateway>>,
    /// 이 노드에서 OVN을 세우는 단계들(opld `[sdn]`, 계획 65). 없으면 SDN Task는 실패한다.
    pub sdn: Option<Arc<OvnHost>>,
    /// URL에서 받기(`volume-download`)가 루프백·링크 로컬·사설망 주소에서도 받는지(opld `[download] allow_private`,
    /// 기본 false — 노드 안쪽이나 클라우드 메타데이터에 닿지 않게)
    pub download_allow_private: bool,
    /// VM을 지울 때 놓친 상태 디렉터리(`{state_dir}/vm/{id}`)는 마지막으로 바뀐 지 이만큼 지나야 지운다(계획 59 §10, 기본
    /// 1시간). 정리는 `tag_sweep`마다 돈다. 이 노드가 지우기를 본 VM의 디렉터리는 기다리지 않고 바로 지운다.
    pub state_dir_min_age: Duration,
    /// 이 노드의 CPU 다시 읽기(계획 63). 없으면 `node-cpu-probe` Task는 실패한다.
    pub cpu: Option<Arc<dyn crate::cpu::CpuRefresher>>,
    /// 네트워크 옮기기(계획 67)가 VM 하나의 끄기·켜기·핫플러그를 기다리는 한도(기본 15분 — 시험은 줄인다)
    pub migration_vm_wait: Duration,
    /// 꺼진 VM·옛 백업을 저장소로 읽는 `qemu-nbd`(계획 68 §8.2)
    pub qemu_nbd: PathBuf,
    /// 이 노드의 게스트 도구 ISO(템플릿에 에이전트 넣기 — 계획 96-8). 없으면 그 Task는 실패한다.
    pub guest_tools: Option<PathBuf>,
    /// 저장소 백업·복원의 유닉스 소켓 디렉터리(경로 길이 한도 안 — opld는 `{data_dir}/run`)
    pub backup_run_dir: PathBuf,
    /// fleecing 시작 전 남아 있어야 할 공간의 최소(디스크 크기 합의 10%와 큰 쪽, `[backup] fleece_reserve_min_mib`)
    pub fleece_reserve_min: u64,
    /// fleecing 지킴이가 읽기를 끊는 남은 공간(`[backup] fleece_min_free_mib`)
    pub fleece_min_free: u64,
    /// 저장소 복원 NBD 서버의 풀린 청크 캐시(MiB, `[backup] serve_cache_mib`)
    pub serve_cache_mib: u64,
    /// 저장소 쓰기 잠금·GC 기다림을 다시 보는 간격(기본 5초)
    pub store_poll: Duration,
    /// GC가 시작 때 진행 중이던 백업을 기다리는 한도(기본 24시간 — 넘으면 아무것도 지우지 않고 실패)
    pub gc_wait_max: Duration,
    /// 라이브 복원 오버레이를 만드는 `qemu-img`(계획 68 §11.2)
    pub qemu_img: PathBuf,
    /// 라이브 복원이 저장소 백업을 내보내는 `backup-serve` 헬퍼의 실행 파일(opld 자신). 없으면 opld 안에서 내보낸다
    /// (시험 — opld가 다시 뜨면 Task가 다시 띄운다).
    pub backup_serve_exe: Option<PathBuf>,
    /// 헬퍼를 systemd scope(`orbivisor-bkserve-<id>`)로 감싸 opld가 다시 떠도 살게 한다(systemd가 있는 Linux).
    pub backup_serve_scope: bool,
    /// VMware 이전 동기화(계획 72): 읽기·쓰기 한 조각이 이만큼 끝나지 않으면 회차가 실패한다(바이트가 늘지 않음).
    pub vmware_stall: Duration,
    /// VMware 이전 동기화: 디스크별 체크포인트를 적는 바이트 간격(시험이 줄인다).
    pub vmware_checkpoint_bytes: u64,
    /// VMware 전환(계획 72 §10.1): 만든 VM이 `running`으로 보이기를 기다리는 시간(5분)
    pub vmware_start_timeout: Duration,
    /// VMware 전환: 게스트 종료 기다림의 상한(시험이 줄인다 — 없으면 계획의 `shutdown_timeout_s`)
    pub vmware_shutdown_limit: Option<Duration>,
    /// VMware 따뜻한 이전의 델타 주기(시험이 줄인다 — 없으면 계획의 `sync.interval_min`, 5분 이상)
    pub vmware_sync_every: Option<Duration>,
    /// 이 노드의 계량기(계획 87-3): 마이그레이션 원본 QEMU를 끄기 직전에 마지막으로 읽는다. 없으면 부르지 않는다.
    pub final_read: Option<Arc<dyn orbivisor_driver::FinalRead>>,
    /// Wake-on-LAN 보내기(계획 93-5 `node-wake`). 없으면 WoL 깨우기 Task는 실패한다.
    pub wake: Option<Arc<dyn orbivisor_driver::WakeSender>>,
    /// 이 호스트의 WoL 켜기·OS 정상 종료(계획 93-5 `node-standby`). 없으면 대기 Task는 실패한다(끄지 않는다).
    pub host_power: Option<Arc<dyn orbivisor_driver::HostPower>>,
    /// orbivisord 다시 켜기·재부팅(계획 118 `node-restart`). 없으면 그 Task는 실패한다.
    pub restart: Option<restart::RestartMethod>,
    /// 이 호스트의 SAN 준비(계획 181 `san-prepare`)
    pub san: Arc<orbivisor_driver::san::SanHost>,
    /// 업데이트 묶음 준비·설치(계획 152). 없으면 그 Task는 실패한다.
    pub bundles: Option<Arc<crate::update_bundles::BundleInstaller>>,
    /// OS 보안 패치(계획 199). dnf도 apt도 없는 노드에는 없다.
    pub os_patches: Option<Arc<crate::os_patches::OsPatches>>,
    /// 게스트 OS의 보안 패치(계획 199)
    pub guest_patches: Option<Arc<crate::guest_patches::GuestPatches>>,
    /// 여러 VM을 패치하는 Task가 하위 Task를 보는 간격(기본 3초)
    pub guest_patch_poll: Duration,
    /// 시험 빌드(계획 118 `rolling-it`): 꾸러미 Task(`node-upgrade`)를 apt 대신 흉내 낸다 — 이 파일이 있으면 실패한다.
    pub fake_upgrade: Option<PathBuf>,
    /// 이동 입장 제어(계획 118)가 줄을 다시 보는 간격(기본 1초)
    pub admission_poll: Duration,
    /// 메모리를 보내는 동안 진행을 Task에 쓰는 간격(기본 5초)
    pub migration_progress_interval: Duration,
    /// 이 노드의 USB 장치 에이전트(계획 187). 없으면 USB 장치가 붙은 VM을 옮기지 않는다.
    pub usb: Option<Arc<crate::usb_agent::UsbAgent>>,
}

impl TaskRunnerConfig {
    pub fn new(node: Uuid) -> Self {
        Self {
            node,
            timeout: Duration::from_secs(600),
            poll_interval: Duration::from_millis(200),
            upload_dir: None,
            state_dir: None,
            mount_root: PathBuf::new(),
            orphan_retry: Duration::from_secs(60),
            tag_sweep: Duration::from_secs(30 * 60),
            peers: None,
            ft: None,
            migration_bandwidth: None,
            migration_timeout: Duration::from_secs(30 * 60),
            migration_disk_timeout: Duration::from_secs(12 * 3600),
            migration_disks: None,
            fleet_bandwidth: None,
            fleet_commit_timeout: Duration::from_secs(10 * 60),
            firmware: None,
            import_credentials: Arc::default(),
            updates: None,
            api: None,
            hotplug_timeout: Duration::from_secs(60),
            firewall: None,
            replication_bandwidth: None,
            replication_stall: migrate::DISK_STALL,
            replica_dir: None,
            ceph: None,
            s3: None,
            sdn: None,
            download_allow_private: false,
            state_dir_min_age: firmware::STATE_DIR_MIN_AGE,
            cpu: None,
            migration_vm_wait: network_migrate::VM_WAIT,
            qemu_nbd: PathBuf::from("qemu-nbd"),
            guest_tools: None,
            backup_run_dir: std::env::temp_dir(),
            fleece_reserve_min: 2 << 30,
            fleece_min_free: 1 << 30,
            serve_cache_mib: orbivisor_store::nbd::serve::DEFAULT_CACHE_MIB,
            store_poll: Duration::from_secs(5),
            gc_wait_max: Duration::from_secs(24 * 3600),
            qemu_img: PathBuf::from("qemu-img"),
            backup_serve_exe: None,
            backup_serve_scope: false,
            vmware_stall: vmware::STALL,
            vmware_checkpoint_bytes: vmware::CHECKPOINT_BYTES,
            vmware_start_timeout: vmware::START_TIMEOUT,
            vmware_shutdown_limit: None,
            vmware_sync_every: None,
            final_read: None,
            wake: None,
            host_power: None,
            restart: None,
            san: Arc::default(),
            bundles: None,
            os_patches: None,
            guest_patches: None,
            guest_patch_poll: Duration::from_secs(3),
            fake_upgrade: None,
            admission_poll: Duration::from_secs(1),
            migration_progress_interval: Duration::from_secs(5),
            usb: None,
        }
    }
}

pub struct TaskRunner {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

struct Ctx {
    cluster: Arc<Cluster>,
    storage: Arc<dyn Storage>,
    hv: Arc<dyn Hypervisor>,
    reconciler: ReconcilerHandle,
    config: TaskRunnerConfig,
    /// 실행 중인 복제 Task가 만든 것(Task id별). 실패하면 정리가 지운다.
    cloned: std::sync::Mutex<HashMap<Uuid, clone::Made>>,
    /// 라이브 복원이 opld 안에서 내보내는 저장소 백업(VM별 — `backup-serve` 헬퍼를 쓰지 않을 때, 계획 68)
    live_serving: std::sync::Mutex<HashMap<Uuid, backup_store::Serving>>,
    /// 줄을 잡고 있는 Task(Task id별). 버리면 그 줄의 다음 Task가 시작한다.
    lanes: std::sync::Mutex<HashMap<Uuid, oneshot::Sender<()>>>,
    /// 실행기가 멈췄는지. 뒤에서 도는 일(남은 태그 지우기)이 보고 함께 멈춘다.
    stopped: watch::Sender<bool>,
}

impl Ctx {
    /// 도는 Task `id`가 잡은 줄([`queue`])을 놓는다. 그 뒤로는 VM·볼륨을 바꾸는 다른 Task와 함께 돈다.
    fn release_lane(&self, id: Uuid) {
        self.lanes.lock().unwrap().remove(&id);
    }
}

/// Task가 끝나거나 끊기면 줄을 놓는다.
struct Lane(Arc<Ctx>, Uuid);

impl Drop for Lane {
    fn drop(&mut self) {
        self.0.release_lane(self.1);
    }
}

impl TaskRunner {
    /// 고아(Task 없는 Pending 볼륨·스냅샷, 올린 파일)를 지운 뒤 실행 루프를 띄우고 돌아온다.
    /// API가 막 만든 볼륨이나 올린 파일을 고아로 지우지 않도록 API 서버는 이것을 기다린 뒤 띄운다.
    /// `hv`는 실행 중인 VM의 스냅샷을 다룬다(이 노드의 reconciler와 같은 하이퍼바이저).
    pub async fn spawn(
        cluster: Arc<Cluster>,
        storage: Arc<dyn Storage>,
        hv: Arc<dyn Hypervisor>,
        reconciler: ReconcilerHandle,
        config: TaskRunnerConfig,
    ) -> Self {
        // 꺼진 채 클러스터 사이 옮기기를 받는 것(계획 90-8): 이 노드 API의 통로 받는 끝에 건다.
        fleet_receive::attach(
            config.api.as_ref(),
            cluster.clone(),
            config.node,
            storage.clone(),
            hv.clone(),
            config.qemu_nbd.clone(),
            config.state_dir.clone(),
        );
        let ctx = Arc::new(Ctx {
            cluster,
            storage,
            hv,
            reconciler,
            config,
            cloned: Default::default(),
            live_serving: Default::default(),
            lanes: Default::default(),
            stopped: watch::channel(false).0,
        });
        let (revision, tasks) = loop {
            match ctx.cluster.list::<TaskSpec>() {
                Ok(list) => break list,
                Err(e) => {
                    tracing::warn!(error = %e, "cannot list tasks; will retry");
                    tokio::time::sleep(ctx.config.poll_interval).await;
                }
            }
        };
        // 복구 보류(계획 143-3) 중에는 옛 상태로 고아를 가리지 않는다(백업 뒤 만든 볼륨·스냅샷일 수 있다). 확인 뒤 다시 시작할 때 본다.
        let unmounted = if crate::restore_hold::active(&ctx.cluster) {
            Vec::new()
        } else {
            sweep_orphans(&ctx, revision, &tasks).await
        };
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(ctx, rx, unmounted)),
        }
    }

    /// 실행 중인 Task를 멈추고 돌아온다. 멈춘 Task는 다음에 시작할 때 실패로 기록한다.
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// `unmounted`는 풀이 마운트되지 않아 지우지 못한 고아 볼륨이다. 따로 다시 지워 본다.
async fn run(ctx: Arc<Ctx>, mut shutdown: oneshot::Receiver<()>, unmounted: Vec<Uuid>) {
    let retry = tokio::spawn(retry_orphans(ctx.clone(), unmounted));
    let tags = tokio::spawn(sweep_block_tags_every(ctx.clone()));
    let idle = tokio::spawn(deactivate_idle_volumes_every(ctx.clone()));
    let migrations = tokio::spawn(migrate::sweep_every(ctx.clone()));
    let state_dirs = tokio::spawn(firmware::sweep_state_dirs_every(ctx.clone()));
    let clones = tokio::spawn(clone_snapshot::settle_every(ctx.clone()));
    // 실행을 시작한 Task. 목록을 다시 읽을 때 같은 Task를 두 번 시작하지 않게 한다.
    let mut started: HashSet<Uuid> = HashSet::new();
    // 실행 중인 Task. 실행기가 멈출 때 함께 멈춘다.
    let mut running: HashMap<Uuid, AbortHandle> = HashMap::new();
    // 줄(볼륨, VM)별 마지막 Task가 줄을 놓으면 닫히는 채널. 같은 줄의 Task는 앞의 것이 놓은 뒤에 시작한다(`queue`).
    let mut by_target: HashMap<Uuid, oneshot::Receiver<()>> = HashMap::new();
    let mut first = true;
    'sync: loop {
        let (revision, tasks) = match ctx.cluster.list::<TaskSpec>() {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!(error = %e, "cannot list tasks; will retry");
                tokio::select! {
                    _ = &mut shutdown => break,
                    () = tokio::time::sleep(ctx.config.poll_interval) => continue,
                }
            }
        };
        running.retain(|_, h| !h.is_finished());
        by_target.retain(|_, lane| lane.try_recv() == Err(TryRecvError::Empty));
        started.retain(|id| {
            tasks
                .iter()
                .any(|t| t.id == *id && !t.status.state.is_finished())
        });
        for task in tasks {
            // 복구 보류 중 되살린 Task는 시작·재개하지 않는다(리더가 실패로 끝낸다 — `restore_hold::leader_tick`).
            if task.spec.node != ctx.config.node
                || started.contains(&task.id)
                || crate::restore_hold::holds_task(&ctx.cluster, task.id)
            {
                continue;
            }
            match task.status.state {
                TaskState::Pending => start(
                    &ctx,
                    &mut started,
                    &mut running,
                    &mut by_target,
                    task,
                    false,
                ),
                // 이전 opld가 실행하다 내려갔다.
                TaskState::Running if first => {
                    start(&ctx, &mut started, &mut running, &mut by_target, task, true)
                }
                _ => {}
            }
        }
        first = false;
        let mut watch = match ctx.cluster.watch(revision) {
            Ok(w) => w,
            Err(_) => continue,
        };
        loop {
            tokio::select! {
                _ = &mut shutdown => break 'sync,
                ev = watch.next() => match ev {
                    Ok(WatchEvent::Put { kind: Kind::Task, resource }) => {
                        let Ok(task) = serde_json::to_value(resource).and_then(serde_json::from_value::<Task>)
                        else {
                            continue;
                        };
                        // 지운 VM의 상태 디렉터리를 그 id가 대상인 Task 때문에 두었으면(라이브 복원 버리기·전환) 끝난 뒤에 지운다.
                        if task.status.state.is_finished() {
                            let (ctx, target) = (ctx.clone(), task.spec.target);
                            tokio::spawn(async move {
                                firmware::remove_deleted_state_dir(&ctx, target).await;
                            });
                        } else if task.spec.node == ctx.config.node
                            && task.status.state == TaskState::Pending
                            && !started.contains(&task.id)
                            && !crate::restore_hold::holds_task(&ctx.cluster, task.id)
                        {
                            start(&ctx, &mut started, &mut running, &mut by_target, task, false);
                        }
                    }
                    // 지운 VM의 상태 디렉터리는 바로 지운다(놓친 것은 `sweep_state_dirs`가 뒤에 지운다).
                    Ok(WatchEvent::Deleted { kind: Kind::Vm, resource, .. }) => {
                        let ctx = ctx.clone();
                        tokio::spawn(async move {
                            firmware::remove_deleted_state_dir(&ctx, resource.id).await;
                        });
                    }
                    Ok(WatchEvent::Reset { .. }) | Err(_) => continue 'sync,
                    Ok(_) => {}
                },
            }
        }
    }
    for handle in running.values() {
        handle.abort();
    }
    retry.abort();
    tags.abort();
    idle.abort();
    migrations.abort();
    state_dirs.abort();
    clones.abort();
    ctx.stopped.send_replace(true);
}

/// 공유 풀에서 남은 태그로 보고 지우려면 스냅샷이 만들어진 뒤 지나야 하는 시간. 다른 노드의 스냅샷
/// Task가 막 찍은 태그를 그 리소스보다 먼저 보고 지우지 않게 한다.
const SHARED_TAG_MIN_AGE: Duration = Duration::from_secs(30 * 60);

/// 남은 블록 스냅샷 태그를 시작할 때와 그 뒤 `tag_sweep`마다 지운다([`sweep_block_tags`]). 실행기가
/// 멈추면 함께 멈춘다.
async fn sweep_block_tags_every(ctx: Arc<Ctx>) {
    loop {
        // 복구 보류 중에는 옛 상태로 남은 태그를 가리지 않는다(백업 뒤 찍은 스냅샷의 태그일 수 있다).
        if !crate::restore_hold::active(&ctx.cluster) {
            sweep_block_tags(ctx.clone()).await;
        }
        tokio::time::sleep(ctx.config.tag_sweep).await;
    }
}

/// 시간을 넘긴 블록 스냅샷이 남긴 태그를 지운다: 이 노드가 맡는 블록 풀(LVM-thin, ZFS, RBD) 볼륨의
/// 태그 중 UUID 모양인데 그 id의 스냅샷 리소스가 없는 것. 스냅샷 Task는 리소스를 만든 뒤 태그를
/// 찍고 태그를 지운 뒤 리소스를 지우므로 그런 태그는 남은 것이다. 백업의 임시 스냅샷(백업 id의 simple
/// 문자열)도 같은 모양이므로, 백업 Task가 끝나지 않은 `pending` 백업의 태그는 둔다. Orbivisor 밖에서 만든 태그는 두고,
/// 스토리지 명령이 느려도 실행기 시작을 막지 않게 뒤에서 돈다.
///
/// 노드 로컬 풀의 볼륨은 그 볼륨을 만든 노드가 맡는다. 공유 풀(RBD)의 볼륨은 어느 노드에서나
/// 보이므로 노드마다 같은 답이 나오게 풀을 쓸 수 있는 온라인 노드 가운데 id가 가장 작은 노드가
/// 맡는다(그런 노드가 없으면 만든 노드). 공유 풀에서는 다른 노드의 Task가 막 찍은 태그일 수 있으므로
/// 만든 지 [`SHARED_TAG_MIN_AGE`]가 지난 태그만 지운다.
async fn sweep_block_tags(ctx: Arc<Ctx>) {
    let volumes = match ctx.cluster.list::<VolumeSpec>() {
        Ok((_, volumes)) => volumes,
        Err(e) => {
            tracing::warn!(error = %e, "cannot list volumes");
            return;
        }
    };
    for volume in volumes {
        // 복제 볼륨의 태그는 시점이고, 그 노드의 복제가 맡는다.
        if volume.status.phase != VolumePhase::Ready || volume.spec.replica_of.is_some() {
            continue;
        }
        let Ok(Some(pool)) = ctx
            .cluster
            .get_by_name::<StoragePoolSpec>(&volume.spec.pool)
        else {
            continue;
        };
        if !uses_block_snapshots(&pool) {
            continue;
        }
        let shared = is_shared(&pool);
        let owner = if shared {
            usable_node(&ctx.cluster, &pool, None)
                .ok()
                .flatten()
                .or(volume.status.node)
        } else {
            volume.status.node
        };
        if owner.is_some_and(|n| n != ctx.config.node) {
            continue;
        }
        let format = volume.spec.format;
        let tags = if shared {
            ctx.storage
                .snapshot_tags_older_than(&pool, volume.id, format, SHARED_TAG_MIN_AGE)
                .await
        } else {
            ctx.storage.snapshot_tags(&pool, volume.id, format).await
        };
        let tags = match tags {
            Ok(tags) => tags,
            Err(e) => {
                tracing::debug!(volume = %volume.name, error = %e, "cannot read block snapshots");
                continue;
            }
        };
        let left = backup_api::rbd::left(&ctx, &volume, &pool, &tags).await;
        for tag in tags {
            let Ok(id) = tag.parse::<Uuid>() else {
                if left.contains(&tag) {
                    tracing::info!(volume = %volume.name, tag, "removing an unused backup checkpoint");
                    if let Err(e) = ctx
                        .storage
                        .snapshot_delete(&pool, volume.id, format, &tag)
                        .await
                    {
                        tracing::warn!(volume = %volume.name, tag, error = %e, "cannot remove a backup checkpoint");
                    }
                }
                continue;
            };
            if !matches!(ctx.cluster.get::<SnapshotSpec>(id), Ok(None)) {
                continue;
            }
            match ctx.cluster.get::<BackupSpec>(id) {
                Ok(Some(b)) if b.status.phase != BackupPhase::Pending => {}
                // 채울 Task가 없는 pending 백업(Task가 끝났거나 지워졌다)의 태그도 남은 것이다.
                Ok(Some(_)) if !backing_up(&ctx, id) => {}
                Ok(None) => {}
                _ => continue,
            }
            tracing::warn!(volume = %volume.name, tag, "removing a block snapshot left without its snapshot");
            if let Err(e) = ctx
                .storage
                .snapshot_delete(&pool, volume.id, format, &tag)
                .await
            {
                tracing::warn!(volume = %volume.name, tag, error = %e, "cannot remove block snapshot");
            }
        }
    }
}

/// 백업 `id`를 채우는 백업 Task가 끝나지 않았는지. 목록을 읽지 못하면 그렇다고 본다.
fn backing_up(ctx: &Ctx, id: Uuid) -> bool {
    let Ok((_, tasks)) = ctx.cluster.list::<TaskSpec>() else {
        return true;
    };
    tasks.iter().any(|t| {
        !t.status.state.is_finished()
            && matches!(t.spec.op, TaskOp::VmBackup { backup } if backup == id)
    })
}

/// 이 노드에서 켜진 채 남은 볼륨을 시작할 때와 그 뒤 `tag_sweep`마다 끈다
/// ([`deactivate_idle_volumes`]). 실행기가 멈추면 함께 멈춘다.
async fn deactivate_idle_volumes_every(ctx: Arc<Ctx>) {
    loop {
        deactivate_idle_volumes(&ctx).await;
        tokio::time::sleep(ctx.config.tag_sweep).await;
    }
}

/// 이 노드에서 켜진 채 남은 볼륨(공유 LVM의 배타 활성화)을 끈다. VM이 멈춘 뒤 reconciler가 끄지
/// 못했거나 opld가 그 전에 내려갔을 때 남는다. 이 노드에 놓여 실행 중이거나 켜려는 VM(하이퍼바이저에서
/// 도는 VM 포함)의 디스크, 이 노드에서 끝나지 않은 Task의 볼륨(VM Task면 그 VM의 디스크), 아직
/// 만드는 중인(pending) 볼륨은 그대로 둔다. 리소스가 없는 볼륨은 끈다.
///
/// 켜진 볼륨을 먼저 읽고 그 뒤에 VM·Task를 읽는다: 볼륨을 켜는 VM·Task는 켜기 전에 이미 저장소에
/// 있으므로 쓰는 중인 볼륨을 끄지 않는다(그 사이 켠 볼륨은 이번에 보지 않는다). 이미 켜져 있던 볼륨을
/// 그 사이 시작한 VM이 그대로 쓸 수도 있으므로 VM·Task는 볼륨마다 끄기 직전에 다시 읽는다.
async fn deactivate_idle_volumes(ctx: &Ctx) {
    let me = ctx.config.node;
    let pools = match ctx.cluster.list::<StoragePoolSpec>() {
        Ok((_, pools)) => pools,
        Err(e) => {
            tracing::warn!(error = %e, "cannot list storage pools");
            return;
        }
    };
    let mut active = Vec::new();
    for pool in pools.into_iter().filter(|p| pool_listed_on(p, me)) {
        match ctx.storage.active_volumes(&pool).await {
            Ok(ids) if !ids.is_empty() => active.push((pool, ids)),
            Ok(_) => {}
            Err(e) => {
                tracing::debug!(pool = %pool.name, error = %e, "cannot list active volumes")
            }
        }
    }
    for (pool, ids) in active {
        for id in ids {
            let (in_use, formats) = match volumes_in_use(ctx).await {
                Ok(read) => read,
                Err(e) => {
                    tracing::warn!(error = %e, "cannot read which volumes are in use");
                    return;
                }
            };
            if in_use.contains(&id) {
                continue;
            }
            let format = formats.get(&id).copied().unwrap_or(ImageFormat::Raw);
            tracing::info!(pool = %pool.name, volume = %id, "deactivating a volume left active");
            if let Err(e) = ctx.storage.deactivate_volume(&pool, id, format).await {
                tracing::warn!(pool = %pool.name, volume = %id, error = %e, "cannot deactivate volume");
            }
        }
    }
}

/// 이 노드가 쓰는 볼륨([`deactivate_idle_volumes`]이 그대로 두는 볼륨)과 볼륨별 형식. 이 노드로
/// 마이그레이션하는 중인 VM의 디스크와 다른 클러스터에서 이 노드로 옮겨 오는 예약(`incoming`)의 디스크도 쓰는
/// 중이다(받는 QEMU를 띄우기 전에 켠다). 이 노드에서 보내는
/// 중인 VM은 원하는 상태가 running이고 마이그레이션 Task가 있다.
async fn volumes_in_use(ctx: &Ctx) -> Result<(HashSet<Uuid>, HashMap<Uuid, ImageFormat>), String> {
    let me = ctx.config.node;
    let running = ctx
        .hv
        .list()
        .await
        .map_err(|e| format!("cannot list running VMs: {e}"))?;
    let (volumes, tasks, vms) = ctx
        .cluster
        .list::<VolumeSpec>()
        .and_then(|(_, volumes)| {
            Ok((
                volumes,
                ctx.cluster.list::<TaskSpec>()?.1,
                ctx.cluster.list::<VmSpec>()?.1,
            ))
        })
        .map_err(|e| format!("cannot list volumes, tasks or VMs: {e}"))?;
    let mut in_use: HashSet<Uuid> = volumes
        .iter()
        .filter(|v| v.status.phase != VolumePhase::Ready)
        .map(|v| v.id)
        .collect();
    let mut task_vms = HashSet::new();
    for task in tasks
        .iter()
        .filter(|t| t.spec.node == me && !t.status.state.is_finished())
    {
        in_use.insert(task.spec.target);
        task_vms.insert(task.spec.target);
    }
    let by_name: HashMap<&str, Uuid> = volumes.iter().map(|v| (v.name.as_str(), v.id)).collect();
    for vm in &vms {
        // FT의 보조, 또는 이긴 뒤 스펙이 아직 따라오지 않은 쪽
        if let Some(ft) = &vm.status.ft
            && (ft.primary == me || ft.secondary == Some(me))
        {
            in_use.extend(ft_protect::held(ft));
        }
        let used = task_vms.contains(&vm.id)
            || running.iter().any(|r| r.id == vm.id)
            || (vm.spec.node == Some(me) && vm.spec.power == PowerState::Running)
            || vm.status.migration.as_ref().is_some_and(|m| m.node == me)
            // 다른 클러스터에서 이 노드로 옮겨 오는 예약(계획 91-4 §9.4 — 확정 전 공유로 켠 LV·꺼진 채 받는 쓰기 내보내기)
            || (vm.status.incoming.is_some() && vm.spec.node == Some(me));
        if used {
            // 떼는 중인 디스크(도는 QEMU에 아직 붙음)도 쓰는 중이다.
            let held = vm.status.hardware.iter().flat_map(|hw| &hw.disks);
            in_use.extend(
                vm.spec
                    .disks
                    .iter()
                    .chain(held)
                    .filter_map(|d| by_name.get(d.volume.as_str())),
            );
        }
    }
    let formats = volumes.iter().map(|v| (v.id, v.spec.format)).collect();
    Ok((in_use, formats))
}

/// 풀이 마운트되지 않았거나 응답하지 않아 지우지 못한 고아 볼륨을 `orphan_retry`마다 다시 지워 본다. 지웠거나 볼륨이
/// 없어졌으면 목록에서 뺀다. 마운트 말고 다른 이유로 실패하면 시작할 때처럼 기록만 하고 뺀다.
async fn retry_orphans(ctx: Arc<Ctx>, mut volumes: Vec<Uuid>) {
    while !volumes.is_empty() {
        tokio::time::sleep(ctx.config.orphan_retry).await;
        let mut left = Vec::new();
        for id in volumes {
            match remove_volume(&ctx, id).await {
                Ok(()) => tracing::info!(volume = %id, "removed a volume left unfinished"),
                Err(RemoveError::Storage(
                    DriverError::PoolNotMounted(_) | DriverError::PoolNotResponding(_),
                )) => left.push(id),
                Err(e) => tracing::warn!(volume = %id, error = %e, "cannot remove volume"),
            }
        }
        volumes = left;
    }
}

fn is_volume_op(op: &TaskOp) -> bool {
    matches!(
        op,
        TaskOp::VolumeCreate
            | TaskOp::VolumeImport { .. }
            | TaskOp::VolumeImportPoolFile { .. }
            | TaskOp::VolumeDownload { .. }
            | TaskOp::VolumeDelete
    )
}

fn is_snapshot_op(op: &TaskOp) -> bool {
    matches!(
        op,
        TaskOp::SnapshotCreate { .. }
            | TaskOp::SnapshotRevert { .. }
            | TaskOp::SnapshotDelete { .. }
    )
}

/// Task가 설 줄. 볼륨 Task는 그 볼륨의 줄에 선다(`Storage`의 요구). 스냅샷 Task는 VM의 줄에
/// 선다(부모·현재 위치가 차례로 바뀐다). 복제 Task도 원본 VM의 줄에 선다. 복사하는 동안 그 스냅샷을
/// 지우거나 디스크를 되돌리면 안 된다. 볼륨 크기 늘리기는 그 볼륨을 쓰는 VM의 줄에 선다. 스냅샷
/// 만들기·되돌리기가 같은 디스크를 다루고 되돌리기는 크기도 되돌리므로 섞이면 안 된다. 지금 쓰는
/// VM이 없으면 그 볼륨을 담은 스냅샷의 VM(되돌리면 다시 붙는다), 그것도 없으면 볼륨의 줄이다.
/// VM 전원 Task는 기다리기만 하므로 줄을 두지 않는다. 강제 종료가 앞의 reboot 뒤에 묶이면 안 된다.
/// 마이그레이션 Task는 VM의 줄에 선다(앞의 스냅샷·복제가 끝난 뒤 옮긴다). 백업 Task도 VM의 줄에
/// 선다(임시 스냅샷을 찍고 디스크를 읽는다). 핫플러그 Task도 VM의 줄에 서서 스냅샷·복제·백업·마이그레이션과
/// 차례로 돈다(장치가 바뀌는 중에 디스크를 담거나 옮기면 안 된다). 백업 지우기와 복원은 그 백업의 줄에 서서 겹치지 않는다
/// (복원 Task의 대상은 새 VM이다). 복제도 그 백업의 줄에 서서 보내는 동안 지우기가 파일을 지우지
/// 않는다. VM 가져오기와 가져오기 지우기도 그 가져오기의 줄에 선다(가져오기 Task의 대상은 새 VM이다).
/// 노드 비우기는 그 노드의 줄에 서서 한 노드를 한 번에 하나만 비운다. 로컬 디스크 복제도 VM의 줄에 서서 백업·스냅샷·
/// 핫플러그·마이그레이션과 차례로 돈다(디스크를 읽는 중에 장치가 바뀌거나 VM이 옮겨 가면 안 된다). Ceph Task는
/// `Ceph` 리소스의 줄에 서서 한 노드 안에서 차례로 돈다(같은 노드의 apt·`/etc/ceph`를 함께 만지지 않게). 평탄화(계획 58)는
/// 크기 늘리기처럼 그 볼륨을 쓰는 VM의 줄에 서서 스냅샷·복제·백업과 섞이지 않는다. 템플릿 되돌리기는 템플릿 VM의 줄에
/// 서서 앞서 받은 배포(복제) Task가 끝난 뒤 남은 연결 복제를 본다. 펌웨어 초기화(계획 59)도 VM의 줄에 서서 스냅샷·백업·복제가
/// 펌웨어 파일을 담는 중에 지우지 않는다. SDN Task(계획 65)는 chassis 설치까지 `Sdn` 리소스의 줄에 서서 한 노드 안에서
/// 차례로 돈다(Ceph와 같은 까닭 — 같은 노드의 apt·OVS DB).
fn queue(ctx: &Ctx, task: &Task) -> Option<Uuid> {
    let target = task.spec.target;
    if task.spec.op.is_sdn() {
        return Some(sdn::queue(ctx, task));
    }
    match task.spec.op {
        // 라이브 복원도 백업의 줄에 서서 끝날 때까지 그 백업을 지우지 않게 한다(헬퍼·QEMU가 읽는다).
        TaskOp::BackupRestore { backup, .. } | TaskOp::BackupLiveRestore { backup, .. } => {
            return Some(backup);
        }
        TaskOp::ReplicaRecover { replica, .. } => return Some(replica),
        // 저장소 Task는 저장소의 줄(같은 저장소의 GC·검증은 이 노드 안에서 차례로 — 계획 68 §10.2. 다른 노드에서는 함께
        // 돌 수 있다: GC는 가리키지 않는 청크만, 검증은 가리키는 청크만 건드리고 잠금은 Raft의 저장소 상태다 — 리뷰 1 M5)
        TaskOp::BackupStoreInit
        | TaskOp::BackupStoreGc
        | TaskOp::BackupStoreVerify { .. }
        | TaskOp::BackupStoreScan
        | TaskOp::BackupStoreRecover { .. } => return Some(target),
        TaskOp::VmImport { import, .. } => return Some(import),
        // 옮기기의 걸음은 그 옮기기의 줄에서 차례로(계획 67)
        TaskOp::NetworkMigrate { .. } => return Some(target),
        // 인증서 하나에 주문 하나(계획 73 §11.2), 적용 묶음 하나에 적용 하나(대상 — 묶음 또는 계획)
        TaskOp::AcmeOrder { .. } | TaskOp::Apply { .. } => return Some(target),
        // 묶음 하나에 Task 하나(계획 124 — 대상은 묶음 id)
        TaskOp::VmBatchCreate { .. } => return Some(target),
        // 백업 API 읽기 세션(계획 113)은 VM의 줄 — 백업·스냅샷·마이그레이션과 겹치지 않는다(대상 = VM). RBD 스냅샷에서 읽는
        // 세션(계획 196)은 연 뒤에 줄을 놓는다.
        TaskOp::BackupApiSession {
            mode: orbivisor_types::backup_api::SessionMode::Read,
            ..
        } => return Some(target),
        // 제안 하나에 셈 하나씩 차례로(고치기가 앞 셈을 기다린다 — 계획 89-6)
        TaskOp::FlowSuggest | TaskOp::FlowSuggestionApply => return Some(target),
        // VMware 이전 Task는 항목(`vmware-vm`)의 줄에서 차례로 — 같은 VM의 회차·정리가 겹치지 않는다(계획 72).
        TaskOp::VmwareSync { .. }
        | TaskOp::VmwareCutover
        | TaskOp::VmwareRevert
        | TaskOp::VmwareCleanup { .. } => return Some(target),
        _ => {}
    }
    // 볼륨 스냅샷 찍기·지우기와 복사(계획 88)는 그 볼륨(복사는 출처)의 줄 — 크기 늘리기와 같다(쓰는 VM이 있으면 그 VM의 줄에서
    // VM 스냅샷·백업·핫플러그·마이그레이션과 차례로).
    let volume_id = match &task.spec.op {
        TaskOp::VolumeSnapshot | TaskOp::VolumeSnapshotDelete => {
            match ctx
                .cluster
                .get::<orbivisor_types::storage::VolumeSnapshotSpec>(target)
            {
                Ok(Some(s)) => s.spec.volume,
                _ => return Some(target),
            }
        }
        TaskOp::VolumeCopy { source, .. } => *source,
        _ => target,
    };
    // 백업 API 쓰기 세션(계획 113)은 크기 늘리기처럼 그 볼륨(쓰는 VM이 있으면 그 VM)의 줄
    if !matches!(
        task.spec.op,
        TaskOp::VolumeResize { .. }
            // 디스크 옮기기(계획 121)도 그 볼륨(쓰는 VM이 있으면 그 VM)의 줄 — 스냅샷·백업·핫플러그·마이그레이션과 차례로
            | TaskOp::VolumeMove { .. }
            | TaskOp::BackupApiSession { .. }
            | TaskOp::VolumeFlatten
            | TaskOp::VolumeReclaim { .. }
            | TaskOp::VolumeSnapshot
            | TaskOp::VolumeSnapshotDelete
            | TaskOp::VolumeCopy { .. }
    ) {
        let vm_queue = matches!(
            task.spec.op,
            TaskOp::VmClone { .. }
                | TaskOp::VmMigrate { .. }
                | TaskOp::VmBackup { .. }
                | TaskOp::VmHotplug
                | TaskOp::VmReplicate { .. }
                | TaskOp::VmUntemplate
                | TaskOp::VmTemplateTools
                | TaskOp::VmFirmwareReset { .. }
                | TaskOp::VmEncrypt { .. }
                | TaskOp::VmDecrypt
                | TaskOp::FileRestoreToGuest { .. }
                | TaskOp::VmExport { .. }
                | TaskOp::VmFleetMigrate { .. }
                | TaskOp::VmFleetMove { .. }
                | TaskOp::VmMoveCold { .. }
                | TaskOp::VmGuestAgentUpdate
                | TaskOp::VmOsPatchCheck { .. }
                | TaskOp::VmOsPatch { .. }
                | TaskOp::VmFtProtect
                | TaskOp::VmFtDisable
                | TaskOp::VmFtTestFailover
        );
        let backup_queue = matches!(
            task.spec.op,
            TaskOp::BackupDelete
                | TaskOp::BackupReplicate { .. }
                | TaskOp::BackupConvert { .. }
                | TaskOp::BackupCopy { .. }
                | TaskOp::VmImportDelete
                | TaskOp::VmExportDelete
        );
        let node_queue = task.spec.op == TaskOp::NodeDrain;
        return (is_volume_op(&task.spec.op)
            || is_snapshot_op(&task.spec.op)
            || vm_queue
            || backup_queue
            || node_queue
            || task.spec.op.is_ceph()
            || task.spec.op.is_share()
            || task.spec.op.is_bucket())
        .then_some(target);
    }
    let Ok(Some(volume)) = ctx.cluster.get::<VolumeSpec>(volume_id) else {
        return Some(volume_id);
    };
    let uses = |spec: &VmSpec| spec.disks.iter().any(|d| d.volume == volume.name);
    if let Ok((_, vms)) = ctx.cluster.list::<VmSpec>()
        && let Some(vm) = vms.iter().find(|vm| vm_uses_volume(vm, &volume.name))
    {
        return Some(vm.id);
    }
    if let Ok((_, snapshots)) = ctx.cluster.list::<SnapshotSpec>()
        && let Some(s) = snapshots.iter().find(|s| uses(&s.spec.vm_spec))
    {
        return Some(s.spec.vm);
    }
    Some(volume_id)
}

/// Task를 실행한다. 줄(`queue`)이 있으면 그 줄의 앞 Task가 끝난(또는 줄을 놓은, [`Ctx::release_lane`]) 뒤에 시작한다.
/// `interrupted`면 이전 opld가 실행하다 멈춘 Task이므로 실패로 기록한다. 업그레이드 Task는 opld 밖의
/// 유닛에서 돌고 opld를 다시 시작하게 하므로 실패로 기록하지 않고 그 유닛을 이어서 지켜본다.
fn start(
    ctx: &Arc<Ctx>,
    started: &mut HashSet<Uuid>,
    running: &mut HashMap<Uuid, AbortHandle>,
    by_target: &mut HashMap<Uuid, oneshot::Receiver<()>>,
    task: Task,
    interrupted: bool,
) {
    started.insert(task.id);
    let id = task.id;
    let queue = queue(ctx, &task);
    let previous = queue.and_then(|q| by_target.remove(&q));
    if let Some(q) = queue {
        let (held, released) = oneshot::channel();
        ctx.lanes.lock().unwrap().insert(id, held);
        by_target.insert(q, released);
    }
    let lane = Lane(ctx.clone(), id);
    let ctx = ctx.clone();
    let handle = tokio::spawn(async move {
        let _lane = lane;
        if let Some(previous) = previous {
            let _ = previous.await;
        }
        // 옮기기 Task(계획 67 §9.4)는 VM마다 상태를 리소스에 적으므로 다시 뜬 opld가 이어서 한다.
        // VMware 동기화·정리(계획 72 §9.5)도 걸음마다 항목에 먼저 적으므로 체크포인트부터 잇는다.
        let resumes = matches!(
            task.spec.op,
            TaskOp::NodeUpgrade
                | TaskOp::NodePackageInstall { .. }
                | TaskOp::NodeOsPatch { .. }
                // 다시 해도 같다(받은 파일은 해시로 보고 건너뛴다).
                | TaskOp::NodeUpdatePrepare { .. }
                | TaskOp::NodeRollbackCheck { .. }
                // orbivisord를 다시 켜는 것이 일의 가운데다: 다시 뜬 쪽이 결과를 본다.
                | TaskOp::SanPrepare { .. }
                | TaskOp::NetworkMigrate { .. }
                | TaskOp::BackupLiveRestore { .. }
                | TaskOp::VmwareSync { .. }
                | TaskOp::VmwareCutover
                | TaskOp::VmwareRevert
                | TaskOp::VmwareCleanup { .. }
        );
        if interrupted && !resumes {
            let error = format!("{} while the task was running", failure::INTERRUPTED);
            fail(&ctx, &task, error, true, None).await;
        } else {
            execute(&ctx, task, interrupted).await;
        }
    });
    running.insert(id, handle.abort_handle());
}

/// `resume`이면 이전 opld가 실행하던 Task를 이어서 한다(업그레이드만).
async fn execute(ctx: &Ctx, task: Task, resume: bool) {
    if !begin(ctx, task.id).await {
        return;
    }
    // 시간을 넘겨 버린 작업은 끝나지 않았다(명령이 아직 돌 수 있다). 마이그레이션은 단계마다
    // 시간 제한이 있고(`migration_timeout`, RPC 기한), 확정 쓰기 도중에 버리면 안 되므로 감싸지 않는다.
    // 백업과 복원, 복제, VM 가져오기는 디스크 크기만큼 오래 걸릴 수 있으므로 시간 제한을 두지 않는다
    // (설계 §2.3, 복제는 원격 클라이언트가 조각 사이 60초를 본다).
    // 업그레이드도 오래 걸릴 수 있고 apt를 중간에 끊으면 더 나쁘다. 노드 비우기는 마이그레이션을 여럿
    // 하므로 VM마다 기다리는 시간만 둔다(`migration_timeout`). 로컬 디스크 복제는 전체 회차가 디스크 크기만큼
    // 걸리므로 보낸 양이 늘지 않는 시간만 본다(`replication_stall`). Ceph Task는 꾸러미 설치·디스크 지우기처럼
    // 오래 걸리는 단계마다 한도가 따로 있다(SDN Task도 같다 — apt, Raft 기다리기). URL 받기는 이미지 크기만큼 걸리므로 연결·읽기 쉼 한도만 둔다. 평탄화는
    // 기반 데이터를 디스크 크기만큼 복사한다(`qemu-img rebase`, `zfs send`).
    let unlimited = matches!(
        task.spec.op,
        TaskOp::VmMigrate { .. }
            | TaskOp::VmBackup { .. }
            | TaskOp::BackupRestore { .. }
            | TaskOp::ReplicaRecover { .. }
            | TaskOp::BackupReplicate { .. }
            | TaskOp::VmImport { .. }
            | TaskOp::NodeUpgrade
            | TaskOp::NodePackageInstall { .. }
            | TaskOp::NodeOsPatch { .. }
            // 명령마다 한도가 있다.
            | TaskOp::NodeOsPatchCheck
            // 게스트의 일마다 한도가 있고, 중간에 버리면 패치 디스크가 남는다.
            | TaskOp::VmOsPatchCheck { .. }
            | TaskOp::VmOsPatch { .. }
            | TaskOp::VmOsPatchMany { .. }
            // 패키지 크기만큼 걸린다(전송이 멈추면·설치 시험이 길면 스스로 끝낸다).
            | TaskOp::NodeUpdatePrepare { .. }
            // 단계마다 한도가 있다.
            | TaskOp::NodeRollbackCheck { .. }
            // sanlock 임대 자리를 만드는 `vgcreate`에 한도가 있다(드라이버).
            | TaskOp::SanVolumeGroupCreate { .. }
            // 노드마다의 다시 읽기와 LVM 명령에 한도가 있다.
            | TaskOp::SanVolumeGroupGrow
            | TaskOp::SanVolumeGroupExtend { .. }
            // 파일 수만큼 걸린다.
            | TaskOp::ShareDelete
            // 게이트웨이에 하는 호출마다 한도가 있고, 비우기는 객체 수만큼 걸린다.
            | TaskOp::BucketCreate
            | TaskOp::BucketApply
            | TaskOp::BucketDelete { .. }
            | TaskOp::NodeDrain
            | TaskOp::VmReplicate { .. }
            | TaskOp::VolumeDownload { .. }
            // 풀기에는 한도가 있다(드라이버).
            | TaskOp::ContainerCreate { .. }
            | TaskOp::VolumeFlatten
            // 돌려줄 부분을 0으로 덮으면(풀 `wipe_on_delete`) 그 크기만큼 걸린다.
            | TaskOp::VolumeReclaim { .. }
            // 볼륨 복사(계획 88)도 디스크 크기만큼 복사한다.
            | TaskOp::VolumeCopy { .. }
            // 클러스터 사이 라이브 옮기기(계획 90-7)는 마이그레이션처럼 단계마다 한도가 있고 확정 중에 버리면 안 된다.
            | TaskOp::VmFleetMigrate { .. }
            // 이중화 시작(계획 177)도 디스크·메모리 크기만큼 걸리고 단계마다 한도가 있다.
            | TaskOp::VmFtProtect
            // 마지막에 넘어간 쓰기를 디스크에 합치기를 기다린다.
            | TaskOp::VmFtDisable
            // 에이전트 넣기(계획 96-8)는 도우미 부팅·답마다 한도가 있다.
            | TaskOp::VmTemplateTools
            // 꺼진 채 클러스터 사이 옮기기(계획 90-8)도 디스크 크기만큼 보낸다(확정 모호는 `COMMIT_WAIT`).
            | TaskOp::VmFleetMove { .. }
            // 꺼서 옮기기(계획 94-5)는 끄기·켜기마다 한도가 있고 노드를 바꾼 뒤 버리면 VM이 꺼진 채 남는다.
            | TaskOp::VmMoveCold { .. }
            // 복제는 디스크 크기만큼 복사한다.
            | TaskOp::VmClone { .. }
            // 디스크 옮기기(계획 121)도 디스크 크기만큼 복사한다(라이브는 마이그레이션처럼 멈춤 한도가 있다).
            | TaskOp::VolumeMove { .. }
    )
        || task.spec.op.is_ceph()
        || task.spec.op.is_sdn()
        // 저장소 Task(계획 68)는 저장소 크기만큼 읽고 쓴다(S3는 다시 하기 60초를 품는다).
        || matches!(
            task.spec.op,
            TaskOp::BackupStoreInit
                | TaskOp::BackupStoreGc
                | TaskOp::BackupStoreVerify { .. }
                | TaskOp::BackupStoreScan
                | TaskOp::BackupStoreRecover { .. }
                | TaskOp::BackupConvert { .. }
                | TaskOp::BackupCopy { .. }
                | TaskOp::BackupLiveRestore { .. }
        )
        || matches!(task.spec.op, TaskOp::NetworkMigrate { .. })
        // 파일 복원 세션은 스스로 유휴·최대 시간으로 끝난다(계획 69 §10.3). 게스트로 되돌려 쓰기는 바이트·파일 수 한도와
        // 파일 일마다의 한도(에이전트 잠금 30초·쓰기 30초)가 있다.
        || matches!(
            task.spec.op,
            TaskOp::FileRestoreSession { .. } | TaskOp::FileRestoreToGuest { .. }
        )
        // 백업 API 세션(계획 113)도 스스로 리스·최대 시간으로 끝난다.
        || matches!(task.spec.op, TaskOp::BackupApiSession { .. })
        // VM 내보내기(계획 72)는 디스크 크기만큼 변환하고 다시 읽어 해시를 잰다.
        || matches!(task.spec.op, TaskOp::VmExport { .. })
        // VMware 동기화는 디스크 크기만큼 복사하고(조각마다 멈춤 한도 `vmware_stall`), 정리는 스냅샷 합치기를 기다린다
        // (vSphere Task마다 한도). 전환은 마지막 델타를 복사하고 걸음마다 한도(게스트 종료·켜기)가 있고, 되돌리기는 VM 끄기를
        // 기다린다.
        || matches!(
            task.spec.op,
            TaskOp::VmwareSync { .. }
                | TaskOp::VmwareCutover
                | TaskOp::VmwareRevert
                | TaskOp::VmwareCleanup { .. }
        )
        // ACME 주문(계획 73)은 걸음마다 한도가 있다(인가·주문 기다림 10분, DNS 전파 `timeout_s`, 요청 30초).
        || matches!(task.spec.op, TaskOp::AcmeOrder { .. })
        // 선언형 적용(계획 73)은 단계마다 지금 길의 Task(볼륨 만들기·VM 켜기)를 기다리므로 그 한도를 따른다.
        || matches!(task.spec.op, TaskOp::Apply { .. })
        // 묶음 만들기(계획 124)도 대마다 볼륨 만들기·복사 Task를 기다린다(100대까지).
        || matches!(task.spec.op, TaskOp::VmBatchCreate { .. });
    // Task가 쓰는 spec은 Task를 만든 사용자와 이 Task를 출처로 이력에 남는다(계획 73 §7.1). `perform`의 future는 크므로
    // 상자에 넣어 범위(`TaskLocalFuture`)가 스택에 싣지 않게 한다(넣지 않으면 VMware 동기화에서 스택이 넘친다).
    let change = task_change(ctx, &task);
    // 실패를 만든 곳이 적는 원인 코드 칸(계획 77-2)
    let slot = failure::Slot::default();
    let run = || {
        failure::scope(
            slot.clone(),
            change.clone().scope(Box::pin(perform(ctx, &task, resume))),
        )
    };
    let (result, unfinished) = if unlimited {
        (run().await, false)
    } else {
        match tokio::time::timeout(ctx.config.timeout, run()).await {
            Ok(r) => (r, false),
            Err(_) => (
                Err(format!("timed out after {:?}", ctx.config.timeout)),
                true,
            ),
        }
    };
    match result {
        Ok(warning) => {
            // 예약 오류는 만들기가 성공해야 지운다(보관 삭제의 성공은 만들기 실패를 풀지 않는다).
            let create = matches!(task.spec.op, TaskOp::SnapshotCreate { .. });
            if let Some(vm) = snapshot::scheduled_vm(ctx, &task).filter(|_| create) {
                snapshot::record_schedule(ctx, vm, None).await;
            }
            if task.spec.op.is_ceph() {
                ceph::finished(ctx, &task, None).await;
            }
            if task.spec.op.is_sdn() {
                sdn::finished(ctx, &task, None, None).await;
            }
            set_status(ctx, task.id, TaskState::Succeeded, warning, None).await
        }
        Err(e) => fail(ctx, &task, e, unfinished, Some(&slot)).await,
    }
}

/// Task 실행의 출처: Task를 만든 사용자(레이블 [`REQUESTED_BY`] — 없으면 사람 아님)와 Task id, 출처 `task`
fn task_change(ctx: &Ctx, task: &Task) -> ChangeContext {
    let user_id: Option<Uuid> = task.labels.get(REQUESTED_BY).and_then(|s| s.parse().ok());
    let user = user_id.and_then(|id| {
        ctx.cluster
            .get::<orbivisor_types::auth::UserSpec>(id)
            .ok()
            .flatten()
            .map(|u| u.name)
    });
    ChangeContext::new(ChangeMeta {
        actor: Actor {
            user,
            user_id,
            auth: ActorAuth::System,
            task: Some(task.id),
        },
        source: ChangeSource::Task,
        ..ChangeMeta::default()
    })
}

/// 실패로 기록한다. 만들다 만 볼륨·스냅샷은 지운다. 예약 스냅샷의 만들기나 예약 정리의 삭제였으면
/// VM에 이유를 남긴다. `unfinished`면 작업이 끝나지 않았다(시간 초과, 재시작으로 중단).
/// `slot`은 실행이 적은 원인 코드다(계획 77-2).
async fn fail(
    ctx: &Ctx,
    task: &Task,
    error: String,
    unfinished: bool,
    slot: Option<&failure::Slot>,
) {
    // 남은 일을 덧붙이기 전의 원문으로 원인을 고른다(시간 초과·중단은 머리로 안다).
    let cause = failure::resolve(&error, slot, unfinished);
    let error = if unfinished {
        unfinished_error(ctx, task, error).await
    } else {
        error
    };
    tracing::warn!(task = %task.id, error = %error, "task failed");
    // 정리가 스냅샷 리소스를 지우므로 먼저 본다.
    let scheduled = snapshot::scheduled_vm(ctx, task);
    let code = cause.as_ref().map(|c| c.code.as_str());
    cleanup(ctx, task, &error, unfinished, code).await;
    if let Some(vm) = scheduled {
        snapshot::record_schedule(ctx, vm, Some(task_failed(error.clone()))).await;
    }
    set_status(ctx, task.id, TaskState::Failed, Some(error), cause).await;
}

/// 끝나지 않은(시간 초과, 재시작으로 중단) Task의 오류에 남은 일을 붙인다. 템플릿 표시를 지운 뒤 끊긴 되돌리기는 다시 보기를
/// 하지 못했으므로 여기서 연결 복제를 다시 본다(남았으면 그 이름, 표시는 되돌리지 않는다). 가져오기를 마친 받기 → 템플릿은
/// 받은 볼륨을 남기므로([`keeps_downloaded`]) 그것으로 손수 만드는 길을 알린다(템플릿을 이미 만들었으면 알리지 않는다).
async fn unfinished_error(ctx: &Ctx, task: &Task, error: String) -> String {
    if task.spec.op == TaskOp::VmUntemplate
        && let Err(e) = template::recheck_unfinished(ctx, task.spec.target).await
    {
        return format!("{error}; {e}");
    }
    if let TaskOp::VolumeDownload {
        template: Some(draft),
        ..
    } = &task.spec.op
        && keeps_downloaded(ctx, task)
        && let Ok(Some(volume)) = ctx.cluster.get::<VolumeSpec>(task.spec.target)
        && !matches!(
            ctx.cluster.get_by_name::<VmSpec>(&draft.name),
            Ok(Some(vm)) if vm.spec.template
        )
    {
        return download::keep_hint(error, &volume.name);
    }
    error
}

/// 실패한 볼륨 생성·가져오기, 스냅샷 만들기, 복제·복원·VM 가져오기의 흔적을 지워 이름을 다시 쓸 수 있게
/// 한다. 실패한 백업은 디렉터리를 지우고 `failed`와 `error`를 남긴다. 실패한 복제는 원본의 사본 기록을
/// `failed`와 `error`로 바꾼다(체인 앞 백업의 copying 기록도). 실패한 VM 가져오기는 `ready`로 돌아가
/// `error`를 남긴다. 스냅샷의 디스크 태그는 만들기가 실패를 확인한 경우에 스스로 지운다. 여기서는(시간 초과,
/// 재시작으로 중단) 작업이 아직 돌고 있을 수 있어 태그를 두고 리소스만 지운다(설계 §6 "태그만 남은 경우").
/// 블록 디스크의 태그는 뒤에서 다시 지운다([`snapshot::remove_unfinished_tags`]). 실패한 로컬 디스크 복제는 그
/// 대상의 상태에 `error`를 남기고 원본 QEMU에 남은 플리싱을 치운 뒤 대상 노드에 회차를 버리게 한다. 실패한
/// Ceph 부트스트랩은 `Ceph` 리소스에 `last_error`를 남기고(다시 하면 이어서 한다), Ceph Task는 잡아 둔 자리
/// (`pending`)를 놓는다. SDN Task도 같다(첫 세우기의 실패는 `Sdn` 리소스의 `last_error`, 자동 관리 Task면 원인 코드
/// `code`로 다음 시도·멈춤 — 계획 92).
async fn cleanup(ctx: &Ctx, task: &Task, error: &str, unfinished: bool, code: Option<&str>) {
    if let TaskOp::SnapshotCreate { snapshot } = task.spec.op {
        if unfinished {
            snapshot::remove_unfinished_tags(ctx, snapshot);
        }
        if let Err(e) = snapshot::discard_pending(ctx, snapshot).await {
            tracing::warn!(snapshot = %snapshot, error = %e, "cannot clean up failed snapshot");
        }
    }
    if task.spec.op.is_guest_patch() && unfinished {
        guest_patch::settle(ctx, task.spec.target).await;
    }
    if let TaskOp::VolumeImport { source, .. } = &task.spec.op {
        let _ = tokio::fs::remove_file(source).await;
    }
    // 끊긴 디스크 옮기기(계획 121): 도는 QEMU의 옮기기를 맞춘다(남은 사본은 Task가 끝난 뒤 정리가 지운다).
    if let (TaskOp::VolumeMove { pool }, true) = (&task.spec.op, unfinished) {
        volume_move::settle(ctx, task, pool).await;
    }
    if let TaskOp::VolumeImportPoolFile {
        source_pool, file, ..
    } = &task.spec.op
    {
        pool_file::give_back(ctx, task.spec.target, *source_pool, file).await;
    }
    if let (TaskOp::VolumeDownload { .. } | TaskOp::ContainerCreate { .. }, Some(dir)) =
        (&task.spec.op, &ctx.config.upload_dir)
    {
        let _ = tokio::fs::remove_file(download::path(dir, task.spec.target)).await;
    }
    if let TaskOp::VmClone { .. }
    | TaskOp::BackupRestore { .. }
    | TaskOp::ReplicaRecover { .. }
    | TaskOp::ContainerCreate { .. }
    | TaskOp::VmEncrypt { .. }
    | TaskOp::VmDecrypt = task.spec.op
    {
        clone::discard(ctx, task.id).await;
    }
    if let TaskOp::VmClone {
        auto_snapshot: true,
        ..
    } = task.spec.op
    {
        clone_snapshot::settle(ctx, task.id).await;
    }
    if let TaskOp::BackupLiveRestore { .. } = task.spec.op {
        clone::discard(ctx, task.id).await;
        live_restore::failed(ctx, task, error).await;
    }
    if let TaskOp::VmBackup { backup } = task.spec.op {
        backup::discard(ctx, task, backup, error, unfinished).await;
    }
    if let TaskOp::BackupReplicate { remote, pool } = &task.spec.op {
        replicate::discard_chain(ctx, task.spec.target, remote, pool, error).await;
    }
    match &task.spec.op {
        TaskOp::BackupConvert { store } => {
            backup_store::discard_convert(ctx, task, store, error).await;
        }
        TaskOp::BackupCopy { store } => {
            backup_store::discard_copy(ctx, task, store, error).await;
        }
        TaskOp::BackupStoreInit => store_tasks::init_failed(ctx, task, error).await,
        TaskOp::BackupStoreGc => store_tasks::gc_failed(ctx, task, error).await,
        TaskOp::BackupStoreVerify { .. } => store_tasks::verify_failed(ctx, task, error).await,
        TaskOp::BackupStoreRecover { before, dry_run } => {
            store_recover::failed(ctx, task, *before, *dry_run, error).await;
        }
        _ => {}
    }
    if let TaskOp::VmImport { import, .. } = task.spec.op {
        import::discard(ctx, task, import, error).await;
    }
    if let TaskOp::VmExport { export } = task.spec.op {
        export::discard(ctx, export, error).await;
    }
    if let TaskOp::VmReplicate { .. } = task.spec.op {
        vm_replicate::discard(ctx, task, error).await;
    }
    if let TaskOp::VmFleetMigrate { remote, .. } = task.spec.op {
        fleet_migrate::discard(ctx, task, remote, error).await;
    }
    if task.spec.op == TaskOp::VmFtProtect {
        ft_protect::discard(ctx, task, error).await;
    }
    if let TaskOp::VmFleetMove { remote, .. } = task.spec.op {
        fleet_move::discard(ctx, task, remote, error).await;
    }
    if task.spec.op.is_ceph() {
        ceph::finished(ctx, task, Some(error)).await;
    }
    if task.spec.op.is_sdn() {
        sdn::finished(ctx, task, Some(error), code).await;
    }
    if task.spec.op == TaskOp::VolumeSnapshot {
        volume_snapshot::failed(ctx, task.spec.target, error).await;
    }
    if task.spec.op == TaskOp::FlowSuggest {
        crate::flow_suggestions::failed(&ctx.cluster, task.spec.target, error).await;
    }
    if task.spec.op == TaskOp::FlowSuggestionApply {
        crate::flow_apply::failed(&ctx.cluster, task).await;
    }
    if matches!(
        task.spec.op,
        TaskOp::VolumeCreate
            | TaskOp::VolumeImport { .. }
            | TaskOp::VolumeImportPoolFile { .. }
            | TaskOp::VolumeDownload { .. }
            | TaskOp::VolumeCopy { .. }
    ) && !keeps_downloaded(ctx, task)
        && let Err(e) = remove_volume(ctx, task.spec.target).await
    {
        tracing::warn!(volume = %task.spec.target, error = %e, "cannot clean up failed volume");
    }
}

/// 템플릿 초안이 있는 받기가 가져오기를 마친 뒤(볼륨 Ready) 실패했으면 받은 볼륨을 남긴다 — 템플릿 만들기만 실패했다
/// (계획 58 §8). 그 볼륨으로 손수 템플릿을 만들 수 있다.
fn keeps_downloaded(ctx: &Ctx, task: &Task) -> bool {
    matches!(
        &task.spec.op,
        TaskOp::VolumeDownload {
            template: Some(_),
            ..
        }
    ) && matches!(
        ctx.cluster.get::<VolumeSpec>(task.spec.target),
        Ok(Some(v)) if v.status.phase == VolumePhase::Ready
    )
}

/// `pending`을 `running`으로 읽은 revision에서만 바꾼다. 그사이 다른 쪽(리더의 정리 작업)이
/// 실패로 끝냈거나 Task가 지워졌으면 `false`로, 실행하지 않는다. `running`으로 읽히면 응답을 잃은
/// 앞의 쓰기가 적용된 것이다(`running`은 이 노드만 쓴다). 기록될 때까지 다시 시도한다.
async fn begin(ctx: &Ctx, id: Uuid) -> bool {
    // 시작 시각(계획 77)
    let running = TaskStatus::running(None, None);
    loop {
        let current = match ctx.cluster.get::<TaskSpec>(id) {
            Ok(Some(task)) => task,
            Ok(None) => return false,
            Err(e) => {
                tracing::warn!(task = %id, error = %e, "cannot read task; will retry");
                tokio::time::sleep(ctx.config.poll_interval).await;
                continue;
            }
        };
        match current.status.state {
            TaskState::Pending => {}
            TaskState::Running => return true,
            TaskState::Succeeded | TaskState::Failed => return false,
        }
        match ctx
            .cluster
            .update_status_checked::<TaskSpec>(id, current.revision, &running)
            .await
        {
            Ok(_) => return true,
            Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return false,
            // 바뀐 Task가 이 노드에 적용되면 다시 읽어 판단한다.
            Err(e) => {
                tracing::warn!(task = %id, error = %e, "cannot record task start; will retry");
                tokio::time::sleep(ctx.config.poll_interval).await;
            }
        }
    }
}

/// 저장소에 기록될 때까지 다시 시도한다. 실행기가 멈추면 이 future도 함께 멈춘다.
async fn set_status(
    ctx: &Ctx,
    id: Uuid,
    state: TaskState,
    error: Option<String>,
    failure: Option<TaskFailure>,
) {
    // 끝 시각을 적고 시작 시각은 잇는다(계획 77). 읽지 못하면 끝 시각만.
    let prev = ctx
        .cluster
        .get::<TaskSpec>(id)
        .ok()
        .flatten()
        .map(|t| t.status);
    let status = TaskStatus::finished(state, error, prev.as_ref()).with_failure(failure);
    loop {
        match ctx.cluster.update_status::<TaskSpec>(id, &status).await {
            Ok(_) => return,
            // 정리 작업이 지운 Task는 끝난 것이다(`begin`과 같다).
            Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return,
            Err(e) => {
                tracing::warn!(task = %id, error = %e, "cannot record task status; will retry");
                tokio::time::sleep(ctx.config.poll_interval).await;
            }
        }
    }
}

/// 퓨처를 이 함수의 프레임에서 만들어 상자에 담는다. `Box::pin(f())`는 최적화 없는 빌드에서 부르는 쪽 프레임에 퓨처만 한 자리를 남겨, 팔이
/// 많은 [`perform`]이 2 MiB 스택을 넘긴다.
#[inline(never)]
fn boxed<F: Future>(make: impl FnOnce() -> F) -> std::pin::Pin<Box<F>> {
    Box::pin(make())
}

/// 성공한 Task가 남길 경고(`error`)가 있으면 `Ok(Some)`이다(지우지 못한 원격 사본, 얼리지 못한 파일 시스템).
async fn perform(ctx: &Ctx, task: &Task, resume: bool) -> Result<Option<String>, String> {
    let id = task.spec.target;
    let done = match &task.spec.op {
        TaskOp::VmStart => boxed(|| wait_vm(ctx, id, started())).await,
        TaskOp::VmStop => boxed(|| wait_vm(ctx, id, stopped)).await,
        TaskOp::VmForceStop => {
            ctx.reconciler.force_stop(id);
            boxed(|| wait_vm(ctx, id, stopped)).await
        }
        TaskOp::VmReboot => boxed(|| reboot(ctx, task)).await,
        TaskOp::VolumeCreate => boxed(|| create_volume(ctx, id)).await,
        TaskOp::VolumeImport {
            source,
            source_format,
        } => boxed(|| import_volume(ctx, task.id, id, source, *source_format)).await,
        TaskOp::VolumeImportPoolFile {
            source_pool,
            file,
            source_format,
        } => {
            boxed(|| pool_file::import(ctx, task.id, id, *source_pool, file, *source_format)).await
        }
        TaskOp::VolumeDelete => boxed(|| delete_volume(ctx, task.id, id)).await,
        // 게스트 에이전트가 파일 시스템을 얼리지 못했으면 경고로 남긴다(계획 59 §9).
        TaskOp::SnapshotCreate { snapshot } => {
            return boxed(|| snapshot::create(ctx, id, *snapshot, true)).await;
        }
        TaskOp::SnapshotRevert { snapshot } => {
            boxed(|| snapshot::revert(ctx, task, *snapshot)).await
        }
        // 예약 정리가 지운 자리는 다음 예약 스냅샷이 다시 쓰므로 저절로 돌려주지 않는다(계획 190).
        TaskOp::SnapshotDelete {
            snapshot,
            scheduled,
        } => boxed(|| snapshot::delete(ctx, id, *snapshot, !*scheduled)).await,
        TaskOp::VolumeReclaim { auto } => {
            boxed(|| volume_reclaim::run(ctx, task.id, id, *auto)).await
        }
        TaskOp::VolumeResize { size_bytes } => boxed(|| resize_volume(ctx, id, *size_bytes)).await,
        TaskOp::VolumeSnapshot => boxed(|| volume_snapshot::create(ctx, id)).await,
        TaskOp::VolumeSnapshotDelete => boxed(|| volume_snapshot::delete(ctx, id)).await,
        TaskOp::VolumeCopy { source, snapshot } => {
            boxed(|| volume_snapshot::copy(ctx, id, *source, *snapshot)).await
        }
        // 연결하지 못해 전체 복사한 디스크, 고정 IP·호스트 이름, 켜지 못한 이유는 경고로 남긴다.
        TaskOp::VmClone {
            name,
            snapshot,
            pool,
            linked,
            overrides,
            auto_snapshot,
            more,
        } => {
            let copy = |snapshot| {
                clone::clone_all(
                    ctx,
                    task,
                    name,
                    more,
                    snapshot,
                    pool.as_deref(),
                    *linked,
                    overrides.as_deref(),
                )
            };
            return if *auto_snapshot {
                boxed(|| clone_snapshot::run(ctx, task, copy)).await
            } else {
                boxed(|| copy(*snapshot)).await
            };
        }
        TaskOp::VmMigrate { node, pool, pools } => {
            boxed(|| migrate::migrate(ctx, task, *node, pool.as_deref(), pools)).await
        }
        TaskOp::VolumeMove { pool } => boxed(|| volume_move::run(ctx, task, pool)).await,
        // 기록 Task는 끝난 상태로 만들어지므로 실행되지 않는다.
        TaskOp::VmHaRecover { .. } => Err("an HA recovery task is a record and is not run".into()),
        TaskOp::NodePowerOff { .. } => {
            Err("a node power-off task is a record and is not run".into())
        }
        TaskOp::NodeLeaseLost { .. } => {
            Err("a node lease-loss task is a record and is not run".into())
        }
        TaskOp::HaCheck { .. } => Err("an HA check task is a record and is not run".into()),
        TaskOp::NodeStandby => return boxed(|| power::standby(ctx, task)).await,
        TaskOp::NodeWake { .. } => return boxed(|| power::wake(ctx, task)).await,
        TaskOp::HaCheckObserve { .. } => {
            Err("an HA check observation task is a record and is not run".into())
        }
        TaskOp::BondDegraded { .. } => Err("a bond warning task is a record and is not run".into()),
        TaskOp::CpuBaseline { .. } => Err("a CPU baseline task is a record and is not run".into()),
        TaskOp::VmBackup { backup } => {
            boxed(|| ft_protect::pause_for(ctx, task)).await?;
            return boxed(|| backup::backup(ctx, task, *backup)).await;
        }
        TaskOp::BackupDelete => return boxed(|| backup::delete(ctx, id)).await,
        // 비운 CD-ROM 드라이브는 경고로 남긴다.
        TaskOp::BackupRestore {
            backup,
            name,
            pool,
            folder,
            remap,
        } => {
            return boxed(|| {
                backup::restore(
                    ctx,
                    task,
                    *backup,
                    name,
                    pool,
                    *folder,
                    remap.as_ref(),
                    false,
                )
            })
            .await;
        }
        TaskOp::ReplicaRecover {
            replica,
            point,
            name,
            folder,
            remap,
            test,
        } => {
            return boxed(|| {
                let new = replica_recover::NewVm {
                    name,
                    folder: *folder,
                    remap: remap.as_ref(),
                };
                replica_recover::recover(ctx, task, *replica, *point, new, *test)
            })
            .await;
        }
        TaskOp::BackupReplicate { remote, pool } => {
            boxed(|| replicate::replicate(ctx, id, remote, pool)).await
        }
        TaskOp::VmImport { import, run } => boxed(|| import::import(ctx, task, *import, run)).await,
        TaskOp::VmImportDelete => boxed(|| import::delete(ctx, id)).await,
        TaskOp::NodeUpdateCheck => match &ctx.config.updates {
            Some(updates) => boxed(|| updates.refresh_waiting(&ctx.cluster, ctx.config.node)).await,
            None => Err("updates are not enabled on this node".into()),
        },
        TaskOp::NodeUpgrade | TaskOp::NodePackageInstall { .. } | TaskOp::NodeOsPatch { .. }
            if ctx.config.fake_upgrade.is_some() =>
        {
            boxed(|| restart::fake_upgrade(ctx)).await
        }
        TaskOp::NodeRestart { reboot } => {
            return boxed(|| restart::restart(ctx, task, *reboot)).await;
        }
        TaskOp::SanPrepare { host_id } => boxed(|| san::prepare(ctx, task, *host_id, resume)).await,
        TaskOp::SanVolumeGroupCreate { wwid, vg } => {
            boxed(|| san::create_vg(ctx, task, wwid, vg)).await
        }
        TaskOp::SanVolumeGroupGrow => boxed(|| san::grow_vg(ctx, task)).await,
        TaskOp::SanVolumeGroupExtend { wwid } => boxed(|| san::extend_vg(ctx, task, wwid)).await,
        TaskOp::NodeUpgrade => match &ctx.config.updates {
            Some(updates) => {
                boxed(|| updates.upgrade(&ctx.cluster, ctx.config.node, task.id, resume)).await
            }
            None => Err("updates are not enabled on this node".into()),
        },
        TaskOp::NodeOsPatchCheck => match &ctx.config.os_patches {
            Some(p) => {
                let checked = boxed(|| p.refresh(&ctx.cluster, ctx.config.node)).await;
                checked.and_then(|e| e.map_or(Ok(()), Err))
            }
            None => Err("this node has neither dnf nor apt".into()),
        },
        TaskOp::NodeOsPatch { scope } => match &ctx.config.os_patches {
            Some(p) => {
                return boxed(|| p.install(&ctx.cluster, ctx.config.node, task.id, *scope, resume))
                    .await;
            }
            None => Err("this node has neither dnf nor apt".into()),
        },
        TaskOp::NodeUpdatePrepare { bundle } => match &ctx.config.bundles {
            Some(b) => boxed(|| b.prepare(ctx.config.node, *bundle)).await,
            None => Err("this node cannot install update bundles".into()),
        },
        TaskOp::NodeRollbackCheck { bundle } => match &ctx.config.bundles {
            Some(b) => boxed(|| b.rollback_check(ctx.config.node, *bundle)).await,
            None => Err("this node cannot install update bundles".into()),
        },
        TaskOp::NodePackageInstall {
            bundle,
            accept_loss,
            rollback,
        } => match &ctx.config.bundles {
            Some(b) => {
                let how = (*rollback, *accept_loss);
                boxed(|| b.install(ctx.config.node, task.id, *bundle, how, resume)).await
            }
            None => Err("this node cannot install update bundles".into()),
        },
        TaskOp::NodeDrain => boxed(|| drain::drain(ctx, id)).await,
        TaskOp::NodeCpuProbe => match &ctx.config.cpu {
            Some(cpu) => boxed(|| cpu.refresh()).await,
            None => Err("this node does not read CPU models (a witness)".into()),
        },
        // 성공해도 다음 재시작 때 적용할 변경이 있으면 경고로 남긴다.
        TaskOp::VmHotplug => return boxed(|| hotplug::hotplug(ctx, task)).await,
        // VM이 이 노드에서 돌지 않아 건너뛴 회차는 경고로 남긴다.
        TaskOp::VmReplicate { .. } => return boxed(|| vm_replicate::replicate(ctx, task)).await,
        TaskOp::CephInit
        | TaskOp::CephMonAdd
        | TaskOp::CephMgrAdd
        | TaskOp::CephOsdAdd { .. }
        | TaskOp::CephPoolCreate { .. }
        | TaskOp::CephClientInstall
        | TaskOp::CephOsdRemove { .. }
        | TaskOp::CephOsdReplace { .. }
        | TaskOp::CephMonRemove
        | TaskOp::CephMgrRemove
        | TaskOp::CephRollingRestart { .. }
        | TaskOp::CephNodeRestart { .. }
        | TaskOp::CephPoolChange { .. }
        | TaskOp::CephCrushSync { .. }
        | TaskOp::CephKeyRotate { .. }
        | TaskOp::CephKeyRevoke { .. }
        | TaskOp::CephMdsAdd
        | TaskOp::CephMdsRemove
        | TaskOp::CephFsCreate { .. }
        | TaskOp::CephRgwAdd
        | TaskOp::CephRgwRemove
        | TaskOp::CephS3Enable { .. }
        | TaskOp::CephS3Set { .. }
        | TaskOp::CephS3Disable => boxed(|| ceph::perform(ctx, task)).await,
        TaskOp::ShareCreate
        | TaskOp::ShareUpdate
        | TaskOp::ShareDelete
        | TaskOp::ShareSnapshotCreate { .. }
        | TaskOp::ShareSnapshotDelete { .. } => boxed(|| share::perform(ctx, task)).await,
        TaskOp::BucketCreate | TaskOp::BucketApply | TaskOp::BucketDelete { .. } => {
            boxed(|| bucket::perform(ctx, task)).await
        }
        // SDN 설치·구성(계획 65). `br-int`의 남의 포트·짝수 중앙은 경고로 남긴다.
        TaskOp::SdnInit { .. }
        | TaskOp::SdnCentralAdd
        | TaskOp::SdnCentralRemove
        | TaskOp::SdnCentralKick { .. }
        | TaskOp::SdnCentralRebuild
        | TaskOp::SdnChassisInstall
        | TaskOp::SdnLockdown { .. } => return boxed(|| sdn::perform(ctx, task)).await,
        // 단순 → SDN 옮기기(계획 67 §9). 원본에 남은 NIC·걷지 못한 다리는 경고로 남긴다.
        TaskOp::NetworkMigrate { .. } => {
            return boxed(|| network_migrate::perform(ctx, task)).await;
        }
        TaskOp::ContainerCreate { draft } => {
            return boxed(|| container::create(ctx, task, draft)).await;
        }
        TaskOp::VolumeDownload {
            url,
            sha256,
            source_format,
            sha512,
            checksum_url,
            template,
        } => {
            let expected = download::Expected {
                sha256: sha256.as_deref(),
                sha512: sha512.as_deref(),
                checksum_url: checksum_url.as_deref(),
            };
            boxed(|| {
                download::download(
                    ctx,
                    task,
                    url,
                    expected,
                    *source_format,
                    template.as_deref(),
                )
            })
            .await
        }
        TaskOp::VolumeFlatten => boxed(|| template::flatten(ctx, id)).await,
        // SDN 주소를 다시 받지 못한 NIC는 Task 경고로 알린다(리뷰 2 N-4).
        TaskOp::VmUntemplate => return boxed(|| template::untemplate(ctx, task)).await,
        TaskOp::VmTemplateTools => boxed(|| agent_inject::template(ctx, task)).await,
        TaskOp::VmFirmwareReset {
            uefi_vars,
            tpm,
            secure_boot,
        } => boxed(|| firmware::reset(ctx, task, (*uefi_vars, *tpm), *secure_boot)).await,
        // 백업 저장소 Task(계획 68 §10·§12). 깨진 백업·읽지 못한 스냅샷은 경고로 남긴다.
        TaskOp::BackupStoreInit => return boxed(|| store_tasks::init(ctx, task)).await,
        TaskOp::BackupStoreGc => return boxed(|| store_tasks::gc(ctx, task)).await,
        TaskOp::BackupStoreVerify { backups } => {
            return boxed(|| store_tasks::verify(ctx, task, backups)).await;
        }
        TaskOp::BackupStoreScan => return boxed(|| store_tasks::scan(ctx, task)).await,
        // 저장소 되돌리기(계획 78 §4.2). 결과 문구(경고 칸)에 메타데이터 검증을 권한다.
        TaskOp::BackupStoreRecover { before, dry_run } => {
            return boxed(|| store_recover::run(ctx, task, *before, *dry_run)).await;
        }
        TaskOp::BackupConvert { store } => {
            return boxed(|| backup_store::convert(ctx, task, store)).await;
        }
        // 디스크를 다 받기 전에 켜고 뒤에서 옮긴다(계획 68 §11). opld가 다시 떠도 잇는다.
        TaskOp::BackupLiveRestore {
            backup,
            name,
            pool,
            folder,
            remap,
        } => {
            return boxed(|| {
                live_restore::run(
                    ctx,
                    task,
                    *backup,
                    name,
                    pool,
                    *folder,
                    remap.as_ref(),
                    resume,
                )
            })
            .await;
        }
        TaskOp::BackupCopy { store } => {
            return boxed(|| backup_store::copy(ctx, task, store)).await;
        }
        // 백업 API 세션(계획 113 §6): abort는 경고, 리스 만료는 실패
        TaskOp::BackupApiSession {
            mode,
            since,
            quiesce,
            lease_s,
            ticket_sha256,
            chain,
            firmware,
        } => {
            let args = backup_api::Args {
                mode: *mode,
                since: *since,
                quiesce: *quiesce,
                lease_s: *lease_s,
                ticket_sha256,
                chain: chain.as_deref(),
                firmware: *firmware,
            };
            return boxed(|| backup_api::run(ctx, task, args)).await;
        }
        // 파일 복원 세션(계획 69 §10): 유휴·최대 시간·닫기로 끝나면 그 까닭을 경고로 남긴다.
        TaskOp::FileRestoreSession { backup } => {
            return boxed(|| file_restore::run(ctx, task, *backup)).await;
        }
        // 게스트로 되돌려 쓰기(계획 69 §12): 결과(쓴·건너뛴 파일, 권한은 되돌리지 않음)를 경고로 남긴다.
        TaskOp::FileRestoreToGuest {
            session,
            volume,
            paths,
            target_dir,
            conflict,
            ..
        } => {
            let req = file_restore::ToGuest {
                session: *session,
                volume,
                paths,
                target_dir,
                conflict: *conflict,
            };
            return boxed(|| file_restore::to_guest(ctx, task, req)).await;
        }
        // VMware 동기화 회차(계획 72 §9). 건너뛴 회차·경고는 Task 경고로 남긴다.
        TaskOp::VmwareSync { full } => return boxed(|| vmware::sync(ctx, task, *full)).await,
        TaskOp::VmwareCleanup { delete_target } => {
            return boxed(|| vmware::cleanup(ctx, task, *delete_target)).await;
        }
        // 전환(이어 감 — 걸음은 항목에)·켠 뒤 되돌리기(계획 72 §10)
        TaskOp::VmwareCutover => return boxed(|| vmware::cutover(ctx, task)).await,
        TaskOp::VmwareRevert => return boxed(|| vmware::revert(ctx, task)).await,
        TaskOp::VmExport { export } => return boxed(|| export::export(ctx, task, *export)).await,
        TaskOp::VmExportDelete => return boxed(|| export::delete(ctx, id)).await,
        // 선언형 적용(계획 73 §8.3): 받은 노드의 저장한 계획을 단계마다 지금 처리기로
        TaskOp::Apply { plan, .. } => {
            return boxed(|| crate::declarative::run_apply(ctx.config.api.clone(), task, *plan))
                .await;
        }
        // 묶음 만들기(계획 124): 받은 노드의 계획대로 대마다 볼륨 → VM
        TaskOp::VmBatchCreate { batch, .. } => {
            return boxed(|| crate::vm_batches::run(ctx.config.api.clone(), task, *batch)).await;
        }
        // ACME 주문(계획 73 §11.2): 받은 인증서(일련번호·만료)를 경고로 남긴다.
        TaskOp::AcmeOrder { certificate, node } => {
            let api = ctx.config.api.clone().ok_or("this node runs no API")?;
            return boxed(|| crate::acme::order::run(&api, *certificate, *node, task.id)).await;
        }
        // 흐름 제안 셈(계획 89-6): 받은 API 노드의 흐름 출처로 셈해 제안 status에 쓴다.
        TaskOp::FlowSuggest => {
            let api = ctx.config.api.clone().ok_or("this node runs no API")?;
            return boxed(|| crate::flow_suggestions::compute(&api, id)).await;
        }
        // 흐름 제안 적용(계획 89-7): 받은 API 노드에서 요청한 주체로 그룹·NIC를 쓰고, 실패하면 되돌린다.
        TaskOp::FlowSuggestionApply => {
            let api = ctx.config.api.clone().ok_or("this node runs no API")?;
            return boxed(|| crate::flow_apply::run(&api, task)).await;
        }
        // 라이브 클러스터 사이 옮기기(계획 90-7)
        TaskOp::VmFleetMigrate { remote, request } => {
            return boxed(|| fleet_migrate::run(ctx, task, *remote, request)).await;
        }
        // 꺼진 채 클러스터 사이 옮기기(계획 90-8)
        TaskOp::VmFleetMove { remote, request } => {
            return boxed(|| fleet_move::run(ctx, task, *remote, request)).await;
        }
        // 꺼서 옮기기(계획 94-5)
        TaskOp::VmMoveCold { node } => boxed(|| move_cold::run(ctx, task, *node)).await,
        TaskOp::VmFtProtect => boxed(|| ft_protect::run(ctx, task)).await,
        TaskOp::VmFtDisable => boxed(|| ft_protect::disable(ctx, id)).await,
        TaskOp::VmFtTestFailover => {
            let ft = ctx.config.ft.as_ref();
            let ft = ft.ok_or("this node cannot run fault tolerant VMs")?;
            let went = boxed(|| ft.yield_to_partner(id)).await;
            went.map_err(|why| why.to_string())
        }
        TaskOp::VmEncrypt { provider } => {
            boxed(|| encrypt::run(ctx, task, Some(provider.as_str()))).await
        }
        TaskOp::VmDecrypt => boxed(|| encrypt::run(ctx, task, None)).await,
        // 에이전트 업데이트(계획 140): 옛 판 → 새 판을 결과 문구로 남긴다.
        TaskOp::VmGuestAgentUpdate => {
            let api = ctx.config.api.clone().ok_or("this node runs no API")?;
            return boxed(|| crate::guest::run_agent_update(&api, id)).await;
        }
        TaskOp::VmOsPatchCheck { source } => boxed(|| guest_patch::check(ctx, id, *source)).await,
        TaskOp::VmOsPatch { install } => {
            return boxed(|| guest_patch::install(ctx, task, install)).await;
        }
        TaskOp::VmOsPatchMany {
            vms,
            parallel,
            install,
        } => {
            let api = ctx.config.api.clone().ok_or("this node runs no API")?;
            let poll = ctx.config.guest_patch_poll;
            return boxed(|| {
                crate::guest_patches::run_many(&api, task.id, vms, *parallel, install, poll)
            })
            .await;
        }
        // 클러스터 상태 백업(계획 143-2). 오래된 파일을 지우지 못하면 경고로 남긴다.
        TaskOp::StateBackup => {
            return boxed(|| {
                crate::state_backup::run_task(&ctx.cluster, ctx.config.node, &ctx.config.mount_root)
            })
            .await;
        }
    };
    done.map(|()| None)
}

/// VM을 켰다: 원하는 상태와 실제 상태가 모두 running. reconciler가 포기해 원하는 상태를
/// stopped로 바꿨으면 실패다. 이전 실행의 Failed status는 원하는 상태가 running인 동안 무시한다.
/// reconciler가 켜지 못하고 남긴 `last_error`의 원인 코드(계획 77-2 리뷰 I1). 머리로 확실히 아는 것만: QEMU가 켜자마자
/// 끝남, 방화벽(nftables) 없음, 방화벽 규칙을 넣지 못함. CPU·NUMA 배치 불가·복제본 승격 불가·swtpm·vCPU 고정 등은 원문이
/// 까닭을 말하므로 코드를 달지 않는다.
fn start_failure(error: &str) -> Option<&'static str> {
    use orbivisor_reconciler::{
        FIREWALL_FAILED, NO_FIREWALL, QEMU_START_FAILED, START_FAILED_NOT_QEMU,
    };
    if error == NO_FIREWALL {
        Some(code::VM_NO_FIREWALL)
    } else if error.starts_with(FIREWALL_FAILED) {
        Some(code::VM_FIREWALL_FAILED)
    } else if let Some(rest) = error.strip_prefix(QEMU_START_FAILED) {
        (!START_FAILED_NOT_QEMU.iter().any(|p| rest.starts_with(p)))
            .then_some(code::QEMU_START_FAILED)
    } else {
        None
    }
}

/// 원하는 상태가 stopped인데 오류(`last_error`)가 없는 꺼진 VM을 실패로 보기 전에 더 기다리는 시간(계획 79-2).
/// reconciler는 포기할 때 spec.power(stopped)와 status(오류)를 따로 쓴다 — 그 사이를 읽으면 까닭 없는 "VM was
/// stopped"가 된다(GitHub에서 간헐 실패). 이 시간 안에 오류가 오면 그 오류로, 오지 않으면 사용자가 켜는 중에 껐다고
/// 본다.
const STOPPED_GRACE: Duration = Duration::from_secs(5);

/// [`wait_vm`]에 주는 켜기 확인. 오류 없이 꺼진 VM을 처음 본 때를 기억한다.
fn started() -> impl FnMut(&Vm) -> Option<Result<(), String>> {
    let mut quiet_since = None;
    move |vm| started_at(vm, &mut quiet_since, tokio::time::Instant::now())
}

fn started_at(
    vm: &Vm,
    quiet_since: &mut Option<tokio::time::Instant>,
    now: tokio::time::Instant,
) -> Option<Result<(), String>> {
    match (vm.spec.power, vm.status.phase) {
        (PowerState::Running, VmPhase::Running) => Some(Ok(())),
        (PowerState::Stopped, VmPhase::Stopped | VmPhase::Failed) => {
            let error = match vm.status.last_error.clone() {
                Some(error) => error,
                None if now.duration_since(*quiet_since.get_or_insert(now)) < STOPPED_GRACE => {
                    return None;
                }
                None => "VM was stopped".into(),
            };
            Some(Err(match start_failure(&error) {
                Some(code) => coded(TaskFailure::new(code).param("vm", &vm.name), error),
                None => error,
            }))
        }
        _ => {
            *quiet_since = None;
            None
        }
    }
}

fn stopped(vm: &Vm) -> Option<Result<(), String>> {
    match (vm.spec.power, vm.status.phase) {
        (PowerState::Stopped, VmPhase::Stopped | VmPhase::Failed) => Some(Ok(())),
        (PowerState::Running, _) => Some(Err("VM was started again".into())),
        _ => None,
    }
}

/// VM이 조건을 만족할 때까지 로컬 저장소를 다시 읽는다.
async fn wait_vm(
    ctx: &Ctx,
    id: Uuid,
    mut done: impl FnMut(&Vm) -> Option<Result<(), String>>,
) -> Result<(), String> {
    loop {
        let vm = ctx
            .cluster
            .get::<VmSpec>(id)
            .map_err(|e| e.to_string())?
            .ok_or("VM was deleted")?;
        if let Some(result) = done(&vm) {
            return result;
        }
        tokio::time::sleep(ctx.config.poll_interval).await;
    }
}

/// 원하는 상태를 바꾼다. reconciler의 status 쓰기와 부딪치면 다시 읽어 쓴다.
async fn set_power(ctx: &Ctx, id: Uuid, power: PowerState) -> Result<(), String> {
    loop {
        let vm = ctx
            .cluster
            .get::<VmSpec>(id)
            .map_err(|e| e.to_string())?
            .ok_or("VM was deleted")?;
        if vm.spec.power == power {
            return Ok(());
        }
        let mut spec = vm.spec.clone();
        spec.power = power;
        match ctx
            .cluster
            .update_spec(id, Some(vm.revision), vm.labels.clone(), &spec)
            .await
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::Rejected(_)) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// 신뢰된 노드를 요구하는 폴더(계획 205)
fn trust_folders(ctx: &Ctx) -> Result<TrustFolders, String> {
    let folders = ctx
        .cluster
        .list::<FolderSpec>()
        .map_err(|e| e.to_string())?;
    Ok(TrustFolders::new(&folders.1))
}

/// 껐다 켤 VM을 이 노드가 다시 켤지 끄기 전에 본다(계획 205).
fn starts_again(ctx: &Ctx, id: Uuid) -> Result<(), String> {
    let vm = ctx.cluster.get::<VmSpec>(id).map_err(|e| e.to_string())?;
    let vm = vm.ok_or("VM was deleted")?;
    let refusal = crate::trust_placement::restart_refusal(&ctx.cluster, &vm);
    refusal.map_err(|e| e.to_string())?.map_or(Ok(()), Err)
}

/// ACPI로 끈 뒤 다시 켠다. 게스트가 ACPI를 무시하면 reconciler가 `acpi_timeout` 뒤 강제로 끈다.
/// 그 사이 같은 VM에 대한 요청(시작, 정지, 강제 종료)이 새로 들어오면 그 요청을 따르고 다시 켜지 않는다.
async fn reboot(ctx: &Ctx, task: &Task) -> Result<(), String> {
    let id = task.spec.target;
    // 뒤의 요청이 이미 끝났을 수 있다(켜진 VM의 start는 곧바로 끝난다). 그 뒤에 끄면 안 된다.
    if superseded(ctx, task)? {
        return Err("superseded by a later request for this VM".into());
    }
    starts_again(ctx, id)?;
    set_power(ctx, id, PowerState::Stopped).await?;
    wait_vm(ctx, id, |vm| match (vm.spec.power, vm.status.phase) {
        (PowerState::Running, _) | (_, VmPhase::Stopped | VmPhase::Failed) => Some(Ok(())),
        _ => None,
    })
    .await?;
    if superseded(ctx, task)? {
        return Err("superseded by a later request for this VM".into());
    }
    set_power(ctx, id, PowerState::Running).await?;
    wait_vm(ctx, id, started()).await
}

/// 이 Task 뒤에 같은 VM의 전원을 바꾸는 Task(동작, 스냅샷 되돌리기)가 만들어졌는지.
/// 스냅샷 만들기·삭제는 전원을 바꾸지 않으므로 세지 않는다. Task id는 UUIDv7이라 만든 순서대로 커진다.
fn superseded(ctx: &Ctx, task: &Task) -> Result<bool, String> {
    let (_, tasks) = ctx.cluster.list::<TaskSpec>().map_err(|e| e.to_string())?;
    Ok(tasks.iter().any(|t| {
        t.spec.target == task.spec.target
            && t.id > task.id
            && matches!(
                t.spec.op,
                TaskOp::VmStart
                    | TaskOp::VmStop
                    | TaskOp::VmForceStop
                    | TaskOp::VmReboot
                    | TaskOp::SnapshotRevert { .. }
            )
    }))
}

fn volume_and_pool(ctx: &Ctx, id: Uuid) -> Result<(Volume, StoragePool), String> {
    let volume = ctx
        .cluster
        .get::<VolumeSpec>(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| coded(TaskFailure::new(code::TARGET_DELETED), "volume was deleted"))?;
    let pool = ctx
        .cluster
        .get_by_name::<StoragePoolSpec>(&volume.spec.pool)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            coded(
                TaskFailure::new(code::POOL_NOT_FOUND).param("pool", &volume.spec.pool),
                format!("storage pool {:?} not found", volume.spec.pool),
            )
        })?;
    Ok((volume, pool))
}

/// 볼륨 스펙의 크기를 바꾼다. 다른 쓰기(라벨 등)를 덮지 않게 다시 읽은 revision으로 쓰고,
/// 그 사이 바뀌었으면 다시 읽어 쓴다.
async fn set_volume_size(ctx: &Ctx, id: Uuid, size_bytes: u64) -> Result<(), String> {
    loop {
        let volume = ctx
            .cluster
            .get::<VolumeSpec>(id)
            .map_err(|e| e.to_string())?
            .ok_or("volume was deleted")?;
        if volume.spec.size_bytes == size_bytes {
            return Ok(());
        }
        let spec = VolumeSpec {
            size_bytes,
            ..volume.spec.clone()
        };
        match ctx
            .cluster
            .update_spec(id, Some(volume.revision), volume.labels.clone(), &spec)
            .await
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// 파일이 준비된 볼륨을 Ready로 기록한다. 실제 크기(qemu-img가 512바이트 단위로 올림하고, 가져온
/// 이미지는 원본 크기다)와 할당 크기도 남기는데, 이것은 실패해도 넘어간다. Ready는 기록될 때까지
/// 다시 시도한다. 실패로 끝내면 정리하면서 다 만든 파일을 지우게 된다.
async fn mark_ready(ctx: &Ctx, volume: &Volume, pool: &StoragePool) {
    let info = match ctx
        .storage
        .volume_info(pool, volume.id, volume.spec.format)
        .await
    {
        Ok(info) => Some(info),
        Err(e) => {
            tracing::warn!(volume = %volume.id, error = %e, "cannot read volume size");
            None
        }
    };
    if let Some(info) = info
        && volume.spec.size_bytes != info.virtual_bytes
    {
        let mut spec = volume.spec.clone();
        spec.size_bytes = info.virtual_bytes;
        if let Err(e) = ctx
            .cluster
            .update_spec(volume.id, None, volume.labels.clone(), &spec)
            .await
        {
            tracing::warn!(volume = %volume.id, error = %e, "cannot record volume size");
        }
    }
    let status = VolumeStatus {
        phase: VolumePhase::Ready,
        allocated_bytes: info.map(|i| i.allocated_bytes),
        allocated_at: info.map(|_| orbivisor_types::task::now_ms()),
        ..volume.status.clone()
    };
    while let Err(e) = ctx
        .cluster
        .update_status::<VolumeSpec>(volume.id, &status)
        .await
    {
        tracing::warn!(volume = %volume.id, error = %e, "cannot mark volume ready; will retry");
        tokio::time::sleep(ctx.config.poll_interval).await;
    }
}

/// 이 노드의 KEK 고리(계획 103 — API를 도는 노드만 있다)
fn node_keys(ctx: &Ctx) -> Option<&dyn orbivisor_types::disk_key::KekLookup> {
    ctx.config.api.as_ref().map(|a| a.keys.as_ref() as _)
}

/// 암호화 볼륨이면 그 LUKS 문구(이 노드의 KEK로 푼다). KEK가 아직 없으면 오류다.
fn volume_secret(
    ctx: &Ctx,
    volume: &Volume,
) -> Result<Option<orbivisor_types::disk_key::DiskSecret>, String> {
    orbivisor_reconciler::resolve::volume_secret(node_keys(ctx), volume).map_err(|e| e.to_string())
}

/// 암호화 원본 `enc`의 복사본·복제 VM의 새 DEK(계획 103-3): 원본 공급자(없어졌으면 기본 공급자)의 지금 KEK로 감싼다.
async fn fresh_encryption(
    ctx: &Ctx,
    enc: &orbivisor_types::key_provider::VolumeEncryption,
    id: Uuid,
    purpose: orbivisor_types::disk_key::Purpose,
) -> Result<orbivisor_types::key_provider::VolumeEncryption, String> {
    let api = ctx.config.api.as_ref().ok_or("this node runs no API")?;
    let p = crate::encryption::provider(api, &enc.provider)
        .or_else(|_| crate::encryption::provider(api, ""))
        .map_err(|e| e.message)?;
    crate::encryption::fresh(api, &p, id, purpose)
        .await
        .map_err(|e| e.message)
}

/// 백업 기록의 감싼 DEK 사본(계획 103-3 — 붙는 자료는 `shared_from`)의 LUKS 문구
async fn sealed_key(
    ctx: &Ctx,
    enc: &orbivisor_types::key_provider::VolumeEncryption,
) -> Result<orbivisor_types::disk_key::DiskSecret, String> {
    let api = ctx.config.api.as_ref().ok_or("this node runs no API")?;
    let id = enc.shared_from.unwrap_or_default();
    let dek = crate::encryption::unwrap(api, enc, id, orbivisor_types::disk_key::Purpose::Disk)
        .await
        .map_err(|e| e.message)?;
    Ok(orbivisor_types::disk_key::DiskSecret::from(&dek))
}

/// 되살린 암호화 VM(계획 103-3)의 vTPM DEK: 백업의 TPM 상태가 원래 VM(`from`)의 DEK로 암호화돼 있으므로 같은 DEK를 새 VM
/// id로 다시 감싼다.
async fn restored_tpm_key(ctx: &Ctx, vm: &mut Vm, from: Uuid) -> Result<(), String> {
    let Some(enc) = vm.spec.encryption.take() else {
        return Ok(());
    };
    let api = ctx.config.api.as_ref().ok_or("this node runs no API")?;
    let tpm = orbivisor_types::disk_key::Purpose::Tpm;
    vm.spec.encryption = Some(
        crate::encryption::moved(api, &enc, from, vm.id, tpm)
            .await
            .map_err(|e| e.message)?,
    );
    Ok(())
}

async fn create_volume(ctx: &Ctx, id: Uuid) -> Result<(), String> {
    let (volume, pool) = volume_and_pool(ctx, id)?;
    let (size, format) = (volume.spec.size_bytes, volume.spec.format);
    let made = match volume_secret(ctx, &volume)? {
        Some(key) => {
            ctx.storage
                .create_encrypted_volume(&pool, id, size, format, &key)
                .await
        }
        None => ctx.storage.create_volume(&pool, id, size, format).await,
    };
    match made {
        // 볼륨 id는 유일하므로 이미 있는 파일은 이 Task의 이전 시도가 만든 것이다.
        Ok(_) | Err(DriverError::VolumeExists(_)) => {}
        // 풀에 공간이 없으면 그 풀로 안내한다(계획 79 장애 주입 — 가져오기만 코드를 달았다).
        Err(e) => {
            return Err(failure::if_no_space(e.to_string(), || {
                TaskFailure::new(code::POOL_OUT_OF_SPACE)
                    .param("pool", &pool.name)
                    .param("node", failure::node_name(&ctx.cluster, ctx.config.node))
            }));
        }
    }
    mark_ready(ctx, &volume, &pool).await;
    Ok(())
}

/// 가져오기 Task의 진행 단계(계획 77-8): 원본 확인 → 변환 → 마무리(크기를 읽어 ready). 바로 쓴 조각 업로드는 변환이 없다.
pub(crate) const IMPORT_CHECKING: &str = "checking";
pub(crate) const IMPORT_CONVERTING: &str = "converting";
pub(crate) const IMPORT_FINISHING: &str = "finishing";
/// 변환 진행을 Task에 쓰는 간격
const CONVERT_PROGRESS_EVERY: Duration = Duration::from_secs(2);

async fn import_volume(
    ctx: &Ctx,
    task: Uuid,
    id: Uuid,
    source: &Path,
    source_format: SourceFormat,
) -> Result<(), String> {
    let (volume, pool) = volume_and_pool(ctx, id)?;
    let total = tokio::fs::metadata(source).await.map_or(0, |m| m.len());
    let stage = |name: &'static str, done: u64| {
        migrate::write_progress(
            ctx,
            task,
            name,
            orbivisor_driver::migration::MirrorProgress {
                done_bytes: done,
                total_bytes: total,
            },
        )
    };
    // 조각 업로드가 풀에 바로 쓴 raw·qcow2(계획 77-8, 2차 고도화 3일차): 원본이 곧 볼륨 파일이다 — 확인만 하고 변환하지
    // 않는다.
    let in_place = crate::uploads::as_is(source_format, volume.spec.format)
        && orbivisor_driver::check_pool_root(&pool, &ctx.config.mount_root).is_ok()
        && source
            == orbivisor_driver::DirStorage::volume_path(
                &pool,
                &ctx.config.mount_root,
                id,
                volume.spec.format,
            );
    stage(IMPORT_CHECKING, 0).await;
    if !volume.spec.content.is_disk() {
        check_iso_source(source).await?;
    }
    ctx.storage
        .check_import_source(source, source_format)
        .await
        .map_err(|e| match e {
            // 기술자만 있는 VMDK, 다른 파일을 가리키는 이미지(-flat·extent), 기반 파일·외부 데이터 파일이 있는 qcow2
            // (계획 77-2). 경로 검사(`path …`)는 이미지 탓이 아니다.
            DriverError::InvalidSpec(ref m) if !m.starts_with("path ") => {
                coded(TaskFailure::new(code::IMAGE_UNSUPPORTED), e.to_string())
            }
            e => e.to_string(),
        })?;
    if in_place {
        // 변환이 대신 보던 것(qcow2 손상)을 본다.
        ctx.storage
            .check_in_place(source, volume.spec.format)
            .await
            .map_err(|e| match e {
                DriverError::InvalidSpec(_) => {
                    coded(TaskFailure::new(code::IMAGE_UNSUPPORTED), e.to_string())
                }
                e => e.to_string(),
            })?;
    } else {
        stage(IMPORT_CONVERTING, 0).await;
        // `qemu-img convert -p`의 퍼센트(× 100)를 받아 `CONVERT_PROGRESS_EVERY`마다 바뀌었으면 쓴다.
        let percent = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let report: orbivisor_driver::ConvertProgress = {
            let percent = percent.clone();
            Arc::new(move |p: f64| {
                percent.store((p * 100.0) as u64, std::sync::atomic::Ordering::Relaxed);
            })
        };
        let work = orbivisor_driver::with_convert_progress(
            report,
            ctx.storage
                .import_volume(&pool, id, source, source_format, volume.spec.format),
        );
        tokio::pin!(work);
        let mut tick = tokio::time::interval(CONVERT_PROGRESS_EVERY);
        tick.tick().await;
        let mut written = 0;
        let imported = loop {
            tokio::select! {
                r = &mut work => break r,
                _ = tick.tick() => {
                    let now = percent.load(std::sync::atomic::Ordering::Relaxed);
                    if now != written {
                        written = now;
                        stage(IMPORT_CONVERTING, total.saturating_mul(now.min(10_000)) / 10_000).await;
                    }
                }
            }
        };
        // 풀에 쓰다 공간이 바닥나면 그 풀로 안내한다(리뷰 I2 — 원문만으로는 어느 디스크인지 모른다).
        imported.map_err(|e| {
            failure::if_no_space(e.to_string(), || {
                TaskFailure::new(code::POOL_OUT_OF_SPACE)
                    .param("pool", &pool.name)
                    .param("node", failure::node_name(&ctx.cluster, ctx.config.node))
            })
        })?;
        let _ = tokio::fs::remove_file(source).await;
    }
    stage(IMPORT_FINISHING, total).await;
    mark_ready(ctx, &volume, &pool).await;
    Ok(())
}

/// ISO 볼륨의 원본이 설치 매체(ISO 9660·UDF)인지 앞부분으로 본다.
async fn check_iso_source(source: &Path) -> Result<(), String> {
    use tokio::io::AsyncReadExt;

    let mut header = Vec::with_capacity(ISO_HEADER_LEN);
    tokio::fs::File::open(source)
        .await
        .map_err(|e| e.to_string())?
        .take(ISO_HEADER_LEN as u64)
        .read_to_end(&mut header)
        .await
        .map_err(|e| e.to_string())?;
    if !is_iso_image(&header) {
        return Err(coded(
            TaskFailure::new(code::IMAGE_UNSUPPORTED),
            "not an ISO 9660 or UDF image",
        ));
    }
    Ok(())
}

async fn delete_volume(ctx: &Ctx, task: Uuid, id: Uuid) -> Result<(), String> {
    check_deletable(ctx, id)?;
    backup_api::rbd::close_readers(ctx, &[id], "the volume is being deleted").await;
    ft_protect::until_free(ctx, id).await?;
    volume_reclaim::until_done(ctx, id).await?;
    // 풀의 `wipe_on_delete`(계획 127-5)대로 남은 데이터를 지운다. 지우는 동안 API는 이 볼륨을 붙이거나 찍거나 복사·옮기지
    // 않지만(끝나지 않은 지우기 Task가 막는다) 오래 걸리므로 저장소에서 지우기 바로 전에 다시 본다.
    wipe_volume_for_delete(ctx, task, id)
        .await
        .map_err(|e| e.to_string())?;
    check_deletable(ctx, id)?;
    remove_volume(ctx, id).await.map_err(|e| e.to_string())
}

/// 지우기 Task가 볼륨을 지워도 되는지 다시 본다(API의 확인 뒤 다른 노드의 요청이 그새 바꿨을 수 있다).
fn check_deletable(ctx: &Ctx, id: Uuid) -> Result<(), String> {
    // 연결 복제의 기반과 템플릿 디스크는 지우지 않는다(계획 58). API가 확인한 뒤 다른 노드의 복제 Task가 그새 기록을
    // 만들었거나 다른 노드의 요청이 템플릿으로 바꿨을 수 있다.
    if let Some(volume) = ctx
        .cluster
        .get::<VolumeSpec>(id)
        .map_err(|e| e.to_string())?
    {
        let (_, volumes) = ctx
            .cluster
            .list::<VolumeSpec>()
            .map_err(|e| e.to_string())?;
        let clones: Vec<&str> = volumes
            .iter()
            .filter(|v| v.spec.base == Some(id))
            .map(|v| v.name.as_str())
            .collect();
        if !clones.is_empty() {
            return Err(crate::volumes::has_clones_message(&volume.name, &clones));
        }
        // 다른 노드의 요청이 그새 찍은 볼륨 스냅샷(계획 88)이 있으면 지우지 않는다(스냅샷이 디스크와 함께 사라진다).
        let (_, snapshots) = ctx
            .cluster
            .list::<orbivisor_types::storage::VolumeSnapshotSpec>()
            .map_err(|e| e.to_string())?;
        if snapshots.iter().any(|s| s.spec.volume == id) {
            return Err(format!("volume {:?} has volume snapshots", volume.name));
        }
        // 복제의 볼륨에는 복구 지점이 있다(계획 196).
        crate::dr::replica::check_volume(&ctx.cluster, &volume).map_err(|e| e.message)?;
        // 그새 템플릿이 된 VM의 디스크도 지우지 않는다(다음 배포의 기반이다).
        let (_, vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
        if let Some(template) = crate::volumes::template_of(&vms, &volume.name) {
            return Err(format!(
                "volume {:?} is a disk of template {:?}",
                volume.name, template.name
            ));
        }
    }
    // ISO는 여러 VM이 함께 쓰므로 API가 확인한 뒤 다른 노드의 요청이 CD에 넣었거나 그 VM의 스냅샷을 찍었을 수 있다.
    // 지우기 전에 다시 본다.
    if let Some(volume) = ctx
        .cluster
        .get::<VolumeSpec>(id)
        .map_err(|e| e.to_string())?
        .filter(|v| !v.spec.content.is_disk())
    {
        let (_, vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
        let users: Vec<&Vm> = vms
            .iter()
            .filter(|vm| vm_uses_volume(vm, &volume.name))
            .collect();
        if !users.is_empty() {
            return Err(crate::volumes::in_cdrom_message(&volume.name, &users));
        }
        let (_, snapshots) = ctx
            .cluster
            .list::<SnapshotSpec>()
            .map_err(|e| e.to_string())?;
        if let Some(s) = snapshots
            .iter()
            .find(|s| crate::volumes::spec_refers_to(&s.spec.vm_spec, &volume.name))
        {
            return Err(crate::volumes::in_snapshot_message(
                &volume.name,
                &s.spec.name,
                s.spec.vm,
            ));
        }
    }
    Ok(())
}

/// 볼륨 크기를 늘린다(설계 §5). 실행 중인 VM이 쓰면 그 QEMU로(`block_resize`, 게스트가 바로
/// 본다. 블록 볼륨(LVM-thin, ZFS, RBD, 공유 LVM)은 스토리지로 먼저 늘린다), 아니면 스토리지로 늘린 뒤 실제 크기를
/// 스펙에 기록한다. API가 확인한 뒤 VM이 켜지거나 꺼졌을 수 있고 앞의 Task가 크기를 바꿨을 수 있어 여기서
/// 다시 본다.
///
/// 폴더 할당량(계획 62 리뷰 1): 저장소를 건드리기 전에 요청한 크기를 스펙에 먼저 써서 Raft의 할당량 검사로 몫을
/// 잡는다(두 노드가 동시에 늘려도 하나만 잡는다). 늘린 뒤의 실제 크기(LVM extent·ZFS 단위 올림)는 상태
/// `disk_bytes`에 적은 뒤 스펙에 기록해 할당량에 막히지 않는다(사용량을 적게 세지 않는다). 늘리지 못하면 디스크의
/// 실제 크기로 되돌린다.
async fn resize_volume(ctx: &Ctx, id: Uuid, size_bytes: u64) -> Result<(), String> {
    let (volume, pool) = volume_and_pool(ctx, id)?;
    if volume.status.phase != VolumePhase::Ready {
        return Err("volume is not ready".into());
    }
    if size_bytes <= volume.spec.size_bytes {
        return Err(format!(
            "size_bytes must be larger than the current size ({} bytes)",
            volume.spec.size_bytes
        ));
    }
    let (_, vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
    if let Some(vm) = vms.iter().find(|vm| {
        vm_uses_volume(vm, &volume.name) && !vm.spec.disks.iter().any(|d| d.volume == volume.name)
    }) {
        return Err(format!(
            "volume {:?} is still being released by VM {:?}; run `vm hotplug` or restart the VM",
            volume.name, vm.name
        ));
    }
    let user = vms.iter().find_map(|vm| {
        let disk = vm.spec.disks.iter().position(|d| d.volume == volume.name)?;
        Some((vm, disk))
    });
    // 꺼진 VM의 경로(저장소로 늘린다)는 원하는 상태도 꺼짐일 때만 탄다. 켜는 중에 늘리면 그동안
    // 시작한 QEMU가 늘리는 중인 볼륨을 열 수 있다.
    if let Some((vm, _)) = user
        && vm.status.phase != VmPhase::Running
        && !is_stopped(vm)
    {
        return Err(coded(
            TaskFailure::new(code::TARGET_BUSY).param("name", &vm.name),
            format!(
                "VM {:?} is starting or stopping; try again when it has settled",
                vm.name
            ),
        ));
    }
    // 앞 Task가 지우지 못한 허가(기록 실패·노드 죽음)가 남아 있으면 먼저 지운다(리뷰 2 N8): 남은 허가는 그 크기까지의
    // 기록을 할당량 없이 통과시킨다.
    clear_disk_bytes(ctx, id).await?;
    // 할당량을 미리 본 뒤(경로가 든 메시지) 스펙에 써서 Raft가 몫을 잡는다. 거절되면 디스크는 그대로다.
    crate::quota::precheck(
        &ctx.cluster,
        crate::quota::Change::Volume {
            name: &volume.name,
            size: size_bytes,
        },
    )
    .map_err(|e| e.message)?;
    set_volume_size(ctx, id, size_bytes).await?;
    if let Err(e) = grow_storage(ctx, &volume, &pool, user, size_bytes).await {
        // 늘리지 못했다: 잡아 둔 크기를 디스크의 실제 크기로 되돌린다(읽지 못하면 크게 센 채로 둔다).
        if let Ok(info) = ctx.storage.volume_info(&pool, id, volume.spec.format).await
            && let Err(undo) = record_grown_size(ctx, id, info.virtual_bytes).await
        {
            tracing::warn!(volume = %volume.name, error = %undo, "cannot record the volume size after a failed resize");
        }
        return Err(e);
    }
    let info = ctx
        .storage
        .volume_info(&pool, id, volume.spec.format)
        .await
        .map_err(|e| format!("cannot read the new size: {e}"))?;
    record_grown_size(ctx, id, info.virtual_bytes).await
}

/// 저장소(실행 중이면 QEMU도)로 볼륨을 늘린다.
async fn grow_storage(
    ctx: &Ctx,
    volume: &Volume,
    pool: &StoragePool,
    user: Option<(&Vm, usize)>,
    size_bytes: u64,
) -> Result<(), String> {
    let id = volume.id;
    match user {
        // 실행 중에는 디스크를 바꿀 수 없으므로 스펙의 순서가 QEMU의 디스크 번호다. 블록 볼륨은
        // QEMU가 늘릴 수 없으므로 저장소로 먼저 늘린 뒤 QEMU에 볼륨의 실제 크기(LVM은 extent,
        // ZFS는 1 MiB 단위로 올린다)를 알린다. 그래야 게스트가 보는 크기가 기록하는 크기와 같다.
        Some((vm, disk)) if vm.status.phase == VmPhase::Running => {
            let mut size_bytes = size_bytes;
            // 컨테이너의 루트는 QEMU가 없어 파일이어도 저장소가 늘린다(노드는 그 위의 파일 시스템만 늘린다).
            if orbivisor_types::storage::pool_is_block(&pool.spec.backend)
                || vm.spec.shares_kernel()
            {
                ctx.storage
                    .resize_volume(pool, id, volume.spec.format, size_bytes)
                    .await
                    .map_err(|e| e.to_string())?;
                size_bytes = ctx
                    .storage
                    .volume_info(pool, id, volume.spec.format)
                    .await
                    .map_err(|e| format!("cannot read the new size: {e}"))?
                    .virtual_bytes;
            }
            ctx.hv
                .block_resize(vm.id, disk, size_bytes)
                .await
                .map_err(|e| e.to_string())
        }
        _ => ctx
            .storage
            .resize_volume(pool, id, volume.spec.format, size_bytes)
            .await
            .map_err(|e| e.to_string()),
    }
}

/// 늘린 디스크의 실제 크기를 기록한다. 상태 `disk_bytes`를 먼저 적어 스펙 기록이 폴더 할당량에 막히지 않게 하고
/// (Raft 쪽 `quota_check`) 기록한 뒤 지운다. 기록하지 못하면 오류다(Task가 실패로 알린다).
async fn record_grown_size(ctx: &Ctx, id: Uuid, size_bytes: u64) -> Result<(), String> {
    let volume = ctx
        .cluster
        .get::<VolumeSpec>(id)
        .map_err(|e| e.to_string())?
        .ok_or("volume was deleted")?;
    if volume.status.disk_bytes != Some(size_bytes) {
        let status = VolumeStatus {
            disk_bytes: Some(size_bytes),
            ..volume.status.clone()
        };
        ctx.cluster
            .update_status::<VolumeSpec>(id, &status)
            .await
            .map_err(|e| e.to_string())?;
    }
    set_volume_size(ctx, id, size_bytes).await.map_err(|e| {
        format!("the disk now has {size_bytes} bytes but the size was not recorded: {e}")
    })?;
    // 허가는 한 번만 쓴다: 남겨 두면 스냅샷 되돌리기로 작아진 뒤 그 크기까지 다시 늘리는 것이 할당량을 건너뛴다.
    // 지우지 못하면 다음 늘리기·되돌리기가 지운다.
    if let Err(e) = clear_disk_bytes(ctx, id).await {
        tracing::warn!(volume = %id, error = %e, "cannot clear the recorded disk size");
    }
    Ok(())
}

/// 볼륨 상태의 `disk_bytes`(늘리기 허가)를 지운다. 쓰기가 실패하면 세 번까지 다시 한다. 볼륨이 없으면 할 일이 없다.
async fn clear_disk_bytes(ctx: &Ctx, id: Uuid) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..3 {
        let Some(volume) = ctx
            .cluster
            .get::<VolumeSpec>(id)
            .map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        if volume.status.disk_bytes.is_none() {
            return Ok(());
        }
        let status = VolumeStatus {
            disk_bytes: None,
            ..volume.status.clone()
        };
        match ctx.cluster.update_status::<VolumeSpec>(id, &status).await {
            Ok(_) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
    }
    Err(format!("cannot clear the recorded disk size: {last}"))
}

/// 볼륨을 지우지 못한 이유
#[derive(Debug, thiserror::Error)]
enum RemoveError {
    #[error(transparent)]
    Storage(DriverError),
    #[error("{0}")]
    Other(String),
}

impl From<String> for RemoveError {
    fn from(e: String) -> Self {
        RemoveError::Other(e)
    }
}

/// VM이 쓰지 않는 볼륨의 파일(있으면)과 리소스를 지운다. 실패한 생성·가져오기를 정리할 때도
/// 쓴다. 준비되지 않은 볼륨은 API가 붙이지 못하게 하지만, 확인과 생성 사이에 붙었을 수도 있어
/// 여기서 다시 본다.
async fn remove_volume(ctx: &Ctx, id: Uuid) -> Result<(), RemoveError> {
    let Some(volume) = ctx
        .cluster
        .get::<VolumeSpec>(id)
        .map_err(|e| e.to_string())?
    else {
        return Ok(());
    };
    check_unused(ctx, &volume)?;
    if let Some(pool) = ctx
        .cluster
        .get_by_name::<StoragePoolSpec>(&volume.spec.pool)
        .map_err(|e| e.to_string())?
    {
        match ctx
            .storage
            .delete_volume(&pool, id, volume.spec.format)
            .await
        {
            Ok(()) | Err(DriverError::VolumeNotFound(_)) => {}
            Err(e) => return Err(RemoveError::Storage(e)),
        }
    }
    match ctx.cluster.delete::<VolumeSpec>(id, None).await {
        Ok(_) | Err(ClusterError::Rejected(_)) => Ok(()),
        Err(e) => Err(e.to_string().into()),
    }
}

/// 볼륨을 쓰는 VM이 있으면 실패한다.
fn check_unused(ctx: &Ctx, volume: &Volume) -> Result<(), RemoveError> {
    let (_, vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
    if let Some(vm) = vms.iter().find(|vm| vm_uses_volume(vm, &volume.name)) {
        return Err(coded(
            TaskFailure::new(code::VOLUME_IN_USE)
                .param("volume", &volume.name)
                .param("vm", &vm.name),
            format!("volume is attached to VM {:?}", vm.name),
        )
        .into());
    }
    Ok(())
}

/// 지우기 Task가 남은 데이터를 지우는 진행 단계(계획 127-5)
pub(crate) const DELETE_WIPING: &str = "wiping";
/// 지우기 진행을 Task에 쓰는 간격
const WIPE_PROGRESS_EVERY: Duration = Duration::from_secs(2);

/// [`remove_volume`]과 같되 저장소에서 지우기 전에 풀의 `wipe_on_delete`대로 남은 데이터를 지운다(계획 127-5 — 암호화
/// 볼륨은 늘 LUKS 머리를 덮는다). 진행은 Task `task`에 쓴다. 지우지 못하면 볼륨을 그대로 두고 실패한다(다시 지울 수 있다).
async fn remove_volume_wiping(ctx: &Ctx, id: Uuid, task: Uuid) -> Result<(), RemoveError> {
    wipe_volume_for_delete(ctx, task, id).await?;
    remove_volume(ctx, id).await
}

/// 지울 볼륨 `id`의 남은 데이터를 그 풀의 `wipe_on_delete`대로 지운다. 쓰는 VM이 있으면 지우지 않고 실패한다.
async fn wipe_volume_for_delete(ctx: &Ctx, task: Uuid, id: Uuid) -> Result<(), RemoveError> {
    let Some(volume) = ctx
        .cluster
        .get::<VolumeSpec>(id)
        .map_err(|e| e.to_string())?
    else {
        return Ok(());
    };
    check_unused(ctx, &volume)?;
    match ctx
        .cluster
        .get_by_name::<StoragePoolSpec>(&volume.spec.pool)
        .map_err(|e| e.to_string())?
    {
        Some(pool) => wipe_before_delete(ctx, task, &volume, &pool).await,
        None => Ok(()),
    }
}

/// 지운 (바이트, 전체 바이트)
type WipeCount = Arc<(std::sync::atomic::AtomicU64, std::sync::atomic::AtomicU64)>;

/// 지운 양을 세는 지우기 요청
fn counted_wipe(
    mode: orbivisor_types::storage::WipeMode,
    encrypted: bool,
) -> (orbivisor_driver::Wipe, WipeCount) {
    use std::sync::atomic::Ordering::Relaxed;
    let done = WipeCount::default();
    let progress: orbivisor_driver::WipeProgress = {
        let done = done.clone();
        Arc::new(move |d, t| {
            done.0.store(d, Relaxed);
            done.1.store(t, Relaxed);
        })
    };
    let wipe = orbivisor_driver::Wipe {
        mode,
        encrypted,
        progress,
    };
    (wipe, done)
}

/// 지우기 진행([`DELETE_WIPING`])을 Task에 쓴다.
async fn wipe_stage(ctx: &Ctx, task: Uuid, done_bytes: u64, total_bytes: u64) {
    migrate::write_progress(
        ctx,
        task,
        DELETE_WIPING,
        orbivisor_driver::migration::MirrorProgress {
            done_bytes,
            total_bytes,
        },
    )
    .await;
}

/// 지우는 일 `work`가 끝날 때까지 `done`이 바뀌면 [`WIPE_PROGRESS_EVERY`]마다 진행을 쓴다.
async fn report_wipe<T>(
    ctx: &Ctx,
    task: Uuid,
    done: &WipeCount,
    work: impl Future<Output = T>,
) -> T {
    use std::sync::atomic::Ordering::Relaxed;
    tokio::pin!(work);
    let mut tick = tokio::time::interval(WIPE_PROGRESS_EVERY);
    tick.tick().await;
    let mut written = 0;
    loop {
        tokio::select! {
            r = &mut work => return r,
            _ = tick.tick() => {
                let now = done.0.load(Relaxed);
                if now != written {
                    written = now;
                    wipe_stage(ctx, task, now, done.1.load(Relaxed)).await;
                }
            }
        }
    }
}

/// 풀의 `wipe_on_delete`대로 볼륨의 남은 데이터를 지운다(계획 127-5). 평문이고 `none`이면 할 일이 없다. 진행을 Task에
/// [`DELETE_WIPING`]으로 쓰고, 지웠으면 감사 `volume.wiped`(방법·바이트·걸린 시간·풀)를 남긴다. 저장소에 볼륨이 이미
/// 없으면(앞 시도가 지웠다) 할 일이 없다.
async fn wipe_before_delete(
    ctx: &Ctx,
    task: Uuid,
    volume: &Volume,
    pool: &StoragePool,
) -> Result<(), RemoveError> {
    let mode = pool.spec.wipe_on_delete;
    let encrypted = volume.spec.encryption.is_some();
    let (wipe, done) = counted_wipe(mode, encrypted);
    if !wipe.needed() {
        return Ok(());
    }
    let started = std::time::Instant::now();
    wipe_stage(ctx, task, 0, volume.spec.size_bytes).await;
    let work = ctx
        .storage
        .wipe_volume(pool, volume.id, volume.spec.format, &wipe);
    let bytes = match report_wipe(ctx, task, &done, work).await {
        Ok(bytes) => bytes,
        Err(DriverError::VolumeNotFound(_)) => return Ok(()),
        Err(e) => {
            tracing::warn!(volume = %volume.name, pool = %pool.name, mode = mode.as_str(), error = %e, "cannot wipe volume");
            let detail = format!("mode={} pool={} error={e}", mode.as_str(), pool.name);
            audit_wipe(ctx, task, volume, "volume.wipe-failed", detail);
            return Err(RemoveError::Storage(e));
        }
    };
    wipe_stage(ctx, task, bytes, bytes).await;
    let ms = started.elapsed().as_millis();
    tracing::info!(volume = %volume.name, pool = %pool.name, mode = mode.as_str(), bytes, ms = %ms, encrypted, "wiped volume before deleting it");
    let mut detail = format!(
        "mode={} bytes={bytes} duration_ms={ms} pool={}",
        mode.as_str(),
        pool.name
    );
    if encrypted {
        detail.push_str(" crypto_erase=true");
    }
    audit_wipe(ctx, task, volume, "volume.wiped", detail);
    Ok(())
}

/// 지우기의 시스템 감사(`volume.wiped`·`volume.wipe-failed`)를 남긴다.
fn audit_wipe(ctx: &Ctx, task: Uuid, volume: &Volume, action: &str, detail: String) {
    if let Some(api) = &ctx.config.api {
        let mut entry = crate::audit::system_entry(
            action,
            orbivisor_types::audit::AuditTarget {
                kind: "volumes".into(),
                key: volume.name.clone(),
            },
            detail,
        );
        entry.task = Some(task);
        api.audit.record(entry);
    }
}

/// 볼륨이 끝나지 않은 VMware 이전 항목의 대상 볼륨인가(레이블 `orbivisor.io/vmware-vm`의 항목이 있고 끝나지 않았고 그
/// 디스크 표에 이 볼륨이 있다). 읽지 못하면 지우지 않게 참이다.
fn vmware_target_alive(ctx: &Ctx, volume: &Volume) -> bool {
    let Some(item) = volume
        .labels
        .get(orbivisor_types::vmware::VMWARE_VM_LABEL)
        .and_then(|v| v.parse::<Uuid>().ok())
    else {
        return false;
    };
    match ctx
        .cluster
        .get::<orbivisor_types::vmware::VmwareVmSpec>(item)
    {
        Ok(Some(item)) => {
            !item.status.state.is_final()
                && item
                    .status
                    .disks
                    .iter()
                    .any(|d| d.volume == Some(volume.id))
        }
        Ok(None) => false,
        Err(_) => true,
    }
}

/// 이전 opld가 남긴 고아를 지운다: 이 노드가 만들던, 실행할 Task가 없는 Pending 볼륨(볼륨을 만든
/// 뒤 Task를 만들기 전에, 또는 업로드 도중 opld가 죽었다)과 Pending 스냅샷, 가져오기 Task가 없는
/// 올린 파일, VM 가져오기의 남은 파일([`crate::vm_imports::sweep`]).
/// `tasks`는 `revision`에서 읽은 Task 목록이다. 다른 노드가 만드는 볼륨은 그 노드가 정리한다.
/// 풀이 아직 마운트되지 않아(opld가 막 시작했다) 지우지 못한 볼륨을 돌려준다.
async fn sweep_orphans(ctx: &Ctx, revision: u64, tasks: &[Task]) -> Vec<Uuid> {
    let mut unmounted = Vec::new();
    let unfinished: Vec<&Task> = tasks
        .iter()
        .filter(|t| !t.status.state.is_finished())
        .collect();
    match ctx.cluster.list::<VolumeSpec>() {
        Ok((_, volumes)) => {
            for volume in volumes {
                // Task 목록보다 나중에 만든 볼륨은 그 목록으로 판단할 수 없다(다른 노드의 API가
                // 방금 만들었을 수 있다).
                if volume.revision > revision
                    || volume.status.node.is_some_and(|n| n != ctx.config.node)
                {
                    continue;
                }
                let has_task = unfinished.iter().any(|t| t.spec.target == volume.id);
                // VMware 이전의 대상 볼륨은 전환까지 Pending이다 — 그 항목이 살아 있으면 둔다(계획 72 §9.1).
                if volume.status.phase == VolumePhase::Pending
                    && !has_task
                    && !vmware_target_alive(ctx, &volume)
                {
                    tracing::warn!(volume = %volume.name, "removing a volume left unfinished");
                    match remove_volume(ctx, volume.id).await {
                        Ok(()) => {}
                        Err(
                            e @ RemoveError::Storage(
                                DriverError::PoolNotMounted(_) | DriverError::PoolNotResponding(_),
                            ),
                        ) => {
                            tracing::info!(volume = %volume.name, error = %e, "will remove the volume when its pool is mounted");
                            unmounted.push(volume.id);
                        }
                        Err(e) => {
                            tracing::warn!(volume = %volume.name, error = %e, "cannot remove volume")
                        }
                    }
                }
            }
        }
        Err(e) => tracing::warn!(error = %e, "cannot list volumes"),
    }
    match ctx.cluster.list::<SnapshotSpec>() {
        Ok((_, snapshots)) => {
            for s in snapshots {
                if s.revision > revision || s.status.phase != SnapshotPhase::Pending {
                    continue;
                }
                // 복제 Task의 임시 스냅샷(계획 157)은 그 Task가 스스로 치운다.
                let creates = |t: &&Task| {
                    matches!(t.spec.op, TaskOp::SnapshotCreate { snapshot } if snapshot == s.id)
                        || clone_snapshot::left_snapshot(t) == Some(s.id)
                };
                if unfinished.iter().any(creates) {
                    continue;
                }
                // 만들던 노드: 끝난 Task가 있으면 그 노드, 없으면(Task를 만들기 전에 API가 죽었다)
                // API가 Task를 배정했을 노드(`vm_placement`, 공유 풀이면 노드마다 같은 답이 나오게
                // 이 노드를 앞세우지 않는다). 그것도 없으면 디스크가 없는 VM이라 태그가 없으니 어느
                // 노드가 지워도 된다.
                let vm = ctx.cluster.get::<VmSpec>(s.spec.vm).ok().flatten();
                let owner = tasks
                    .iter()
                    .filter(creates)
                    .map(|t| t.spec.node)
                    .next_back()
                    .or_else(|| vm.and_then(|vm| vm_placement(&ctx.cluster, None, &vm)));
                if owner.is_some_and(|n| n != ctx.config.node) {
                    continue;
                }
                tracing::warn!(snapshot = %s.id, vm = %s.spec.vm, "removing a snapshot left unfinished");
                if let Err(e) = snapshot::discard(ctx, &s).await {
                    tracing::warn!(snapshot = %s.id, error = %e, "cannot remove snapshot");
                }
            }
        }
        Err(e) => tracing::warn!(error = %e, "cannot list snapshots"),
    }
    let Some(dir) = &ctx.config.upload_dir else {
        return unmounted;
    };
    crate::vm_imports::sweep(&ctx.cluster, ctx.config.node, dir, revision, tasks).await;
    // 버려진 조각 업로드(계획 77-8 — 하위 디렉터리 `sessions`)
    if let Some(pools) = crate::uploads::pool_roots(&ctx.cluster, &ctx.config.mount_root) {
        crate::uploads::sweep(
            dir,
            ctx.config.node,
            &pools,
            &|_| false,
            orbivisor_types::task::now_ms(),
        )
        .await;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return unmounted;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // 하위 디렉터리(`imports`)는 가져오기의 정리가 맡는다.
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let wanted = unfinished.iter().any(|t| match &t.spec.op {
            // 이름 바꾸기(계획 74) 앞에 쌓인 Task는 옛 경로(`/var/lib/opl/uploads/…`)를 들고 있다 — 같은 파일이다.
            TaskOp::VolumeImport { source, .. } => orbivisor_types::layout::same_path(
                &source.to_string_lossy(),
                &path.to_string_lossy(),
            ),
            TaskOp::VolumeDownload { .. } | TaskOp::ContainerCreate { .. } => {
                download::path(dir, t.spec.target) == path
            }
            _ => false,
        });
        if !wanted {
            tracing::warn!(path = %path.display(), "removing an upload without a task");
            let _ = std::fs::remove_file(&path);
        }
    }
    unmounted
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use orbivisor_types::node::{FEATURES, Node, NodeSpec, NodeStatus};

    /// 켜기 실패의 원인은 reconciler가 남긴 머리로만 고른다(계획 77-2 리뷰 I1, 문구는 reconciler 시험과 같은 것).
    #[test]
    fn start_failures_by_their_head() {
        let f = start_failure;
        assert_eq!(
            f(
                "failed to start: QEMU failed to start: qemu-system-x86_64: -drive file=/x: Could not open"
            ),
            Some(code::QEMU_START_FAILED)
        );
        assert_eq!(
            f("failed to start: firewall: this node has no firewall (nftables)"),
            Some(code::VM_NO_FIREWALL)
        );
        assert_eq!(
            f("failed to start: firewall: nft: boom; gave up after 3 failures"),
            Some(code::VM_FIREWALL_FAILED)
        );
        for raw in [
            "failed to start: the VM's node has no CPU catalog; only the host and max CPU models can run there",
            "failed to start: the VM's node has 100 free 2M hugepages on host NUMA node 0; the VM needs 128 on one",
            "failed to start: disk \"root\" has no complete replica on node \"node-b\"",
            "failed to start: QEMU failed to start: swtpm_setup: boom",
            "failed to start: QEMU failed to start: cannot pin vCPU 3 to CPU 7: EINVAL",
            "failed to start: timed out waiting for QEMU to start; gave up after 3 failures",
            "VM crashed; gave up after 3 failures",
        ] {
            assert_eq!(f(raw), None, "{raw}");
        }
    }

    fn power_vm(power: &str, phase: &str, last_error: Option<&str>) -> Vm {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::now_v7(),
            "name": "web",
            "revision": 1,
            "spec": {
                "cpu": { "cores": 1 },
                "memory_mib": 256,
                "machine": "virt",
                "power": power,
            },
            "status": { "phase": phase, "last_error": last_error },
        }))
        .unwrap()
    }

    /// reconciler가 포기하며 spec.power(stopped)를 쓴 뒤 오류를 쓰기 전에 읽어도 시작 Task는 그 오류로 끝난다
    /// (계획 79-2 — GitHub에서 "VM was stopped"로 간헐 실패). 오류가 끝내 오지 않으면 켜는 중에 사용자가 껐다.
    #[test]
    fn a_stopped_vm_without_an_error_waits_for_the_error() {
        let t0 = tokio::time::Instant::now();
        let mut quiet = None;
        let gap = power_vm("stopped", "stopped", None);
        assert_eq!(started_at(&gap, &mut quiet, t0), None);
        let given_up = power_vm(
            "stopped",
            "failed",
            Some("failed to start: QEMU failed to start: no firmware"),
        );
        let Some(Err(error)) = started_at(&given_up, &mut quiet, t0 + Duration::from_millis(50))
        else {
            panic!("the start should fail");
        };
        assert!(
            error.contains("failed to start: QEMU failed to start: no firmware"),
            "{error}"
        );

        // 사용자가 켜는 중에 껐다: 기다린 뒤 까닭 없이 끝난다.
        let mut quiet = None;
        assert_eq!(started_at(&gap, &mut quiet, t0), None);
        assert_eq!(
            started_at(&gap, &mut quiet, t0 + Duration::from_secs(1)),
            None
        );
        assert_eq!(
            started_at(&gap, &mut quiet, t0 + STOPPED_GRACE),
            Some(Err("VM was stopped".into()))
        );

        // 그 사이 다시 켜기를 원하면 처음부터 다시 센다.
        let mut quiet = None;
        assert_eq!(started_at(&gap, &mut quiet, t0), None);
        let running = power_vm("running", "starting", None);
        assert_eq!(
            started_at(&running, &mut quiet, t0 + Duration::from_secs(4)),
            None
        );
        assert_eq!(started_at(&gap, &mut quiet, t0 + STOPPED_GRACE), None);
    }

    /// 노드 하나짜리 클러스터
    pub(crate) async fn one_node_cluster(dir: &std::path::Path) -> Cluster {
        use orbivisor_cluster::ClusterConfig;
        use orbivisor_cluster::memnet::MemRouter;
        use orbivisor_cluster::types::{NodeId, OrbNode};

        let router = MemRouter::default();
        let id = NodeId(Uuid::now_v7());
        let cluster = Cluster::open(ClusterConfig::new(id, dir), router.network(id))
            .await
            .unwrap();
        router.register(id, &cluster);
        cluster
            .initialize(std::collections::BTreeMap::from([(
                id,
                OrbNode::single(id.to_string()),
            )]))
            .await
            .unwrap();
        cluster
            .raft()
            .unwrap()
            .wait(Some(Duration::from_secs(10)))
            .metrics(|m| m.state == openraft::ServerState::Leader, "leader")
            .await
            .unwrap();
        cluster
    }

    /// 계획 72: VMware 이전·내보내기 Task는 모든 노드가 그 기능을 알 때만 만든다(409 `cluster_upgrading`).
    #[tokio::test]
    async fn vmware_and_export_tasks_need_every_node() {
        let dir = tempfile::TempDir::new().unwrap();
        let cluster = one_node_cluster(dir.path()).await;
        let mut node: Node = Resource::new(
            "n1",
            serde_json::from_value(serde_json::json!({ "address": "10.0.0.1:8007" })).unwrap(),
        );
        node.status = NodeStatus {
            features: FEATURES
                .iter()
                .filter(|f| {
                    !matches!(
                        **f,
                        orbivisor_types::node::VMWARE_MIGRATE | orbivisor_types::node::VM_EXPORT
                    )
                })
                .map(|f| f.to_string())
                .collect(),
            ..NodeStatus::default()
        };
        cluster.create(&node).await.unwrap();
        let ops = [
            TaskOp::VmwareSync { full: false },
            TaskOp::VmwareCutover,
            TaskOp::VmwareRevert,
            TaskOp::VmwareCleanup {
                delete_target: true,
            },
            TaskOp::VmExport {
                export: Uuid::now_v7(),
            },
            TaskOp::VmExportDelete,
        ];
        for op in ops.clone() {
            let err = create_task(&cluster, op.clone(), Uuid::now_v7(), node.id)
                .await
                .unwrap_err();
            assert_eq!(err.code, "cluster_upgrading", "{op:?}");
        }
        // 옛 Task는 그대로 만든다.
        create_task(&cluster, TaskOp::VmStart, Uuid::now_v7(), node.id)
            .await
            .unwrap();
        let mut status = cluster.get::<NodeSpec>(node.id).unwrap().unwrap().status;
        status.features = FEATURES.iter().map(|f| f.to_string()).collect();
        cluster
            .update_status::<NodeSpec>(node.id, &status)
            .await
            .unwrap();
        for op in ops {
            create_task(&cluster, op, Uuid::now_v7(), node.id)
                .await
                .unwrap();
        }
        cluster.shutdown().await.unwrap();
    }
}
