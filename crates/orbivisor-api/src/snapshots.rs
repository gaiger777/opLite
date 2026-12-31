//! VM 스냅샷 목록·조회·만들기·되돌리기·삭제. 권한은 VM을 따른다(보기는 Read, 나머지는 Operate).
//! 스냅샷이나 꺼진 VM에서 VM 복제(VM·볼륨 Write).
//! 실제 작업은 VM이 있는 노드의 Task 실행기가 한다.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::authz::Privilege;
use orbivisor_types::cloud_init::{CloudInit, IpConfig, PASSWORD_MASK, is_crypt_hash};
use orbivisor_types::cpu::{CpuFlag, CpuModel};
use orbivisor_types::network::{NetworkSpec, USER_NETWORK};
use orbivisor_types::node::{
    FOLDERS, HOTPLUG, K8S_INTEGRATION, LVM_SHARED_QCOW2, NodeSpec, TEMPLATES,
};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::snapshot::{Snapshot, SnapshotPhase, SnapshotSpec, SnapshotStatus};
use orbivisor_types::storage::{
    PoolBackend, StoragePool, StoragePoolSpec, Volume, VolumePhase, VolumeSpec, is_shared,
    pool_kind_supports_snapshots, pool_usable_on,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::template::{CloneOverrides, apply_overrides, grown_disks};
use orbivisor_types::vm::{PowerState, RunningHardware, Vm, VmPhase, VmSpec};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::authz::{Owned, Owners};
use crate::cluster::{missing_feature, require_feature};
use crate::error::{ApiError, Json};
use crate::resources::{List, check_name, lookup};
use crate::score::Scorer;
use crate::snapshot_reserve::{self, Adding, LvReserve};
use crate::state::AppState;
use crate::tasks::{LINKED_ONLY_FROM_TEMPLATES, create_task, unlinkable};
use crate::vms::{
    check_nic_qos, check_node_arch, check_not_template, check_not_witness, check_security_groups,
    crypt_password, is_stopped, prepare,
};
use crate::volumes::{check_pool_on, usable_node};

/// 설명의 최대 글자 수
const MAX_DESCRIPTION_CHARS: usize = 1024;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateSnapshotRequest {
    /// VM 안에서 고유한 이름
    pub name: String,
    /// 최대 1024자
    #[serde(default)]
    pub description: String,
    /// 메모리 상태도 담는다. 기본은 VM이 실행 중이고 디스크가 있으며 실행 중에 바꾼 하드웨어가 없으면 true다.
    pub memory: Option<bool>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct CreateSnapshotQuery {
    /// 검사만 하고 만들지 않는다(200 [`SnapshotPreview`], Task 없음, 감사에 적지 않는다).
    #[serde(default)]
    pub dry_run: bool,
}

/// `POST /vms/{key}/snapshots?dry_run=true`의 답: 검사를 모두 지났고, 찍으면 공유 LVM qcow2 디스크의 LV를 이만큼 늘린다
/// (계획 91 §7.3). 남은 공간이 모자라면 미리 보기도 507이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SnapshotPreview {
    pub vm: String,
    /// 메모리 상태도 담는다
    pub memory: bool,
    /// 더 잡을 공간의 합(바이트) — 디스크마다의 `grow_bytes`의 합. 공유 LVM qcow2 디스크가 없으면 0
    pub reserve_bytes: u64,
    /// 공유 LVM qcow2 디스크마다의 예약
    pub disks: Vec<DiskReserve>,
}

/// 공유 LVM qcow2 디스크 하나의 예약
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DiskReserve {
    pub volume: String,
    pub pool: String,
    /// 스냅샷 뒤 LV가 가져야 할 크기
    pub lv_bytes: u64,
    /// 지금보다 더 잡을 몫
    pub grow_bytes: u64,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CloneRequest {
    /// 새 VM의 이름
    pub name: String,
    /// 같은 원본에서 더 만들 VM의 이름(계획 162 — `name`까지 100대, 서로 다름). 스냅샷 하나에서 차례로 복제하므로 모두 같은 시점이다.
    /// 한 대에만 맞는 값(`ips`, cloud-init의 호스트 이름·고정 주소)과 함께 쓸 수 없다(400).
    #[serde(default)]
    pub more: Vec<String>,
    /// 복제할 스냅샷(이름이나 id). 없으면 지금 상태다: 켜져 있든 꺼져 있든 임시 스냅샷을 찍어 거기서 복제하고 지운다(계획 157).
    pub snapshot: Option<String>,
    /// 새 디스크를 둘 풀. 없으면 원본 볼륨마다 그 볼륨의 풀이다.
    pub pool: Option<String>,
    /// 연결 복제(계획 58, 템플릿에서만). 없으면 템플릿의 디스크 가운데 되는 것은 연결하고 안 되는 것은 전체 복사한다
    /// (Task 경고). `true`면 모두 연결하고(안 되면 400), `false`면 전체 복사다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub linked: Option<bool>,
    /// 새 VM을 켤 노드(이름이나 id, `spec.node`). 디스크가 닿아야 한다(공유 풀이거나 그 노드의 로컬 풀).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub node: Option<String>,
    /// vCPU 수(소켓 하나에 코어로 둔다)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub vcpus: Option<u16>,
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub memory_mib: Option<u32>,
    /// NIC 순번별 새 네트워크 이름. null은 그대로다.
    #[serde(default)]
    pub nics: Vec<Option<String>>,
    /// 디스크 순번별 새 크기(바이트, 늘리기만, 512의 배수). null은 그대로다.
    #[serde(default)]
    pub disks: Vec<Option<u64>>,
    /// NIC 순번별 SDN 주소(계획 65, 주소 체계마다 하나까지 — 예 `[[], ["10.10.0.5"]]`). 빈 목록은 서브넷에서 새로
    /// 받는다. 그 네트워크의 `network.assign`이 있어야 하고, 쓰이고 있으면 409 `ip_in_use`다.
    #[serde(default)]
    #[schema(value_type = Vec<Vec<String>>)]
    pub ips: Vec<Vec<std::net::IpAddr>>,
    /// 주어진·비지 않은 칸만 원본의 cloud-init 설정을 바꾼다. 평문 비밀번호는 SHA-512 crypt로 바꿔 Task에 담고,
    /// `********`는 원본의 비밀번호를 그대로 둔다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub cloud_init: Option<CloudInit>,
    /// 만든 뒤 켠다. 놓을 노드가 없으면 꺼진 채 만들고 Task 경고를 남긴다.
    #[serde(default)]
    pub start: bool,
    /// 새 VM을 둘 폴더 id(계획 62). 없으면 원본의 폴더다. 대상 폴더의 `vm.create`가 있어야 한다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub folder: Option<Uuid>,
    /// 새 VM의 CPU 모델(계획 63). 별칭은 버전 모델로 고정된다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub cpu_model: Option<CpuModel>,
    /// 새 VM의 CPU 플래그 전체(`["-avx512vbmi"]`, `[]`는 지운다, 계획 63)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub cpu_flags: Option<Vec<CpuFlag>>,
    /// 새 VM의 CPU 정책(계획 64). `shared`면 스레드·에뮬레이터 정책도 지운다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub cpu_policy: Option<orbivisor_types::numa::CpuPolicy>,
    /// 새 VM의 전용 CPU 스레드 정책(계획 64)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub cpu_thread_policy: Option<orbivisor_types::numa::ThreadPolicy>,
    /// 새 VM의 에뮬레이터 스레드 정책(계획 64)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub cpu_emulator: Option<orbivisor_types::numa::EmulatorPolicy>,
    /// 새 VM의 vNUMA(계획 64)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub numa: Option<orbivisor_types::numa::NumaSpec>,
    /// 원본의 vNUMA를 지운다(계획 64).
    #[serde(default)]
    pub no_numa: bool,
    /// 새 VM의 hugepages(계획 64)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub hugepages: Option<orbivisor_types::numa::PageSize>,
    /// 원본의 hugepages를 지운다(계획 64).
    #[serde(default)]
    pub no_hugepages: bool,
    /// 새 VM의 레이블(계획 88 — 기능 `k8s-integration`). `k8s.orbivisor.io/cluster`가 있으면 복제가 만든 디스크 볼륨에도 붙는다.
    #[serde(default)]
    pub labels: std::collections::BTreeMap<String, String>,
    /// 새 VM의 설명(최대 200자, 계획 88 — 레이블 `orbivisor.io/description`에 둔다)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub description: Option<String>,
    /// 새 VM에 virtio-scsi 컨트롤러를 둔다(계획 88 — 원본에 없어도)
    #[serde(default)]
    pub scsi_controller: bool,
    /// 새 VM의 GPU 청구 전체(계획 94 — 기능 `gpu`, `POOL`·`profile`·`count`). `[]`는 GPU를 뺀다. 없으면 원본의 청구다
    /// (고정 장치는 뺀다). 청구를 바꾸면 새 폴더의 `gpu.use`와 풀의 `allowed_folders`를 본다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub gpus: Option<Vec<orbivisor_types::gpu::GpuRequest>>,
}

/// 복제 설명의 최대 길이(문자)
const MAX_CLONE_DESCRIPTION: usize = 200;

impl CloneRequest {
    /// 계획 88의 새 칸(레이블·설명·scsi 컨트롤러)을 쓰는지
    fn k8s_fields(&self) -> bool {
        !self.labels.is_empty() || self.description.is_some() || self.scsi_controller
    }

    /// 계획 58의 새 칸(연결·덮어쓰기)을 쓰는지
    fn deploys(&self) -> bool {
        self.linked.is_some()
            || self.node.is_some()
            || self.vcpus.is_some()
            || self.memory_mib.is_some()
            || !self.nics.is_empty()
            || !self.disks.is_empty()
            || !self.ips.is_empty()
            || self.cloud_init.is_some()
            || self.start
            || self.folder.is_some()
            || self.cpu_model.is_some()
            || self.cpu_flags.is_some()
            || self.cpu_policy.is_some()
            || self.cpu_thread_policy.is_some()
            || self.cpu_emulator.is_some()
            || self.numa.is_some()
            || self.no_numa
            || self.hugepages.is_some()
            || self.no_hugepages
            || self.gpus.is_some()
            || self.k8s_fields()
    }
}

/// 복제 덮어쓰기에 계획 88의 레이블을 넣는다: 새 VM의 레이블(요청 + 설명 + 토큰 울타리 — 울타리와 다른 값은 403)과 디스크
/// 볼륨의 레이블(`k8s.orbivisor.io/cluster`와 울타리), scsi 컨트롤러. 넣을 것이 없으면 그대로다.
fn with_k8s_fields(
    overrides: Option<CloneOverrides>,
    req: &CloneRequest,
    fence: Option<&crate::fence::Fence>,
) -> Result<Option<CloneOverrides>, ApiError> {
    let mut labels = req.labels.clone();
    if let Some(d) = &req.description {
        if d.chars().count() > MAX_CLONE_DESCRIPTION {
            return Err(ApiError::bad_request(format!(
                "description is longer than {MAX_CLONE_DESCRIPTION} characters"
            )));
        }
        labels.insert(
            orbivisor_types::resource::DESCRIPTION_LABEL.into(),
            d.clone(),
        );
    }
    crate::fence::label_new(fence, &mut labels)?;
    orbivisor_types::recovery_check::drop_test_labels(&Default::default(), &mut labels);
    let mut disk_labels: std::collections::BTreeMap<String, String> =
        fence.cloned().unwrap_or_default();
    if let Some(cluster) = labels.get(orbivisor_types::resource::K8S_CLUSTER_LABEL) {
        disk_labels.insert(
            orbivisor_types::resource::K8S_CLUSTER_LABEL.into(),
            cluster.clone(),
        );
    }
    if labels.is_empty() && !req.scsi_controller {
        return Ok(overrides);
    }
    let mut ov = overrides.unwrap_or_default();
    ov.labels = labels;
    ov.disk_labels = disk_labels;
    ov.scsi_controller = req.scsi_controller;
    Ok(Some(ov))
}

/// VM의 디스크 작업을 할 노드: 다음에 돌 노드(`spec.node`), 지금(또는 마지막으로) 돈 노드
/// (`status.node`), 배치된 적이 없으면 첫 디스크 볼륨을 만든 노드. 꺼진 VM을 다른 노드로 옮겼으면
/// 그 디스크는 옮긴 노드에서 쓰인다. 첫 디스크가 공유 풀에 있으면 볼륨을 만든 노드 대신 풀을 쓸 수
/// 있는 온라인 노드(`prefer`가 그런 노드면 그 노드, 아니면 id가 가장 작은 노드)다. 정할 수 없으면 `None`.
pub(crate) fn vm_placement(cluster: &Cluster, prefer: Option<Uuid>, vm: &Vm) -> Option<Uuid> {
    vm.spec.node.or(vm.status.node).or_else(|| {
        let disk = vm.spec.disks.first()?;
        let volume = cluster.get_by_name::<VolumeSpec>(&disk.volume).ok()??;
        match cluster
            .get_by_name::<StoragePoolSpec>(&volume.spec.pool)
            .ok()?
        {
            Some(pool) if is_shared(&pool) => usable_node(cluster, &pool, prefer).ok()?,
            _ => volume.status.node,
        }
    })
}

/// 스냅샷 Task를 실행할 노드: [`vm_placement`], 없으면 요청을 받은 이 노드(설계 §3).
pub(crate) fn vm_node(state: &AppState, vm: &Vm) -> Uuid {
    vm_placement(&state.cluster, Some(state.node), vm).unwrap_or(state.node)
}

/// 템플릿의 배포·되돌리기 Task를 실행할 노드: 요청을 받은 노드와 상관없이 [`vm_placement`](공유 풀이면 풀을 쓸 수
/// 있는 온라인 노드 가운데 id가 가장 작은 노드)다. 두 Task가 보통 같은 노드의 같은 줄에 서게 한다(엇갈림은 Task가 쓰고
/// 다시 보아 막는다). 템플릿은 켜지 않으므로 `spec.node`·`status.node`는 지난 기록일 뿐이다: 그 노드가 클러스터에서
/// 빠졌거나 오프라인이면 건너뛰고 디스크로 정한다(공유 풀은 쓸 수 있는 노드, 로컬 풀은 볼륨이 있는 노드). 볼륨이 있던
/// 노드도 빠졌으면 요청을 받은 이 노드다. 템플릿이 아니면 [`vm_node`]다.
pub(crate) fn template_node(state: &AppState, vm: &Vm) -> Uuid {
    if !vm.spec.template {
        return vm_node(state, vm);
    }
    let node = |id: &Uuid| state.cluster.get::<NodeSpec>(*id).ok().flatten();
    let mut placed = vm.clone();
    placed.spec.node = vm
        .spec
        .node
        .filter(|n| node(n).is_some_and(|n| n.status.online));
    placed.status.node = vm
        .status
        .node
        .filter(|n| node(n).is_some_and(|n| n.status.online));
    vm_placement(&state.cluster, None, &placed)
        .filter(|n| node(n).is_some())
        .unwrap_or(state.node)
}

/// 시작·정지 중인 VM은 스냅샷 작업을 받지 않는다: phase가 Starting·Stopping이거나, 원하는 전원
/// 상태(`spec.power`)에 아직 닿지 않았거나(reconciler가 켜거나 끄는 중), 전원 Task(시작·정지·
/// 강제 정지·재시작)가 끝나지 않았으면 409 `vm_busy`. 전원 조작이 스냅샷 Task를 기다리는
/// [`check_no_snapshot_task`]의 반대쪽이다. 디스크 크기 늘리기도 같은 규칙이다. 마이그레이션 중인
/// VM도 같다([`check_no_migration`]).
pub(crate) fn check_not_busy(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    check_not_restoring(vm)?;
    check_settled(state, vm)
}

/// 라이브 복원(계획 68 §11.4) 중인 VM이면 409 `vm_restoring`: 디스크를 다루는 동작(마이그레이션·스냅샷·백업·복제·디스크
/// 핫플러그·크기 바꾸기·템플릿으로 바꾸기·지우기·정지)은 라이브 복원이 끝나거나 취소된 뒤에 한다. CPU·메모리·NIC 핫플러그,
/// 강제 정지와 다시 켜기는 된다.
pub(crate) fn check_not_restoring(vm: &Vm) -> Result<(), ApiError> {
    if vm.status.live_restore.is_some() {
        return Err(ApiError::conflict(
            "vm_restoring",
            format!(
                "VM {:?} is being live-restored; wait for the live restore or cancel it",
                vm.name
            ),
        ));
    }
    Ok(())
}

/// [`check_not_busy`]에서 라이브 복원 검사를 뺀 것(라이브 복원 중에도 되는 핫플러그가 쓴다)
pub(crate) fn check_settled(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    check_no_migration(state, vm)?;
    check_no_inject_task(state, vm)?;
    let settled = match vm.spec.power {
        PowerState::Running => vm.status.phase == VmPhase::Running,
        PowerState::Stopped => is_stopped(vm),
    };
    let doing = match vm.status.phase {
        VmPhase::Starting => Some("starting"),
        VmPhase::Stopping => Some("stopping"),
        _ if !settled => Some(match vm.spec.power {
            PowerState::Running => "starting",
            PowerState::Stopped => "stopping",
        }),
        _ => None,
    };
    if let Some(doing) = doing {
        return Err(ApiError::conflict(
            "vm_busy",
            format!("VM {:?} is {doing}; try again when it has settled", vm.name),
        ));
    }
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let busy = tasks.iter().any(|t| {
        t.spec.target == vm.id
            && !t.status.state.is_finished()
            && matches!(
                t.spec.op,
                TaskOp::VmStart | TaskOp::VmStop | TaskOp::VmForceStop | TaskOp::VmReboot
            )
    });
    if busy {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "VM {:?} is being started, stopped or rebooted; try again when the task has finished",
                vm.name
            ),
        ));
    }
    Ok(())
}

/// 이 VM의 스냅샷 만들기·되돌리기나 복제·백업 Task가 끝나지 않았으면 409 `vm_busy`. 스냅샷 Task는
/// 전원을 끄고 켜며 디스크를 바꾸므로, 그사이 전원이나 스펙을 바꾸면 되돌리는 디스크를 QEMU가 열거나
/// 담는 스펙이 실제와 달라진다. 꺼진 VM을 복사하는 동안 켜면 디스크 잠금 때문에 시작이 실패한다. 시작한 Task는 실행기의 시간 제한 안에 끝나지만, 오프라인 노드에 배정된
/// Task는 그 노드가 돌아올 때까지 남는다(설계 §11).
pub(crate) fn check_no_snapshot_task(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    check_no_export_task(state, vm)?;
    // 게스트 OS를 패치하는 동안(계획 199) 끄거나 옮기면 패키지가 깨질 수 있다.
    check_no_task(state, vm, "having its guest OS patched", |op| {
        op.is_guest_patch()
    })?;
    check_no_task(
        state,
        vm,
        "being snapshotted, reverted, cloned or backed up",
        |op| {
            matches!(
                op,
                TaskOp::SnapshotCreate { .. }
                    | TaskOp::SnapshotRevert { .. }
                    | TaskOp::VmClone { .. }
                    | TaskOp::VmBackup { .. }
            )
        },
    )
}

/// 이 VM을 OVF로 내보내는 Task(`vm-export`, 계획 72)가 끝나지 않았으면 409 `vm_exporting`. 내보내기는 꺼진 VM의 디스크를
/// 읽으므로 그사이 켜거나 디스크·스펙을 바꾸면 내보낸 것이 섞인다(켜기는 디스크 잠금에도 막힌다).
pub(crate) fn check_no_export_task(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    if tasks.iter().any(|t| {
        t.spec.target == vm.id
            && !t.status.state.is_finished()
            && matches!(t.spec.op, TaskOp::VmExport { .. })
    }) {
        return Err(ApiError::conflict(
            "vm_exporting",
            format!(
                "VM {:?} is being exported; try again when the export has finished",
                vm.name
            ),
        ));
    }
    Ok(())
}

/// 이 VM의 템플릿 되돌리기 Task(`vm-untemplate`)가 끝나지 않았으면 409 `vm_busy`. 되돌리기는 표시를 지운 뒤 연결 복제가
/// 그새 생겼으면 표시를 되돌리므로, 그사이 켜거나 디스크를 바꾸거나 지우면 템플릿이 아닌 기반을 쓰는 연결 복제가 남는다.
pub(crate) fn check_no_untemplate_task(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    check_no_task(state, vm, "being converted back to a VM", |op| {
        *op == TaskOp::VmUntemplate
    })?;
    check_no_inject_task(state, vm)
}

/// 이 VM의 디스크에 에이전트를 넣는 Task(`vm-template-tools`, 계획 96-8)가 끝나지 않았으면 409 `vm_busy`: 그사이 켜거나 디스크를
/// 다루면 도우미와 함께 쓰게 된다.
pub(crate) fn check_no_inject_task(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    check_no_task(state, vm, "getting the guest agent installed", |op| {
        *op == TaskOp::VmTemplateTools
    })
}

/// 실행 중인 VM의 메모리를 켤 때 모양 그대로 담을 수 있는지: 실행 중에 바꾼 하드웨어·보류가 없고
/// ([`RunningHardware::matches_boot`]) 끝나지 않은 핫플러그 Task(`tasks`)도 없다. 메모리 스냅샷을 되돌리면 켤 때의
/// 장치로 새로 켜서 메모리를 불러오기 때문이다.
pub(crate) fn memory_as_booted(vm: &Vm, tasks: &[Task]) -> bool {
    vm.status
        .hardware
        .as_ref()
        .is_none_or(RunningHardware::matches_boot)
        && !tasks.iter().any(|t| {
            t.spec.target == vm.id
                && !t.status.state.is_finished()
                && t.spec.op == TaskOp::VmHotplug
        })
}

/// 이 VM의 핫플러그 Task가 끝나지 않았으면 409 `vm_busy`. 마이그레이션 대상은 원본이 도는 하드웨어로 켜므로
/// 장치가 바뀌는 중에 옮기면 안 되고, 실패한 Task의 되돌리기가 그사이 바꾼 스펙을 지우지 않게 하드웨어 PUT도 막는다.
pub(crate) fn check_no_hotplug_task(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let busy = tasks.iter().find(|t| {
        t.spec.target == vm.id && !t.status.state.is_finished() && t.spec.op == TaskOp::VmHotplug
    });
    if let Some(t) = busy {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "a hardware change of VM {:?} is still being applied (task {}); try again when it finishes",
                vm.name, t.id
            ),
        ));
    }
    Ok(())
}

/// 마이그레이션 중인 VM(`migrating`이거나 끝나지 않은 마이그레이션 Task가 있다)은 다른 동작을 받지
/// 않는다: 409 `vm_busy`. 원본 QEMU를 끄거나 디스크·스펙을 바꾸면 옮기는 중인 VM이 어긋난다.
pub(crate) fn check_no_migration(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    check_not_migrating(vm)?;
    check_no_task(state, vm, "being migrated", |op| {
        matches!(op, TaskOp::VmMigrate { .. })
    })
}

/// 읽은 VM이 마이그레이션 중(`migrating`, 마이그레이션 표시)이면 409 `vm_busy`. 마이그레이션 Task는
/// 표시를 쓴 뒤에야 움직이므로, spec을 쓰기 직전에 다시 읽은 VM으로 보면 검사와 쓰기 사이에 시작한
/// 마이그레이션도 막는다([`check_no_migration`]의 Task 검사는 그 전에 지나갔을 수 있다).
pub(crate) fn check_not_migrating(vm: &Vm) -> Result<(), ApiError> {
    // 계획 90: 다른 클러스터와 주고받는 VM(받는 쪽 예약 `incoming`·보내는 쪽 `fleet_move`)도 같다.
    if vm.status.fleet_held() {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "VM {:?} is moving between clusters; try again when the move has finished",
                vm.name
            ),
        ));
    }
    if vm.status.phase == VmPhase::Migrating || vm.status.migration.is_some() {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "VM {:?} is migrating; try again when it has settled",
                vm.name
            ),
        ));
    }
    Ok(())
}

/// 이 VM의 스냅샷 되돌리기 Task가 끝나지 않았으면 409 `vm_busy`. 강제 정지는 이것만 막는다
/// (설계 §4). 만들기 중에 끄면 저장이 끊겨 만들기가 실패하고, 복제는 꺼진 VM이거나 실행 중인
/// VM의 스냅샷을 `-U`로 읽으므로 꺼도 된다. 되돌리기는 디스크를 바꾸는 중에 끄고 켜는 것이 섞인다.
pub(crate) fn check_no_revert_task(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    check_no_task(state, vm, "being reverted to a snapshot", |op| {
        matches!(op, TaskOp::SnapshotRevert { .. })
    })
}

pub(crate) fn check_no_task(
    state: &AppState,
    vm: &Vm,
    doing: &str,
    op: impl Fn(&TaskOp) -> bool,
) -> Result<(), ApiError> {
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let busy = tasks
        .iter()
        .any(|t| t.spec.target == vm.id && !t.status.state.is_finished() && op(&t.spec.op));
    if busy {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "VM {:?} is {doing}; try again when the task has finished",
                vm.name
            ),
        ));
    }
    Ok(())
}

/// 디스크 스냅샷을 블록 장치의 스냅샷으로 두는 풀의 종류(`lvm-thin`, `zfs`, `rbd`). 파일 풀과 공유 LVM 풀(qcow2
/// 내부 스냅샷 — 공유 LVM은 LV 안, 계획 91 §7.2)이면 `None`.
pub(crate) fn block_snapshot_kind(pool: &StoragePool) -> Option<&'static str> {
    match pool.spec.backend {
        PoolBackend::LvmThin { .. } => Some("lvm-thin"),
        PoolBackend::Zfs { .. } => Some("zfs"),
        PoolBackend::Rbd { .. } => Some("rbd"),
        PoolBackend::Dir { .. }
        | PoolBackend::Nfs { .. }
        | PoolBackend::Cephfs { .. }
        | PoolBackend::LvmShared { .. } => None,
    }
}

/// 디스크 스냅샷을 블록 스냅샷으로 두는 풀(LVM-thin, ZFS, RBD)인지. 아니면 qcow2 내부 스냅샷이다.
pub(crate) fn uses_block_snapshots(pool: &StoragePool) -> bool {
    block_snapshot_kind(pool).is_some()
}

/// VM의 디스크 중 블록 스냅샷을 쓰는 것([`uses_block_snapshots`])이 있는지. 없는 볼륨·풀은 넘어간다.
pub(crate) fn vm_uses_block_snapshots(cluster: &Cluster, vm: &Vm) -> Result<bool, ClusterError> {
    for disk in &vm.spec.disks {
        let Some(volume) = cluster.get_by_name::<VolumeSpec>(&disk.volume)? else {
            continue;
        };
        if let Some(pool) = cluster.get_by_name::<StoragePoolSpec>(&volume.spec.pool)?
            && uses_block_snapshots(&pool)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 모든 디스크가 스냅샷을 담을 수 있고 다 만들어졌는지. 풀 종류마다 담는 형식이 다르다
/// ([`pool_kind_supports_snapshots`]: 파일 풀은 qcow2, 블록 풀은 raw). 담지 못하는 디스크가
/// 하나라도 있으면 일부 디스크만 되돌아가므로 거부하고, 방식(qcow2 내부 스냅샷, 블록 백엔드
/// 종류마다의 블록 스냅샷)이 섞여도 거부한다. 디스크가 블록 스냅샷을 쓰면 그 종류
/// ([`block_snapshot_kind`]).
pub(crate) fn check_disks(state: &AppState, vm: &Vm) -> Result<Option<&'static str>, ApiError> {
    let mut method = None;
    for disk in &vm.spec.disks {
        let volume = state
            .cluster
            .get_by_name::<VolumeSpec>(&disk.volume)?
            .ok_or_else(|| ApiError::bad_request(format!("volume {:?} not found", disk.volume)))?;
        let pool = state
            .cluster
            .get_by_name::<StoragePoolSpec>(&volume.spec.pool)?
            .ok_or_else(|| {
                ApiError::bad_request(format!("storage pool {:?} not found", volume.spec.pool))
            })?;
        if !pool_kind_supports_snapshots(&pool.spec.backend, volume.spec.format) {
            // 공유 LVM 풀의 raw(두꺼운 LV)는 스냅샷이 없다 — qcow2로 복사하면 된다(계획 91 §7.2).
            let why = if vm.spec.container.is_some() {
                format!(
                    "storage pool {:?} has no snapshots of container roots; use an LVM-thin or ZFS pool",
                    pool.name
                )
            } else if matches!(pool.spec.backend, PoolBackend::LvmShared { .. }) {
                format!(
                    "raw disks in storage pool {:?} have no snapshots; copy the volume to a qcow2 \
                     volume (volume create --from-volume {} --format qcow2) and use that, or back \
                     the VM up to a backup store",
                    pool.name, disk.volume
                )
            } else {
                let only = if uses_block_snapshots(&pool) {
                    "raw"
                } else {
                    "qcow2"
                };
                format!(
                    "only {only} disks in storage pool {:?} can be snapshotted",
                    pool.name
                )
            };
            return Err(ApiError::conflict(
                "snapshot_unsupported",
                format!(
                    "VM {:?} has disk {:?} that cannot be snapshotted; {why}",
                    vm.name, disk.volume
                ),
            ));
        }
        // 공유 LVM 위 qcow2의 내부 스냅샷은 그것을 아는 노드만 찍는다(계획 91-3).
        if snapshot_reserve::needs_reserve(&pool, &volume) {
            require_feature(&state.cluster, LVM_SHARED_QCOW2)?;
        }
        let this = block_snapshot_kind(&pool);
        if method.replace(this).is_some_and(|before| before != this) {
            return Err(ApiError::conflict(
                "snapshot_unsupported",
                format!(
                    "VM {:?} cannot be snapshotted: disks use different snapshot methods",
                    vm.name
                ),
            ));
        }
        if volume.status.phase != VolumePhase::Ready {
            return Err(ApiError::conflict(
                "volume_not_ready",
                format!("volume {:?} is still being created", disk.volume),
            ));
        }
    }
    Ok(method.flatten())
}

/// ZFS는 볼륨의 가장 최근 스냅샷으로만 되돌린다(설계 §4). `snapshot`의 디스크에 ZFS 볼륨이 있고 VM에
/// 그 볼륨 중 하나를 담은 그보다 나중의 스냅샷(만드는 중인 것 포함)이 있으면 409
/// `snapshot_unsupported`. 순서는 만든 시각, 같으면 id(UUIDv7)다. 드라이버도 되돌릴 때 같은 확인을 한다.
fn check_zfs_latest(state: &AppState, vm: &Vm, snapshot: &Snapshot) -> Result<(), ApiError> {
    let mut zfs = Vec::new();
    for disk in &snapshot.spec.vm_spec.disks {
        let Some(volume) = state.cluster.get_by_name::<VolumeSpec>(&disk.volume)? else {
            continue;
        };
        if let Some(pool) = state
            .cluster
            .get_by_name::<StoragePoolSpec>(&volume.spec.pool)?
            && matches!(pool.spec.backend, PoolBackend::Zfs { .. })
        {
            zfs.push(volume.id);
        }
    }
    if zfs.is_empty() {
        return Ok(());
    }
    // 만드는 중인 스냅샷은 가장 나중이다.
    let order = |s: &Snapshot| (s.status.created_at.unwrap_or(u64::MAX), s.id);
    for newer in snapshots_of(state, vm.id)?
        .1
        .iter()
        .filter(|s| order(s) > order(snapshot))
    {
        for disk in &newer.spec.vm_spec.disks {
            let Some(volume) = state.cluster.get_by_name::<VolumeSpec>(&disk.volume)? else {
                continue;
            };
            if zfs.contains(&volume.id) {
                return Err(ApiError::conflict(
                    "snapshot_unsupported",
                    format!(
                        "zfs disks can only revert to the latest snapshot; snapshot {:?} of VM \
                         {:?} is not the latest of volume {:?}",
                        snapshot.spec.name, vm.name, volume.name
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// VM의 스냅샷 전부
fn snapshots_of(state: &AppState, vm: Uuid) -> Result<(u64, Vec<Snapshot>), ApiError> {
    let (revision, items) = state.cluster.list::<SnapshotSpec>()?;
    Ok((
        revision,
        items.into_iter().filter(|s| s.spec.vm == vm).collect(),
    ))
}

/// 경로의 `{name}`은 VM 안의 스냅샷 이름이나 id다.
fn find_snapshot(state: &AppState, vm: &Vm, key: &str) -> Result<Snapshot, ApiError> {
    let id = Uuid::try_parse(key).ok();
    snapshots_of(state, vm.id)?
        .1
        .into_iter()
        .find(|s| Some(s.id) == id || s.spec.name == key)
        .ok_or_else(|| {
            ApiError::not_found(format!("snapshot {key:?} of VM {:?} not found", vm.name))
        })
}

fn check_ready(snapshot: &Snapshot) -> Result<(), ApiError> {
    if snapshot.status.phase != SnapshotPhase::Ready {
        return Err(ApiError::conflict(
            "snapshot_not_ready",
            format!("snapshot {:?} is still being created", snapshot.spec.name),
        ));
    }
    Ok(())
}

/// 모든 VM의 스냅샷. watch와 함께 쓰는 목록이다.
#[utoipa::path(get, path = "/snapshots", tag = "snapshots", responses(
    (status = 200, body = List<Resource<SnapshotSpec, SnapshotStatus>>),
    (status = "4XX", body = crate::error::ErrorBody),
))]
pub async fn list_snapshots(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<List<Snapshot>>, ApiError> {
    let (revision, items) = state.cluster.list::<SnapshotSpec>()?;
    // 스냅샷은 VM을 따른다.
    let owners = Owners::load(&state.cluster)?;
    let mut items = state
        .authz
        .filter_by(&principal, items, |s| Owned::object(owners.vm(s.spec.vm)))?;
    items
        .iter_mut()
        .for_each(|s| mask_snapshot(&state, &principal, s));
    Ok(Json(List { revision, items }))
}

#[utoipa::path(get, path = "/vms/{key}/snapshots", tag = "snapshots",
    params(("key" = String, Path, description = "VM id or name")),
    responses(
        (status = 200, body = List<Resource<SnapshotSpec, SnapshotStatus>>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn list_vm_snapshots(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<List<Snapshot>>, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let (revision, mut items) = snapshots_of(&state, vm.id)?;
    items
        .iter_mut()
        .for_each(|s| mask_snapshot(&state, &principal, s));
    Ok(Json(List { revision, items }))
}

#[utoipa::path(get, path = "/vms/{key}/snapshots/{name}", tag = "snapshots",
    params(("key" = String, Path, description = "VM id or name"), ("name" = String, Path, description = "snapshot name or id")),
    responses(
        (status = 200, body = Resource<SnapshotSpec, SnapshotStatus>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn get_snapshot(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path((key, name)): Path<(String, String)>,
) -> Result<Json<Snapshot>, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let mut snapshot = find_snapshot(&state, &vm, &name)?;
    mask_snapshot(&state, &principal, &mut snapshot);
    Ok(Json(snapshot))
}

/// 응답에서 스냅샷이 담은 VM 스펙의 cloud-init 비밀번호(해시)를 가린다(VM 쓰기 권한이 없으면 user-data·vendor-data도).
fn mask_snapshot(state: &AppState, principal: &Principal, snapshot: &mut Snapshot) {
    // 스냅샷의 주인은 지금 VM이다(지웠으면 루트).
    let folder = state
        .cluster
        .get::<VmSpec>(snapshot.spec.vm)
        .ok()
        .flatten()
        .and_then(|vm| vm.spec.folder);
    let target = orbivisor_types::authz_eval::AuthzTarget::Object {
        kind: Kind::Vm,
        id: snapshot.spec.vm,
        folder,
    };
    crate::vms::mask_spec(state, principal, target, &mut snapshot.spec.vm_spec);
}

/// `pending` 스냅샷을 만들고(부모는 VM의 현재 위치, `vm_spec`은 지금 스펙) 그것을 채울 Task를
/// 돌려준다(202). 시작·정지 중이면 409 `vm_busy`, 스냅샷을 담지 못하는 디스크가 있거나 디스크의
/// 스냅샷 방식이 섞였거나 블록 디스크(LVM-thin, ZFS, RBD)의 VM에 메모리 스냅샷을 요청하면
/// 409 `snapshot_unsupported`. 실행 중에 바꾼 하드웨어나 다음 재시작 때 적용할 변경이 있는 VM과, `hotplug`를 모르는
/// 노드가 있는 동안 핫플러그 배치로 도는 VM도 메모리를 담지 않는다(`memory`를 주지 않으면 디스크만, `true`면 409
/// `snapshot_unsupported`). GPU VM(계획 94-4)도 메모리를 담지 않는다(`memory: true`면 409 `gpu_state_not_savable`). 기밀
/// VM(계획 106)도 같다(409 `confidential_state_not_savable`).
/// 실행 중이 아니거나 디스크가 없는
/// VM의 메모리 스냅샷은 400.
#[utoipa::path(post, path = "/vms/{key}/snapshots", tag = "snapshots",
    params(("key" = String, Path, description = "VM id or name")),
    request_body = CreateSnapshotRequest,
    params(("key" = String, Path, description = "VM id or name"), CreateSnapshotQuery),
    request_body = CreateSnapshotRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>,
            description = "the task; with dry_run=true the answer is 200 and a SnapshotPreview instead"),
        (status = "4XX", body = crate::error::ErrorBody),
        (status = 507, body = crate::error::ErrorBody,
            description = "insufficient_storage: the volume group cannot hold the snapshot reserve")))]
pub async fn create_snapshot(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(query): Query<CreateSnapshotQuery>,
    Json(req): Json<CreateSnapshotRequest>,
) -> Result<Response, ApiError> {
    check_name(&req.name)?;
    if req.description.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(ApiError::bad_request(format!(
            "description must be at most {MAX_DESCRIPTION_CHARS} characters"
        )));
    }
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    crate::shared_disks::refuse_shared(&vm, "taking a snapshot")?;
    if query.dry_run {
        audit.quiet();
        let (memory, reserves) = plan_create(&state, &vm, req.memory, false)?;
        let disks: Vec<DiskReserve> = reserves
            .iter()
            .map(|r| DiskReserve {
                volume: r.volume.name.clone(),
                pool: r.pool.name.clone(),
                lv_bytes: r.lv_bytes,
                grow_bytes: r.grow_bytes,
            })
            .collect();
        return Ok(Json(SnapshotPreview {
            vm: vm.name.clone(),
            memory,
            reserve_bytes: snapshot_reserve::grow_bytes(&reserves),
            disks,
        })
        .into_response());
    }
    let task = start_create(&state, &vm, req.name, req.description, req.memory, false).await?;
    Ok((StatusCode::ACCEPTED, Json(task)).into_response())
}

/// [`create_snapshot`]의 본문: `pending` 스냅샷과 그것을 채울 Task를 만든다. 예약 작업도 쓴다
/// (`scheduled`). 이름과 설명은 부르는 쪽이 확인한다.
/// 메모리 없는 스냅샷을 만들 수 있는 VM인지(패치 전의 스냅샷, 계획 199)
pub(crate) fn check_can_snapshot(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    plan_create(state, vm, Some(false), false).map(drop)
}

pub(crate) async fn start_create(
    state: &AppState,
    vm: &Vm,
    name: String,
    description: String,
    memory: Option<bool>,
    scheduled: bool,
) -> Result<Task, ApiError> {
    let (memory, _) = plan_create(state, vm, memory, scheduled)?;
    let mut snapshot: Snapshot = Resource::new(
        "",
        SnapshotSpec {
            vm: vm.id,
            name,
            parent: vm.status.snapshot,
            memory,
            description,
            scheduled,
            vm_spec: vm.spec.clone(),
            // 옛 노드는 이 필드가 있는 스냅샷을 읽지 못한다. 없으면 되돌리기가 배치 없이 켠다.
            hardware: if memory && missing_feature(&state.cluster, HOTPLUG)?.is_empty() {
                vm.status.hardware.clone()
            } else {
                None
            },
        },
    );
    snapshot.name = snapshot.id.to_string();
    // 같은 VM에 같은 이름이 있으면 저장소가 거부한다(409 name_taken).
    state.cluster.create(&snapshot).await?;
    let op = TaskOp::SnapshotCreate {
        snapshot: snapshot.id,
    };
    match create_task(&state.cluster, op, vm.id, vm_node(state, vm)).await {
        Ok(task) => Ok(task),
        Err(e) => {
            // 채울 Task가 없는 pending 스냅샷은 이름만 차지한다. 지우지 못하면 주인 노드의
            // Task 실행기가 다음 시작에 고아로 지운다.
            if let Err(d) = state
                .cluster
                .delete::<SnapshotSpec>(snapshot.id, None)
                .await
            {
                tracing::warn!(snapshot = %snapshot.id, error = %d, "cannot remove snapshot without a task");
            }
            Err(e)
        }
    }
}

/// 스냅샷을 찍을 수 있는지 모두 확인하고 메모리를 담을지와 공유 LVM qcow2 디스크의 예약(계획 91 §7.3)을 돌려준다. 예약이
/// VG의 남은 공간보다 크면 507 `insufficient_storage`.
fn plan_create(
    state: &AppState,
    vm: &Vm,
    memory: Option<bool>,
    scheduled: bool,
) -> Result<(bool, Vec<LvReserve>), ApiError> {
    // 템플릿은 스냅샷이 없다(되돌리기가 연결 복제의 기반을 바꾼다).
    check_not_template(vm)?;
    // 복제본은 활성 층만 담아 승격·마이그레이션 뒤 스냅샷 기록이 매달린다.
    if !vm.spec.replication.is_empty() {
        return Err(ApiError::conflict(
            "snapshot_unsupported",
            format!(
                "VM {:?} is replicated to other nodes; replicas do not keep snapshots, remove the replication first",
                vm.name
            ),
        ));
    }
    check_not_busy(state, vm)?;
    // GPU VM(계획 94-4)은 passthrough·vGPU 장치 상태를, 기밀 VM(계획 106)은 암호화된 메모리를 저장할 수 없다: 메모리는
    // 담지 않는다(디스크만은 된다).
    if let Some(e) = state_not_savable(&vm.spec, vm, "take a snapshot without memory")
        && memory == Some(true)
    {
        return Err(e);
    }
    // `status.usb`가 남았으면 뗀 USB 장치가 아직 QEMU에 있다.
    if memory == Some(true) && !vm.status.usb.is_empty() {
        return Err(ApiError::conflict(
            "usb_state_not_savable",
            format!(
                "the guest of VM {:?} has not released a removed USB device yet; take a snapshot without memory or try again later",
                vm.name
            ),
        ));
    }
    let memory = if state_not_savable(&vm.spec, vm, "").is_some() || !vm.status.usb.is_empty() {
        Some(false)
    } else {
        memory
    };
    let block = check_disks(state, vm)?;
    let running = vm.status.phase == VmPhase::Running;
    let has_disk = !vm.spec.disks.is_empty();
    // 블록 스냅샷에는 메모리 상태를 담을 qcow2가 없다.
    if let Some(kind) = block
        && memory == Some(true)
    {
        return Err(ApiError::conflict(
            "snapshot_unsupported",
            format!(
                "VM {:?} has {kind} disks; their snapshots cannot hold the memory state",
                vm.name
            ),
        ));
    }
    // 되돌리기는 켤 때 모양으로 새로 켜서 메모리를 불러오므로, 실행 중에 바꾼 하드웨어나 보류가 있으면 메모리를
    // 담지 않는다.
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    // 핫플러그 배치로 도는 VM의 메모리는 그 하드웨어를 스냅샷에 적어야 같은 장치로 되돌릴 수 있다. `hotplug`를 모르는
    // 노드가 있으면 적지 않으므로 메모리를 담지 않는다(예약 스냅샷은 디스크만).
    let laid_out = vm
        .status
        .hardware
        .as_ref()
        .is_some_and(|hw| hw.layout.is_some());
    let recordable = !laid_out || missing_feature(&state.cluster, HOTPLUG)?.is_empty();
    let memory = if scheduled && !recordable {
        Some(false)
    } else {
        memory
    };
    if running && !recordable && memory == Some(true) {
        return Err(ApiError::conflict(
            "snapshot_unsupported",
            format!(
                "VM {:?} runs with hotplug support, which cannot be recorded in a snapshot while a node lacks it; take a snapshot without memory or upgrade every node first",
                vm.name
            ),
        ));
    }
    let as_booted = recordable && memory_as_booted(vm, &tasks);
    if running && !as_booted && memory == Some(true) {
        return Err(ApiError::conflict(
            "snapshot_unsupported",
            format!(
                "VM {:?} has hardware changed while running or pending changes; restart it to take a snapshot with memory",
                vm.name
            ),
        ));
    }
    let memory = memory.unwrap_or(running && has_disk && block.is_none() && as_booted);
    if memory && !running {
        return Err(ApiError::bad_request(format!(
            "VM {:?} is not running; only its disks can be snapshotted",
            vm.name
        )));
    }
    if memory && !has_disk {
        return Err(ApiError::bad_request(format!(
            "VM {:?} has no disk to hold the memory state",
            vm.name
        )));
    }
    // 메모리 상태는 첫 디스크에 든다. 크기는 아직 모르므로 VM의 메모리 크기로 잡는다.
    let disks = snapshot_reserve::vm_disks(&state.cluster, &vm.spec)?;
    let adding = Adding {
        snapshots: 1,
        vmstate_bytes: if memory {
            u64::from(vm.spec.memory_mib) << 20
        } else {
            0
        },
    };
    let reserves = snapshot_reserve::reserves(&state.cluster, &disks, adding)?;
    snapshot_reserve::check_room(&state.cluster, &reserves)?;
    Ok((memory, reserves))
}

/// 디스크·UEFI 변수·VM 스펙을 스냅샷 것으로 되돌릴 Task를 돌려준다(202). 실행 중이면 강제로 끈다.
/// 스냅샷 스펙의 볼륨이 모두 있고 다 만들어졌으며 다른 VM이 쓰지 않아야 한다. ZFS 디스크는 VM의
/// 가장 최근 스냅샷으로만 되돌린다(아니면 409 `snapshot_unsupported`). 메모리 스냅샷은 스냅샷 때나 지금 VM에 GPU가
/// 있으면 되돌리지 않는다(409 `gpu_state_not_savable`, 계획 94-4). 기밀 VM이었거나 기밀 VM이면 409
/// `confidential_state_not_savable`(계획 106).
#[utoipa::path(post, path = "/vms/{key}/snapshots/{name}/revert", tag = "snapshots",
    params(("key" = String, Path, description = "VM id or name"), ("name" = String, Path, description = "snapshot name or id")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn revert_snapshot(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path((key, name)): Path<(String, String)>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    // 템플릿에는 스냅샷이 없지만(바꾸기가 막음) 되돌리기가 연결 복제의 기반을 바꾸지 않게 한 번 더 막는다.
    check_not_template(&vm)?;
    check_not_busy(&state, &vm)?;
    let snapshot = find_snapshot(&state, &vm, &name)?;
    check_ready(&snapshot)?;
    check_zfs_latest(&state, &vm, &snapshot)?;
    check_memory_devices(&vm, &snapshot)?;
    // 메모리 되돌리기는 GPU 장치 상태·기밀 VM 메모리를 불러올 수 없다(계획 94-4·106): 스냅샷 때나 지금 그러면 막는다.
    if snapshot.spec.memory
        && let Some(e) = state_not_savable(
            &snapshot.spec.vm_spec,
            &vm,
            "revert to a snapshot without memory",
        )
    {
        return Err(e);
    }
    // 되돌린 스펙을 VM 수정처럼 검증한다. 노드는 지금 것을 유지하고, 시작은 Task가 한다. HA와 고정은 Task가
    // 지금 것을 지키므로(스냅샷의 것은 쓰지 않는다) 지금 것으로 검증한다.
    let mut reverted = vm.clone();
    reverted.spec = snapshot.spec.vm_spec.clone();
    reverted.spec.node = vm.spec.node;
    reverted.spec.power = PowerState::Stopped;
    reverted.spec.ha = vm.spec.ha.clone();
    reverted.spec.placement = vm.spec.placement.clone();
    reverted.spec.container = vm.spec.container;
    reverted.spec.usb = vm.spec.usb.clone();
    reverted.spec.shares = vm.spec.shares.clone();
    // 폴더도 Task가 지금 것을 지킨다: `gpu.use`와 풀의 허용 폴더, 할당량을 지금 폴더로 본다(Q-1974).
    reverted.spec.folder = vm.spec.folder;
    // 되돌리기가 지금보다 넓은 허용 주소를 되살리면 그 네트워크의 `network.config`(계획 139-2 — 뒤에 줄인 것을 되돌려 열지 않게)
    crate::vms::check_allowed_addresses(&state, &principal, &reverted.spec, Some(&vm.spec))?;
    // 그 뒤에 뺀 네트워크·보안 그룹·장치, 제한된 CPU 플래그, 전용 CPU·메모리도 VM 수정처럼 권한이 있어야 되살린다(Q-264)
    crate::vms::check_attachments(&state, &principal, &reverted.spec, Some(&vm.spec))?;
    crate::cpu::check_flag_privilege(
        &state,
        &principal,
        &reverted.spec.cpu.flags,
        &vm.spec.cpu.flags,
    )?;
    crate::numa::check_privilege(&state, &principal, &reverted.spec, Some(&vm))?;
    // 꺼진 채 검증하므로 노드를 고르지 않는다(부하를 읽지 않는다).
    prepare(&state, &mut reverted, &Scorer::default())?;
    let op = TaskOp::SnapshotRevert {
        snapshot: snapshot.id,
    };
    let task = create_task(&state.cluster, op, vm.id, vm_node(&state, &vm)).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 스펙 `spec`이나 VM `vm`(스펙·켤 때 붙인 것)에 GPU가 있다(계획 94-4).
fn has_gpus(spec: &VmSpec, vm: &Vm) -> bool {
    !spec.gpus.is_empty() || !vm.spec.gpus.is_empty() || !vm.status.gpus.is_empty()
}

/// 스펙 `spec`이나 VM `vm`(스펙·켠 상태)이 기밀 VM이다(계획 106).
fn is_confidential(spec: &VmSpec, vm: &Vm) -> bool {
    spec.confidential.is_some()
        || vm.spec.confidential.is_some()
        || vm.status.confidential.is_some()
}

/// 메모리를 담거나 불러올 수 없으면 그 오류: GPU가 있으면 409 `gpu_state_not_savable`(계획 94-4 — 장치 상태는 메모리와 함께
/// 저장·불러오기를 할 수 없다), 기밀 VM이면 409 `confidential_state_not_savable`(계획 106 — 호스트가 게스트 메모리를 읽거나
/// 다시 넣을 수 없다), 공유 폴더가 있으면 409 `share_state_not_savable`(계획 194 — virtiofsd의 상태는 마이그레이션으로만 옮긴다).
/// `instead`는 대신 할 일이다.
fn state_not_savable(spec: &VmSpec, vm: &Vm, instead: &str) -> Option<ApiError> {
    if has_gpus(spec, vm) {
        return Some(ApiError::conflict(
            "gpu_state_not_savable",
            format!(
                "VM {:?} has GPUs whose device state cannot be saved with its memory; {instead}",
                vm.name
            ),
        ));
    }
    if !spec.usb.is_empty() {
        return Some(ApiError::conflict(
            "usb_state_not_savable",
            format!(
                "VM {:?} has USB devices whose state cannot be saved with its memory; {instead}",
                vm.name
            ),
        ));
    }
    if !spec.shares.is_empty() || orbivisor_types::share::in_use(vm).next().is_some() {
        return Some(ApiError::conflict(
            "share_state_not_savable",
            format!(
                "VM {:?} has shared folders whose state cannot be saved with its memory; {instead}",
                vm.name
            ),
        ));
    }
    if spec.container.is_some() {
        return Some(ApiError::conflict(
            "container_unsupported",
            format!(
                "{:?} is a container whose memory cannot be saved; {instead}",
                vm.name
            ),
        ));
    }
    is_confidential(spec, vm).then(|| {
        ApiError::conflict(
            "confidential_state_not_savable",
            format!(
                "VM {:?} is a confidential VM whose encrypted memory cannot be saved or loaded; {instead}",
                vm.name
            ),
        )
    })
}

/// 메모리 스냅샷은 찍을 때의 장치로만 이어 켤 수 있다(`snapshot-load`가 vmstate의 장치를 찾는다, 409
/// `snapshot_mismatch`).
/// - QGA 채널: 되돌리기는 지금 HA 정책을 지키므로 게스트 감시(`ha.guest_watch`)가 정하는 채널(`agent_channel`, 계획 59)이
///   스냅샷 때와 다를 수 있다. 스냅샷에 `guest_agent`가 있으면 채널은 늘 있다.
/// - TPM·Secure Boot(계획 59 §7): 되돌린 스펙은 스냅샷의 것이지만, 스냅샷이 기록한 하드웨어(`hardware`)와 다르면 그
///   장치로 켤 수 없다.
fn check_memory_devices(vm: &Vm, snapshot: &Snapshot) -> Result<(), ApiError> {
    if !snapshot.spec.memory {
        return Ok(());
    }
    let then = &snapshot.spec.vm_spec;
    let mut reverted = then.clone();
    reverted.ha = vm.spec.ha.clone();
    if then.agent_channel() != reverted.agent_channel() {
        let watched = |s: &VmSpec| s.ha.as_ref().is_some_and(|ha| ha.guest_watch.is_some());
        let then = if watched(then) { "on" } else { "off" };
        return Err(ApiError::conflict(
            "snapshot_mismatch",
            format!(
                "snapshot {:?} of VM {:?} holds the memory state with guest_watch {then}; set guest_watch to match the snapshot ({then}) before reverting",
                snapshot.spec.name, vm.name,
            ),
        ));
    }
    let Some(hw) = &snapshot.spec.hardware else {
        return Ok(());
    };
    let mut differ = Vec::new();
    if hw.tpm != reverted.tpm {
        differ.push("tpm");
    }
    if hw.secure_boot != reverted.secure_boot {
        differ.push("secure_boot");
    }
    if differ.is_empty() {
        return Ok(());
    }
    Err(ApiError::conflict(
        "snapshot_mismatch",
        format!(
            "snapshot {:?} of VM {:?} holds the memory state of a VM whose {} differs from the snapshot's VM spec; it cannot be reverted",
            snapshot.spec.name,
            vm.name,
            differ.join(" and "),
        ),
    ))
}

/// 스냅샷을 지울 Task를 돌려준다(202). 자식은 지운 스냅샷의 부모로 옮겨 붙는다.
#[utoipa::path(delete, path = "/vms/{key}/snapshots/{name}", tag = "snapshots",
    params(("key" = String, Path, description = "VM id or name"), ("name" = String, Path, description = "snapshot name or id")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_snapshot(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path((key, name)): Path<(String, String)>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let task = start_delete(&state, &vm, &name, false).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// [`delete_snapshot`]의 본문: VM의 스냅샷 `key`(이름이나 id)를 지울 Task를 만든다. 예약 작업도
/// 쓴다(`scheduled`).
pub(crate) async fn start_delete(
    state: &AppState,
    vm: &Vm,
    key: &str,
    scheduled: bool,
) -> Result<Task, ApiError> {
    check_not_busy(state, vm)?;
    let snapshot = find_snapshot(state, vm, key)?;
    check_ready(&snapshot)?;
    let op = TaskOp::SnapshotDelete {
        snapshot: snapshot.id,
        scheduled,
    };
    create_task(&state.cluster, op, vm.id, vm_node(state, vm)).await
}

/// VM을 `name`으로 복제할 Task를 돌려준다(202). 원본은 `ready` 스냅샷이나 꺼진 VM의 지금 상태다
/// (실행 중인데 스냅샷이 없으면 409 `vm_running`). 원본 스펙의 볼륨이 모두 있어야 하고, `pool`은 Task
/// 노드에서 쓸 수 있어야 한다. Task는 원본 VM을 대상으로 그 VM의 디스크 노드에서 돈다.
///
/// 템플릿에서 배포(계획 58 §6): 템플릿이면 디스크를 기반과 같은 풀에 연결 복제로 만든다(`linked`). `linked: true`는
/// 템플릿의 지금 상태에서만이고(400) 디스크마다 연결할 수 있어야 한다(400 `disk0: …` — 다른 풀, 연결 복제를 못 하는
/// 백엔드). `node`·`vcpus`·`memory_mib`·`nics`·`disks`·`cloud_init`·`start`는 원본 스펙을 바꿔 VM 만들기와 같은 검사를
/// 한다(400 — 디스크 줄이기, 없는 네트워크, 디스크가 닿지 않는 노드, 맞지 않는 아키텍처). 새 칸은 모든 노드가
/// `templates`를 알아야 한다(409 `cluster_upgrading`). 응답 Task의 cloud-init 비밀번호는 가린다.
#[utoipa::path(post, path = "/vms/{key}/clone", tag = "vms",
    params(("key" = String, Path, description = "VM id or name")),
    request_body = CloneRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn clone_vm(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<CloneRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    check_not_busy(&state, &vm)?;
    let (op, node, detail) = plan_clone(&state, Some(&principal), &vm, req)?;
    let mut task = create_task(&state.cluster, op, vm.id, node).await?;
    // 요청한 주체(VM 쓰기 권한)가 준 값이다.
    crate::volumes::public_task(&mut task, true);
    audit.detail(detail);
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 복제 요청 `req`를 검사해 Task의 동작·노드와 감사 설명을 만든다. `principal`이 없으면(자동 확장 — 설정할 때 이 함수로
/// 권한을 봤다, 계획 156) 권한은 보지 않는다. 할당량은 마지막에 본다.
pub(crate) fn plan_clone(
    state: &AppState,
    principal: Option<&Principal>,
    vm: &Vm,
    req: CloneRequest,
) -> Result<(TaskOp, Uuid, String), ApiError> {
    // 원본의 `vm.clone`은 부른 쪽이 봤다. 새 VM의 폴더·풀·네트워크는 아래에서 본다.
    // 새 칸은 옛 노드가 풀지 못한다(계획 58). 기능 검사는 검증보다 먼저다.
    if req.deploys() {
        require_feature(&state.cluster, TEMPLATES)?;
    }
    if req.folder.is_some() {
        require_feature(&state.cluster, FOLDERS)?;
    }
    if req.k8s_fields() {
        require_feature(&state.cluster, K8S_INTEGRATION)?;
    }
    if req.gpus.is_some() {
        require_feature(&state.cluster, orbivisor_types::node::DEPLOY_GPUS)?;
    }
    if !req.more.is_empty() {
        require_feature(&state.cluster, orbivisor_types::node::CLONE_MANY)?;
        check_many(&req)?;
    }
    for name in std::iter::once(&req.name).chain(&req.more) {
        check_name(name)?;
        // 이름이 그새 쓰이면 Task가 VM을 만들 때 실패한다.
        if state.cluster.get_by_name::<VmSpec>(name)?.is_some() {
            return Err(ApiError::conflict(
                "name_taken",
                format!("VM {name:?} already exists"),
            ));
        }
    }
    let mut made_at = None;
    let (snapshot, spec) = match &req.snapshot {
        Some(key) => {
            let snapshot = find_snapshot(state, vm, key)?;
            check_ready(&snapshot)?;
            made_at = snapshot.status.created_at;
            // 격리는 지금 것이다(되돌리기와 같다): 볼륨의 종류가 지금 격리를 따른다.
            let spec = VmSpec {
                container: vm.spec.container,
                ..snapshot.spec.vm_spec
            };
            (Some(snapshot.id), spec)
        }
        None => (None, vm.spec.clone()),
    };
    // 막은 VM의 지금 상태로 막히지 않은 VM을 만들지 않는다(계획 203). 의심 앞의 스냅샷은 복구하는 데 쓴다.
    let distrust = crate::ransomware::distrust_after(&state.cluster, vm.id)?;
    let trusted = |at: u64| distrust.is_none_or(|after| at <= after);
    if !made_at.is_some_and(trusted) {
        crate::ransomware::refuse_contained(&state.cluster, vm, "cloning it")?;
    }
    // 스냅샷을 고르지 않았으면 전원과 상관없이 임시 스냅샷을 찍어 거기서 복제한다(계획 157). 템플릿은 스냅샷이 없고 늘 꺼져
    // 있다. 스냅샷을 찍을 수 없는 VM(raw 디스크, 로컬 디스크 복제 중, 옛 노드가 있음)도 꺼져 있으면 지금 상태에서 복제한다.
    let auto_snapshot = if snapshot.is_some() || vm.spec.template {
        false
    } else {
        match check_auto_snapshot(state, principal, vm) {
            Ok(()) => true,
            Err(_) if is_stopped(vm) => false,
            Err(e) => return Err(e),
        }
    };
    if req.linked == Some(true) && (!vm.spec.template || snapshot.is_some()) {
        return Err(ApiError::bad_request(LINKED_ONLY_FROM_TEMPLATES));
    }
    let node = template_node(state, vm);
    let target = match &req.pool {
        Some(name) => {
            let pool = state
                .cluster
                .get_by_name::<StoragePoolSpec>(name)?
                .ok_or_else(|| ApiError::bad_request(format!("storage pool {name:?} not found")))?;
            check_pool_on(state, &pool, node, || {
                format!(
                    "storage pool {name:?} is not available on the node holding VM {:?}",
                    vm.name
                )
            })?;
            Some(pool)
        }
        None => None,
    };
    let mut disks = Vec::with_capacity(spec.disks.len());
    for disk in &spec.disks {
        let Some(volume) = state.cluster.get_by_name::<VolumeSpec>(&disk.volume)? else {
            return Err(ApiError::bad_request(format!(
                "volume {:?} not found",
                disk.volume
            )));
        };
        let pool = state
            .cluster
            .get_by_name::<StoragePoolSpec>(&volume.spec.pool)?
            .ok_or_else(|| {
                ApiError::bad_request(format!("storage pool {:?} not found", volume.spec.pool))
            })?;
        disks.push((volume, pool));
    }
    if spec.container.is_some() {
        for (_, pool) in &disks {
            crate::containers::check_root_pool(target.as_ref().unwrap_or(pool))?;
        }
    }
    // 모두 연결하라고 했으면 디스크마다 될 수 있어야 한다(Task가 줄에서 기다린 뒤 다시 본다).
    if req.linked == Some(true) {
        for (i, (volume, pool)) in disks.iter().enumerate() {
            if let Some(reason) = unlinkable(i, volume, pool, target.as_ref().unwrap_or(pool)) {
                return Err(ApiError::bad_request(reason));
            }
        }
    }
    if let (Some(flags), Some(p)) = (&req.cpu_flags, principal) {
        crate::cpu::check_flag_privilege(state, p, flags, &spec.cpu.flags)?;
    }
    let overrides = overrides(state, vm, &spec, &req, &disks, target.as_ref(), node)?;
    let overrides = with_k8s_fields(
        overrides,
        &req,
        match principal {
            Some(p) => crate::fence::of(state, p)?,
            None => None,
        }
        .as_ref(),
    )?;
    let source = spec.clone();
    let spec = match &overrides {
        Some(ov) => apply_overrides(&spec, ov).map_err(|e| match e {
            orbivisor_types::template::TemplateError::Invalid(v) => crate::cpu::validation_error(v),
            e => ApiError::bad_request(e.to_string()),
        })?,
        None => spec,
    };
    crate::containers::check_spec(&spec, None)?;
    // 새 VM은 원본 스펙의 NIC를 그대로 가진다(VM 만들기와 같은 검사).
    for nic in spec.nics.iter().filter(|n| n.network != USER_NETWORK) {
        if state
            .cluster
            .get_by_name::<NetworkSpec>(&nic.network)?
            .is_none()
        {
            return Err(ApiError::bad_request(format!(
                "network {:?} not found",
                nic.network
            )));
        }
    }
    check_nic_qos(state, &spec)?;
    check_security_groups(state, &spec)?;
    if let Some(principal) = principal {
        state
            .authz
            .require_new(principal, Privilege::VmCreate, Kind::Vm, spec.folder)?;
    }
    // 배포가 준 GPU 청구: 풀·프로필 규칙(VM 만들기와 같은 검사), 바꾼 청구만 `gpu.use`·`allowed_folders`(물려받으면 보지 않는다)
    if req.gpus.is_some() {
        let pools = state.cluster.list::<orbivisor_types::gpu::GpuPoolSpec>()?.1;
        orbivisor_types::gpu::request::validate_vm(&spec, |name| {
            pools.iter().find(|p| p.name == name).map(|p| &p.spec)
        })
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    }
    if let Some(principal) = principal {
        crate::vms::check_gpu_use(state, principal, &spec, Some(&source))?;
        crate::vms::check_node_group_use(state, principal, &spec, Some(&source))?;
        // 전용 CPU·hugepages VM을 만들면 새 폴더의 `vm.dedicated`(원본에서 물려받아도, 계획 64)
        crate::numa::require_privilege(
            state,
            principal,
            orbivisor_types::numa::uses_host_resources(&spec),
            spec.folder,
        )?;
        crate::containers::check_privilege(state, principal, &spec, None)?;
        crate::shares::check_vm(state, principal, &spec, None)?;
        state
            .authz
            .require_networks(principal, spec.nics.iter().map(|n| n.network.as_str()))?;
        // 복제본이 원본(템플릿)의 허용 주소를 가져오면 그 네트워크의 `network.config`(계획 139-2 — 새 VM이라 물려받아도 본다)
        crate::vms::check_allowed_addresses(state, principal, &spec, None)?;
    }
    // 준 SDN 주소(계획 65 §12)는 권한을 본 뒤에 미리 본다(리뷰 1 I-2, Task가 만들 때 다시 본다).
    crate::ipam::check_requested(
        &state.cluster,
        &spec,
        &req.ips,
        &crate::ipam::readable(state, principal),
        crate::ipam::chooses_any_ip(state, principal),
    )?;
    if let Some(principal) = principal {
        match &target {
            Some(pool) => state.authz.require_pool(principal, &pool.name)?,
            None => {
                for (_, pool) in &disks {
                    state.authz.require_pool(principal, &pool.name)?;
                }
            }
        }
    }
    // 폴더 할당량: 새 VM은 템플릿이 아니고 디스크는 원본 크기(배포가 늘리면 그 크기, 연결 복제도 가상 크기)다.
    let grown = overrides
        .as_ref()
        .map(|o| o.disks.clone())
        .unwrap_or_default();
    let bytes = disks.iter().enumerate().fold(0u64, |sum, (i, (v, _))| {
        let size = grown.get(i).copied().flatten().unwrap_or(0);
        sum.saturating_add(size.max(v.spec.size_bytes))
    });
    let new_vm = VmSpec {
        template: false,
        ..spec.clone()
    };
    crate::quota::precheck(
        &state.cluster,
        crate::quota::Change::Vm {
            replaces: None,
            folder: spec.folder,
            usage: orbivisor_types::folder::FolderUsage::of_vm(&new_vm, bytes),
            count: 1 + req.more.len() as u64,
        },
    )?;
    let how = match (vm.spec.template && snapshot.is_none(), req.linked) {
        (true, Some(false)) => " (full)",
        (true, _) => " (linked)",
        (false, _) => "",
    };
    let names = match req.more.last() {
        Some(last) => format!("{} … {last} ({} VMs)", req.name, 1 + req.more.len()),
        None => req.name.clone(),
    };
    let mut detail = format!("vm clone {} -> {names}{how}", vm.name);
    // 복제가 바꾼 CPU 모델·플래그(별칭에서 고정한 이름 포함, 리뷰 2 #7)
    let from = req
        .cpu_model
        .as_ref()
        .filter(|m| **m != spec.cpu.model)
        .map(|m| m.to_string());
    if let Some(cpu) = crate::cpu::audit_cpu(&spec.cpu, Some(&source.cpu), from.as_deref()) {
        detail.push_str(&format!(" {cpu}"));
    }
    if let Some(numa) = orbivisor_types::numa::audit(&spec, Some(&source)) {
        detail.push_str(&format!(" {numa}"));
    }
    // 확인한 폴더를 Task에 못 박는다: 줄에서 기다리는 사이 원본이 옮겨져도 복제본은 확인한 폴더에 든다(리뷰 1).
    // 루트면 비워 두고 Task가 루트에 둔다.
    let overrides = match spec.folder {
        Some(folder) => {
            let mut ov = overrides.unwrap_or_default();
            ov.folder = Some(folder);
            Some(ov)
        }
        None => overrides,
    };
    let op = TaskOp::VmClone {
        name: req.name,
        snapshot,
        pool: req.pool,
        linked: req.linked,
        overrides: overrides.map(Box::new),
        auto_snapshot,
        more: req.more,
    };
    Ok((op, node, detail))
}

/// 여러 대 복제(계획 162)의 이름 수·겹침과, 한 대에만 맞는 값이 없는지
fn check_many(req: &CloneRequest) -> Result<(), ApiError> {
    use orbivisor_types::vm_batch::MAX_BATCH;
    if req.more.len() >= MAX_BATCH {
        return Err(ApiError::bad_request(format!(
            "more: at most {MAX_BATCH} clones at a time"
        )));
    }
    let mut seen = std::collections::BTreeSet::from([&req.name]);
    if let Some(name) = req.more.iter().find(|n| !seen.insert(n)) {
        return Err(ApiError::bad_request(format!(
            "more: {name:?} is given more than once"
        )));
    }
    let one_vm = |what: &str| {
        Err(ApiError::bad_request(format!(
            "{what} fits only one VM; leave it out to make several clones"
        )))
    };
    if req.ips.iter().any(|ips| !ips.is_empty()) {
        return one_vm("ips");
    }
    if let Some(ci) = &req.cloud_init {
        if ci.hostname.is_some() {
            return one_vm("cloud_init.hostname");
        }
        let fixed = |c: &Option<IpConfig>| matches!(c, Some(IpConfig::Static { .. }));
        if ci.networks.iter().any(|n| fixed(&n.ipv4) || fixed(&n.ipv6)) {
            return one_vm("a static address in cloud_init.networks");
        }
    }
    Ok(())
}

/// 복제가 쓸 임시 스냅샷(메모리 없음)을 찍을 수 있는지
fn check_auto_snapshot(
    state: &AppState,
    principal: Option<&Principal>,
    vm: &Vm,
) -> Result<(), ApiError> {
    require_feature(&state.cluster, orbivisor_types::node::CLONE_SNAPSHOT)?;
    // 울타리 토큰(계획 88)은 울타리 밖의 원본을 읽을 수만 있다: 스냅샷은 도는 게스트를 잠깐 멈춘다.
    if let Some(p) = principal {
        let fence = crate::fence::of(state, p)?;
        crate::fence::require_inside(fence.as_ref(), &format!("VM {:?}", vm.name), &vm.labels)?;
    }
    crate::shared_disks::refuse_shared(vm, "cloning")?;
    plan_create(state, vm, Some(false), false).map(|_| ())
}

/// 원본 스펙 `spec`에 적용할 배포 요청의 덮어쓰기(계획 58 §6). 바꾸는 것이 없으면 `None`(계획 57과 같은 Task). `node`는 있어야 하고(400) 위트니스가
/// 아니며(409 `node_unavailable`) 새 디스크가 닿아야 한다: 공유 풀이면 그 노드에서 쓸 수 있고, 로컬 풀이면 Task
/// 노드(`task_node`, 복제 볼륨을 만드는 노드)여야 한다(400). 디스크 크기는 원본보다 작으면(400) 안 되고 512의
/// 배수다. cloud-init 평문 비밀번호는 SHA-512 crypt로 바꾸고 `********`는 원본 것을 그대로 둔다(칸을 뺀다).
fn overrides(
    state: &AppState,
    vm: &Vm,
    spec: &VmSpec,
    req: &CloneRequest,
    disks: &[(Volume, StoragePool)],
    target: Option<&StoragePool>,
    task_node: Uuid,
) -> Result<Option<CloneOverrides>, ApiError> {
    let node = match &req.node {
        Some(key) => {
            let found = match Uuid::try_parse(key) {
                Ok(id) => state.cluster.get::<NodeSpec>(id)?,
                Err(_) => state.cluster.get_by_name::<NodeSpec>(key)?,
            };
            Some(found.ok_or_else(|| ApiError::bad_request(format!("node {key:?} not found")))?)
        }
        None => None,
    };
    let mut cloud_init = req.cloud_init.clone();
    if let Some(ci) = cloud_init.as_mut() {
        match ci.password.as_deref() {
            Some(PASSWORD_MASK) => ci.password = None,
            Some(p) if !is_crypt_hash(p) => ci.password = Some(crypt_password(p)),
            _ => {}
        }
    }
    let ov = CloneOverrides {
        node: node.as_ref().map(|n| n.id),
        vcpus: req.vcpus,
        memory_mib: req.memory_mib,
        nics: req.nics.clone(),
        ips: req.ips.clone(),
        disks: req.disks.clone(),
        cloud_init,
        start: req.start,
        folder: req.folder,
        cpu_model: req.cpu_model.clone(),
        cpu_flags: req.cpu_flags.clone(),
        cpu_policy: req.cpu_policy,
        cpu_thread_policy: req.cpu_thread_policy,
        cpu_emulator: req.cpu_emulator,
        numa: req.numa.clone(),
        no_numa: req.no_numa,
        hugepages: req.hugepages,
        no_hugepages: req.no_hugepages,
        gpus: req.gpus.clone(),
        // 계획 88의 레이블·scsi 컨트롤러는 울타리와 함께 `with_k8s_fields`가 넣는다.
        ..CloneOverrides::default()
    };
    if ov.is_empty() {
        return Ok(None);
    }
    // instance-id = VM id(계획 88-4)는 옛 노드가 풀지 못한다.
    if ov
        .cloud_init
        .as_ref()
        .is_some_and(|c| !c.instance_id.is_content())
    {
        require_feature(&state.cluster, K8S_INTEGRATION)?;
    }
    // NIC 주소(계획 65)는 옛 노드가 풀지 못한다(검증보다 먼저).
    if !ov.ips.is_empty() {
        require_feature(&state.cluster, orbivisor_types::node::SDN)?;
    }
    // CPU 정책·vNUMA·hugepages(계획 64)는 옛 노드가 풀지 못한다(검증보다 먼저).
    if !ov.numa_overrides().is_empty() {
        require_feature(&state.cluster, orbivisor_types::node::NUMA)?;
    }
    let mut ov = ov;
    // CPU 모델·플래그(계획 63): 옛 노드가 풀지 못하고, 별칭은 버전 모델로 고정한다.
    if ov.cpu_model.is_some() || ov.cpu_flags.is_some() {
        let mut cpu = spec.cpu.clone();
        if let Some(m) = &ov.cpu_model {
            cpu.model = m.clone();
        }
        if let Some(f) = &ov.cpu_flags {
            cpu.flags = f.clone();
        }
        crate::cpu::require_cpu_feature(&state.cluster, &cpu.model, &cpu.flags)?;
        orbivisor_types::cpu::validate_flags(&cpu.flags).map_err(crate::cpu::cpu_error)?;
        let inv = crate::scheduler::Inventory::load(&state.cluster)?;
        let pinned = crate::cpu::check_cpu(&inv, spec.machine.arch(), &cpu, Some(&spec.cpu))?;
        if ov.cpu_model.is_some() {
            ov.cpu_model = Some(pinned.model);
        }
    }
    if let Some(size) = ov.disks.iter().flatten().find(|s| *s % 512 != 0) {
        return Err(ApiError::bad_request(format!(
            "disks: {size} bytes is not a multiple of 512"
        )));
    }
    let sizes: Vec<u64> = disks.iter().map(|(v, _)| v.spec.size_bytes).collect();
    grown_disks(&ov, &sizes).map_err(|e| ApiError::bad_request(e.to_string()))?;
    if let Some(node) = &node {
        check_not_witness(node)?;
        let what = if vm.spec.template { "template" } else { "VM" };
        for (_, source) in disks {
            let pool = target.unwrap_or(source);
            let reaches = if is_shared(pool) {
                pool_usable_on(pool, node)
            } else {
                node.id == task_node
            };
            if reaches {
                continue;
            }
            let mut message = format!(
                "node {:?} cannot reach pool {:?} of {what} {:?}",
                node.name, pool.name, vm.name
            );
            if !is_shared(pool)
                && let Some(here) = state.cluster.get::<NodeSpec>(task_node)?
            {
                message.push_str(&format!(
                    "; deploy on node {:?} and migrate the VM",
                    here.name
                ));
            }
            return Err(ApiError::bad_request(message));
        }
        let applied =
            apply_overrides(spec, &ov).map_err(|e| ApiError::bad_request(e.to_string()))?;
        check_node_arch(node, &applied)?;
    }
    Ok(Some(ov))
}

/// VM의 스냅샷 수. VM 삭제를 막는 데 쓴다.
pub(crate) fn count_snapshots(state: &AppState, vm: Uuid) -> Result<usize, ApiError> {
    Ok(snapshots_of(state, vm)?.1.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(backend: PoolBackend) -> StoragePool {
        Resource::new(
            "p",
            StoragePoolSpec {
                backend,
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        )
    }

    #[test]
    fn block_pools_use_block_snapshots_of_their_kind() {
        let dir = pool(PoolBackend::Dir {
            path: "/pools/local".into(),
        });
        let lvm = pool(PoolBackend::LvmThin {
            vg: "vg0".into(),
            thinpool: "tp".into(),
        });
        let zfs = pool(PoolBackend::Zfs {
            dataset: "tank/opl".into(),
        });
        assert_eq!(block_snapshot_kind(&dir), None);
        assert_eq!(block_snapshot_kind(&lvm), Some("lvm-thin"));
        assert_eq!(block_snapshot_kind(&zfs), Some("zfs"));
        let rbd = pool(PoolBackend::Rbd {
            pool: "rbd".into(),
            namespace: None,
            user: None,
            conf: None,
        });
        assert_eq!(block_snapshot_kind(&rbd), Some("rbd"));
        // 공유 LVM 풀은 스냅샷이 없다.
        let shared = pool(PoolBackend::LvmShared {
            vg: "san".into(),
            iscsi: None,
            nvme: None,
        });
        assert_eq!(block_snapshot_kind(&shared), None);
        assert!(!uses_block_snapshots(&dir));
        assert!(uses_block_snapshots(&zfs));
    }
}
