//! VM 생성·수정·삭제와 동작(start, stop, reboot).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::ai::AiWarning;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::cloud_init::{PASSWORD_MASK, is_crypt_hash};
use orbivisor_types::crypt::{CRYPT_SALT_CHARS, sha512_crypt};
use orbivisor_types::disk_key::Purpose;
use orbivisor_types::hotplug;
use orbivisor_types::network::{Network, NetworkSpec, USER_NETWORK};
use orbivisor_types::node::{
    AI_ASSISTANT, DISK_ATTACH, DISK_IDS, FAST_HA, FOLDERS, GUEST_AGENT, GUEST_WATCH_APP,
    HA_LIVE_ENABLE, HA_PLACEMENT, HOTPLUG, INSTALL_MEDIA, MEMORY_RECLAIM, NODE_REPLICATION, Node,
    NodeSpec, PLACEMENT, TEMPLATES, VTPM, ha_capable,
};
use orbivisor_types::placement::PlacementRuleSpec;
use orbivisor_types::recovery_check::drop_test_labels;
use orbivisor_types::resource::{
    Kind, MigratedFrom, Resource, ResourceSpec, keep_migrated_from, set_migrated_from,
};
use orbivisor_types::security_group::SecurityGroupSpec;
use orbivisor_types::storage::{
    Volume, VolumeContent, VolumePhase, VolumeSpec, is_shared, pool_usable_on,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::{
    Arch, CdromSpec, HaState, MacAddr, MachineType, PowerState, RunningHardware, ValidationError,
    Vm, VmHa, VmHaStatus, VmPhase, VmSpec, VmStatus,
};
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::cluster::{missing_feature, require_feature};
use crate::error::{ApiError, Json, Query};
use crate::placement::{Assign, hard_violations};
use crate::replication::start_replication;
use crate::resources::{
    CreateRequest, MigratedFromQuery, UpdateRequest, check_name, if_match, lookup,
};
use crate::revision::{TASK, WARNING};
use crate::scheduler::{
    HaCapacity, Inventory, RoomNeed, ScheduleError, cpu_receives, cpu_starts, disk_moves,
    gpu_starts, ha_capacity, host_cpu_lacks, host_cpu_warning, migration_fits, migration_moves,
    numa_receives, numa_starts, override_pools, room_receives, room_starts, schedule_with,
};
use crate::score::{self, Scorer};
use crate::snapshots::{
    check_no_hotplug_task, check_no_migration, check_no_revert_task, check_no_snapshot_task,
    check_no_untemplate_task, check_not_busy, check_not_migrating, check_not_restoring,
    check_settled, count_snapshots,
};
use crate::state::AppState;
use crate::tasks::create_task;
use crate::vm_firmware::{check_no_firmware_reset_task, check_secure_boot_change, check_tpm_state};
use crate::volumes::{clone_names, linked_clones, template_in_use_message};

/// 원하는 상태도 실제 상태도 꺼져 있다. 삭제와 노드·디스크 변경은 이때만 할 수 있다.
pub(crate) fn is_stopped(vm: &Vm) -> bool {
    vm.spec.power == PowerState::Stopped
        && matches!(vm.status.phase, VmPhase::Stopped | VmPhase::Failed)
}

/// VM `vm`이 볼륨 `volume`(이름)을 쓰는지: 스펙의 디스크·CD-ROM 매체이거나, 도는 QEMU에 아직 붙은 디스크·매체
/// (`status.hardware` — 스펙에서 뺐지만 게스트가 아직 내려 주지 않은 디스크, 아직 빼지 못한 매체)다.
pub(crate) fn vm_uses_volume(vm: &Vm, volume: &str) -> bool {
    let in_cdrom = |cdroms: &[CdromSpec]| cdroms.iter().any(|c| c.iso.as_deref() == Some(volume));
    vm.spec.disks.iter().any(|d| d.volume == volume)
        || in_cdrom(&vm.spec.cdroms)
        || vm
            .status
            .hardware
            .as_ref()
            .is_some_and(|hw| hw.disks.iter().any(|d| d.volume == volume) || in_cdrom(&hw.cdroms))
}

/// 볼륨 `volume`을 VM `vm`이 써서 다룰 수 없다(409 `volume_in_use`). 스펙의 디스크면 `attached` 문구, 떼는 중인
/// 디스크면 `vm hotplug`나 재시작을 알린다.
pub(crate) fn volume_in_use(vm: &Vm, volume: &str, attached: String) -> ApiError {
    let message = if vm.spec.disks.iter().any(|d| d.volume == volume) {
        attached
    } else {
        format!(
            "volume {volume:?} is still being released by VM {:?}; run `vm hotplug` or restart the VM",
            vm.name
        )
    };
    ApiError::conflict("volume_in_use", message)
}

fn vm_running(vm: &Vm, what: &str) -> ApiError {
    ApiError::conflict(
        "vm_running",
        format!(
            "cannot {what} VM {:?} while it is running; stop it first",
            vm.name
        ),
    )
}

/// 템플릿에 할 수 없는 동작의 409 `vm_is_template`(계획 58 §3)
pub(crate) fn vm_is_template(name: &str) -> ApiError {
    ApiError::conflict(
        "vm_is_template",
        format!("VM {name:?} is a template; deploy a VM from it or convert it back"),
    )
}

/// 템플릿이면 409 `vm_is_template`: 켜기·재시작·마이그레이션·복제(계획 55)·스냅샷 만들기·CD 넣기를 막는다.
pub(crate) fn check_not_template(vm: &Vm) -> Result<(), ApiError> {
    if vm.spec.template {
        return Err(vm_is_template(&vm.name));
    }
    Ok(())
}

/// 템플릿 스펙의 규칙(계획 58 §3): 켤 수 없고(409 `vm_is_template`), HA·복제 대상·스냅샷 예약을 가질 수 없으며(400),
/// 디스크가 연결 복제가 아니다(400 — 사슬은 1단). 볼륨이 있는지·준비됐는지는 [`prepare`]가 본다.
fn check_template_spec(name: &str, spec: &VmSpec, inv: &Inventory) -> Result<(), ApiError> {
    if spec.power == PowerState::Running {
        return Err(vm_is_template(name));
    }
    for (field, set) in [
        ("ha", spec.ha.is_some()),
        ("replication", !spec.replication.is_empty()),
        ("snapshot_schedule", spec.snapshot_schedule.is_some()),
    ] {
        if set {
            return Err(ApiError::bad_request(format!(
                "a template cannot have {field}; remove it first"
            )));
        }
    }
    for disk in &spec.disks {
        if inv
            .volumes
            .iter()
            .any(|v| v.name == disk.volume && v.spec.base.is_some())
        {
            return Err(ApiError::bad_request(format!(
                "volume {:?} is a linked clone; flatten it before making a template",
                disk.volume
            )));
        }
    }
    Ok(())
}

/// 템플릿 디스크의 모양(볼륨·버스·개수). 템플릿인 동안 바꿀 수 없다(형식은 볼륨에 있다).
fn disk_layout(spec: &VmSpec) -> Vec<(&str, orbivisor_types::vm::DiskBus)> {
    spec.disks
        .iter()
        .map(|d| (d.volume.as_str(), d.bus))
        .collect()
}

/// hard 배치 규칙 때문에 놓을 노드가 없으면 409 `placement_rule`(`details.rules`에 어긴 규칙 이름)
pub(crate) fn placement_rule(message: String, rules: Vec<String>) -> ApiError {
    let mut e = ApiError::conflict("placement_rule", message);
    e.details = Some(serde_json::json!({ "rules": rules }));
    e
}

/// 노드를 고르지 못한 VM의 409: [`schedule_error`]에 더해 `no_node`면 노드마다 맞지 않는 까닭(이 VM 아키텍처의 위트니스
/// 아닌 노드)을 문구 끝과 `details.nodes`에 붙인다 — 예: CPU 모델을 켤 수 있는 노드가 없음(계획 63).
///
/// 계획 93-6: 자리가 없어 거절했으면 리더의 전원 관리자에 알린다(대기 노드를 깨움 — [`crate::power_manager::record_shortfall`]).
fn no_node_error(state: &AppState, vm: &Vm, inv: &Inventory, e: ScheduleError) -> ApiError {
    let mut err = schedule_error(e);
    if err.code != "no_node" {
        return err;
    }
    if let Some(e) = crate::containers::unavailable(vm, inv, &inv.nodes) {
        return e;
    }
    crate::power_manager::record_shortfall(state, &err.message);
    let arch = vm.spec.machine.arch();
    let reasons: BTreeMap<String, String> = inv
        .nodes
        .iter()
        .filter(|n| !n.spec.witness && n.status.arch == Some(arch))
        .filter_map(|n| {
            crate::scheduler::node_fits(&vm.spec, inv, n)
                .err()
                .map(|why| (n.name.clone(), why))
        })
        .collect();
    if !reasons.is_empty() {
        let list: Vec<&str> = reasons.values().map(String::as_str).collect();
        err.message = format!("{}: {}", err.message, list.join("; "));
        err.details = Some(serde_json::json!({ "nodes": reasons }));
    }
    err
}

/// 노드가 신뢰되지 않아 VM을 켤 수 없다(409 `no_node`). 판정의 까닭은 `details`에도 두어 [`hide_node_reasons`]가 숨길 수 있게 한다.
pub(crate) fn untrusted_node(node: &Node, why: String) -> ApiError {
    let mut e = ApiError::conflict("no_node", why.clone());
    e.details = Some(serde_json::json!({ "nodes": { node.name.as_str(): why } }));
    e
}

/// 루트 `cluster.read`가 없는 사용자에게는 `no_node`의 노드마다 까닭(노드 이름이 든다)을 보이지 않는다 — `/cpu/models`와
/// 같은 규칙(리뷰 1 M2). `insufficient_gpu`는 괄호 속 노드마다 까닭을 뗀다.
pub(crate) fn hide_node_reasons(
    state: &AppState,
    principal: &Principal,
    mut e: ApiError,
) -> ApiError {
    if matches!(e.code, "no_node" | "container_unavailable")
        && e.details.is_some()
        && !crate::cpu::sees_node_names(state, principal)
    {
        e.message = ScheduleError::NoNode.to_string();
        e.details = None;
    }
    // 계획 94: GPU 모자람 글도 노드마다 까닭(노드 이름)을 담는다.
    if e.code == "insufficient_gpu" && !crate::cpu::sees_node_names(state, principal) {
        e.message = e
            .message
            .split_once(" (")
            .map_or(e.message.clone(), |(head, _)| head.to_string());
    }
    e
}

/// 노드 이름을 볼 수 없는 사용자(루트 `cluster.read` 없음)에게는 CPU 까닭의 앞 노드 이름을 감춘다(리뷰 2 #6, `no_node`의
/// [`hide_node_reasons`]와 같은 규칙).
fn cpu_reason(state: &AppState, principal: &Principal, why: String) -> String {
    if crate::cpu::sees_node_names(state, principal) {
        why
    } else {
        orbivisor_reconciler::cpu::without_node_name(&why)
    }
}

/// Raft 장부가 노드의 전용 CPU·hugepages가 모자라 쓰기를 거절했으면(`HostResourcesExceeded` → 409 `no_capacity`의
/// `details.node`) 그 노드
fn host_full(e: &ApiError) -> Option<Uuid> {
    if e.code != "no_capacity" {
        return None;
    }
    let details = e.details.as_ref()?;
    details.get("resource")?;
    details.get("node")?.as_str()?.parse().ok()
}

/// 꺼진 VM을 고정된 노드 `node`에서 켤 수 있는지(CPU 모델·플래그, 전용 CPU·hugepages·NUMA). `full`은 Raft 장부가 방금
/// 자리가 없다고 거절한 노드와 그 문구다.
fn starts_on(
    vm: &Vm,
    inv: &Inventory,
    node: &Node,
    full: Option<&(Uuid, String)>,
) -> Result<(), String> {
    if let Some((id, why)) = full
        && *id == node.id
    {
        return Err(why.replace(&id.to_string(), &format!("{:?}", node.name)));
    }
    // 계획 104 §5: 강화 VM은 강화 노드에서만 켠다(아니면 다른 노드를 고른다).
    if let Some(why) = crate::scheduler::not_hardened(&vm.spec, node) {
        return Err(why);
    }
    // 계획 106 §6: 기밀 VM은 그 기술이 ready이고 자리가 남은 노드에서만 켠다.
    if let Some(why) =
        crate::scheduler::not_confidential(&vm.spec, inv, node, vm.id, &Assign::default())
    {
        return Err(why);
    }
    if let Some(why) =
        crate::scheduler::no_container(&vm.spec, inv, node, vm.id, &Assign::default())
    {
        return Err(why);
    }
    // 계획 105 §3.5·205: 호스트 신뢰 enforce거나 VM이 요구하면 신뢰된 노드에서만 켠다.
    if let Some(why) = inv.not_trusted(&vm.spec, node) {
        return Err(why);
    }
    // 계획 107 §5.3: 내장 DHCP NIC가 있는 VM은 `kernel-dhcp`를 알리는 노드에서만 켠다.
    if let Some(why) = crate::scheduler::no_kernel_dhcp(&vm.spec, inv, node) {
        return Err(why);
    }
    cpu_receives(vm, inv, node)?;
    numa_receives(vm, inv, node)
}

/// 스케줄러가 노드를 고르지 못함: 노드 조건이면 409 `no_node`, hard 규칙이면 409 `placement_rule`
fn schedule_error(e: ScheduleError) -> ApiError {
    let message = e.to_string();
    match e {
        ScheduleError::NoNode => ApiError::conflict("no_node", message),
        ScheduleError::InsufficientGpu(_) => ApiError::conflict("insufficient_gpu", message),
        ScheduleError::PlacementRule(rules) => placement_rule(message, rules),
    }
}

/// HA 용량 예약을 넘으면 409 `ha_capacity`(`details`에 MiB 단위 셈)
pub(crate) fn ha_capacity_error(vm: &Vm, c: HaCapacity) -> ApiError {
    let free = c.capacity_mib.saturating_sub(c.reserve_mib + c.used_mib);
    let scope = c
        .group
        .as_ref()
        .map(|g| format!(" in node group {g:?}"))
        .unwrap_or_default();
    let mut e = ApiError::conflict(
        "ha_capacity",
        format!(
            "starting HA VM {:?} ({} MiB) would use capacity reserved for HA recovery{scope}: {free} MiB left of {} MiB ({} MiB reserved, {} MiB used)",
            vm.name, c.need_mib, c.capacity_mib, c.reserve_mib, c.used_mib
        ),
    );
    let mut details = serde_json::json!({
        "capacity_mib": c.capacity_mib,
        "reserve_mib": c.reserve_mib,
        "used_mib": c.used_mib,
        "need_mib": c.need_mib,
    });
    // 클러스터 예약이면 칸을 두지 않는다(전과 같은 모양).
    if let Some(group) = c.group {
        details["group"] = group.into();
    }
    e.details = Some(details);
    e
}

/// 이 VM을 켜도 HA 용량 예약이 남는지 본다(아니면 409 `ha_capacity`).
fn check_ha_capacity(state: &AppState, inv: &Inventory, vm: &Vm) -> Result<(), ApiError> {
    let settings = crate::settings::current(&state.cluster)?.spec;
    ha_capacity(inv, &settings, vm).map_err(|c| {
        let e = ha_capacity_error(vm, c);
        // 계획 93-6: HA 예약이 모자라면 대기 노드를 깨운다.
        crate::power_manager::record_shortfall(state, &e.message);
        e
    })
}

/// 저장하기 전에 VM의 spec을 검증하고 채운다: 빠진 MAC 할당, 참조 확인, 필요하면 노드 배치.
/// `vm`은 저장할 모양이다(id·이름·레이블은 배치 규칙에 쓰고, 자기 자신의 MAC과 디스크는 충돌로 보지 않는다).
/// 노드를 고를 때 `scorer`의 부하 점수를 쓴다.
pub(crate) fn prepare(state: &AppState, vm: &mut Vm, scorer: &Scorer) -> Result<(), ApiError> {
    prepare_with(state, vm, scorer, &Planned::default())
}

/// 아직 만들지 않은 것(계획 71 미리 확인 `POST /vm-checks`): 만들 볼륨(준비된 볼륨으로 본다)과 배치 규칙. 만들기·고치기는
/// 빈 것으로 [`prepare`]를 부른다.
#[derive(Debug, Default)]
pub(crate) struct Planned {
    pub volumes: Vec<Volume>,
    pub rules: Vec<orbivisor_types::placement::PlacementRule>,
    /// 아직 만들지 않은 다른 VM(계획 124 묶음 미리 보기의 앞 대 — MAC·주소·놓일 노드를 쓴 것으로 본다)
    pub vms: Vec<Vm>,
    /// `volumes` 가운데 만들 노드를 아직 고르지 않은 것([`Inventory::unplaced`])
    pub unplaced: BTreeSet<Uuid>,
    /// 미리 확인이다: 평문 cloud-init 비밀번호를 해시하지 않는다(저장하지 않으니 검증만 하면 된다 — 리뷰 1 4).
    pub preview: bool,
    /// 시스템이 만드는 VM이다: 사용자가 적을 수 없는 `appliance`(계획 178)를 받는다.
    pub system: bool,
}

/// [`prepare`]를 `planned`를 얹은 목록으로 돈다(검사는 같다).
pub(crate) fn prepare_with(
    state: &AppState,
    vm: &mut Vm,
    scorer: &Scorer,
    planned: &Planned,
) -> Result<(), ApiError> {
    let id = vm.id;
    let spec = &mut vm.spec;
    let mut inv = Inventory::load(&state.cluster)?;
    inv.volumes.extend(planned.volumes.iter().cloned());
    inv.rules.extend(planned.rules.iter().cloned());
    inv.vms.extend(planned.vms.iter().cloned());
    inv.unplaced.clone_from(&planned.unplaced);
    let inv = inv;
    let others = inv.vms.iter().filter(|v| v.id != id);

    let mut used: BTreeSet<MacAddr> = others
        .clone()
        .flat_map(|v| v.spec.nics.iter().filter_map(|n| n.mac))
        .collect();
    for nic in &spec.nics {
        if let Some(mac) = nic.mac
            && !used.insert(mac)
        {
            return Err(ApiError::conflict(
                "mac_in_use",
                format!("MAC address {mac} is already in use"),
            ));
        }
    }
    for nic in spec.nics.iter_mut().filter(|n| n.mac.is_none()) {
        let mac = std::iter::repeat_with(MacAddr::generate)
            .find(|m| !used.contains(m))
            .expect("random MACs eventually differ");
        used.insert(mac);
        nic.mac = Some(mac);
    }
    // CD-ROM 드라이브와 cloud-init은 옛 노드가 풀지 못한다.
    if !spec.cdroms.is_empty() || spec.cloud_init.is_some() {
        require_feature(&state.cluster, INSTALL_MEDIA)?;
    }
    // 템플릿 표시는 옛 노드가 풀지 못한다(계획 58).
    if spec.template {
        require_feature(&state.cluster, TEMPLATES)?;
    }
    // TPM·Secure Boot와 게스트 에이전트는 옛 노드가 풀지 못한다(계획 59).
    if spec.tpm || spec.secure_boot {
        require_feature(&state.cluster, VTPM)?;
    }
    if spec.guest_agent.is_some() {
        require_feature(&state.cluster, GUEST_AGENT)?;
    }
    // 자동 설치·에이전트 종류(계획 96)는 옛 노드가 풀지 못한다.
    if spec.guest_agent.is_some_and(|g| g.uses_guest_tools()) {
        require_feature(&state.cluster, orbivisor_types::node::GUEST_TOOLS)?;
    }
    // 디스크 serial·WWN·scsi 버스·디스크 컨트롤러는 옛 노드가 풀지 못한다(계획 88).
    if spec.uses_disk_ids() {
        require_feature(&state.cluster, DISK_IDS)?;
    }
    if spec.uses_disk_attach() {
        require_feature(&state.cluster, DISK_ATTACH)?;
    }
    // 게스트 OS(Windows on Arm의 장치)는 옛 노드가 풀지 못한다.
    if spec.guest_os.is_some() {
        require_feature(&state.cluster, orbivisor_types::node::GUEST_OS)?;
    }
    // instance-id = VM id(계획 88-4)는 옛 노드가 풀지 못한다.
    if spec
        .cloud_init
        .as_ref()
        .is_some_and(|c| !c.instance_id.is_content())
    {
        require_feature(&state.cluster, orbivisor_types::node::K8S_INTEGRATION)?;
    }
    // 강화 VM(계획 104)은 옛 노드가 풀지 못한다(검증보다 먼저).
    if spec.hardened {
        require_feature(&state.cluster, orbivisor_types::node::HARDENED_VM)?;
    }
    // 기밀 VM(계획 106)은 옛 노드가 풀지 못한다(검증보다 먼저).
    if spec.confidential.is_some() {
        require_feature(&state.cluster, orbivisor_types::node::CONFIDENTIAL_VM)?;
    }
    crate::containers::require_containers(&state.cluster, spec)?;
    // 부하 분산 프록시(계획 178)는 부하 분산기만 만들고 바꾸지 않는다. 옛 노드가 풀지 못한다.
    if let Some(stored) = inv.vms.iter().find(|v| v.id == id) {
        crate::lb_proxy::refuse_managed(stored)?;
    }
    if spec.appliance.is_some() {
        if !planned.system {
            return Err(ApiError::bad_request(
                "appliance is set by the system; create a load balancer with proxy instead",
            ));
        }
        require_feature(&state.cluster, orbivisor_types::node::LB_PROXY)?;
    }
    // 무중단 이중화(계획 177)는 옛 노드가 풀지 못한다.
    if spec.ft.is_some() {
        require_feature(&state.cluster, orbivisor_types::node::VM_FT)?;
    }
    // `host`·`max` 밖의 CPU 모델과 플래그는 옛 노드가 풀지 못한다(계획 63, 검증보다 먼저).
    crate::cpu::require_cpu_feature(&state.cluster, &spec.cpu.model, &spec.cpu.flags)?;
    // CPU 정책·vNUMA·hugepages는 옛 노드가 풀지 못한다(계획 64, 검증보다 먼저).
    crate::numa::require_numa_feature(&state.cluster, spec)?;
    // NIC 주소와 SDN NIC(계획 65)는 옛 노드가 풀지 못한다(검증보다 먼저).
    let sdn_nic = |n: &orbivisor_types::vm::NicSpec| {
        inv.networks
            .iter()
            .any(|net| net.name == n.network && net.spec.is_sdn())
    };
    if spec.nics.iter().any(|n| !n.ips.is_empty() || sdn_nic(n)) {
        require_feature(&state.cluster, orbivisor_types::node::SDN)?;
    }
    // 커널 네트워크 NIC 주소(계획 107 §4)는 옛 노드가 뜻을 모른다.
    if spec.nics.iter().any(|n| !n.ips.is_empty() && !sdn_nic(n)) {
        require_feature(&state.cluster, orbivisor_types::node::KERNEL_IPAM)?;
    }
    check_nic_queues(state, spec)?;
    // 예약 스냅샷의 시각은 옛 노드가 풀지 못한다(검증보다 먼저).
    if (spec.snapshot_schedule.as_ref()).is_some_and(|s| s.time.is_some()) {
        require_feature(&state.cluster, orbivisor_types::node::SNAPSHOT_TIME)?;
    }
    // 허용 주소(계획 139-2)는 옛 노드가 풀지 못한다(NIC의 모르는 칸 — 검증보다 먼저).
    if spec.nics.iter().any(|n| !n.allowed_addresses.is_empty()) {
        require_feature(&state.cluster, orbivisor_types::node::NIC_ALLOWED_ADDRESSES)?;
    }
    // NIC 주소는 표준 꼴로 저장한다(IPv4 대응 IPv6 → IPv4, 리뷰 1 I-3).
    spec.nics
        .iter_mut()
        .flat_map(|n| n.ips.iter_mut())
        .for_each(|ip| *ip = ip.to_canonical());
    // 핫플러그 상한은 준 그대로 둔다(지금 값과 같아도): 상한까지 늘린 VM이 상한을 잃으면 나중에 줄일 때 상한이
    // 바뀐 것이 되어 다시 켜야 한다.
    spec.validate().map_err(crate::cpu::validation_error)?;
    // 모델·플래그가 노드 카탈로그에 있는지 보고 별칭을 버전 모델로 고정한다(계획 63 §8). 모델이 그대로면 다시 해석하지
    // 않는다.
    let stored_cpu = inv.vms.iter().find(|v| v.id == id).map(|v| &v.spec.cpu);
    spec.cpu.model = crate::cpu::check_cpu(&inv, spec.machine.arch(), &spec.cpu, stored_cpu)?.model;
    // 핫플러그 상한은 옛 노드가 풀지 못한다.
    if spec.cpu.max_vcpus.is_some() || spec.max_memory_mib.is_some() {
        require_feature(&state.cluster, HOTPLUG)?;
    }
    // 보장 메모리(계획 188)는 옛 노드가 풀지 못한다.
    if spec.memory_guarantee_mib.is_some() {
        require_feature(&state.cluster, MEMORY_RECLAIM)?;
    }
    // 복제 대상은 옛 노드가 풀지 못한다.
    if !spec.replication.is_empty() {
        require_feature(&state.cluster, NODE_REPLICATION)?;
    }
    // 기본과 다른 HA 정책은 객체로 저장되어 옛 노드가 VM을 읽지 못한다.
    if spec.ha.as_ref().is_some_and(|ha| *ha != VmHa::default()) {
        require_feature(&state.cluster, HA_PLACEMENT)?;
    }
    // 우선순위·게스트 감시는 계획 50 노드도 풀지 못한다.
    if spec.ha.as_ref().is_some_and(VmHa::uses_fast_ha) {
        require_feature(&state.cluster, FAST_HA)?;
    }
    // 게스트 감시의 건강 검사(계획 158)는 옛 노드가 풀지 못한다.
    if spec.ha.as_ref().is_some_and(VmHa::watches_app) {
        require_feature(&state.cluster, GUEST_WATCH_APP)?;
    }
    // 고정하지 않음(`pinned: false`)이고 노드 그룹도 없으면 쓰지 않아 옛 VM 모양 그대로 둔다. 고정은 옛 노드가 풀지
    // 못한다. 노드 그룹(계획 94)이 없으면 그 세기(`mode`)도 뜻이 없어 버린다.
    spec.placement = spec.placement.take().and_then(|mut p| {
        if p.node_group.is_none() {
            p.mode = Default::default();
        }
        (p.pinned || p.node_group.is_some() || p.trusted_host).then_some(p)
    });
    if spec.placement.is_some() {
        require_feature(&state.cluster, PLACEMENT)?;
    }
    // 신뢰된 노드 요구(계획 205)는 옛 노드가 풀지 못하고, 호스트 신뢰를 켜야 새로 켤 수 있다.
    if spec.placement.as_ref().is_some_and(|p| p.trusted_host) {
        let stored = inv.vms.iter().find(|v| v.id == id);
        let had = stored.and_then(|v| v.spec.placement.as_ref());
        if !had.is_some_and(|p| p.trusted_host) {
            crate::trust_placement::require_host_trust(&state.cluster)?;
        }
    }
    // GPU 청구·이동 정책·게스트 GPU 지표·노드 그룹 배치(계획 94)는 옛 노드가 풀지 못한다(검증보다 먼저).
    if !spec.gpus.is_empty()
        || spec.gpu_policy.is_some()
        || spec.gpu_guest_metrics
        || spec
            .placement
            .as_ref()
            .is_some_and(|p| p.node_group.is_some())
    {
        require_feature(&state.cluster, orbivisor_types::node::GPU)?;
    }
    // GPU 칸 검사(설계 §6.1): 풀이 있는지·프로필 규칙·VM당 vGPU 형식 하나·수동 고정은 노드가 있어야 함·메모리 고정
    orbivisor_types::gpu::request::validate_vm(spec, |name| {
        inv.gpu_pools
            .iter()
            .find(|p| p.name == name)
            .map(|p| &p.spec)
    })
    .map_err(|e| ApiError::bad_request(e.to_string()))?;
    if let Some(group) = spec.placement.as_ref().and_then(|p| p.node_group.as_ref())
        && !inv.node_groups.iter().any(|g| &g.name == group)
    {
        return Err(ApiError::bad_request(format!(
            "node group {group:?} not found"
        )));
    }
    if let Some(group) = spec.ha.as_ref().and_then(|ha| ha.group.as_ref())
        && !inv.groups.iter().any(|g| &g.name == group)
    {
        return Err(ApiError::bad_request(format!(
            "HA group {group:?} not found"
        )));
    }

    for nic in spec.nics.iter().filter(|n| n.network != USER_NETWORK) {
        if !inv.networks.iter().any(|n| n.name == nic.network) {
            return Err(ApiError::bad_request(format!(
                "network {:?} not found",
                nic.network
            )));
        }
    }
    // SDN NIC 주소(계획 65 §9): 검사하고 새 NIC에 채운다.
    let others_list: Vec<&Vm> = others.clone().collect();
    let principal = crate::audit::principal();
    let current = inv.vms.iter().find(|v| v.id == id).map(|v| &v.spec);
    // 주소 전환(계획 128)은 서버만 정한다: 저장된 같은 NIC(MAC·네트워크)의 것과 다르면 버린다 — 요청이 남의 주소를 옛 주소로
    // 적어 포트 보안을 여는 길을 막는다. `PUT`은 뒤에서 `ip_transition::apply`가 다시 정한다.
    for nic in spec.nics.iter_mut() {
        let stored = current
            .and_then(|c| {
                c.nics
                    .iter()
                    .find(|n| n.mac.is_some() && n.mac == nic.mac && n.network == nic.network)
            })
            .and_then(|n| n.ip_transition.as_ref());
        if nic.ip_transition.as_ref() != stored {
            nic.ip_transition = None;
        }
    }
    if !crate::ipam::chooses_any_ip(state, principal.as_ref()) {
        crate::ipam::check_provider_ips(spec, current, &inv.networks)?;
    }
    crate::ipam::assign(
        spec,
        current,
        &others_list,
        &inv.networks,
        &crate::ipam::load_held(&state.cluster)?,
        &crate::ipam::readable(state, principal.as_ref()),
    )?;
    // 허용 주소는 주소 있는 NIC에만(계획 139-2 — IPAM이 채운 뒤)
    spec.check_allowed_addresses_have_ips()
        .map_err(crate::cpu::validation_error)?;
    check_nic_qos(state, spec)?;
    check_security_groups(state, spec)?;
    if spec.template {
        check_template_spec(&vm.name, spec, &inv)?;
    }
    crate::containers::check_spec(spec, inv.vms.iter().find(|v| v.id == id))?;
    let mut disks = BTreeSet::new();
    for disk in &spec.disks {
        if !disks.insert(&disk.volume) {
            return Err(ApiError::bad_request(format!(
                "volume {:?} is attached more than once",
                disk.volume
            )));
        }
        let Some(volume) = inv.volumes.iter().find(|v| v.name == disk.volume) else {
            return Err(ApiError::bad_request(format!(
                "volume {:?} not found",
                disk.volume
            )));
        };
        if volume.spec.content == VolumeContent::Iso {
            return Err(ApiError::bad_request(format!(
                "volume {:?} is an ISO image; attach it as a CD-ROM",
                disk.volume
            )));
        }
        crate::containers::check_volume(spec, volume)?;
        crate::ft_api::check_attach(&inv.vms, volume)?;
        crate::dr::replica::check_volume(&state.cluster, volume)?;
        if volume.status.phase != VolumePhase::Ready {
            return Err(ApiError::conflict(
                "volume_not_ready",
                format!("volume {:?} is still being created", disk.volume),
            ));
        }
        // 공유 볼륨(계획 121)은 여러 VM이 함께 붙인다.
        if volume.spec.shared {
            crate::cluster::require_feature(&state.cluster, orbivisor_types::node::SHARED_DISKS)?;
            if spec.template {
                return Err(ApiError::conflict(
                    "shared_disk",
                    format!("a template cannot have shared volume {:?}", disk.volume),
                ));
            }
        } else if let Some(other) = others.clone().find(|v| vm_uses_volume(v, &disk.volume)) {
            return Err(volume_in_use(
                other,
                &disk.volume,
                format!(
                    "volume {:?} is already attached to VM {:?}",
                    disk.volume, other.name
                ),
            ));
        }
    }
    // 디스크의 공유 표시는 볼륨을 따른다(사용자가 적은 값은 쓰지 않는다 — reconciler·배타 값이 본다).
    for disk in &mut spec.disks {
        disk.shared = inv
            .volumes
            .iter()
            .any(|v| v.name == disk.volume && v.spec.shared);
    }
    // CD 매체는 읽기 전용이라 여러 VM이 같은 ISO를 함께 넣는다("볼륨은 VM 하나" 검사는 디스크만).
    let deleting = deleting_volumes(state, spec)?;
    // 지우는 중인 디스크(계획 127-5 — 남은 데이터를 지우는 동안 볼륨은 준비된 채다)는 붙이지 않는다.
    for disk in &spec.disks {
        if let Some(task) = inv
            .volumes
            .iter()
            .find(|v| v.name == disk.volume)
            .and_then(|v| deleting.get(&v.id))
        {
            return Err(crate::volumes::deleting_error(&disk.volume, *task));
        }
        if let Some(volume) = inv.volumes.iter().find(|v| v.name == disk.volume) {
            crate::volumes::check_not_injecting(state, volume)?;
        }
    }
    for iso in cdrom_isos(spec) {
        let volume = cdrom_volume(&inv, iso)?;
        if let Some(task) = deleting.get(&volume.id) {
            return Err(ApiError::conflict(
                "volume_in_use",
                format!("ISO {iso:?} is being deleted (task {task})"),
            ));
        }
        let pool = inv.pools.iter().find(|p| p.name == volume.spec.pool);
        if (spec.ha_active() || !spec.replication.is_empty()) && !pool.is_some_and(is_shared) {
            return Err(ApiError::bad_request(format!(
                "HA and replicated VMs can use ISOs only from shared pools; ISO {iso:?} is in node-local pool {:?}",
                volume.spec.pool
            )));
        }
    }
    crate::ft_api::check_conflicts(&state.cluster, id, spec, &inv)?;
    let current = inv.vms.iter().find(|v| v.id == id);
    hash_password(spec, current, !planned.preview)?;
    keep_masked_data(spec, current)?;
    // 암호화(계획 103)는 고치기 본문으로 넣거나 바꾸거나 빼지 않는다 — 저장된 값을 둔다(보기는 감싼 DEK를 뺀다). 새 VM은
    // 만드는 쪽(만들기 핸들러·복제)이 채운 값을 둔다. 미리 확인(`POST /vm-checks`)은 요청 꼴(`{}`·`{provider}`)을 그대로
    // 둔다(키를 만들지 않음 — 공급자는 미리 확인이 본다, 계획 104-4).
    match current {
        Some(v) => spec.encryption = v.spec.encryption.clone(),
        None if !planned.preview && spec.encryption.as_ref().is_some_and(|e| e.is_request()) => {
            return Err(ApiError::bad_request(
                "encryption can be asked for only when creating a VM with POST /vms",
            ));
        }
        None => {}
    }
    check_encrypted_disks(spec, &inv)?;
    check_confidential(spec, current.map(|v| &v.spec), &inv)?;
    check_hardened(spec)?;
    check_replication(state, vm, &inv)?;
    // 이미 그 노드에 있는 VM(실행 중이거나 고정된 채 꺼진 VM)의 다른 고치기는 유지보수로 막지 않는다.
    if let Some(node_id) = vm.spec.node {
        let Some(node) = inv.nodes.iter().find(|n| n.id == node_id) else {
            return Err(ApiError::bad_request(format!("node {node_id} not found")));
        };
        check_not_witness(node)?;
        if current.and_then(|v| v.spec.node) != Some(node_id) {
            check_not_in_maintenance(node)?;
        }
        check_ha_capable(node, &vm.spec)?;
        check_node_arch(node, &vm.spec)?;
        check_firewall(node, &vm.spec, &inv.networks)?;
        check_qos_node(node, &vm.spec, &inv.networks)?;
        check_cdrom_node(&inv, node, &vm.spec, current)?;
        if vm.spec.power == PowerState::Running
            && let Some(e) = crate::containers::unavailable(vm, &inv, [node])
            && current
                .is_none_or(|v| v.spec.power != PowerState::Running || v.spec.node != Some(node_id))
        {
            return Err(e);
        }
        // 계획 104 §5: 켜진 채 노드를 준 강화 VM은 강화 노드여야 한다. 계획 106 §6: 기밀 VM은 그 기술이 ready이고 자리가
        // 남은 노드여야 한다. 계획 105 §3.5: 호스트 신뢰 enforce면 신뢰된 노드여야 한다(모두 이미 그 노드에서 도는 VM은
        // 막지 않는다).
        if vm.spec.power == PowerState::Running
            && current
                .is_none_or(|v| v.spec.power != PowerState::Running || v.spec.node != Some(node_id))
            && let Some(why) = crate::scheduler::not_hardened(&vm.spec, node)
                .or_else(|| {
                    crate::scheduler::not_confidential(&vm.spec, &inv, node, id, &Assign::default())
                })
                .or_else(|| {
                    crate::scheduler::no_container(&vm.spec, &inv, node, id, &Assign::default())
                })
                .or_else(|| crate::scheduler::no_kernel_dhcp(&vm.spec, &inv, node))
        {
            return Err(ApiError::conflict("no_node", why));
        }
        if vm.spec.power == PowerState::Running
            && current
                .is_none_or(|v| v.spec.power != PowerState::Running || v.spec.node != Some(node_id))
            && let Some(why) = inv.not_trusted(&vm.spec, node)
        {
            return Err(untrusted_node(node, why));
        }
        // 켜진 채 노드를 준 요청은 hard 배치 규칙도 지켜야 한다. 이미 그 노드에 자리 잡은 VM(실행 중 고치기)은
        // 새 규칙을 어겨도 옮기거나 막지 않는다(위반으로 보인다).
        let placed = current
            .is_some_and(|v| v.spec.power == PowerState::Running && v.spec.node == Some(node_id));
        // 계획 86 리뷰 I2: 켜진 채 그 노드에 두는 VM이 몫을 늘리면(켜진 채 만들기·켜기로 바꾸기·도는 VM의 스펙 늘리기 —
        // 핫플러그든 다음 껐다 켜기든) 그 노드의 오버커밋 한도 안이어야 한다(409 `overcommit_*`). 늘리지 않는 고치기는
        // 넘친 노드(비율을 낮춘 뒤)에서도 막지 않는다.
        if vm.spec.power == PowerState::Running && inv.limits.is_some() {
            let want = RoomNeed::of(vm);
            let had = current
                .filter(|_| placed)
                .map(RoomNeed::of)
                .unwrap_or_default();
            if want.vcpus > had.vcpus
                || want.memory_mib > had.memory_mib
                || want.guaranteed_mib > had.guaranteed_mib
            {
                inv.room_check(node, want, &[id], &Assign::default())
                    .map_err(|r| ApiError::conflict(r.code(), r.to_string()))?;
            }
        }
        // 계획 94: 켜진 채 노드를 준 요청도 GPU 자리·노드 그룹·아끼기를 지켜야 한다.
        if vm.spec.power == PowerState::Running && !placed {
            gpu_starts(vm, &inv, node).map_err(|e| ApiError::conflict(e.code(), e.to_string()))?;
        }
        if vm.spec.power == PowerState::Running && !placed {
            let broken = hard_violations(vm, node, &inv, &Assign::default());
            if !broken.is_empty() {
                return Err(placement_rule(
                    format!(
                        "VM {:?} on node {:?} breaks placement rules: {}",
                        vm.name,
                        node.name,
                        broken.join(", ")
                    ),
                    broken,
                ));
            }
        }
    }
    if vm.spec.power == PowerState::Running && vm.spec.node.is_none() {
        vm.spec.node =
            Some(schedule_with(vm, &inv, scorer).map_err(|e| no_node_error(state, vm, &inv, e))?);
        // 스케줄러가 고른 노드도 복제 대상이면 안 된다.
        if vm
            .spec
            .replication
            .iter()
            .any(|t| Some(t.node) == vm.spec.node)
        {
            return Err(ApiError::bad_request(
                ValidationError::ReplicationOwnNode.to_string(),
            ));
        }
    }
    // 켜진 채 만들거나, 켜진 채로 바꾸거나 메모리를 늘리면 HA 용량 예약을 본다. 이미 켜진 HA VM의 다른
    // 고치기는 예약이 넘친 때(노드 장애 뒤)에도 막지 않는다.
    let started = |v: &Vm| {
        v.spec.power == PowerState::Running
            && v.spec
                .ha
                .as_ref()
                .is_some_and(|ha| ha.state == HaState::Started)
    };
    let adds = current.is_none_or(|c| !started(c) || c.spec.memory_mib < vm.spec.memory_mib);
    if started(vm) && adds {
        check_ha_capacity(state, &inv, vm)?;
    }
    // GPU 할당량은 켤 때 센다(계획 94 §11): 켜진 채 만들기·켜기로 바꾸기·켜진 VM의 GPU 청구 바꾸기
    let running = |v: &Vm| v.spec.power == PowerState::Running;
    if running(vm) && current.is_none_or(|c| !running(c) || c.spec.gpus != vm.spec.gpus) {
        crate::quota::check_gpu_start(&state.cluster, vm.id, &vm.spec)?;
    }
    Ok(())
}

/// 복제 대상(계획 55)이 클러스터에 맞는지: 대상 노드가 있고 위트니스가 아니며(400), VM에 노드 로컬 풀의 디스크가
/// 있고(400) 그 디스크마다 대상 풀(`pool`, 없으면 같은 이름)이 노드 로컬 풀이고 대상 노드에서 쓸 수 있으며(400),
/// 스냅샷과 예약 스냅샷이 없다(409 `replication_unsupported` — 복제본은 스냅샷을 담지 않는다). 복제가 없으면 보지
/// 않는다. 이미 저장된 대상(노드와 풀이 같음)은 다시 보지 않는다 — 대상 노드를 지웠거나 바뀌어도 VM의 다른
/// 고치기를 막지 않게(복제 회차가 그 오류를 알린다).
fn check_replication(state: &AppState, vm: &Vm, inv: &Inventory) -> Result<(), ApiError> {
    let spec = &vm.spec;
    if spec.replication.is_empty() {
        return Ok(());
    }
    let stored = inv
        .vms
        .iter()
        .find(|v| v.id == vm.id)
        .map_or(&[][..], |v| &v.spec.replication[..]);
    let mut targets = Vec::new();
    for target in spec
        .replication
        .iter()
        .filter(|t| !stored.iter().any(|s| s.node == t.node && s.pool == t.pool))
    {
        let Some(node) = inv.nodes.iter().find(|n| n.id == target.node) else {
            return Err(ApiError::bad_request(format!(
                "replication target node {} not found",
                target.node
            )));
        };
        if node.spec.witness {
            return Err(ApiError::bad_request(format!(
                "node {:?} is a witness and cannot hold replicas",
                node.name
            )));
        }
        targets.push((target, node));
    }
    // 공유 풀의 디스크는 대상 노드도 그대로 열므로 복제하지 않는다.
    let local = disk_moves(spec, inv, None);
    if local.is_empty() {
        return Err(ApiError::bad_request(format!(
            "VM {:?} has no disks on node-local pools; replication applies only to them",
            vm.name
        )));
    }
    // 연결 복제 디스크는 복제하지 않는다(계획 58 §9): 복제 마이그레이션 뒤 옛 원본이 기반을 계속 가리킨다.
    for disk in &local {
        let Some(volume) = inv.volumes.iter().find(|v| v.id == disk.volume) else {
            continue;
        };
        if let Some(base) = volume.spec.base {
            let base = inv
                .volumes
                .iter()
                .find(|v| v.id == base)
                .map_or_else(|| base.to_string(), |v| v.name.clone());
            return Err(ApiError::bad_request(format!(
                "volume {:?} is a linked clone of {base:?}; flatten it before enabling replication",
                volume.name
            )));
        }
    }
    for (target, node) in targets {
        for disk in &local {
            let pool = target.pool.as_ref().unwrap_or(&disk.pool);
            let found = inv.pools.iter().find(|p| &p.name == pool);
            if found.is_some_and(is_shared) {
                return Err(ApiError::bad_request(format!(
                    "replica pool {pool:?} is shared; replication needs a node-local pool"
                )));
            }
            let usable = found.is_some_and(|p| pool_usable_on(p, node));
            if !usable {
                let volume = inv
                    .volumes
                    .iter()
                    .find(|v| v.id == disk.volume)
                    .map_or_else(|| disk.volume.to_string(), |v| v.name.clone());
                return Err(ApiError::bad_request(format!(
                    "node {:?} cannot use storage pool {pool:?} for the replica of disk {volume:?}",
                    node.name
                )));
            }
        }
    }
    // 계획 94-5: GPU 자리가 없는 대상은 막지 않고 알린다(HA가 그 복제본으로 켤 수 없다).
    for warning in replica_gpu_warnings(vm, inv) {
        tracing::warn!(vm = %vm.name, "{warning}");
    }
    if spec.snapshot_schedule.is_some() || count_snapshots(state, vm.id)? > 0 {
        return Err(ApiError::conflict(
            "replication_unsupported",
            format!(
                "VM {:?} has snapshots (or a snapshot schedule); replicas do not keep snapshots, delete them first",
                vm.name
            ),
        ));
    }
    Ok(())
}

/// 복제 대상 노드(계획 55) 가운데 이 GPU VM을 켤 GPU 자리가 없는 노드마다 경고(계획 94-5 — 막지 않는다: 그 노드가 죽은
/// 노드의 VM을 복제본으로 켜려 해도 GPU가 없다). GPU 청구가 없으면 비어 있다.
pub(crate) fn replica_gpu_warnings(vm: &Vm, inv: &Inventory) -> Vec<String> {
    if vm.spec.gpus.is_empty() {
        return Vec::new();
    }
    vm.spec
        .replication
        .iter()
        .filter_map(|t| {
            let node = inv.nodes.iter().find(|n| n.id == t.node)?;
            gpu_starts(vm, inv, node).err().map(|e| {
                format!(
                    "replication target node {:?} cannot run the VM's GPUs ({e}); HA cannot start the VM from that replica",
                    node.name
                )
            })
        })
        .collect()
}

/// 스펙의 CD-ROM 드라이브에 넣은 ISO 이름들(빈 드라이브는 빼고, 드라이브 순)
fn cdrom_isos(spec: &VmSpec) -> impl Iterator<Item = &String> {
    spec.cdroms.iter().filter_map(|c| c.iso.as_ref())
}

/// 끝나지 않은 볼륨 지우기 Task의 대상(볼륨 id → Task id). 스펙에 디스크도 CD 매체도 없으면 Task를 읽지 않는다. 지우기
/// API의 확인 뒤 넣은 ISO·디스크를 지우기 Task가 지우지 않게 그런 볼륨은 넣지 않는다(409 `volume_in_use`).
fn deleting_volumes(state: &AppState, spec: &VmSpec) -> Result<BTreeMap<Uuid, Uuid>, ApiError> {
    if cdrom_isos(spec).next().is_none() && spec.disks.is_empty() {
        return Ok(BTreeMap::new());
    }
    crate::volumes::deleting_volumes(&state.cluster)
}

/// CD에 넣을 ISO 볼륨: 있고(400) 준비됐고(409 `volume_not_ready`) ISO여야(400) 한다.
fn cdrom_volume<'a>(inv: &'a Inventory, iso: &str) -> Result<&'a Volume, ApiError> {
    let Some(volume) = inv.volumes.iter().find(|v| v.name == iso) else {
        return Err(ApiError::bad_request(format!("volume {iso:?} not found")));
    };
    if volume.status.phase != VolumePhase::Ready {
        return Err(ApiError::conflict(
            "volume_not_ready",
            format!("volume {iso:?} is still being created"),
        ));
    }
    if volume.spec.content != VolumeContent::Iso {
        return Err(ApiError::bad_request(format!(
            "volume {iso:?} is not an ISO image"
        )));
    }
    Ok(volume)
}

/// 지정한 노드 `node`가 CD의 ISO를 모두 읽을 수 있는지: 풀을 쓸 수 있고, 노드 로컬 풀이면 그 파일이 이 노드에
/// 있다(스케줄러의 디스크 규칙과 같음). 아니면 400. 같은 노드에서 이미 저장된 VM(`current`)이 넣은 ISO는 다시 보지
/// 않는다 — 풀이 잠깐 준비되지 않아도 그 VM의 다른 고치기를 막지 않게.
fn check_cdrom_node(
    inv: &Inventory,
    node: &Node,
    spec: &VmSpec,
    current: Option<&Vm>,
) -> Result<(), ApiError> {
    let stored = current
        .filter(|v| v.spec.node == Some(node.id))
        .map_or(&[][..], |v| &v.spec.cdroms[..]);
    for iso in cdrom_isos(spec) {
        if stored.iter().any(|c| c.iso.as_ref() == Some(iso)) {
            continue;
        }
        let Some(volume) = inv.volumes.iter().find(|v| &v.name == iso) else {
            continue;
        };
        let usable = inv
            .pools
            .iter()
            .find(|p| p.name == volume.spec.pool)
            .is_some_and(|pool| {
                let here = match volume.status.node {
                    Some(n) => n == node.id,
                    None => pool.spec.nodes == [node.id],
                };
                pool_usable_on(pool, node) && (is_shared(pool) || here)
            });
        if !usable {
            return Err(ApiError::bad_request(format!(
                "node {:?} cannot use ISO {iso:?}",
                node.name
            )));
        }
    }
    Ok(())
}

/// cloud-init 비밀번호를 저장할 모양으로 바꾼다: crypt 해시는 그대로, 평문은 SHA-512 crypt(무작위 솔트 16자),
/// [`PASSWORD_MASK`]는 저장된 VM(`current`)의 해시(없으면 400). 검증([`VmSpec::validate`]) 뒤에 부른다. `crypt`가
/// 거짓이면(미리 확인) 평문을 그대로 둔다.
pub(crate) fn hash_password(
    spec: &mut VmSpec,
    current: Option<&Vm>,
    crypt: bool,
) -> Result<(), ApiError> {
    let Some(password) = spec.cloud_init.as_mut().and_then(|c| c.password.as_mut()) else {
        return Ok(());
    };
    if password == PASSWORD_MASK {
        let stored = current
            .and_then(|v| v.spec.cloud_init.as_ref())
            .and_then(|c| c.password.as_ref())
            .filter(|p| is_crypt_hash(p));
        let Some(stored) = stored else {
            return Err(ApiError::bad_request(
                "cloud_init.password: give a new password",
            ));
        };
        *password = stored.clone();
    } else if crypt && !is_crypt_hash(password) {
        *password = crypt_password(password);
    }
    Ok(())
}

/// 평문 비밀번호의 SHA-512 crypt(무작위 솔트 16자)
pub(crate) fn crypt_password(password: &str) -> String {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).expect("system random source");
    let salt: String = random
        .iter()
        .map(|b| char::from(CRYPT_SALT_CHARS[usize::from(*b) % CRYPT_SALT_CHARS.len()]))
        .collect();
    sha512_crypt(password.as_bytes(), &salt)
}

/// 응답에서 감싼 vTPM DEK(계획 103)를 빼고 cloud-init 비밀번호(해시)와 `user_data`(계획 88 §13 — 부트스트랩 비밀이 든다)를 [`PASSWORD_MASK`]로 가린다(watch의
/// 규칙 — 해시도 내보내지 않는다). 가린 `user_data`를 되보내면 저장된 값을 둔다([`keep_masked_data`]).
pub(crate) fn mask_password(spec: &mut VmSpec) {
    // 감싼 vTPM DEK(계획 103)도 내지 않는다.
    if let Some(e) = spec.encryption.as_mut() {
        e.redact();
    }
    if let Some(ci) = spec.cloud_init.as_mut() {
        for secret in [&mut ci.password, &mut ci.user_data].into_iter().flatten() {
            *secret = PASSWORD_MASK.into();
        }
    }
}

/// VM 쓰기 권한이 없는 주체에게 낼 응답에서 cloud-init `user_data`·`vendor_data`(비밀이 들 수 있다)를
/// [`PASSWORD_MASK`]로 가린다. 쓰기 권한이 있으면 그대로다(고쳐 다시 보내야 한다).
pub(crate) fn mask_data(spec: &mut VmSpec) {
    if let Some(ci) = spec.cloud_init.as_mut() {
        for data in [&mut ci.user_data, &mut ci.vendor_data]
            .into_iter()
            .flatten()
        {
            *data = PASSWORD_MASK.into();
        }
    }
}

/// 대상(VM 또는 그 VM을 따르는 것)에서 VM 설정 권한(`vm.config`)이 있는 주체인지(cloud-init user-data·vendor-data를
/// 그대로 본다)
pub(crate) fn writes_vm(state: &AppState, principal: &Principal, target: AuthzTarget) -> bool {
    state.authz.allows(principal, Privilege::VmConfig, target)
}

/// 주체 `principal`에게 낼 VM 스펙(그 VM은 `target`): 비밀번호·user-data는 늘 가리고, 그 VM의 설정 권한이 없으면
/// vendor-data도 가린다.
pub(crate) fn mask_spec(
    state: &AppState,
    principal: &Principal,
    target: AuthzTarget,
    spec: &mut VmSpec,
) {
    mask_password(spec);
    if !writes_vm(state, principal, target) {
        mask_data(spec);
    }
}

/// 새로 붙이는 네트워크(NIC마다 `network.assign`)와 볼륨(디스크마다 볼륨 주인의 `storage.allocate`). `current`가 있으면
/// 이미 붙은 것은 다시 보지 않는다. 첫 거절에서 멈춘다: 네트워크는 NIC 차례, 볼륨·ISO는 이름 차례, 복제 대상 순(계획 71
/// 앞과 같은 상태·코드 — 리뷰 1 3). 미리 확인은 모두 모으는 [`attachment_problems`]를 쓴다.
pub(crate) fn check_attachments(
    state: &AppState,
    principal: &Principal,
    spec: &VmSpec,
    current: Option<&VmSpec>,
) -> Result<(), ApiError> {
    let had = |name: &str| current.is_some_and(|c| c.nics.iter().any(|n| n.network == name));
    state.authz.require_networks(
        principal,
        spec.nics
            .iter()
            .map(|n| n.network.as_str())
            .filter(|n| !had(n)),
    )?;
    // 새로 거는 보안 그룹(계획 102-3): 그룹마다 `network.assign`(공용 그룹은 공간 구성원이 갖는다)
    let had_group = |name: &str| {
        current.is_some_and(|c| {
            c.nics
                .iter()
                .any(|n| n.security_groups.iter().any(|g| g == name))
        })
    };
    state.authz.require_security_groups(
        principal,
        spec.nics
            .iter()
            .flat_map(|n| n.security_groups.iter().map(String::as_str))
            .filter(|g| !had_group(g)),
    )?;
    let had_disk = |name: &str| current.is_some_and(|c| c.disks.iter().any(|d| d.volume == name));
    state.authz.require_volumes(
        principal,
        spec.disks
            .iter()
            .map(|d| d.volume.as_str())
            .filter(|v| !had_disk(v)),
    )?;
    // 울타리 토큰(계획 88)은 울타리 안의 볼륨만 붙인다.
    crate::fence::require_volumes(
        state,
        crate::fence::of(state, principal)?.as_ref(),
        spec.disks
            .iter()
            .map(|d| d.volume.as_str())
            .filter(|v| !had_disk(v)),
    )?;
    let had_iso = |name: &str| {
        current.is_some_and(|c| c.cdroms.iter().any(|d| d.iso.as_deref() == Some(name)))
    };
    state.authz.require_isos(
        principal,
        spec.cdroms
            .iter()
            .filter_map(|d| d.iso.as_deref())
            .filter(|v| !had_iso(v)),
    )?;
    // 새 복제 대상(리뷰 2 N2): 복제본을 만들 풀마다 `storage.allocate`. 대상에 풀이 없으면 디스크마다 같은 이름의 풀이다.
    let had_target = |t: &orbivisor_types::replication::ReplicationTarget| {
        current.is_some_and(|c| {
            c.replication
                .iter()
                .any(|s| s.node == t.node && s.pool == t.pool)
        })
    };
    for target in spec.replication.iter().filter(|t| !had_target(t)) {
        match &target.pool {
            Some(pool) => state.authz.require_pool(principal, pool)?,
            None => {
                for disk in &spec.disks {
                    if let Some(v) = state.cluster.get_by_name::<VolumeSpec>(&disk.volume)? {
                        state.authz.require_pool(principal, &v.spec.pool)?;
                    }
                }
            }
        }
    }
    crate::ft_api::check_use(state, principal, spec, current)?;
    check_gpu_use(state, principal, spec, current)?;
    crate::usb::check(state, principal, spec, current)?;
    crate::shares::check_vm(state, principal, spec, current)?;
    check_node_group_use(state, principal, spec, current)?;
    check_allowed_addresses(state, principal, spec, current)
}

/// 허용 주소(계획 139-2)를 넣거나 넓힌 NIC: 허용 주소가 비지 않고, `before`의 같은 NIC(같은 MAC·같은 네트워크)의 목록에 없는
/// 대역이 하나라도 있다. 새 NIC(`before`에 없음 — MAC이 없거나 네트워크를 바꾼 NIC 포함)는 늘 넓힌 것이다. 그대로 두거나
/// 빼기만 하면 아니다(흉내 범위가 넓어지지 않는다).
pub(crate) fn widened_allowed_addresses<'a>(
    spec: &'a VmSpec,
    before: Option<&'a VmSpec>,
) -> impl Iterator<Item = (usize, &'a orbivisor_types::vm::NicSpec)> + 'a {
    spec.nics.iter().enumerate().filter(move |(_, nic)| {
        if nic.allowed_addresses.is_empty() {
            return false;
        }
        let stored = before.and_then(|b| {
            b.nics
                .iter()
                .find(|n| n.mac.is_some() && n.mac == nic.mac && n.network == nic.network)
        });
        !stored.is_some_and(|s| {
            nic.allowed_addresses
                .iter()
                .all(|a| s.allowed_addresses.contains(a))
        })
    })
}

/// NIC가 네트워크 `network`에서 남의 주소로 보내게 하는 권한(계획 139-2): 그 네트워크의 `network.config`(403). 허용 주소는 같은
/// 네트워크의 다른 VM 주소를 흉내 낼 수 있게 하므로 VM 설정이나 NIC 붙이기(`network.assign`)보다 크다. 없는 네트워크는 보지
/// 않는다(검증이 400을 낸다).
pub(crate) fn require_allowed_addresses(
    state: &AppState,
    principal: &Principal,
    network: &str,
) -> Result<(), ApiError> {
    let Some(net) = state.cluster.get_by_name::<NetworkSpec>(network)? else {
        return Ok(());
    };
    if state.authz.allows(
        principal,
        Privilege::NetworkConfig,
        crate::authz::AuthzObject::authz_target(&net),
    ) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "forbidden",
        format!(
            "permission denied: allowed addresses on network {network:?} need network.config on it"
        ),
    ))
}

/// 허용 주소를 넣거나 넓힌 NIC마다([`widened_allowed_addresses`]) 그 네트워크의 `network.config`(403). 첫 거절에서 멈춘다.
pub(crate) fn check_allowed_addresses(
    state: &AppState,
    principal: &Principal,
    spec: &VmSpec,
    before: Option<&VmSpec>,
) -> Result<(), ApiError> {
    for (_, nic) in widened_allowed_addresses(spec, before) {
        require_allowed_addresses(state, principal, &nic.network)?;
    }
    Ok(())
}

/// 감사 설명의 허용 주소 부분(계획 139-2): 바뀐 NIC마다 `nic[i].allowed=10.0.0.0/8+0.0.0.0/0`(비우면 `none`). 같은 NIC는 MAC으로
/// 찾는다.
pub(crate) fn allowed_address_notes(spec: &VmSpec, before: Option<&VmSpec>) -> Vec<String> {
    spec.nics
        .iter()
        .enumerate()
        .filter_map(|(i, nic)| {
            let old = before
                .and_then(|b| b.nics.iter().find(|n| n.mac.is_some() && n.mac == nic.mac))
                .map(|n| n.allowed_addresses.as_slice())
                .unwrap_or_default();
            if old == nic.allowed_addresses.as_slice() {
                return None;
            }
            let list = if nic.allowed_addresses.is_empty() {
                "none".to_string()
            } else {
                nic.allowed_addresses
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("+")
            };
            Some(format!("nic[{i}].allowed={list}"))
        })
        .collect()
}

/// 노드 그룹 배치를 넣거나 바꾸면(계획 101 §3.2) 그 그룹의 `node_group.assign`(403)을 본다. 그대로이거나 빼기만 하면 보지
/// 않는다. 없는 그룹은 검증이 400을 낸다.
pub(crate) fn check_node_group_use(
    state: &AppState,
    principal: &Principal,
    spec: &VmSpec,
    current: Option<&VmSpec>,
) -> Result<(), ApiError> {
    let group_of = |s: &VmSpec| s.placement.as_ref().and_then(|p| p.node_group.clone());
    let Some(name) = group_of(spec) else {
        return Ok(());
    };
    if current.is_some_and(|c| group_of(c).as_ref() == Some(&name)) {
        return Ok(());
    }
    let Some(group) = state
        .cluster
        .get_by_name::<orbivisor_types::gpu::NodeGroupSpec>(&name)?
    else {
        return Ok(());
    };
    if !state.authz.allows(
        principal,
        Privilege::NodeGroupAssign,
        crate::authz::AuthzObject::authz_target(&group),
    ) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            format!(
                "permission denied: placing a VM in node group {name:?} needs node_group.assign on it"
            ),
        ));
    }
    Ok(())
}

/// GPU 청구를 넣거나 바꾸면(계획 94 §11) VM 폴더의 `gpu.use`(403)와 청한 풀마다 `allowed_folders`(비면 모두 — VM 폴더나 그
/// 조상이 목록에 있어야 함, 403)를 본다. 청구가 그대로이거나 빼기만 하면 보지 않는다. 없는 풀은 검증이 400을 낸다.
pub(crate) fn check_gpu_use(
    state: &AppState,
    principal: &Principal,
    spec: &VmSpec,
    current: Option<&VmSpec>,
) -> Result<(), ApiError> {
    if spec.gpus.is_empty() || current.is_some_and(|c| c.gpus == spec.gpus) {
        return Ok(());
    }
    let target = AuthzTarget::Object {
        kind: VmSpec::KIND,
        id: Uuid::nil(),
        folder: spec.folder,
    };
    if !state.authz.allows(principal, Privilege::GpuUse, target) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "permission denied: giving a VM GPUs needs gpu.use on its folder",
        ));
    }
    let pools = state.cluster.list::<orbivisor_types::gpu::GpuPoolSpec>()?.1;
    let mut folders: Option<Vec<orbivisor_types::folder::Folder>> = None;
    for name in spec.gpus.iter().map(|r| &r.pool).collect::<BTreeSet<_>>() {
        let Some(pool) = pools.iter().find(|p| &p.name == name) else {
            continue;
        };
        if pool.spec.allowed_folders.is_empty() {
            continue;
        }
        let folders = match &folders {
            Some(f) => f,
            None => folders.insert(
                state
                    .cluster
                    .list::<orbivisor_types::folder::FolderSpec>()?
                    .1,
            ),
        };
        // VM 폴더와 그 조상(자기 먼저)
        let mut at = spec.folder;
        let mut seen = BTreeSet::new();
        let mut allowed = false;
        while let Some(id) = at {
            if pool.spec.allowed_folders.contains(&id) {
                allowed = true;
                break;
            }
            if !seen.insert(id) {
                break;
            }
            at = folders
                .iter()
                .find(|f| f.id == id)
                .and_then(|f| f.spec.parent);
        }
        if !allowed {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "forbidden",
                format!("gpu pool {name:?} is not allowed for VMs in this folder"),
            ));
        }
    }
    Ok(())
}

/// [`check_attachments`]의 검사를 멈추지 않고 돌려 거절을 모두 자리(`nics.N`·`disks.N`·`cdroms.N`·`replication` — 계획 71
/// 미리 확인의 칸)와 함께 칸 차례대로 모은다. 권한 판단 밖의 오류(저장소 읽기)는 `Err`다.
pub(crate) fn attachment_problems(
    state: &AppState,
    principal: &Principal,
    spec: &VmSpec,
    current: Option<&VmSpec>,
) -> Result<Vec<(String, ApiError)>, ApiError> {
    let mut found = Vec::new();
    let mut note = |at: String, r: Result<(), ApiError>| -> Result<(), ApiError> {
        match r {
            Err(e) if e.status.is_client_error() => {
                found.push((at, e));
                Ok(())
            }
            r => r,
        }
    };
    let had = |name: &str| current.is_some_and(|c| c.nics.iter().any(|n| n.network == name));
    for (i, nic) in spec.nics.iter().enumerate() {
        if !had(&nic.network) {
            note(
                format!("nics.{i}"),
                state
                    .authz
                    .require_networks(principal, [nic.network.as_str()]),
            )?;
        }
    }
    let had_group = |name: &str| {
        current.is_some_and(|c| {
            c.nics
                .iter()
                .any(|n| n.security_groups.iter().any(|g| g == name))
        })
    };
    for (i, nic) in spec.nics.iter().enumerate() {
        let new: Vec<&str> = nic
            .security_groups
            .iter()
            .map(String::as_str)
            .filter(|g| !had_group(g))
            .collect();
        if !new.is_empty() {
            note(
                format!("nics.{i}.security_groups"),
                state.authz.require_security_groups(principal, new),
            )?;
        }
    }
    let had_disk = |name: &str| current.is_some_and(|c| c.disks.iter().any(|d| d.volume == name));
    for (i, disk) in spec.disks.iter().enumerate() {
        if !had_disk(&disk.volume) {
            note(
                format!("disks.{i}"),
                state
                    .authz
                    .require_volumes(principal, [disk.volume.as_str()]),
            )?;
        }
    }
    let had_iso = |name: &str| {
        current.is_some_and(|c| c.cdroms.iter().any(|d| d.iso.as_deref() == Some(name)))
    };
    for (i, cdrom) in spec.cdroms.iter().enumerate() {
        if let Some(iso) = cdrom.iso.as_deref()
            && !had_iso(iso)
        {
            note(
                format!("cdroms.{i}"),
                state.authz.require_isos(principal, [iso]),
            )?;
        }
    }
    // 새 복제 대상(리뷰 2 N2): 복제본을 만들 풀마다 `storage.allocate`. 대상에 풀이 없으면 디스크마다 같은 이름의 풀이다.
    let had_target = |t: &orbivisor_types::replication::ReplicationTarget| {
        current.is_some_and(|c| {
            c.replication
                .iter()
                .any(|s| s.node == t.node && s.pool == t.pool)
        })
    };
    for target in spec.replication.iter().filter(|t| !had_target(t)) {
        let r = match &target.pool {
            Some(pool) => state.authz.require_pool(principal, pool),
            None => (|| {
                for disk in &spec.disks {
                    if let Some(v) = state.cluster.get_by_name::<VolumeSpec>(&disk.volume)? {
                        state.authz.require_pool(principal, &v.spec.pool)?;
                    }
                }
                Ok(())
            })(),
        };
        note("replication".into(), r)?;
    }
    for (i, nic) in widened_allowed_addresses(spec, current) {
        note(
            format!("nics.{i}.allowed_addresses"),
            require_allowed_addresses(state, principal, &nic.network),
        )?;
    }
    note(
        "usb".into(),
        crate::usb::check(state, principal, spec, current),
    )?;
    note(
        "shares".into(),
        crate::shares::check_vm(state, principal, spec, current),
    )?;
    Ok(found)
}

/// PUT 본문의 `user_data`·`vendor_data`가 [`PASSWORD_MASK`]면(가린 응답을 그대로 되보냄) 저장된 값을 둔다. 저장된 것이
/// 없으면 400이다.
fn keep_masked_data(spec: &mut VmSpec, current: Option<&Vm>) -> Result<(), ApiError> {
    let Some(ci) = spec.cloud_init.as_mut() else {
        return Ok(());
    };
    let stored = current.and_then(|v| v.spec.cloud_init.as_ref());
    for (field, data, old) in [
        (
            "user_data",
            &mut ci.user_data,
            stored.and_then(|c| c.user_data.as_ref()),
        ),
        (
            "vendor_data",
            &mut ci.vendor_data,
            stored.and_then(|c| c.vendor_data.as_ref()),
        ),
    ] {
        if data.as_deref() == Some(PASSWORD_MASK) {
            let Some(old) = old else {
                return Err(ApiError::bad_request(format!(
                    "cloud_init.{field}: give the {field} itself"
                )));
            };
            *data = Some(old.clone());
        }
    }
    Ok(())
}

/// 응답으로 낼 VM(비밀번호를 가림)
pub(crate) fn public_vm(mut vm: Vm) -> Vm {
    mask_password(&mut vm.spec);
    vm
}

/// `user_data`가 만든 user-data를 대신해 쓰이지 않는 칸이 있으면 그 경고(응답 헤더 `orbivisor-warning`)
pub(crate) fn user_data_warning(spec: &VmSpec) -> Option<&'static str> {
    let ci = spec.cloud_init.as_ref()?;
    let unused = ci.user.is_some() || ci.password.is_some() || !ci.ssh_keys.is_empty();
    (ci.user_data.is_some() && unused).then_some(
        "cloud_init.user_data replaces the generated user-data; user, password and ssh_keys are not used",
    )
}

/// 노드 로컬 풀의 ISO가 CD에 들어 있으면 그 409 `cdrom_local` 문구. 도는 QEMU의 매체(기록, 없으면 스펙)를 본다.
/// 마이그레이션·비우기는 매체를 옮겨 주지 않는다.
pub(crate) fn local_cdrom(vm: &Vm, inv: &Inventory) -> Option<String> {
    let (iso, pool) = local_cdrom_iso(vm, inv)?;
    Some(format!(
        "VM {:?} has ISO {iso:?} from node-local pool {pool:?} in a CD-ROM drive; eject it or keep ISOs in a shared pool",
        vm.name
    ))
}

/// [`local_cdrom`]의 ISO와 그 노드 로컬 풀 이름
pub(crate) fn local_cdrom_iso(vm: &Vm, inv: &Inventory) -> Option<(String, String)> {
    let cdroms = vm
        .status
        .hardware
        .as_ref()
        .map_or(&vm.spec.cdroms, |hw| &hw.cdroms);
    cdroms
        .iter()
        .filter_map(|c| c.iso.as_ref())
        .find_map(|iso| {
            let volume = inv.volumes.iter().find(|v| &v.name == iso)?;
            let pool = inv.pools.iter().find(|p| p.name == volume.spec.pool)?;
            (!is_shared(pool)).then(|| (iso.clone(), pool.name.clone()))
        })
}

/// 감사의 NIC QoS 설명(계획 67 §8.3): 바뀐 NIC마다 `nic-qos 0 out=100 in=200 dscp=46`, 뺐으면 `nic-qos 0 clear`
pub(crate) fn qos_notes(spec: &VmSpec, before: Option<&VmSpec>) -> Vec<String> {
    let old = |i: usize| before.and_then(|b| b.nics.get(i)).and_then(|n| n.qos);
    let mut out = Vec::new();
    for (i, nic) in spec.nics.iter().enumerate() {
        if nic.qos == old(i) {
            continue;
        }
        let Some(q) = nic.qos else {
            out.push(format!("nic-qos {i} clear"));
            continue;
        };
        let mut parts = vec![format!("nic-qos {i}")];
        for (k, v) in [
            ("out", q.out_mbps),
            ("in", q.in_mbps),
            ("burst", q.burst_kbit),
            ("dscp", q.dscp.map(u32::from)),
        ] {
            if let Some(v) = v {
                parts.push(format!("{k}={v}"));
            }
        }
        out.push(parts.join(" "));
    }
    out
}

/// NIC 큐 수(계획 139-1, 검증보다 먼저): 1은 없음으로 둔다(큐 하나 — 저장 모양이 지금과 같아 옛 노드도 푼다). 둘 이상이면
/// 모든 노드가 `nic-multiqueue`를 알아야 하고(409 `cluster_upgrading` — 옛 노드는 이 칸을 풀지 못한다), `user` 네트워크
/// NIC는 tap이 없어 400 `invalid_nic`이다. 범위·모델·vCPU 수는 스펙 검증(400 `invalid_nic`)이 본다.
fn check_nic_queues(state: &AppState, spec: &mut VmSpec) -> Result<(), ApiError> {
    for nic in &mut spec.nics {
        if nic.queues == Some(1) {
            nic.queues = None;
        }
    }
    if spec.nics.iter().all(|n| n.queues.is_none()) {
        return Ok(());
    }
    require_feature(&state.cluster, orbivisor_types::node::NIC_MULTIQUEUE)?;
    if let Some(i) = spec
        .nics
        .iter()
        .position(|n| n.network == USER_NETWORK && n.queues.is_some())
    {
        return Err(ApiError::bad_request(format!(
            "nics[{i}]: the user network has no tap device; queues need a bridge, VXLAN or SDN network"
        ))
        .with_code("invalid_nic"));
    }
    Ok(())
}

/// 켜진 VM에서 같은 MAC NIC의 큐 수가 바뀌는지(계획 139-1 — tap과 장치 모양은 켤 때 정해진다)
fn nic_queues_changed(current: &VmSpec, spec: &VmSpec) -> bool {
    spec.nics.iter().any(|n| {
        current
            .nics
            .iter()
            .find(|c| c.mac.is_some() && c.mac == n.mac)
            .is_some_and(|c| c.queues.unwrap_or(1) != n.queues.unwrap_or(1))
    })
}

/// NIC `qos`(계획 67 §8): 모든 노드가 `sdn-services`를 알아야 하고(409 `cluster_upgrading` — 옛 노드는 이 칸을 풀지
/// 못한다), `user` 네트워크 NIC에는 tap이 없어 걸 수 없으며(400 `invalid_qos`), DSCP는 SDN NIC만(400 `qos_dscp_needs_sdn`
/// — 단순 NIC는 tc 속도 제한뿐).
pub(crate) fn check_nic_qos(state: &AppState, spec: &VmSpec) -> Result<(), ApiError> {
    if !spec.nics.iter().any(|n| n.qos.is_some()) {
        return Ok(());
    }
    require_feature(&state.cluster, orbivisor_types::node::SDN_SERVICES)?;
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    for (i, nic) in spec.nics.iter().enumerate() {
        let Some(qos) = &nic.qos else {
            continue;
        };
        if nic.network == USER_NETWORK {
            return Err(ApiError::bad_request(format!(
                "nics[{i}]: the user network has no tap device; qos needs a bridge, VXLAN or SDN network"
            ))
            .with_code("invalid_qos"));
        }
        let sdn = networks
            .iter()
            .any(|n| n.name == nic.network && n.spec.is_sdn());
        if qos.dscp.is_some() && !sdn {
            return Err(ApiError::bad_request(format!(
                "nics[{i}]: DSCP marking needs an SDN network; network {:?} only takes rate limits \
                 (qos out_mbps/in_mbps)",
                nic.network
            ))
            .with_code("qos_dscp_needs_sdn"));
        }
    }
    Ok(())
}

/// NIC의 보안 그룹이 모두 있고, 그룹을 건 NIC가 `user` 네트워크가 아닌지(아니면 400). SDN NIC에 그룹을 걸면 모든 노드가
/// `sdn-routing`을 알아야 한다(아니면 409 `cluster_upgrading`).
pub(crate) fn check_security_groups(state: &AppState, spec: &VmSpec) -> Result<(), ApiError> {
    if spec.nics.iter().all(|n| n.security_groups.is_empty()) {
        return Ok(());
    }
    let (_, groups) = state.cluster.list::<SecurityGroupSpec>()?;
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    for (i, nic) in spec.nics.iter().enumerate() {
        if nic.security_groups.is_empty() {
            continue;
        }
        // SDN NIC의 그룹은 OVN ACL(계획 66 §11)이다. 옛 노드는 그 뜻을 모르므로(계획 65는 400) 모두 알 때만 받는다.
        if networks
            .iter()
            .any(|n| n.name == nic.network && n.spec.is_sdn())
        {
            require_feature(&state.cluster, orbivisor_types::node::SDN_ROUTING)?;
        }
        // user 네트워크는 QEMU 안의 NAT라 노드의 방화벽 규칙이 닿지 않는다.
        if nic.network == USER_NETWORK {
            return Err(ApiError::bad_request(format!(
                "NIC {i}: security groups cannot be used on the {USER_NETWORK:?} network"
            )));
        }
        for name in &nic.security_groups {
            if !groups.iter().any(|g| &g.name == name) {
                return Err(ApiError::bad_request(format!(
                    "security group {name:?} not found"
                )));
            }
        }
    }
    Ok(())
}

/// 위트니스 노드면 409 `node_unavailable`. 위트니스는 VM을 돌리지 않는다.
pub(crate) fn check_not_witness(node: &Node) -> Result<(), ApiError> {
    if node.spec.witness {
        return Err(ApiError::conflict(
            "node_unavailable",
            format!("node {:?} is a witness node and cannot run VMs", node.name),
        ));
    }
    Ok(())
}

/// 유지보수 노드면 409 `node_unavailable`. 유지보수 노드에는 VM을 새로 놓지 않는다.
fn check_not_in_maintenance(node: &Node) -> Result<(), ApiError> {
    if node.spec.maintenance {
        return Err(ApiError::conflict(
            "node_unavailable",
            format!(
                "node {:?} is in maintenance and cannot take VMs; end maintenance first",
                node.name
            ),
        ));
    }
    Ok(())
}

/// HA VM인데 노드가 HA 가능 노드(펜싱이 켜진 노드)가 아니면 409 `ha_unsupported`.
fn check_ha_capable(node: &Node, spec: &VmSpec) -> Result<(), ApiError> {
    if spec.ha_active() && !ha_capable(node) {
        return Err(ApiError::conflict(
            "ha_unsupported",
            format!(
                "node {:?} does not support HA (fencing is off) and cannot run HA VMs",
                node.name
            ),
        ));
    }
    Ok(())
}

/// 보안 그룹을 건 단순 네트워크 NIC나 주소가 있는 커널 네트워크 NIC(포트 보안 — 계획 107 §6)가 있는데 노드에 방화벽
/// (nftables)이 없으면 409 `firewall_unsupported`. SDN NIC의 그룹·주소는 OVN ACL·포트 보안이라 노드 방화벽이 필요 없다(계획 66
/// §11.4).
fn check_firewall(node: &Node, spec: &VmSpec, networks: &[Network]) -> Result<(), ApiError> {
    if spec.has_simple_firewall(networks) && !node.status.firewall {
        return Err(ApiError::conflict(
            "firewall_unsupported",
            format!(
                "node {:?} has no firewall (nftables) for security groups",
                node.name
            ),
        ));
    }
    Ok(())
}

/// 속도 제한을 건 단순 네트워크 NIC가 있는데 노드가 tap에 tc를 걸 수 없으면(`NodeStatus.qos`가 거짓 — macOS·옛 노드)
/// 409 `qos_unsupported`(계획 67 §8.2). SDN NIC의 QoS는 OVN `QoS` 행이라 노드 tc가 필요 없다.
fn check_qos_node(node: &Node, spec: &VmSpec, networks: &[Network]) -> Result<(), ApiError> {
    if spec.has_simple_qos(networks) && !node.status.qos {
        return Err(ApiError::conflict(
            "qos_unsupported",
            format!(
                "node {:?} cannot rate-limit NICs (tc) for the VM's QoS",
                node.name
            ),
        ));
    }
    Ok(())
}

/// 노드의 arch가 머신과 다르면 400 `machine_arch_mismatch`. arch를 모르는 노드(옛 버전)는 막지 않는다.
/// 업그레이드 중에도 VM을 고칠 수 있게.
pub(crate) fn check_node_arch(node: &Node, spec: &VmSpec) -> Result<(), ApiError> {
    if let Some(arch) = node.status.arch
        && arch != spec.machine.arch()
    {
        // Debug 이름을 소문자로 바꾸면 API의 값(q35, x86_64 등)과 같다.
        let name = |v: &dyn std::fmt::Debug| format!("{v:?}").to_lowercase();
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "machine_arch_mismatch",
            format!(
                "machine type {} needs an {} node, but node {:?} is {}",
                name(&spec.machine),
                name(&spec.machine.arch()),
                node.name,
                name(&arch)
            ),
        ));
    }
    Ok(())
}

/// 암호화 VM(계획 103 §7)의 디스크 볼륨은 모두 암호화 볼륨이어야 한다(400 `disk_not_encrypted` — 암호화로 만들거나
/// `vm encrypt`). CD-ROM 매체(ISO)는 평문이다.
fn check_encrypted_disks(spec: &VmSpec, inv: &Inventory) -> Result<(), ApiError> {
    if spec.encryption.is_none() {
        return Ok(());
    }
    let plain: Vec<&str> = spec
        .disks
        .iter()
        .filter(|d| {
            inv.volumes
                .iter()
                .find(|v| v.name == d.volume)
                .is_some_and(|v| v.spec.encryption.is_none())
        })
        .map(|d| d.volume.as_str())
        .collect();
    if plain.is_empty() {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::BAD_REQUEST,
        "disk_not_encrypted",
        format!(
            "the VM is encrypted but volume {} is not; create its disks encrypted",
            plain.join(", ")
        ),
    ))
}

/// 강화 VM(계획 104 §5)은 UEFI 펌웨어·Secure Boot·TPM·암호화를 갖추고 GPU 통과가 없어야 한다: 400 `hardened_requires`,
/// `details.missing`에 고칠 칸 모두([`VmSpec::hardened_missing`] — `firmware`·`secure_boot`·`tpm`·`encryption`·`gpus`). 강화
/// VM에서 이 칸을 끄는 바꾸기도 같다(먼저 `hardened`를 끈다).
pub(crate) fn check_hardened(spec: &VmSpec) -> Result<(), ApiError> {
    let missing = spec.hardened_missing();
    if !spec.hardened || missing.is_empty() {
        return Ok(());
    }
    Err(hardened_requires(
        format!(
            "a hardened VM needs UEFI firmware, secure_boot, tpm and encryption and no gpus; fix {} (or turn off hardened first)",
            missing.join(", ")
        ),
        &missing,
    ))
}

/// 기밀 VM(계획 106 §2): 함께 쓸 수 없는 칸이 있으면 400 `confidential_conflicts`(`details.conflicts`에 고칠 칸 모두 —
/// [`VmSpec::confidential_conflicts`]), 새로 켜거나 기술을 바꿀 때 그 기술이 `ready`인 노드(위트니스 빼고)가 없으면 409
/// `confidential_unavailable`. 기밀이 아니면 보지 않는다.
fn check_confidential(
    spec: &VmSpec,
    current: Option<&VmSpec>,
    inv: &Inventory,
) -> Result<(), ApiError> {
    let Some(tech) = spec.confidential else {
        return Ok(());
    };
    let conflicts = spec.confidential_conflicts();
    if !conflicts.is_empty() {
        let mut e = ApiError::new(
            StatusCode::BAD_REQUEST,
            "confidential_conflicts",
            format!(
                "a confidential VM needs the q35 machine, UEFI firmware and the host CPU model, without secure_boot, tpm, gpus, hugepages, memory or vCPU hotplug, CPU flags or NUMA memory binding; fix {}",
                conflicts.join(", ")
            ),
        );
        e.details = Some(serde_json::json!({ "conflicts": conflicts }));
        return Err(e);
    }
    if current.is_some_and(|c| c.confidential == Some(tech)) {
        return Ok(());
    }
    let ready = inv.nodes.iter().any(|n| {
        !n.spec.witness
            && n.status
                .confidential
                .as_ref()
                .is_some_and(|c| c.ready(tech))
    });
    if ready {
        return Ok(());
    }
    Err(ApiError::conflict(
        "confidential_unavailable",
        format!(
            "no node can run {} VMs; see `orbivisorctl node get` for what each node lacks",
            tech.label()
        ),
    ))
}

/// 409 `confidential_live_migration_unsupported`(계획 106 §6): 기밀 VM은 라이브로 옮기지 않는다. `instead`는 대신 쓸 길이다.
pub(crate) fn confidential_live_migration(vm: &Vm, instead: &str) -> ApiError {
    ApiError::conflict(
        "confidential_live_migration_unsupported",
        format!(
            "VM {:?} is a confidential VM and cannot be migrated live; stop it and start it on another node, or use {instead}",
            vm.name
        ),
    )
}

/// 400 `hardened_requires`(`details.missing`에 고칠 칸)
pub(crate) fn hardened_requires(message: String, missing: &[&str]) -> ApiError {
    let mut e = ApiError::new(StatusCode::BAD_REQUEST, "hardened_requires", message);
    e.details = Some(serde_json::json!({ "missing": missing }));
    e
}

/// 시작이 노드를 고를 수 있다: 노드가 없거나, 그 노드가 유지보수 중이거나 hard 배치 규칙을 어긴다(아래 시작의
/// 닫힘과 같은 조건 — 잠그기 전에 보므로 그사이 바뀌면 부하 없이 고른다). 그때만 점수용 부하를 읽는다.
fn start_picks(state: &AppState, vm: &Vm) -> Result<bool, ApiError> {
    let Some(node) = vm.spec.node else {
        return Ok(true);
    };
    let Some(node) = state.cluster.get::<NodeSpec>(node)? else {
        return Ok(false);
    };
    if node.spec.maintenance {
        return Ok(true);
    }
    let inv = Inventory::load(&state.cluster)?;
    Ok(!hard_violations(vm, &node, &inv, &Assign::default()).is_empty())
}

/// 빠진 MAC을 채우고, 켜진 채로 만들면 노드를 고른다. cloud-init 평문 비밀번호는 SHA-512 crypt로 바꿔 저장하고
/// 응답에서는 `********`로 가린다. `cloud_init.user_data`가 만든 user-data의 칸(`user`·`password`·`ssh_keys`)을
/// 쓰이지 않게 하면 응답 헤더 `orbivisor-warning`으로 알린다. `machine`을 빼면 지정 노드나 클러스터 아키텍처의
/// 기본값이다(노드 목록을 읽지 못하는 폴더 사용자의 웹 만들기 화면이 쓴다, 아키텍처가 섞였으면 400).
#[utoipa::path(post, path = "/vms", tag = "vms",
    params(MigratedFromQuery),
    request_body = CreateRequest<VmSpec>,
    responses(
        (status = 201, body = Resource<VmSpec, VmStatus>, headers(
            ("orbivisor-warning" = String, description = "a warning about the stored spec (only when there is one)"),
        )),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn create_vm(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Query(migrated): Query<MigratedFromQuery>,
    Json(req): Json<CreateRequest<serde_json::Value>>,
) -> Result<(StatusCode, HeaderMap, Json<Vm>), ApiError> {
    check_name(&req.name)?;
    let migrated = migrated.check(MigratedFrom::DiskImage)?;
    let req = with_machine(&state, req)?;
    // 폴더는 모든 노드가 알아야 쓴다(옛 노드는 폴더 권한을 모른다).
    if req.spec.folder.is_some() {
        require_feature(&state.cluster, FOLDERS)?;
    }
    state
        .authz
        .require_new(&principal, Privilege::VmCreate, Kind::Vm, req.spec.folder)?;
    check_attachments(&state, &principal, &req.spec, None)?;
    crate::cpu::check_flag_privilege(&state, &principal, &req.spec.cpu.flags, &[])?;
    crate::numa::check_privilege(&state, &principal, &req.spec, None)?;
    crate::containers::check_privilege(&state, &principal, &req.spec, None)?;
    crate::quota::precheck_vm(&state.cluster, None, &req.spec)?;
    // 복구 보류(계획 143-3) 중 켜진 채 만들기는 루트 `cluster.admin`만(다른 사용자는 409 `restore_hold`) — 만든 뒤에 적는다.
    let held_start = req.spec.power == PowerState::Running
        && crate::restore_hold::check_start(&state, &principal)?;
    let mut vm: Vm = Resource::new(req.name, req.spec);
    // 주소 전환(계획 128)은 켜진 VM에서 서버가 둔다 — 새 VM은 없다.
    vm.spec.nics.iter_mut().for_each(|n| n.ip_transition = None);
    vm.labels = req.labels;
    crate::fence::label_new(
        crate::fence::of(&state, &principal)?.as_ref(),
        &mut vm.labels,
    )?;
    set_migrated_from(&mut vm.labels, migrated);
    drop_test_labels(&Default::default(), &mut vm.labels);
    // 암호화 VM(계획 103 §7): 본문의 `spec.encryption` 요청(`{}`·`{"provider"}`)을 새 vTPM DEK로 채운다.
    if let Some(req) = vm.spec.encryption.take() {
        vm.spec.encryption =
            Some(crate::encryption::fill(&state, &req, vm.id, Purpose::Tpm).await?);
    }
    // 부하는 잠그기 전에 읽는다(리더가 아니면 리더에 물을 수 있다). 켜진 채 노드 없이 만들 때만 노드를 고른다.
    let picks = vm.spec.power == PowerState::Running && vm.spec.node.is_none();
    let scoring = score::scorer(&state, picks).await;
    let _lock = state.vm_lock.lock().await;
    let asked = vm.spec.cpu.model.clone();
    // 다른 API 노드가 그새 같은 SDN 주소를 잡았으면(Raft가 거절) 요청 그대로 다시 고른다(계획 65 §9).
    let wanted = vm.spec.clone();
    let mut retries = 0;
    loop {
        prepare(&state, &mut vm, &scoring.scorer())
            .map_err(|e| hide_node_reasons(&state, &principal, e))?;
        // 이름이 겹치면 아래에서 거절된다. 되돌릴 수 없는 표시를 남기지 않는다.
        if state.cluster.get_by_name::<VmSpec>(&vm.name)?.is_none() {
            crate::containers::mark_root(&state.cluster, &vm.spec).await?;
        }
        match state.cluster.create(&vm).await {
            Ok(revision) => {
                vm.revision = revision;
                break;
            }
            Err(e) if crate::ipam::is_ip_taken(&e) && retries < crate::ipam::RETRIES => {
                retries += 1;
                vm.spec = wanted.clone();
            }
            Err(e) => return Err(e.into()),
        }
    }
    if held_start {
        crate::restore_hold::allow_start(&state.cluster, vm.id).await?;
    }
    let from = (asked != vm.spec.cpu.model).then(|| asked.to_string());
    let notes: Vec<String> = crate::cpu::audit_cpu(&vm.spec.cpu, None, from.as_deref())
        .into_iter()
        .chain(orbivisor_types::numa::audit(&vm.spec, None))
        .chain(qos_notes(&vm.spec, None))
        .chain(gpu_note(&vm.spec, None))
        .chain(crate::usb::note(&vm.spec, None))
        .chain(crate::shares::note(&vm.spec, None))
        .chain(allowed_address_notes(&vm.spec, None))
        .collect();
    if !notes.is_empty() {
        audit.detail(format!("vm create {} {}", vm.name, notes.join(" ")));
    }
    let headers = warning_header(&vm.spec);
    Ok((StatusCode::CREATED, headers, Json(public_vm(vm))))
}

/// GPU 청구가 바뀌었으면 감사 설명 `vm.gpu pool[:profile]xN,…`(계획 94 §11 — 비면 `vm.gpu none`)
/// 감사 설명의 HA 부분(계획 135): 활성 HA를 켜거나 껐으면 `ha=on`·`ha=off`.
/// 보호 준비 중 표(계획 135)를 뺀 status. 표가 없으면 None.
fn without_protect_pending(status: &VmStatus) -> Option<VmStatus> {
    status.ha.as_ref()?.protect_pending?;
    let mut status = status.clone();
    if let Some(ha) = status.ha.as_mut() {
        ha.protect_pending = None;
        if *ha == VmHaStatus::default() {
            status.ha = None;
        }
    }
    Some(status)
}

/// PUT의 감사 설명에 크기 바꾼 것을 남긴다(`vcpus=2→4 memory_mib=1024→2048`): 목록 ⋯ 메뉴의 vCPU·메모리 바꾸기만
/// 하면 설명이 비었다. 상한(`max_vcpus`·`max_memory_mib`)도 바뀌면 적는다. 같으면 None.
fn size_note(spec: &VmSpec, before: Option<&VmSpec>) -> Option<String> {
    let b = before?;
    let mut out = Vec::new();
    let mut note = |name: &str, old: Option<u32>, new: Option<u32>| {
        if old != new {
            let show = |v: Option<u32>| v.map_or("none".to_string(), |v| v.to_string());
            out.push(format!("{name}={}→{}", show(old), show(new)));
        }
    };
    note("vcpus", Some(b.cpu.vcpus()), Some(spec.cpu.vcpus()));
    note(
        "max_vcpus",
        b.cpu.max_vcpus.map(u32::from),
        spec.cpu.max_vcpus.map(u32::from),
    );
    note("memory_mib", Some(b.memory_mib), Some(spec.memory_mib));
    note("max_memory_mib", b.max_memory_mib, spec.max_memory_mib);
    (!out.is_empty()).then(|| out.join(" "))
}

fn ha_note(spec: &VmSpec, before: Option<&VmSpec>) -> Option<String> {
    let was = before.is_some_and(VmSpec::ha_active);
    match (was, spec.ha_active()) {
        (false, true) => Some("ha=on".into()),
        (true, false) => Some("ha=off".into()),
        _ => None,
    }
}

fn gpu_note(spec: &VmSpec, before: Option<&VmSpec>) -> Option<String> {
    let had = before.map_or(&[][..], |b| &b.gpus[..]);
    if had == &spec.gpus[..] {
        return None;
    }
    let list: Vec<String> = spec
        .gpus
        .iter()
        .map(|r| {
            let mut s = r.pool.clone();
            if let Some(p) = &r.profile {
                s.push(':');
                s.push_str(p);
            }
            if r.count != 1 {
                s.push_str(&format!("x{}", r.count));
            }
            if let Some(d) = &r.device {
                s.push('@');
                s.push_str(d);
            }
            s
        })
        .collect();
    Some(if list.is_empty() {
        "vm.gpu none".into()
    } else {
        format!("vm.gpu {}", list.join(","))
    })
}

/// 만들기 요청의 spec을 푼다. `machine`이 없으면 [`default_machine`]으로 채운다.
fn with_machine(
    state: &AppState,
    req: CreateRequest<serde_json::Value>,
) -> Result<CreateRequest<VmSpec>, ApiError> {
    let CreateRequest {
        name,
        labels,
        mut spec,
    } = req;
    fill_machine(state, &mut spec)?;
    let spec = parse_spec(spec)?;
    Ok(CreateRequest { name, labels, spec })
}

/// 만들기 spec(JSON)에 `machine`이 없으면 [`default_machine`]으로 채운다.
pub(crate) fn fill_machine(state: &AppState, spec: &mut serde_json::Value) -> Result<(), ApiError> {
    if let Some(obj) = spec.as_object_mut()
        && !obj.contains_key("machine")
    {
        let node = obj
            .get("node")
            .and_then(|n| n.as_str())
            .and_then(|n| n.parse::<Uuid>().ok());
        let (_, nodes) = state.cluster.list::<NodeSpec>()?;
        let machine = default_machine(&nodes, node)?;
        obj.insert(
            "machine".into(),
            serde_json::to_value(machine).expect("machine"),
        );
    }
    Ok(())
}

/// 만들기 spec(JSON)을 푼다(못 풀면 400).
pub(crate) fn parse_spec(spec: serde_json::Value) -> Result<VmSpec, ApiError> {
    serde_json::from_value(spec).map_err(|e| ApiError::bad_request(format!("spec: {e}")))
}

/// `machine`을 뺀 만들기의 머신: 지정 노드(`node`)의 아키텍처, 아니면 아키텍처를 아는 노드(위트니스 제외)가 모두
/// 같을 때 그 아키텍처의 머신이다(웹 `defaultMachine`과 같다). 아는 노드가 없으면 이 노드의 아키텍처이고,
/// 아키텍처가 섞였으면 400이다(고를 수 없다).
pub(crate) fn default_machine(nodes: &[Node], node: Option<Uuid>) -> Result<MachineType, ApiError> {
    if let Some(arch) = node
        .and_then(|id| nodes.iter().find(|n| n.id == id))
        .and_then(|n| n.status.arch)
    {
        return Ok(arch.machine());
    }
    let mut archs: Vec<Arch> = Vec::new();
    for arch in nodes
        .iter()
        .filter(|n| !n.spec.witness)
        .filter_map(|n| n.status.arch)
    {
        if !archs.contains(&arch) {
            archs.push(arch);
        }
    }
    match archs.as_slice() {
        [] => Ok(Arch::native().machine()),
        [arch] => Ok(arch.machine()),
        _ => Err(ApiError::bad_request(
            "give spec.machine: the cluster has nodes of more than one architecture",
        )),
    }
}

/// [`user_data_warning`]이 있으면 그 응답 헤더
pub(crate) fn warning_header(spec: &VmSpec) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Some(warning) = user_data_warning(spec) {
        headers.insert(WARNING, HeaderValue::from_static(warning));
    }
    headers
}

/// spec 전체를 바꾼다. 실행 중인 VM의 `node`는 바꿀 수 없고 `guest_watch`를 켜고 끌 수 없다(409 `vm_running`). 실행 중인
/// VM의 `ha`를 켜면 VM을 돌리는 노드가 펜싱을 맡았다고 알릴 때까지 `status.ha.protect_pending`(보호 준비 중 — 그동안 HA
/// 복구 없음)이고, 모든 노드가 `ha-live-enable`을 알아야 한다(아니면 409 `vm_running`, 계획 135). NIC의 `security_groups`는
/// 곧바로 적용된다.
///
/// 모든 노드가 `hotplug`를 알면 실행 중인 VM의 하드웨어(CPU·메모리·상한·펌웨어·머신·디스크·NIC) 변경은 핫플러그
/// Task(`vm-hotplug`)를 만들고 그 id를 응답 헤더 `orbivisor-task`로 준다. 상한 안의 vCPU(`cpu.cores`)·메모리, 끝에
/// 붙이는 virtio-blk·scsi 디스크·NIC, 실행 중 붙인 것을 끝에서 떼기는 바로 하고, 나머지는 `status.hardware.pending`(다음
/// 재시작 때 적용)에 남는다. 실행 중 붙인 디스크와 scsi 디스크(켤 때 단 것도)는 가운데서도 뗀다(계획 88 — 모든 노드가
/// `disk-attach`를 알아야 하고 아니면 409 `cluster_upgrading`). 부팅 때 단 virtio-blk·SATA 디스크·NIC 떼기, NIC 가운데 떼기,
/// 순서·버스·MAC·모델·네트워크 바꾸기, SATA 디스크 붙이기는 409 `vm_running`, 핫플러그 없이 켠 VM이나 빈 루트 포트가 없을 때의
/// 디스크·NIC 붙이기·떼기는 409
/// `hotplug_unavailable`, 켜거나 끄는 중이거나 앞의 핫플러그 Task가 끝나지 않았으면 409 `vm_busy`, 메모리를 바로
/// 늘릴 미할당 메모리가 노드에 없으면 409 `no_capacity`다. 같은 PUT으로 끄는(`power: stopped`) VM의 하드웨어 변경은
/// Task 없이 다음 시작부터 적용된다. 기능이 모자라거나 켜져 있어야 하지만 QEMU가 없는 VM(실패, 다시 켜기를
/// 기다림)은 실행 중에 디스크와 NIC 개수·순서·MAC을 바꿀 수 없고(보안 그룹을 건 NIC가 있으면 `security_groups`만)
/// 다른 변경은 다음 시작부터 적용된다. `If-Match`가 없으면 검증한 revision에 쓰고, 그
/// 사이 바뀌었으면 다시 읽어 검증한다.
///
/// CD-ROM 매체(`cdroms[i].iso`)는 실행 중에도 핫플러그 Task로 바꾼다(드라이브 더하기·빼기는 409 `vm_running`, CD
/// 부팅 순서와 `cloud_init`은 다음 재시작 때 적용). `cloud_init.password`가 `********`이면 저장된 비밀번호를 그대로
/// 둔다(받은 스펙을 고쳐 다시 보내는 길). 경고는 `POST /vms`처럼 `orbivisor-warning`이다.
///
/// 실행 중 VM의 GPU 청구(`gpus`) 바꿈은 핫플러그하지 않고 다음 켤 때 적용할 보류(`gpus`, 자세한 설명
/// `gpu_hotplug_unsupported`)가 된다(계획 94-4).
///
/// `template`은 바꾸지 않는다(`POST`·`DELETE /vms/{key}/template`). 템플릿은 켤 수 없고(`power: running`은 409
/// `vm_is_template`) 디스크 목록(볼륨·버스·개수)을 바꿀 수 없으며(409 `vm_is_template`) `ha`·`replication`·
/// `snapshot_schedule`을 가질 수 없다(400). 연결 복제 디스크가 있는 VM의 복제 대상(`replication`)은 400이다.
///
/// `tpm`·`secure_boot`가 켜진 스펙은 모든 노드가 `vtpm`을, `guest_agent`가 있는 스펙은 `guest-agent`를 알아야 한다(409
/// `cluster_upgrading`). 실행 중에 `tpm`이나 게스트 에이전트 채널(`guest_agent`)을 켜고 끄면 다음 재시작 때 적용하는
/// 보류(`status.hardware.pending`)가 되고, `guest_agent`의 `freeze_fs`·`shutdown`은 바로 적용된다. `secure_boot`는
/// 실행 중이면 409 `vm_running`, UEFI 변수가 있으면(`status.firmware_node`) 409 `firmware_reset_required`다(변수 초기화와
/// 함께 `POST /vms/{key}/firmware/reset`의 `secure_boot`로 바꾼다). 끝나지 않은 펌웨어 초기화 Task가 있으면 켜기는 409
/// `vm_busy`다.
///
/// CPU 정책(`cpu.policy`·`thread_policy`·`emulator`)·vNUMA(`numa`)·`hugepages`(계획 64)는 모든 노드가 `numa`를 알아야
/// 하고(409 `cluster_upgrading`) 맞지 않으면 400 `invalid_numa`다. 전용 CPU·hugepages를 켜거나 그 칸을 바꾸려면 그 VM의
/// `vm.dedicated`가 든다(403). 실행 중에 바꾸면 보류 `numa`(다음 전원 껐다 켜기 때 적용)이고, 전용 VM의 vCPU·메모리는
/// 핫플러그 상한 안에서 바로 바꾼다(켤 때 상한까지 pCPU를 잡아 두었다).
///
/// 기밀 VM(`confidential`, 계획 106)은 모든 노드가 `confidential-vm`을 알아야 하고(409 `cluster_upgrading`), 함께 쓸 수 없는
/// 칸이 있으면 400 `confidential_conflicts`(`details.conflicts`), 켜거나 기술을 바꿀 때 그 기술이 `ready`인 노드가 없으면 409
/// `confidential_unavailable`, 실행 중에 켜고 끄거나 바꾸면 409 `vm_running`이다.
#[utoipa::path(put, path = "/vms/{key}", tag = "vms",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = UpdateRequest<VmSpec>,
    responses(
        (status = 200, body = Resource<VmSpec, VmStatus>, headers(
            ("orbivisor-task" = String, description = "id of the vm-hotplug task that applies a hardware change to the running VM (only when one was created)"),
            ("orbivisor-warning" = String, description = "a warning about the stored spec (only when there is one)"),
        )),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn update_vm(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateRequest<VmSpec>>,
) -> Result<(HeaderMap, Json<Vm>), ApiError> {
    let expected = if_match(&headers)?;
    // 울타리 토큰(계획 88)은 울타리 레이블을 지우거나 바꾸지 못한다(VM이 울타리 안인지는 경로표가 봤다).
    crate::fence::require_kept(crate::fence::of(&state, &principal)?.as_ref(), &req.labels)?;
    let picks = req.spec.power == PowerState::Running && req.spec.node.is_none();
    // 감사 설명의 CPU·NUMA 부분(계획 63·64): 바꾸기 전 스펙
    let before = std::sync::Mutex::new(None);
    // 복구 보류(계획 143-3) 중 켜기는 루트 `cluster.admin`만(다른 사용자는 409 `restore_hold`) — 쓴 뒤에 적는다.
    let held_start = std::sync::atomic::AtomicBool::new(false);
    let (headers, vm) = write_spec(&state, &key, expected, picks, |current| {
        *before.lock().unwrap() = Some(current.spec.clone());
        if req.spec.power == PowerState::Running
            && current.spec.power != PowerState::Running
            && crate::restore_hold::check_start(&state, &principal)?
        {
            crate::restore_hold::check_not_running_elsewhere(&state.cluster, current.id)?;
            held_start.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        // 옮기기는 원본·대상 폴더의 `inventory.move`를 따로 보는 `POST /folders/{id}/members`로만 한다.
        if req.spec.folder != current.spec.folder {
            return Err(ApiError::bad_request(
                "use POST /folders/{id}/members to move a VM to another folder",
            ));
        }
        check_attachments(&state, &principal, &req.spec, Some(&current.spec))?;
        crate::cpu::check_flag_privilege(
            &state,
            &principal,
            &req.spec.cpu.flags,
            &current.spec.cpu.flags,
        )?;
        crate::numa::check_privilege(&state, &principal, &req.spec, Some(current))?;
        crate::containers::check_privilege(&state, &principal, &req.spec, Some(current))?;
        // 템플릿 표시는 바꾸기·되돌리기 경로(`/vms/{key}/template`)로만 바꾼다. 이 필드를 모르는 옛 클라이언트의
        // PUT이 템플릿을 보통 VM으로 만들지 않게 저장된 값을 둔다.
        let mut spec = req.spec.clone();
        spec.template = current.spec.template;
        // 이중화도 그 경로(`/vms/{key}/ft`)로만 켜고 끈다.
        spec.ft = current.spec.ft.clone();
        Ok((spec, req.labels.clone()))
    })
    .await
    .map_err(|e| hide_node_reasons(&state, &principal, e))?;
    if held_start.into_inner() {
        crate::restore_hold::allow_start(&state.cluster, vm.id).await?;
    }
    let from = (req.spec.cpu.model != vm.spec.cpu.model).then(|| req.spec.cpu.model.to_string());
    let before = before.into_inner().unwrap();
    let notes: Vec<String> = crate::cpu::audit_cpu(
        &vm.spec.cpu,
        before.as_ref().map(|s| &s.cpu),
        from.as_deref(),
    )
    .into_iter()
    .chain(orbivisor_types::numa::audit(&vm.spec, before.as_ref()))
    .chain(qos_notes(&vm.spec, before.as_ref()))
    .chain(gpu_note(&vm.spec, before.as_ref()))
    .chain(crate::usb::note(&vm.spec, before.as_ref()))
    .chain(crate::shares::note(&vm.spec, before.as_ref()))
    .chain(size_note(&vm.spec, before.as_ref()))
    .chain(ha_note(&vm.spec, before.as_ref()))
    .chain(crate::ip_transition::audit(&vm.spec, before.as_ref()))
    .chain(allowed_address_notes(&vm.spec, before.as_ref()))
    .collect();
    if !notes.is_empty() {
        audit.detail(format!("vm set {} {}", vm.name, notes.join(" ")));
    }
    // NIC가 네트워크를 바꿨으면 그 NIC를 멤버로 가진 부하 분산기의 건강 검사 출발 주소를 다시 고른다(리뷰 2 m4).
    let moved = before.as_ref().is_some_and(|b| {
        vm.spec.nics.iter().any(|n| {
            b.nics
                .iter()
                .any(|o| o.mac.is_some() && o.mac == n.mac && o.network != n.network)
        })
    });
    if moved {
        Box::pin(crate::load_balancers::refresh_monitors(
            &state.cluster,
            vm.id,
        ))
        .await;
    }
    Ok((headers, Json(vm)))
}

/// VM `key`의 스펙과 레이블을 `edit`(지금 VM → 새 스펙·레이블)으로 바꿔 쓴다: [`update_vm`]의 검사와 실행 중
/// 하드웨어 변경의 핫플러그 Task. 응답 헤더(`orbivisor-task`·`orbivisor-warning`)와 가린 VM을 돌려준다. `picks`면
/// 노드를 고를 때 쓸 부하를 읽는다.
pub(crate) async fn write_spec(
    state: &AppState,
    key: &str,
    expected: Option<u64>,
    picks: bool,
    edit: impl Fn(&Vm) -> Result<(VmSpec, BTreeMap<String, String>), ApiError>,
) -> Result<(HeaderMap, Vm), ApiError> {
    let scoring = score::scorer(state, picks).await;
    let mut ip_retries = 0;
    for _ in 0..10 {
        let _lock = state.vm_lock.lock().await;
        let current = lookup::<VmSpec>(&state.cluster, key)?;
        check_no_migration(state, &current)?;
        check_no_snapshot_task(state, &current)?;
        check_no_untemplate_task(state, &current)?;
        if let Some(expected) = expected
            && expected != current.revision
        {
            return Err(ClusterError::Rejected(Rejection::RevisionMismatch {
                expected,
                actual: current.revision,
            })
            .into());
        }
        let (spec, labels) = edit(&current)?;
        // 이전 출처 레이블은 서버만 단다 — 고치기가 붙이거나 지우지 않는다(리뷰 2 중요 4)
        let mut labels = keep_migrated_from(&current.labels, labels);
        drop_test_labels(&current.labels, &mut labels);
        // 라이브 복원 중인 VM(계획 68)은 그 노드의 배선(디스크마다)으로만 켜진다: 디스크·노드를 바꾸지 않는다.
        if spec.disks != current.spec.disks || spec.node != current.spec.node {
            check_not_restoring(&current)?;
        }
        // 템플릿의 디스크 목록(볼륨·버스·개수)은 배포한 연결 복제의 기반이라 바꿀 수 없다(계획 58 §3).
        if current.spec.template
            && spec.template
            && disk_layout(&spec) != disk_layout(&current.spec)
        {
            return Err(ApiError::conflict(
                "vm_is_template",
                format!(
                    "the disks of template {:?} cannot change; convert it back to a VM first",
                    current.name
                ),
            ));
        }
        let mut next = current.clone();
        next.spec = spec;
        next.labels = labels;
        prepare(state, &mut next, &scoring.scorer())?;
        let (mut spec, labels) = (next.spec, next.labels);
        crate::ft_api::check_edit(&current, &spec)?;
        // 켜진 VM의 NIC 주소 바꾸기(계획 128): 옛 주소를 함께 받는 전환을 서버가 정한다(요청의 칸은 버림). 모든 노드가
        // `live-nic-ip`를 알지 않으면 지금처럼 409 `vm_running`.
        crate::ip_transition::apply(
            &current,
            &mut spec,
            is_stopped(&current),
            missing_feature(&state.cluster, orbivisor_types::node::LIVE_NIC_IP)?.is_empty(),
            orbivisor_types::task::now_ms(),
        )?;
        if spec.node != current.spec.node && !is_stopped(&current) {
            return Err(vm_running(&current, "move"));
        }
        // 게스트 OS는 화면·CD 장치를 바꾼다(virt) — 도는 QEMU와 마이그레이션 대상이 어긋나지 않게 꺼진 VM에서만.
        if spec.guest_os != current.spec.guest_os && !is_stopped(&current) {
            return Err(vm_running(&current, "change the guest OS of"));
        }
        // NIC 큐 수(계획 139-1)는 tap·장치 모양이라 꺼진 VM에서만 바꾼다.
        if !is_stopped(&current) && nic_queues_changed(&current.spec, &spec) {
            return Err(vm_running(&current, "change the NIC queues of"));
        }
        // 기밀 VM(계획 106 §2)은 켤 때 메모리 암호화가 정해진다 — 꺼진 VM에서만 켜고 끄고 바꾼다.
        if spec.confidential != current.spec.confidential && !is_stopped(&current) {
            return Err(vm_running(
                &current,
                "turn confidential computing on or off for",
            ));
        }
        if !is_stopped(&current) {
            check_running_network(state, &current, &spec)?;
        }
        // Secure Boot는 꺼진 VM에서, UEFI 변수가 없을 때만 바꾼다(변수 초기화와 함께 바꾸기는
        // `POST /vms/{key}/firmware/reset`).
        if spec.secure_boot != current.spec.secure_boot {
            check_secure_boot_change(&current, spec.secure_boot)?;
        }
        // 모든 노드가 `hotplug`를 알면 실행 중인 VM의 하드웨어 변경을 핫플러그 Task로 맞춘다. 같은 PUT으로 끄면
        // 다음 시작부터 적용하는 변경이다. 켜져 있어야 하지만 QEMU가 없고 전원 Task도 없는 VM(실패, 다시 켜기를
        // 기다림)은 지금 규칙대로 받는다(CPU·메모리는 다음 시작부터, 디스크·NIC 순서는 그대로).
        let hot = !is_stopped(&current) && missing_feature(&state.cluster, HOTPLUG)?.is_empty();
        let stopping = spec.power == PowerState::Stopped;
        let idle = current.status.hardware.is_none()
            && matches!(current.status.phase, VmPhase::Stopped | VmPhase::Failed)
            && !power_task_running(state, &current)?;
        let changed = hotplug::hardware_changed(&current.spec, &spec);
        let hotplug = hot && !stopping && !idle && changed;
        if hotplug {
            check_hot_change(state, &current, &spec)?;
        } else if !(is_stopped(&current) || hot && stopping) {
            check_running_devices(&current, &spec)?;
        }
        // 끄면서 바꾸는 하드웨어도 끝나지 않은 핫플러그 Task의 되돌리기가 지우지 않게 기다린다.
        if hot && stopping && changed {
            check_no_hotplug_task(state, &current)?;
        }
        if spec.power == PowerState::Running && current.spec.power == PowerState::Stopped {
            check_stopping_devices(&current, &spec)?;
            check_no_firmware_reset_task(state, &current)?;
        }
        // 켜진 VM의 HA 켜기(계획 135): 노드가 과반수와 끊긴 동안 켜면 그 노드는 HA인 줄 모르고 펜싱하지 않는다. 그래서
        // 스펙보다 먼저 status에 보호 준비 중 표를 쓰고, 리더는 그 노드가 펜싱을 맡았다고 알려 표를 지울 때까지 VM을 HA가
        // 아닌 것처럼 다룬다. 옛 노드가 있으면(표를 모름) 지금처럼 멈춘 VM에서만. 끄기는 언제든.
        let live_enable = spec.ha_active() && !current.spec.ha_active() && !is_stopped(&current);
        if live_enable && !missing_feature(&state.cluster, HA_LIVE_ENABLE)?.is_empty() {
            return Err(ApiError::conflict(
                "vm_running",
                format!(
                    "cannot turn on HA for VM {:?} while it is running until every node is upgraded; finish the upgrade or turn on HA while the VM is stopped",
                    current.name
                ),
            ));
        }
        // 게스트 에이전트 채널은 `guest_watch`가 있는 VM에만 다는 장치다. 실행 중에 켜거나 끄면 도는 QEMU와
        // 어긋나 라이브 마이그레이션(비우기·종료·되돌아가기·옮기기)이 장치 차이로 실패한다. 시간만 바꾸기는 된다.
        let watched = |s: &VmSpec| s.ha.as_ref().is_some_and(|ha| ha.guest_watch.is_some());
        if watched(&spec) != watched(&current.spec) && !is_stopped(&current) {
            return Err(ApiError::conflict(
                "vm_running",
                format!(
                    "cannot turn guest_watch on or off for VM {:?} while it is running; guest_watch can be turned on or off only while the VM is stopped",
                    current.name
                ),
            ));
        }
        // 폴더 할당량(핫플러그·CPU·메모리·디스크 붙이기, 템플릿 되돌리기)
        crate::quota::precheck_vm(&state.cluster, Some((current.id, &current.spec)), &spec)?;
        // 보호 준비 중 표를 먼저 쓰고 그 revision에 스펙을 쓴다: 그 사이 누가 쓰면 스펙 쓰기가 실패하고 다시 한다. 스펙만
        // 실패하면 표가 HA 꺼진 VM에 남는데 뜻이 없다(리더는 HA가 아닌 VM을 복구하지 않는다). 다시 켜면 새 표로 바뀌고, 멈춘
        // VM에서 켜면 노드가 지운다(QEMU가 없음).
        crate::containers::mark_root(&state.cluster, &spec).await?;
        let mut revision = current.revision;
        if live_enable {
            let mut status = current.status.clone();
            let mut ha = status.ha.take().unwrap_or_default();
            ha.protect_pending = Some(Uuid::new_v4());
            status.ha = Some(ha);
            match state
                .cluster
                .update_status_checked::<VmSpec>(current.id, current.revision, &status)
                .await
            {
                Ok(r) => revision = r,
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. }))
                    if expected.is_none() =>
                {
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
        }
        match state
            .cluster
            .update_spec(current.id, Some(revision), labels, &spec)
            .await
        {
            Ok(written) => {
                // HA를 끄면(노드가 아직 알리지 않았어도) 보호 준비 중 표를 지운다: 스펙을 먼저 썼으므로 리더는 이미 이 VM을
                // 보지 않는다. 노드는 HA 아닌 VM의 표를 지우지 않으므로 그대로 두면 멈춘 채 다시 켤 때까지 남았다. 그새
                // 다른 쓰기가 있으면 두고 간다(남아도 안전한 쪽).
                if !spec.ha_active()
                    && let Some(cleared) = without_protect_pending(&current.status)
                    && let Err(e) = state
                        .cluster
                        .update_status_checked::<VmSpec>(current.id, written, &cleared)
                        .await
                {
                    tracing::debug!(vm = %current.id, error = %e, "left the HA protect-pending mark after turning HA off");
                }
            }
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. }))
                if expected.is_none() =>
            {
                continue;
            }
            // 다른 API 노드가 그새 같은 SDN 주소를 잡았다: 다시 고른다(계획 65 §9).
            Err(e) if crate::ipam::is_ip_taken(&e) && ip_retries < crate::ipam::RETRIES => {
                ip_retries += 1;
                continue;
            }
            Err(e) => return Err(e.into()),
        }
        // 같은 잠금 안에서 Task를 만들어 그사이 마이그레이션이 시작하지 않게 한다.
        let mut response = warning_header(&spec);
        if hotplug {
            // 스펙은 이미 썼다. Task를 만들지 못하면 헤더 없이 200이고 변경은 `vm hotplug`로 다시 맞출 수 있다.
            match start_hotplug(state, &current).await {
                Ok(task) => {
                    response.insert(
                        TASK,
                        HeaderValue::from_str(&task.id.to_string()).expect("uuid"),
                    );
                }
                Err(e) => {
                    tracing::warn!(vm = %current.id, error = %e.message, "cannot start the hotplug task after updating the spec; run `vm hotplug` to apply it");
                }
            }
        }
        let vm = lookup::<VmSpec>(&state.cluster, &current.id.to_string())?;
        return Ok((response, public_vm(vm)));
    }
    Err(ApiError::conflict(
        "busy",
        "the VM kept changing while being updated; try again",
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CdromMediaRequest {
    /// CD-ROM 드라이브 번호(`cdroms`의 순번)
    #[serde(default)]
    pub drive: u8,
    /// 넣을 ISO 볼륨 이름. 없으면 매체를 뺀다.
    #[serde(default)]
    pub iso: Option<String>,
}

/// CD-ROM 드라이브 하나의 매체를 넣거나 뺀다: 스펙의 `cdroms[drive].iso`만 바꿔 `PUT /vms/{key}`와 같은 길로 쓴다
/// (같은 검사, 실행 중이면 `vm-hotplug` Task와 헤더 `orbivisor-task`). 드라이브가 없으면 400, 모든 노드가
/// `install-media`를 알아야 한다(409 `cluster_upgrading`). 지우는 중인(끝나지 않은 지우기 Task가 있는) ISO는 409
/// `volume_in_use`다. 드라이브 더하기·빼기는 `PUT`이다(꺼진 VM). 템플릿에 매체를 넣으면 409 `vm_is_template`이다.
#[utoipa::path(post, path = "/vms/{key}/cdrom", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    request_body = CdromMediaRequest,
    responses(
        (status = 200, body = Resource<VmSpec, VmStatus>, headers(
            ("orbivisor-task" = String, description = "id of the vm-hotplug task that changes the medium of the running VM (only when one was created)"),
        )),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn cdrom_media(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<CdromMediaRequest>,
) -> Result<(HeaderMap, Json<Vm>), ApiError> {
    require_feature(&state.cluster, INSTALL_MEDIA)?;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    if let Some(iso) = &req.iso {
        check_not_template(&vm)?;
        // 넣을 ISO를 볼 수 있어야 한다(볼 수 없는 풀의 ISO를 게스트에서 읽지 못하게, 리뷰 1).
        state.authz.require_isos(&principal, [iso.as_str()])?;
    }
    let picks = vm.spec.power == PowerState::Running && vm.spec.node.is_none();
    let drive = usize::from(req.drive);
    let (headers, vm) = write_spec(&state, &key, None, picks, |current| {
        let mut spec = current.spec.clone();
        let Some(cdrom) = spec.cdroms.get_mut(drive) else {
            return Err(ApiError::bad_request(format!(
                "VM {:?} has no CD-ROM drive {drive}",
                current.name
            )));
        };
        cdrom.iso = req.iso.clone();
        Ok((spec, current.labels.clone()))
    })
    .await
    .map_err(|e| hide_node_reasons(&state, &principal, e))?;
    let what = match &req.iso {
        Some(iso) => format!("insert {iso}"),
        None => "eject".into(),
    };
    audit.detail(format!("vm cdrom {} drive {drive}: {what}", vm.name));
    Ok((headers, Json(vm)))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VmHaRequest {
    /// 켜면 참, 끄면 거짓
    pub enabled: bool,
}

/// VM의 HA를 켜거나 끈다(계획 135 — VM 목록·여러 대). 켜기: 정책이 없으면 기본 정책, `ignored`면 `started`(나머지 값은
/// 그대로). 끄기: 기본 정책이면 없애고 아니면 `ignored`(우선순위·그룹을 잃지 않음). 이미 그 상태면 그대로 200이다.
/// `PUT /vms/{key}`와 같은 길로 쓴다(같은 검사 — HA 가능 노드 409 `ha_unsupported`, 템플릿 400). 켜진 VM의 HA를 켜면
/// 노드가 펜싱을 맡았다고 알릴 때까지 `status.ha.protect_pending`(보호 준비 중)이다. 모든 노드가 `ha-live-enable`을
/// 알아야 한다(VM을 찾기 전 409 `cluster_upgrading`).
#[utoipa::path(post, path = "/vms/{key}/ha", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    request_body = VmHaRequest,
    responses(
        (status = 200, body = Resource<VmSpec, VmStatus>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn set_vm_ha(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<VmHaRequest>,
) -> Result<Json<Vm>, ApiError> {
    require_feature(&state.cluster, HA_LIVE_ENABLE)?;
    let (_, vm) = write_spec(&state, &key, None, false, |current| {
        let mut spec = current.spec.clone();
        spec.ha = match (req.enabled, spec.ha.take()) {
            (true, None) => Some(VmHa::default()),
            (true, Some(ha)) if ha.state == HaState::Ignored => Some(VmHa {
                state: HaState::Started,
                ..ha
            }),
            (false, Some(ha)) if ha == VmHa::default() => None,
            (false, Some(ha)) => Some(VmHa {
                state: HaState::Ignored,
                ..ha
            }),
            (_, ha) => ha,
        };
        Ok((spec, current.labels.clone()))
    })
    .await
    .map_err(|e| hide_node_reasons(&state, &principal, e))?;
    let what = if req.enabled { "on" } else { "off" };
    audit.detail(format!("vm ha {} {what}", vm.name));
    Ok(Json(vm))
}

#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub struct ConvertQuery {
    /// 디스크의 Linux에 게스트 에이전트를 넣은 뒤 바꾼다(202 Task — cloud-init 없는 이미지)
    #[serde(default)]
    #[param(default = false)]
    pub guest_tools: bool,
}

/// VM을 템플릿으로 바꾼다(계획 58 §3, Raft 쓰기 하나). 꺼져 있어야 하고(409 `vm_running`), 마이그레이션·스냅샷·
/// 복제·백업 Task가 없어야 하며(409 `vm_busy`), 스냅샷이 없어야 한다(409 `vm_has_snapshots` — 템플릿의 되돌리기가
/// 연결 복제의 기반을 바꾸면 안 된다). `ha`·`replication`·`snapshot_schedule`이 있거나 디스크가 연결 복제면 400이다.
/// 모든 노드가 `templates`를 알아야 한다(409 `cluster_upgrading`). 이미 템플릿이면 그대로 200이다. 저장소에는
/// 아무것도 하지 않는다(기반 스냅샷은 첫 연결 복제가 만든다).
///
/// `guest_tools=true`면(계획 96-8) 디스크의 Linux에 Orbivisor 게스트 에이전트를 넣은 뒤 바꾸는 Task(`vm-template-tools`)를
/// 돌려준다(202). cloud-init이 없는 이미지용이고 ext4·XFS·Btrfs 루트만 된다. VM의 노드에 파일 복원 도우미 이미지(409
/// `file_restore_unavailable`)와 게스트 도구 ISO(409 `guest_tools_missing`)가 있어야 하고, 모든 노드가 `guest-tools-inject`를
/// 알아야 한다. 이미 템플릿이면 409 `vm_is_template`, Windows면 400이다.
#[utoipa::path(post, path = "/vms/{key}/template", tag = "vms",
    params(("key" = String, Path, description = "id or name"), ConvertQuery, ("If-Match" = Option<u64>, Header)),
    responses(
        (status = 200, body = Resource<VmSpec, VmStatus>),
        (status = 202, body = Resource<TaskSpec, TaskStatus>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn convert_template(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(query): Query<ConvertQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_feature(&state.cluster, TEMPLATES)?;
    let expected = if_match(&headers)?;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    crate::containers::refuse(&vm, "templates")?;
    if query.guest_tools {
        let task = convert_with_tools(&state, &vm, expected).await?;
        audit.detail(format!("vm template {} with guest tools", vm.name));
        return Ok((StatusCode::ACCEPTED, Json(task)).into_response());
    }
    if vm.spec.template {
        return Ok(Json(public_vm(vm)).into_response());
    }
    // 마이그레이션·전원·스냅샷·복제·백업 Task가 도는 VM은 바꾸지 않는다(설계 §3).
    check_not_busy(&state, &vm)?;
    check_no_snapshot_task(&state, &vm)?;
    let (_, vm) = write_spec(&state, &key, expected, false, |current| {
        check_convertible(&state, current)?;
        let mut spec = current.spec.clone();
        spec.template = true;
        Ok((spec, current.labels.clone()))
    })
    .await?;
    audit.detail(format!("vm template {}", vm.name));
    Ok(Json(vm).into_response())
}

/// 템플릿으로 바꿀 VM: 꺼져 있고(409 `vm_running`) 스냅샷이 없다(409 `vm_has_snapshots`).
fn check_convertible(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    if !is_stopped(vm) {
        return Err(vm_running(vm, "make a template of"));
    }
    let snapshots = count_snapshots(state, vm.id)?;
    if snapshots > 0 {
        return Err(ApiError::conflict(
            "vm_has_snapshots",
            format!(
                "VM {:?} has {snapshots} snapshot(s); delete them before making a template",
                vm.name
            ),
        ));
    }
    Ok(())
}

/// 에이전트를 넣고 템플릿으로 바꾸는 Task를 만든다(계획 96-8). 바꿀 수 없는 VM은 디스크에 쓰기 전에 여기서 막는다.
async fn convert_with_tools(
    state: &AppState,
    vm: &Vm,
    expected: Option<u64>,
) -> Result<Task, ApiError> {
    require_feature(&state.cluster, orbivisor_types::node::GUEST_TOOLS_INJECT)?;
    check_not_template(vm)?;
    // 켜기(`start`)와 엇갈리지 않게 검사와 Task 만들기를 한 잠금 안에서 한다.
    let _lock = state.vm_lock.lock().await;
    let vm = &lookup::<VmSpec>(&state.cluster, &vm.id.to_string())?;
    if let Some(expected) = expected
        && expected != vm.revision
    {
        return Err(ClusterError::Rejected(Rejection::RevisionMismatch {
            expected,
            actual: vm.revision,
        })
        .into());
    }
    check_not_template(vm)?;
    check_not_busy(state, vm)?;
    // 이 VM이나 그 디스크를 다루는 Task가 하나라도 남았으면 쓰지 않는다(다른 노드에서 도는 것은 줄이 막지 못한다 — 백업 API
    // 쓰기 세션, 암호화, 펌웨어 초기화, 볼륨 크기·스냅샷·옮기기).
    let (_, volumes) = state.cluster.list::<VolumeSpec>()?;
    let targets: Vec<Uuid> = volumes
        .iter()
        .filter(|v| vm_uses_volume(vm, &v.name))
        .map(|v| v.id)
        .chain([vm.id])
        .collect();
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    if let Some(t) = tasks
        .iter()
        .find(|t| targets.contains(&t.spec.target) && !t.status.state.is_finished())
    {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "VM {:?} or one of its disks has an unfinished task ({}); try again when it has finished",
                vm.name, t.id
            ),
        ));
    }
    check_convertible(state, vm)?;
    if vm.spec.guest_os == Some(orbivisor_types::vm::VmGuestOs::Windows) {
        return Err(ApiError::bad_request(
            "guest tools can be added to Linux disks only; install the agent inside Windows",
        ));
    }
    let mut spec = vm.spec.clone();
    spec.template = true;
    check_template_spec(&vm.name, &spec, &Inventory::load(&state.cluster)?)?;
    let node = crate::snapshots::vm_node(state, vm);
    crate::guest::check_can_inject(state, node)?;
    create_task(&state.cluster, TaskOp::VmTemplateTools, vm.id, node).await
}

/// 템플릿을 보통 VM으로 되돌릴 Task(`vm-untemplate`)를 VM의 노드에 만든다(202, 계획 58 §3). 템플릿이 아니면 400,
/// 연결 복제가 남았으면 409 `template_in_use`(쓰는 VM이나 붙지 않은 복제 볼륨의 이름), 앞 되돌리기 Task가 끝나지 않았으면
/// 409 `vm_busy`, 모든 노드가 `templates`를 알아야 한다(409 `cluster_upgrading`). 되돌리기 Task가 끝날 때까지 켜기·고치기·
/// 지우기도 409 `vm_busy`다. Task는 줄에서 기다린 뒤 다시 확인하고 디스크마다 기반 스냅샷을 푼 다음
/// `template: false`를 쓴다.
#[utoipa::path(delete, path = "/vms/{key}/template", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn untemplate_vm(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, TEMPLATES)?;
    // 그새 시작한 배포와의 엇갈림은 Task가 본다(`template: false`를 쓴 뒤 연결 복제를 다시 본다).
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    if !vm.spec.template {
        return Err(ApiError::bad_request(format!(
            "VM {:?} is not a template",
            vm.name
        )));
    }
    let inv = Inventory::load(&state.cluster)?;
    let bases: Vec<Uuid> = inv
        .volumes
        .iter()
        .filter(|v| vm.spec.disks.iter().any(|d| d.volume == v.name))
        .map(|v| v.id)
        .collect();
    // 끝나지 않은 되돌리기가 있으면 둘째는 받지 않는다.
    check_no_untemplate_task(&state, &vm)?;
    let clones = linked_clones(&inv.volumes, &bases);
    if !clones.is_empty() {
        return Err(ApiError::conflict(
            "template_in_use",
            template_in_use_message(&vm.name, &clone_names(&clones, &inv.vms)),
        ));
    }
    let task = create_task(
        &state.cluster,
        TaskOp::VmUntemplate,
        vm.id,
        crate::snapshots::template_node(&state, &vm),
    )
    .await?;
    audit.detail(format!("vm untemplate {}", vm.name));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 이 VM의 전원 Task(시작·정지·강제 정지·재시작)가 끝나지 않았는지(켜는 중이라 곧 QEMU가 생긴다)
fn power_task_running(state: &AppState, vm: &Vm) -> Result<bool, ApiError> {
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    Ok(tasks.iter().any(|t| {
        t.spec.target == vm.id
            && !t.status.state.is_finished()
            && matches!(
                t.spec.op,
                TaskOp::VmStart | TaskOp::VmStop | TaskOp::VmForceStop | TaskOp::VmReboot
            )
    }))
}

/// 실행 중인 VM NIC의 네트워크를 단순 ↔ SDN으로 바꾸기(같은 순번·MAC·모델)는 옮기기 도구만 한다(계획 67 §9.4 — tap만
/// 옮기는 `RelinkNic`은 주소·다리·되돌리기를 함께 다루는 `network-migrate` Task의 몫): 409 `nic_network_live`.
fn check_running_network(state: &AppState, current: &Vm, spec: &VmSpec) -> Result<(), ApiError> {
    let changed: Vec<usize> = spec
        .nics
        .iter()
        .zip(&current.spec.nics)
        .enumerate()
        .filter(|(_, (a, b))| a.mac.is_some() && a.mac == b.mac && a.network != b.network)
        .map(|(i, _)| i)
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    let sdn = |name: &str| {
        networks
            .iter()
            .find(|n| n.name == name)
            .map(|n| n.spec.is_sdn())
    };
    for i in changed {
        let (to, from) = (&spec.nics[i].network, &current.spec.nics[i].network);
        if matches!((sdn(to), sdn(from)), (Some(a), Some(b)) if a != b) {
            return Err(ApiError::conflict(
                "nic_network_live",
                format!(
                    "cannot move NIC {i} of running VM {:?} from network {from:?} to {to:?} by editing it; use `network migrate {from} --to {to}` (it carries the address over and moves the NIC live)",
                    current.name
                ),
            ));
        }
    }
    Ok(())
}

/// `hotplug` 기능이 모자란 클러스터에서 실행 중인 VM의 디스크·NIC 변경을 거절한다(409 `vm_running`).
fn check_running_devices(current: &Vm, spec: &VmSpec) -> Result<(), ApiError> {
    if spec.disks != current.spec.disks {
        return Err(vm_running(current, "change the disks of"));
    }
    // 방화벽 규칙은 spec의 NIC 순번·MAC으로 tap을 정한다. 실행 중에 NIC 구성이 바뀌면 도는 tap과
    // 어긋나 막히지 않은 채가 되므로, 방화벽 NIC가 있으면(전이나 뒤) 그룹만 바꿀 수 있다.
    let firewalled = |s: &VmSpec| s.nics.iter().any(|n| !n.security_groups.is_empty());
    // SDN 주소(`ips`)와 그 전환은 장치가 아니다 — [`crate::ip_transition::apply`]가 따로 본다(계획 128).
    let without_groups = |s: &VmSpec| {
        let mut nics = s.nics.clone();
        nics.iter_mut().for_each(|n| {
            n.security_groups.clear();
            n.ips.clear();
            n.ip_transition = None;
            // 허용 주소(계획 139-2)도 장치가 아니다 — 포트 보안이 곧바로 따른다.
            n.allowed_addresses.clear();
        });
        nics
    };
    let only_groups = || {
        ApiError::conflict(
            "vm_running",
            format!(
                "cannot change the NICs of VM {:?} while it is running; only security groups can change",
                current.name
            ),
        )
    };
    if (firewalled(spec) || firewalled(&current.spec))
        && without_groups(spec) != without_groups(&current.spec)
    {
        return Err(only_groups());
    }
    // 방화벽이 없어도 NIC 개수·순서·MAC은 그대로 둔다. 그룹 없이 바꾼 뒤 그룹을 걸면 위 검사를 비켜
    // 규칙의 tap이 도는 tap과 어긋난다.
    let macs = |s: &VmSpec| s.nics.iter().map(|n| n.mac).collect::<Vec<_>>();
    if macs(spec) != macs(&current.spec) {
        return Err(vm_running(
            current,
            "change the number, order or MAC addresses of the NICs of",
        ));
    }
    // 도는 하드웨어 기록이 있으면(마이그레이션 대상이 기록의 NIC로 켠다) 그룹이 없어도 네트워크·모델을 바꾸지 않는다.
    if current.status.hardware.is_some() && without_groups(spec) != without_groups(&current.spec) {
        return Err(only_groups());
    }
    Ok(())
}

/// 실행 중인 VM `vm`의 하드웨어를 `spec`으로 바꾸는 핫플러그를 받을 수 있는지 본다. 도는 하드웨어 기록이 있는 실행
/// 중 VM이어야 하고 전원 Task와 끝나지 않은 핫플러그 Task가 없어야 하며(409 `vm_busy` — 실패한 Task의 되돌리기가 이
/// 변경을 지우지 않게), 디스크를 바꾸면 크기 늘리기 Task도 없어야 한다. 디스크·NIC
/// 변경은 끝에 붙이기와 실행 중 붙인 것 떼기만 된다([`hotplug::plan`]). 메모리를 바로 늘리면 VM이 도는 노드에 그만큼
/// 미할당 메모리가 있어야 한다(409 `no_capacity`).
fn check_hot_change(state: &AppState, vm: &Vm, spec: &VmSpec) -> Result<(), ApiError> {
    let hw =
        vm.status.hardware.as_ref().filter(|_| {
            vm.spec.power == PowerState::Running && vm.status.phase == VmPhase::Running
        });
    let Some(hw) = hw else {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "VM {:?} is starting or stopping; change its hardware when it is running or stopped",
                vm.name
            ),
        ));
    };
    // 라이브 복원 중(계획 68)에도 CPU·메모리·NIC는 바꾼다. 디스크는 배선이 디스크마다라 바꾸지 않는다.
    if spec.disks != vm.spec.disks {
        check_not_restoring(vm)?;
    }
    check_settled(state, vm)?;
    check_no_hotplug_task(state, vm)?;
    // CD-ROM 드라이브(컨트롤러 포트)는 켤 때만 정해진다.
    if spec.cdroms.len() != hw.cdroms.len() {
        return Err(ApiError::conflict(
            "vm_running",
            format!(
                "cannot add or remove CD-ROM drives of VM {:?} while it is running; change the media instead or stop it first",
                vm.name
            ),
        ));
    }
    // 게스트가 아직 내려 주지 않은 디스크·NIC가 있으면 디스크·NIC 목록은 바꾸지 않는다(떼기를 먼저 마친다).
    let devices = |s: &VmSpec| {
        let mut nics = s.nics.clone();
        nics.iter_mut().for_each(|n| n.security_groups.clear());
        (s.disks.clone(), nics)
    };
    let releasing: Vec<String> = hw
        .unplugging
        .iter()
        .filter(|d| !d.starts_with("cpu"))
        .map(|d| hotplug::device_name(hw, d))
        .collect();
    if !releasing.is_empty() && devices(spec) != devices(&vm.spec) {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "the guest is still releasing {} from VM {:?}; run `vm hotplug` first",
                releasing.join(", "),
                vm.name
            ),
        ));
    }
    let inv = Inventory::load(&state.cluster)?;
    if spec.disks != vm.spec.disks {
        check_no_resize_task(state, &inv, vm)?;
    }
    let node = vm
        .status
        .node
        .and_then(|id| inv.nodes.iter().find(|n| n.id == id));
    let caps = node.and_then(|n| n.status.hotplug).unwrap_or_default();
    let plan =
        hotplug::plan(vm.id, &vm.name, spec, hw, caps).map_err(|e| device_error(vm, hw, e))?;
    check_middle_removal(state, hw, &plan)?;
    check_hot_boot_order(vm, spec, hw, &plan)?;
    check_hotplug_memory(&inv, vm, hw, node, &plan)
}

/// 실행 중 가운데 디스크 떼기(계획 88 — 켤 때 단 scsi 디스크나 뒤에 남는 디스크가 있는 떼기)는 배치에 QEMU 번호 표
/// (`disk_slots`)를 남기므로 모든 노드가 `disk-attach`를 알아야 한다(409 `cluster_upgrading`). 끝에서 떼기는 지금 그대로다.
fn check_middle_removal(
    state: &AppState,
    hw: &RunningHardware,
    plan: &hotplug::Plan,
) -> Result<(), ApiError> {
    let removed: BTreeSet<usize> = plan
        .steps
        .iter()
        .filter_map(|s| match s {
            hotplug::Step::RemoveDisk(i) => Some(*i),
            _ => None,
        })
        .collect();
    let boot = hw
        .layout
        .as_ref()
        .map_or(hw.disks.len(), |l| usize::from(l.boot_disks));
    let middle = removed
        .iter()
        .any(|&i| i < boot || (i + 1..hw.disks.len()).any(|k| !removed.contains(&k)));
    if middle {
        require_feature(&state.cluster, DISK_ATTACH)?;
    }
    Ok(())
}

/// 실행 중 붙일 디스크의 `boot_order`가 도는 QEMU의 `bootindex`(켤 때 단 디스크·CD로 셈한 실제 순서 — CD에는 값을
/// 주지 않아도 매겨진다)와 겹치면 409 `vm_running`: QEMU `device_add`가 겹치는 `bootindex`를 거절한다.
fn check_hot_boot_order(
    vm: &Vm,
    spec: &VmSpec,
    hw: &RunningHardware,
    plan: &hotplug::Plan,
) -> Result<(), ApiError> {
    let boot = hw
        .layout
        .as_ref()
        .map_or(hw.disks.len(), |l| usize::from(l.boot_disks))
        .min(hw.disks.len());
    let disks: Vec<_> = hw.disks[..boot].iter().map(|d| d.boot_order).collect();
    let cdroms: Vec<_> = hw.cdroms.iter().map(|c| c.boot_order).collect();
    let (disks, cdroms) = orbivisor_types::vm::effective_boot(&disks, &cdroms);
    let hot = hw.disks[boot..].iter().map(|d| d.boot_order);
    let used: Vec<(u8, String)> = disks
        .into_iter()
        .chain(hot)
        .enumerate()
        .filter_map(|(i, o)| o.map(|o| (o, format!("disk{i}"))))
        .chain(
            cdroms
                .into_iter()
                .enumerate()
                .filter_map(|(i, o)| o.map(|o| (o, format!("cdrom{i}")))),
        )
        .collect();
    for step in &plan.steps {
        let hotplug::Step::AddDisk { index, .. } = step else {
            continue;
        };
        let Some(order) = spec.disks.get(*index).and_then(|d| d.boot_order) else {
            continue;
        };
        if let Some((_, device)) = used.iter().find(|(o, _)| *o == order) {
            return Err(ApiError::conflict(
                "vm_running",
                format!(
                    "boot_order {order} is already used by {device} in the running VM {:?}; pick another or set it after a restart",
                    vm.name
                ),
            ));
        }
    }
    Ok(())
}

/// 끄는 중인 VM(QEMU가 아직 돌아 기록이 있음)을 다시 켤 때 스펙 `spec`의 디스크·NIC가 도는 장치와 다르면 409
/// `vm_busy`다: 작업자는 도는 QEMU를 그대로 이어 쓰므로 스펙과 장치가 어긋난다. 꺼진 뒤 켜면 스펙대로 켠다.
fn check_stopping_devices(vm: &Vm, spec: &VmSpec) -> Result<(), ApiError> {
    match &vm.status.hardware {
        Some(hw) if !hotplug::devices_match(spec, hw) => Err(ApiError::conflict(
            "vm_busy",
            format!(
                "VM {:?} is stopping with changed devices; start it after it stops",
                vm.name
            ),
        )),
        _ => Ok(()),
    }
}

/// 실행 중에 할 수 없는 디스크·NIC 변경의 409
fn device_error(vm: &Vm, hw: &RunningHardware, e: hotplug::DeviceError) -> ApiError {
    use hotplug::DeviceError;
    match e {
        DeviceError::Changed(what) => ApiError::conflict(
            "vm_running",
            format!(
                "cannot {what} of VM {:?} while it is running; only disks and NICs added at the end can be removed while it runs; stop it first",
                vm.name
            ),
        ),
        DeviceError::SataDisk(volume) => ApiError::conflict(
            "vm_running",
            format!(
                "SATA disks cannot be added while the VM is running; add disk {volume:?} to VM {:?} as virtio-blk or stop it first",
                vm.name
            ),
        ),
        DeviceError::NoLayout => ApiError::conflict(
            "hotplug_unavailable",
            format!(
                "VM {:?} was started without hotplug support; restart it once to add or remove disks and NICs while it runs",
                vm.name
            ),
        ),
        DeviceError::NoFreePort => ApiError::conflict(
            "hotplug_unavailable",
            format!(
                "no free hotplug port ({} in use); restart VM {:?} to add more disks or NICs while it runs",
                hw.layout.as_ref().map_or(0, |l| l.ports),
                vm.name
            ),
        ),
        DeviceError::NoScsiController => ApiError::conflict(
            "hotplug_unavailable",
            format!(
                "VM {:?} was started without a SCSI controller; set scsi_controller and restart it once to add SCSI disks while it runs",
                vm.name
            ),
        ),
    }
}

/// 꺼진 VM만 지울 수 있다. 스냅샷이 남아 있으면 409 `vm_has_snapshots`, 끝나지 않은 스냅샷·복제
/// Task가 있으면 409 `vm_busy`(복제는 원본 VM과 그 스냅샷을 읽는다). 템플릿은 먼저 VM으로 되돌린다(409
/// `vm_is_template`).
#[utoipa::path(delete, path = "/vms/{key}", tag = "vms",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_vm(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    delete_checked(&state, &vm, if_match(&headers)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 지울 수 있는 VM인지: 꺼져 있고, 템플릿이 아니고, 스냅샷도 도는 Task도 없다.
pub(crate) fn check_deletable(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    check_deletable_with(state, vm, 0)
}

/// [`check_deletable`]과 같되, 부르는 쪽이 VM과 함께 지울 스냅샷 `along`개는 세지 않는다.
pub(crate) fn check_deletable_with(
    state: &AppState,
    vm: &Vm,
    along: usize,
) -> Result<(), ApiError> {
    // 되돌리기 Task가 블록 백엔드의 기반 스냅샷을 풀어야 낡은 `opl-base`가 남지 않는다(계획 58 §3).
    if vm.spec.template {
        return Err(ApiError::conflict(
            "vm_is_template",
            format!(
                "convert template {:?} back to a VM before deleting it",
                vm.name
            ),
        ));
    }
    // 라이브 복원 중인 VM은 취소(`discard`)로만 지운다(계획 68 §11.4 — 오버레이·헬퍼를 함께 치움).
    check_not_restoring(vm)?;
    check_no_migration(state, vm)?;
    check_no_untemplate_task(state, vm)?;
    if !is_stopped(vm) {
        return Err(vm_running(vm, "delete"));
    }
    let snapshots = count_snapshots(state, vm.id)?.saturating_sub(along);
    if snapshots > 0 {
        return Err(ApiError::conflict(
            "vm_has_snapshots",
            format!(
                "VM {:?} has {snapshots} snapshot(s); delete them first",
                vm.name
            ),
        ));
    }
    check_no_snapshot_task(state, vm)
}

/// VM을 확인하고([`check_deletable`]) 지운다. 볼륨은 남는다. `revision`을 주면 그사이 바뀐 VM은 지우지 않는다.
pub(crate) async fn delete_checked(
    state: &AppState,
    vm: &Vm,
    revision: Option<u64>,
) -> Result<(), ApiError> {
    check_deletable(state, vm)?;
    state.cluster.delete::<VmSpec>(vm.id, revision).await?;
    crate::permissions::drop_orphans(&state.cluster).await;
    // 이 VM에 붙은 유동 IP를 뗀다(계획 66 §9.5).
    crate::routing::detach_vm(state, vm.id).await;
    if let Err(e) = crate::tasks::ft_protect::drop_unused(&state.cluster, vm.id).await {
        tracing::warn!(vm = %vm.id, error = %e, "cannot remove the volumes of the secondary of a deleted VM");
    }
    Ok(())
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ActionQuery {
    /// `stop`에만 쓴다. `force`면 ACPI 응답을 기다리지 않는다.
    #[serde(default)]
    #[param(inline)]
    pub mode: StopMode,
    /// 검사만 하고 바꾸지 않는다(`start`·`stop`·`reboot` — 200 [`VmActionPreview`], Task 없음, 감사에 적지 않는다).
    #[serde(default)]
    pub dry_run: bool,
}

/// `POST /vms/{key}/actions/{action}?dry_run=true`의 답: 동작의 검사를 모두 지났고, 하면 이렇게 된다(계획 84 §6.3).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ToSchema)]
pub struct VmActionPreview {
    pub vm: String,
    /// `start`·`stop`·`reboot`
    pub action: String,
    /// `stop`이 ACPI를 기다리지 않는다(`mode=force`)
    pub force: bool,
    /// 지금의 원하는 전원 상태와 단계
    pub power: PowerState,
    pub phase: VmPhase,
    /// 동작 뒤의 원하는 전원 상태
    pub power_after: PowerState,
    /// 만들 Task의 종류(`vm-start`·`vm-stop`·`vm-force-stop`·`vm-reboot`)
    pub task: String,
    /// 알아 둘 것(이미 그 상태임, HA VM을 끄면 HA가 다시 켜지 않음 등) — 화면이 번역할 `code`와 영어 문구
    pub warnings: Vec<AiWarning>,
}

/// `POST /vms/{key}/migrate?dry_run=true`의 답: 옮기기의 검사를 모두 지났다(계획 84 §6.3).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ToSchema)]
pub struct VmMigratePreview {
    pub vm: String,
    /// 지금 도는 노드(노드 이름을 볼 수 없는 사용자 — 루트 `cluster.read` 없음 — 에게는 빈 글)
    pub source: String,
    /// 옮겨 갈 노드(`node`를 주지 않았으면 비우기와 같은 규칙으로 고른 노드). 노드 이름을 볼 수 없으면 빈 글이다.
    pub target: String,
    pub target_id: Uuid,
    /// 지난 검사
    pub checks: Vec<String>,
    /// 대상 노드에 복사할 노드 로컬 풀의 디스크 수
    pub disks_copied: usize,
    /// 알아 둘 것(넘은 배치 규칙, `host`·`max` VM의 CPU 차이) — 화면이 번역할 `code`와 영어 문구
    pub warnings: Vec<AiWarning>,
}

/// 마이그레이션 미리 보기가 지난 검사(차례대로 — [`check_migration`])
const MIGRATION_CHECKS: &[&str] = &[
    "vm_running",
    "vm_not_busy",
    "devices_match",
    "local_disks",
    "target_available",
    "target_cpu_and_numa",
    "target_capacity",
    "placement_rules",
];

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct MigrateQuery {
    /// 검사만 하고 옮기지 않는다(200 [`VmMigratePreview`], Task 없음, 감사에 적지 않는다). `node`를 빼면 대상을 고른다.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum StopMode {
    #[default]
    Acpi,
    Force,
}

/// `start`와 `stop`은 `spec.power`를 바꾸고, 그 결과를 지켜볼 Task를 돌려준다(202).
/// `stop?mode=force`와 `reboot`은 대상 노드의 Task 실행기가 수행한다. `hotplug`는 실행 중인 VM의 하드웨어를
/// 지금 스펙에 맞추는 Task(`vm-hotplug`, 실패한 변경 다시 해 보기)다: 모든 노드가 `hotplug`를 알아야 하고(409
/// `cluster_upgrading`) 핫플러그 기록이 있는 실행 중 VM이어야 한다(409 `vm_not_running`). 끝나지 않은 스냅샷·되돌리기·
/// 복제·백업 Task가 있으면 409 `vm_busy`이고, 메모리를 바로 늘리면 VM이 도는 노드에 그만큼 미할당 메모리가 있어야 한다
/// (409 `no_capacity`). 템플릿의 `start`·`reboot`은 409 `vm_is_template`이고, 템플릿 되돌리기 Task가 끝나지 않은 VM의
/// `start`·`reboot`은 409 `vm_busy`다. 끝나지 않은 펌웨어 초기화 Task(`vm-firmware-reset`)가 있어도 `start`·`reboot`은 409
/// `vm_busy`이고, 꺼진 TPM VM을 켤 노드가 지금 TPM 상태를 얻을 수 없으면(`firmware_node`가 오프라인이고 온라인 사본이
/// 없음) `start`는 409 `tpm_state_unavailable`이다. 꺼진 VM이 고정된 노드가 VM의 CPU 모델·플래그를 켤 수 없거나 전용
/// CPU·hugepages·NUMA 모양이 들지 않으면 켤 수 있는 다른 노드를 고르고, 없으면 `start`는 409 `no_capacity`(까닭)다. 고른
/// 노드의 전용 CPU·hugepages를 그사이 다른 켜기가 잡았으면(클러스터 장부의 거절) 그 노드를 빼고 한 번 다시 고른다.
/// `reboot`은 그 노드가 새 스펙의 CPU·NUMA를 켤 수 없으면 409 `no_capacity`다.
///
/// `?dry_run=true`(`start`·`stop`·`reboot`만 — `hotplug`는 400): 같은 권한과 같은 검사를 지나되 쓰기 전에 멈춰 200
/// `VmActionPreview`를 돌려준다. 아무것도 바꾸지 않고 Task를 만들지 않으며 감사에 적지 않는다. 모든 노드가
/// `ai-assistant`를 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(post, path = "/vms/{key}/actions/{action}", tag = "vms",
    params(("key" = String, Path, description = "id or name"), ("action" = String, Path, description = "start, stop, reboot or hotplug"), ActionQuery),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>,
            description = "the task; with dry_run=true the answer is 200 and a VmActionPreview instead"),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn vm_action(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path((key, action)): Path<(String, String)>,
    Query(query): Query<ActionQuery>,
) -> Result<Response, ApiError> {
    if query.dry_run {
        audit.quiet();
    }
    Ok(
        match act_on_vm(&state, principal, key, action, query).await? {
            ActionDone::Task(task) => (StatusCode::ACCEPTED, Json(*task)).into_response(),
            ActionDone::Preview(preview) => Json(preview).into_response(),
        },
    )
}

/// [`vm_action`]이 한 일
pub(crate) enum ActionDone {
    Task(Box<Task>),
    /// `dry_run`: 검사만 했다.
    Preview(VmActionPreview),
}

/// [`vm_action`]의 몸(DR 실행도 부른다).
pub(crate) async fn act_on_vm(
    state: &Arc<AppState>,
    principal: Principal,
    key: String,
    action: String,
    query: ActionQuery,
) -> Result<ActionDone, ApiError> {
    if query.mode == StopMode::Force && action != "stop" {
        return Err(ApiError::bad_request("mode=force applies only to stop"));
    }
    let dry = query.dry_run;
    if dry {
        require_feature(&state.cluster, AI_ASSISTANT)?;
        if action == "hotplug" {
            return Err(ApiError::bad_request(
                "dry_run applies to start, stop and reboot",
            ));
        }
    }
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let before = (vm.spec.power, vm.status.phase);
    if matches!(action.as_str(), "start" | "reboot") {
        check_not_template(&vm)?;
        check_no_untemplate_task(state, &vm)?;
        check_no_firmware_reset_task(state, &vm)?;
    }
    // 스냅샷 Task가 끝나지 않았으면 막는다. 시작한 스냅샷 Task는 실행기의 시간 제한으로 끝난다.
    // 강제 정지는 되돌리기만 막는다. 저장이 멈춘 만들기 중에도 VM을 끌 수 있어야 한다.
    // 마이그레이션 중에는 모두 막는다. 실패하면 원본이 계속 돌고, 시간 제한으로 끝난다.
    check_no_migration(state, &vm)?;
    if action == "hotplug" {
        // 마이그레이션 검사와 Task 만들기 사이에 마이그레이션이 시작하지 않게 한다(`start_migration`과 같은 잠금).
        let _lock = state.vm_lock.lock().await;
        let vm = lookup::<VmSpec>(&state.cluster, &vm.id.to_string())?;
        check_no_migration(state, &vm)?;
        check_no_snapshot_task(state, &vm)?;
        check_hotplug_room(state, &vm)?;
        let task = start_hotplug(state, &vm).await?;
        return Ok(ActionDone::Task(Box::new(task)));
    }
    if query.mode == StopMode::Force {
        check_no_revert_task(state, &vm)?;
    } else {
        check_no_snapshot_task(state, &vm)?;
    }
    let id = vm.id;
    // 복구 보류(계획 143-3) 중 손으로 켜기는 루트 `cluster.admin`만(다른 사용자는 409 `restore_hold`). 켜기를 쓴 뒤에 적는다.
    let held_start =
        action == "start" && !dry && crate::restore_hold::check_start(state, &principal)?;
    if held_start {
        crate::restore_hold::check_not_running_elsewhere(&state.cluster, id)?;
    }
    let (op, vm) = match action.as_str() {
        // 라이브 복원 중인 VM(계획 68 §11.4 — 강제로 끈 것)은 그 노드에서 같은 배선으로만 켠다(자리를 다시 고르지 않는다).
        "start" if vm.status.live_restore.is_some() => {
            let vm = if dry {
                planned(&vm, |spec| spec.power = PowerState::Running)
            } else {
                let vm = modify_spec(state, id, |spec| {
                    spec.power = PowerState::Running;
                    Ok(())
                })
                .await?;
                if held_start {
                    crate::restore_hold::allow_start(&state.cluster, id).await?;
                }
                vm
            };
            (TaskOp::VmStart, vm)
        }
        "start" if dry => {
            // 켜기의 검사(켤 노드 고르기·규칙·CPU·HA 자리·TPM 상태)를 쓰지 않고 지금 스펙의 사본에 돌린다.
            let scoring = score::scorer(state, start_picks(state, &vm)?).await;
            let mut spec = vm.spec.clone();
            start_spec(state, &principal, &vm, &scoring.scorer(), None, &mut spec)
                .map_err(|e| hide_node_reasons(state, &principal, e))?;
            (TaskOp::VmStart, planned(&vm, |s| *s = spec))
        }
        "start" => {
            let scoring = score::scorer(state, start_picks(state, &vm)?).await;
            let scorer = scoring.scorer();
            let _lock = state.vm_lock.lock().await;
            // 계획 64: 고른 노드에 전용 CPU·hugepages 자리가 없다고 Raft 장부가 거절하면(다른 API 노드·HA가 먼저
            // 잡았다) 그 노드를 빼고 한 번 다시 고른다.
            let mut full: Option<(Uuid, String)> = None;
            let vm = loop {
                let result = Box::pin(modify_spec(state, id, |spec| {
                    start_spec(state, &principal, &vm, &scorer, full.as_ref(), spec)
                }))
                .await;
                match result {
                    Err(e) if full.is_none() && host_full(&e).is_some() => {
                        full = host_full(&e).map(|node| (node, e.message));
                    }
                    r => break r.map_err(|e| hide_node_reasons(state, &principal, e))?,
                }
            };
            // 복구 보류 중 관리자가 손으로 켜는 VM: 노드가 이 VM은 켠다(나머지는 확인 뒤).
            if held_start {
                crate::restore_hold::allow_start(&state.cluster, id).await?;
            }
            (TaskOp::VmStart, vm)
        }
        "stop" => {
            // 라이브 복원 중에는 강제 정지만 받는다(오버레이·대상은 남고 `vm start`가 잇는다).
            if query.mode != StopMode::Force {
                check_not_restoring(&vm)?;
            }
            let vm = if dry {
                planned(&vm, |spec| spec.power = PowerState::Stopped)
            } else {
                modify_spec(state, id, |spec| {
                    spec.power = PowerState::Stopped;
                    Ok(())
                })
                .await?
            };
            let op = match query.mode {
                StopMode::Acpi => TaskOp::VmStop,
                StopMode::Force => TaskOp::VmForceStop,
            };
            (op, vm)
        }
        "reboot" => {
            let vm = lookup::<VmSpec>(&state.cluster, &id.to_string())?;
            if vm.spec.power != PowerState::Running || vm.status.phase != VmPhase::Running {
                return Err(ApiError::conflict(
                    "vm_not_running",
                    format!("VM {:?} is not running", vm.name),
                ));
            }
            if let Some(why) = crate::trust_placement::restart_refusal(&state.cluster, &vm)? {
                return Err(ApiError::conflict("host_untrusted", why));
            }
            // 껐다 켜기는 같은 노드에서 지금 스펙을 새로 해석해 켠다(계획 63). 그 노드가 새 CPU를 켤 수 없으면 끈 뒤
            // 켜지 못해 꺼진 채로 남는다 — 끄기 전에 거절한다(리뷰 1 I2). 다른 노드로 옮겨 켜기는 하지 않는다: 어디서
            // 켤지는 끈 뒤에야 정할 수 있고, 그때 TPM 상태·디스크·규칙·HA 자리를 다시 보다 실패하면 같은 결과다.
            if let Some(node) = vm.status.node.or(vm.spec.node)
                && let Some(node) = state.cluster.get::<NodeSpec>(node)?
            {
                let inv = Inventory::load(&state.cluster)?;
                if let Err(why) =
                    cpu_starts(&vm.spec, &inv, &node).and_then(|()| numa_starts(&vm, &inv, &node))
                {
                    let why = cpu_reason(state, &principal, why);
                    return Err(ApiError::conflict(
                        "no_capacity",
                        format!(
                            "{why}; migrate VM {:?} to a node that can run its CPU, then power cycle it",
                            vm.name
                        ),
                    ));
                }
                // 계획 86 리뷰 I2: 다음 켜기에 적용될 큰 크기(한도를 끈 동안 받았거나 비율을 낮추기 전에 받은 것)가
                // 그 노드의 한도를 넘으면 끄기 전에 거절한다.
                let pending = RoomNeed::fits_start(&vm.spec);
                let running = RoomNeed::running(&vm);
                if inv.limits.is_some()
                    && (pending.vcpus > running.vcpus
                        || pending.memory_mib > running.memory_mib
                        || pending.guaranteed_mib > running.guaranteed_mib)
                {
                    inv.room_check(&node, pending, &[vm.id], &Assign::default())
                        .map_err(|r| ApiError::conflict(r.code(), r.to_string()))?;
                }
            }
            (TaskOp::VmReboot, vm)
        }
        _ => {
            return Err(ApiError::not_found(format!(
                "unknown action {action:?} (start, stop, reboot, hotplug)"
            )));
        }
    };
    if dry {
        let mut warnings = Vec::new();
        if before.0 == vm.spec.power && action != "reboot" {
            let power = if vm.spec.power == PowerState::Running {
                "running"
            } else {
                "stopped"
            };
            warnings.push(
                AiWarning::new(
                    "already_in_state",
                    format!("the VM is already set to {power}; the action changes nothing"),
                )
                .with("power", power),
            );
        }
        if action == "stop" && vm.spec.ha.is_some() {
            warnings.push(AiWarning::new(
                "ha_not_restarted",
                "this is an HA VM: HA does not restart a VM that was stopped on purpose",
            ));
        }
        if op == TaskOp::VmForceStop {
            warnings.push(AiWarning::new(
                "force_stop_data_loss",
                "a forced stop does not wait for the guest to shut down; unsaved data in the guest is lost",
            ));
        }
        return Ok(ActionDone::Preview(VmActionPreview {
            vm: vm.name.clone(),
            action,
            force: query.mode == StopMode::Force,
            power: before.0,
            phase: before.1,
            power_after: vm.spec.power,
            task: match op {
                TaskOp::VmStart => "vm-start",
                TaskOp::VmStop => "vm-stop",
                TaskOp::VmForceStop => "vm-force-stop",
                _ => "vm-reboot",
            }
            .to_string(),
            warnings,
        }));
    }
    // 배치되지 않은 VM은 돌고 있지 않다. 정지 Task는 이 노드에서 곧바로 끝난다.
    let node = vm.spec.node.unwrap_or(state.node);
    let task = create_task(&state.cluster, op, vm.id, node).await?;
    Ok(ActionDone::Task(Box::new(task)))
}

/// 켜기(`start`)가 스펙에 쓰는 것과 그 검사: 켤 노드를 고르고(고정된 노드가 유지보수이거나 hard 배치 규칙을 어기거나 VM의
/// CPU·NUMA 모양을 켤 수 없으면 다른 노드), 장치·HA 자리·TPM 상태를 본 뒤 `power`를 `running`으로 둔다. `full`은 Raft
/// 장부가 전용 CPU·hugepages 자리가 없다고 거절한 노드다(빼고 다시 고른다). 쓰기([`modify_spec`])와 미리 보기(`dry_run` —
/// 스펙의 사본에)가 같은 검사를 지난다.
fn start_spec(
    state: &AppState,
    principal: &Principal,
    vm: &Vm,
    scorer: &Scorer,
    full: Option<&(Uuid, String)>,
    spec: &mut VmSpec,
) -> Result<(), ApiError> {
    let id = vm.id;
    let load = || -> Result<Inventory, ApiError> {
        let mut inv = Inventory::load(&state.cluster)?;
        if let Some((node, _)) = full {
            inv.nodes.retain(|n| n.id != *node);
        }
        Ok(inv)
    };
    // 검사 뒤 템플릿으로 바뀌었을 수 있다(바꾸기와 엇갈림). 쓰기 직전의 스펙으로 다시 본다.
    if spec.template {
        return Err(vm_is_template(&vm.name));
    }
    crate::snapshots::check_no_inject_task(state, vm)?;
    // 배치 규칙은 VM의 이름·레이블로 고른다.
    let mut me = vm.clone();
    me.spec = spec.clone();
    // 고정된 노드는 VM을 고칠 때 확인했지만, 그때 arch를 모르던 노드일 수 있다.
    // 유지보수 노드나 hard 배치 규칙을 어기는 노드에 고정된 꺼진 VM은 다른 노드를 고른다.
    // 아직 그 노드에서 돌거나 멈추는 중인 VM은 옮기지 않는다.
    if let Some(node) = spec.node
        && let Some(node) = state.cluster.get::<NodeSpec>(node)?
    {
        if node.spec.maintenance && stopped_now(state, id)? {
            let inv = load()?;
            let other = schedule_with(&me, &inv, scorer).map_err(|e| match e {
                ScheduleError::NoNode => ApiError::conflict(
                    "node_unavailable",
                    format!(
                        "node {:?} is in maintenance and no other node can run this VM; end maintenance first",
                        node.name
                    ),
                ),
                e => schedule_error(e),
            })?;
            spec.node = Some(other);
        } else {
            check_node_arch(&node, spec)?;
            let inv = load()?;
            let broken = hard_violations(&me, &node, &inv, &Assign::default());
            if !broken.is_empty() && stopped_now(state, id)? {
                let other = schedule_with(&me, &inv, scorer).map_err(|e| {
                    let rules = match e {
                        ScheduleError::PlacementRule(rules) => rules,
                        ScheduleError::NoNode | ScheduleError::InsufficientGpu(_) => {
                            broken.clone()
                        }
                    };
                    placement_rule(
                        format!(
                            "node {:?} breaks placement rules of VM {:?} and no other node can run it: {}",
                            node.name,
                            me.name,
                            rules.join(", ")
                        ),
                        rules,
                    )
                })?;
                spec.node = Some(other);
            } else if let Err(why) = starts_on(&me, &inv, &node, full)
                .map_err(|why| ApiError::conflict("no_capacity", cpu_reason(state, principal, why)))
                .and_then(|()| {
                    // 계획 94: GPU 자리·노드 그룹·아끼기
                    gpu_starts(&me, &inv, &node).map_err(|e| {
                        ApiError::conflict(e.code(), cpu_reason(state, principal, e.to_string()))
                    })
                })
                .and_then(|()| {
                    // 계획 86: 오버커밋 한도(설정이 있을 때만)
                    room_starts(&me, &inv, &node).map_err(|r| {
                        ApiError::conflict(r.code(), cpu_reason(state, principal, r.to_string()))
                    })
                })
                && stopped_now(state, id)?
            {
                // 계획 63: 고정된 노드가 VM의 CPU를 켤 수 없으면(작업자가 켜지 않는다) 켤 수 있는 노드로.
                // 계획 64: 전용 CPU·hugepages·NUMA 모양이 맞지 않아도 같다. 계획 86: 한도에 자리가 없어도 같다.
                let other = schedule_with(&me, &inv, scorer).map_err(|_| why)?;
                spec.node = Some(other);
            }
        }
    }
    if spec.node.is_none() {
        let inv = load()?;
        spec.node =
            Some(schedule_with(&me, &inv, scorer).map_err(|e| no_node_error(state, &me, &inv, e))?);
    }
    // 끄는 중에 디스크·NIC를 바꾼 VM은 QEMU가 끝난 뒤 켠다.
    if spec.power != PowerState::Running
        && let Some(now) = state.cluster.get::<VmSpec>(id)?
    {
        check_stopping_devices(&now, spec)?;
    }
    // 이미 켜기로 된 VM은 자리를 더 쓰지 않는다.
    if spec.power != PowerState::Running {
        me.spec = spec.clone();
        check_ha_capacity(state, &Inventory::load(&state.cluster)?, &me)?;
        // GPU 할당량(계획 94 §11)은 켤 때 센다.
        crate::quota::check_gpu_start(&state.cluster, id, spec)?;
        // 꺼진 TPM VM을 켤 노드가 지금 TPM 상태를 얻을 수 없으면 켜지 않는다(409
        // `tpm_state_unavailable`, 작업자도 켜지 않고 기다린다).
        if let Some(now) = state.cluster.get::<VmSpec>(id)?.filter(is_stopped) {
            me.status = now.status;
            check_tpm_state(state, &me, spec.node.expect("node picked above"))?;
        }
    }
    spec.power = PowerState::Running;
    Ok(())
}

/// 미리 보기(`dry_run`)가 보는, 스펙을 `change`대로 바꾼 VM의 사본(저장하지 않는다)
fn planned(vm: &Vm, change: impl FnOnce(&mut VmSpec)) -> Vm {
    let mut vm = vm.clone();
    change(&mut vm.spec);
    vm
}

/// 실행 중인 VM `vm`의 하드웨어를 지금 스펙에 맞출 핫플러그 Task(`vm-hotplug`)를 VM이 도는 노드에 만든다. `vm_lock`
/// 안에서 부른다. 모든 노드가 `hotplug`를 알아야 하고(409 `cluster_upgrading`), 핫플러그 기록(`status.hardware`)이
/// 있는 실행 중 VM이어야 한다(409 `vm_not_running`).
pub(crate) async fn start_hotplug(state: &AppState, vm: &Vm) -> Result<Task, ApiError> {
    require_feature(&state.cluster, HOTPLUG)?;
    let running = vm.spec.power == PowerState::Running
        && vm.status.phase == VmPhase::Running
        && vm.status.hardware.is_some();
    let Some(node) = vm.status.node.filter(|_| running) else {
        return Err(ApiError::conflict(
            "vm_not_running",
            format!("VM {:?} is not running", vm.name),
        ));
    };
    create_task(&state.cluster, TaskOp::VmHotplug, vm.id, node).await
}

/// 실행 중인 VM `vm`을 지금 스펙에 맞추는 계획이 메모리를 바로 늘리면 VM이 도는 노드에 그만큼 미할당 메모리가 있는지
/// 본다(409 `no_capacity`). 기록이 없거나 계획할 수 없으면(Task가 실패로 알린다) 보지 않는다.
fn check_hotplug_room(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    let Some(hw) = &vm.status.hardware else {
        return Ok(());
    };
    let inv = Inventory::load(&state.cluster)?;
    let node = vm
        .status
        .node
        .and_then(|id| inv.nodes.iter().find(|n| n.id == id));
    let caps = node.and_then(|n| n.status.hotplug).unwrap_or_default();
    match hotplug::plan(vm.id, &vm.name, &vm.spec, hw, caps) {
        Ok(plan) => check_hotplug_memory(&inv, vm, hw, node, &plan),
        Err(_) => Ok(()),
    }
}

/// 핫플러그 계획 `plan`이 메모리를 바로 늘리면 VM이 도는 노드 `node`에 늘리는 만큼 미할당 메모리가 있어야 한다(409
/// `no_capacity`).
/// 오버커밋 한도가 있으면(계획 86) 메모리·공유 vCPU를 바로 늘릴 때 그 노드의 할당 가능 몫 안이어야 한다(409
/// `overcommit_memory`·`overcommit_cpu`).
fn check_hotplug_memory(
    inv: &Inventory,
    vm: &Vm,
    hw: &orbivisor_types::vm::RunningHardware,
    node: Option<&Node>,
    plan: &hotplug::Plan,
) -> Result<(), ApiError> {
    let plugged = plan.steps.iter().find_map(|s| match s {
        hotplug::Step::SetMemory { plugged_mib } => Some(*plugged_mib),
        _ => None,
    });
    // 계획 86: vCPU를 바로 늘리면 오버커밋 한도(설정이 있을 때만, 공유 vCPU만)
    let vcpus = plan.steps.iter().find_map(|s| match s {
        hotplug::Step::SetVcpus(n) => Some(u32::from(*n)),
        _ => None,
    });
    if let (Some(want), Some(node), Some(_)) = (vcpus, node, &inv.limits)
        && want > hw.vcpus()
        && hw.cpu.policy != orbivisor_types::numa::CpuPolicy::Dedicated
    {
        let need = crate::scheduler::RoomNeed {
            vcpus: want,
            memory_mib: 0,
            guaranteed_mib: 0,
        };
        inv.room_check(node, need, &[vm.id], &Assign::default())
            .map_err(|r| ApiError::conflict(r.code(), r.to_string()))?;
    }
    if let (Some(plugged), Some(node)) = (plugged, node) {
        // 다른 VM에 배정되지 않은 메모리에서 이 VM이 지금 도는 만큼을 뺀 것이 늘릴 수 있는 양이다(스펙은 이미 새 값일
        // 수 있다 — 다시 적용).
        let now = hw.memory_now();
        let want = hw.memory_mib + plugged;
        // 계획 86: 한도가 있으면 할당 가능 메모리에서(hugepages VM은 풀에서 쓰므로 아래 NUMA 맞춤만)
        let hugepages = hw.numa.as_ref().is_some_and(|n| n.page.is_some());
        if inv.limits.is_some() && want > now && !hugepages {
            let need = crate::scheduler::RoomNeed {
                vcpus: 0,
                memory_mib: want,
                guaranteed_mib: orbivisor_types::reclaim::guarantee_mib(&vm.spec, Some(hw))
                    .min(want),
            };
            inv.room_check(node, need, &[vm.id], &Assign::default())
                .map_err(|r| ApiError::conflict(r.code(), r.to_string()))?;
        }
        let free = inv.free_memory_mib(node, vm.id) - i64::from(now);
        if inv.limits.is_none() && want > now && free < i64::from(want - now) {
            return Err(ApiError::conflict(
                "no_capacity",
                format!(
                    "node {:?} has only {} MiB of unallocated memory{}; VM {:?} needs {} MiB more",
                    node.name,
                    free.max(0),
                    crate::scheduler::reserve_note(node),
                    vm.name,
                    want - now
                ),
            ));
        }
        // 묶는 VM의 꽂은 메모리는 같은 호스트 노드에 묶인다(`vmem<i>`의 `host-nodes`): 호스트 노드마다 들어야 한다 —
        // 노드 전체로는 남아도 한 호스트 노드에 넘치게 묶으면 커널이 그 노드의 VM을 OOM으로 죽인다(리뷰 2 N2).
        if want > now
            && let (Some(numa), Some(place), Some(topology)) = (
                hw.numa.as_ref(),
                hw.host_placement.as_ref(),
                node.status.topology.as_ref(),
            )
            && numa.memory.is_some()
            && place.node == node.id
        {
            let mut grown = hw.clone();
            if let Some(layout) = grown.layout.as_mut() {
                layout.plugged_mib = plugged;
            }
            let sets =
                orbivisor_types::numa::HostSets::new(node.spec.host_resources.as_ref(), topology);
            let (usage, _) = inv.host_usage(node, topology, &sets, vm.id, &Assign::default());
            let free = orbivisor_types::numa::HostFree::new(topology, &sets, &usage);
            if let Some(grown) = orbivisor_types::numa::now(&grown)
                && let Err(e) = orbivisor_types::numa::grown_fits(&grown, place, &free)
            {
                return Err(ApiError::conflict(
                    "no_capacity",
                    format!(
                        "VM {:?} cannot grow its memory to {want} MiB: {}",
                        vm.name,
                        e.for_node(&node.name)
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// 저장소의 VM이 지금 꺼져 있는지([`is_stopped`]). [`modify_spec`] 안에서 부르면 그 쓰기가 같은 revision을
/// 확인하므로 읽은 뒤 바뀐 상태로 쓰지 않는다.
fn stopped_now(state: &AppState, id: Uuid) -> Result<bool, ApiError> {
    Ok(state
        .cluster
        .get::<VmSpec>(id)?
        .is_some_and(|vm| is_stopped(&vm)))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MigrateRequest {
    /// 옮겨 갈 노드(이름이나 id). 빼면 비우기와 같은 규칙으로 자원이 남는 노드를 고른다(`force`와 함께는 안 된다).
    #[serde(default)]
    #[schema(nullable = false)]
    pub node: Option<String>,
    /// 노드 로컬 풀의 디스크를 복사해 둘 대상 노드의 풀. 없으면 디스크마다 같은 이름의 풀이다.
    #[serde(default)]
    pub pool: Option<String>,
    /// 디스크마다 대상 풀(계획 121, 기능 `disk-move`): 디스크 볼륨 이름(또는 id) → 대상 노드의 풀. 적지 않은 디스크는
    /// `pool`(없으면 같은 이름의 풀)이다. 노드 로컬 풀의 디스크(복사하는 것)만 적을 수 있다(아니면 400).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pools: BTreeMap<String, String>,
    /// hard 배치 규칙(restricted HA 그룹 포함)을 넘어 옮긴다. 노드 조건과 메모리는 그대로 본다. 배치 규칙을
    /// 쓸 수 있는 사용자(관리자)만이다(아니면 403). 넘은 규칙은 감사 기록에 남는다.
    #[serde(default)]
    pub force: bool,
}

/// 마이그레이션이 배치 규칙을 보는 방법
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RuleCheck {
    /// 대상 노드가 hard 규칙을 어기면 409 `placement_rule`(자리 잡은 hard affinity 상대가 있는 VM 하나만 옮기기 포함)
    Enforce,
    /// 규칙을 넘는다(관리자의 `force`).
    Force,
    /// 이 VM들(affinity 묶음)도 대상 노드로 함께 옮긴다고 보고 hard 규칙을 본다(비우기). 중간의 잠깐 위반은 받아들인다.
    Group(Vec<Uuid>),
}

/// 실행 중인 VM을 다른 노드로 라이브 마이그레이션할 Task를 돌려준다(202). Task는 지금 노드의 실행기가
/// 한다. 노드 로컬 풀의 디스크는 대상 노드의 같은 이름의 풀(`pool`을 주면 그 풀)에 복사한다. 그런 디스크가
/// 있으면 모든 노드가 디스크 복사를 알아야 하고(409 `cluster_upgrading`) VM에 스냅샷이 없어야 한다(409
/// `migration_unsupported`). `pool`을 줬는데 그런 디스크가 없으면 400, 없는 풀이면 404다. HVF(macOS)
/// 노드는 원본도 대상도 될 수 없다(409 `migration_unsupported`). 핫플러그 배치로 도는 VM은 대상이 같은 장치로 켤 수
/// 있어야 하고(`hotplug` 기능, vCPU 핫플러그, virtio-mem — 아니면 409 `migration_unsupported`), 핫플러그 Task가 끝나지
/// 않았거나 스펙의 디스크·NIC가 도는 장치와 다르면 409 `vm_busy`다. 대상 노드가 위트니스이거나 오프라인이거나
/// 유지보수 중이거나 호스트 종료 중이면 409 `node_unavailable`, HA VM인데 대상이 HA 가능 노드가 아니면 409 `ha_unsupported`,
/// 스케줄러가 고를 수 없는 노드(풀, 대상 풀, 네트워크, 남은 메모리, VM이 켤 때 기록한 CPU 모델·플래그를 켤 수 없음)면
/// 409 `no_capacity`다. 오버커밋 한도가 있고 대상의 할당 가능 vCPU·메모리가 모자라면 409 `overcommit_cpu`·`overcommit_memory`다
/// (계획 86). 대상이 VM이 켤 때 기록한 NUMA 모양(전용 CPU·hugepages)을 받을 수 없으면 409
/// `migration_unsupported`(까닭)다. 라이브 마이그레이션을 막는 CPU 플래그(`+invtsc`)로 도는 VM은 409 `migration_unsupported`다. `host`·`max` VM을 원본에 있던 CPU 플래그가 없는 노드로 옮기면 막지 않고 감사 detail에
/// `cpu-warning: target node "n3" lacks …`를 남긴다. 대상 노드가 hard
/// 배치 규칙을 어기면(자리 잡은 hard affinity 상대가 있는 VM 하나만 옮기기 포함) 409 `placement_rule`
/// (`details.rules`)이고, 관리자는 `force`로 넘을 수 있다(감사 detail `force rules=<이름들>`). CD-ROM에 노드 로컬 풀의
/// ISO가 들어 있으면 409 `cdrom_local`이다(매체를 빼거나 공유 풀의 ISO를 쓴다). 실행 중 cloud-init을 바꿨으면(호스트
/// 이름 없는 VM의 이름 바꾸기 포함) 다시 켤 때까지 409 `restart_required`다. 템플릿은 409 `vm_is_template`이다. GPU VM은
/// 409 `gpu_live_migration_unsupported`다(계획 94-4 — 끄고 다른 노드에서 켠다). 기밀 VM은 409
/// `confidential_live_migration_unsupported`다(계획 106).
///
/// `?dry_run=true`: 같은 권한과 같은 검사를 지나되 Task를 만들기 전에 멈춰 200 `VmMigratePreview`를 돌려준다. 아무것도
/// 바꾸지 않고 감사에 적지 않는다. 모든 노드가 `ai-assistant`를 알아야 한다(409 `cluster_upgrading`).
///
/// `node`를 빼면(미리 보기든 진짜든) 비우기와 같은 규칙으로 대상을 고른다(받을 노드가 없으면 409 `no_capacity`). 노드 이름을
/// 볼 수 없는 사용자에게는 고른 노드 이름과 까닭의 노드 이름을 숨긴다. 고른 노드는 감사 detail `auto target <노드>`에 남는다.
/// 자동 고르기는 hard 배치 규칙을 넘지 않는다(`force`와 함께면 400).
#[utoipa::path(post, path = "/vms/{key}/migrate", tag = "vms",
    params(("key" = String, Path, description = "id or name"), MigrateQuery),
    request_body = MigrateRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>,
            description = "the task; with dry_run=true the answer is 200 and a VmMigratePreview instead"),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn migrate_vm(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(query): Query<MigrateQuery>,
    Json(req): Json<MigrateRequest>,
) -> Result<Response, ApiError> {
    if query.dry_run {
        audit.quiet();
        require_feature(&state.cluster, AI_ASSISTANT)?;
    }
    // 규칙을 넘는 것은 규칙을 쓸 수 있는 사용자만이다.
    let rules = if req.force {
        state.authorize(&principal, Action::Write, PlacementRuleSpec::KIND)?;
        RuleCheck::Force
    } else {
        RuleCheck::Enforce
    };
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    if vm.spec.shares_kernel() {
        crate::containers::refuse(&vm, "live migration")?;
    }
    let target = match &req.node {
        Some(node) => lookup::<NodeSpec>(&state.cluster, node)?,
        // 자동으로 고른 노드는 규칙을 넘지 않는다 — 넘으려면 노드를 집어 준다.
        None if req.force => {
            return Err(ApiError::bad_request(
                "force needs a node; an automatically chosen node never overrides placement rules",
            ));
        }
        None => {
            pick_migration_target(&state, &vm, crate::cpu::sees_node_names(&state, &principal))
                .await?
        }
    };
    // 디스크를 옮겨 갈 풀에도 볼륨을 만들 권한이 있어야 한다(복제·복원·가져오기와 같다).
    if let Some(pool) = &req.pool {
        state.authz.require_pool(&principal, pool)?;
    }
    for pool in req.pools.values() {
        state.authz.require_pool(&principal, pool)?;
    }
    if query.dry_run {
        // 노드 이름을 볼 수 없는 사용자(루트 `cluster.read` 없음)에게는 미리 보기도 노드 이름을 돌려주지 않는다
        // (계획 84 리뷰 1 — `/vm-checks`·`no_node`와 같은 규칙): 이름 칸은 비우고 까닭에서 노드 이름을 뺀다.
        let sees = crate::cpu::sees_node_names(&state, &principal);
        let checked = check_migration(&state, vm.id, target.id, req.pool, &req.pools, None, rules)
            .await
            .map_err(|e| hide_node_reasons(&state, &principal, e))?;
        let mut warnings = Vec::new();
        if !checked.broken.is_empty() {
            let rules = checked.broken.join(", ");
            warnings.push(
                AiWarning::new(
                    "placement_rules_overridden",
                    format!("force overrides placement rules: {rules}"),
                )
                .with("rules", rules),
            );
        }
        warnings.extend(checked.cpu_warning.map(|why| {
            AiWarning::new("cpu_differs", cpu_reason(&state, &principal, why))
                .with("flags", checked.cpu_lacks.join(", "))
        }));
        let source = if sees {
            state
                .cluster
                .get::<NodeSpec>(checked.source)?
                .map_or_else(|| checked.source.to_string(), |n| n.name)
        } else {
            String::new()
        };
        return Ok(Json(VmMigratePreview {
            vm: vm.name,
            source,
            target: if sees { target.name } else { String::new() },
            target_id: target.id,
            checks: MIGRATION_CHECKS.iter().map(|c| c.to_string()).collect(),
            disks_copied: checked.disks_copied,
            warnings,
        })
        .into_response());
    }
    let (task, forced, cpu_warning) =
        start_migration_warned(&state, vm.id, target.id, req.pool, &req.pools, None, rules).await?;
    let mut detail = Vec::new();
    if req.node.is_none() {
        detail.push(format!("auto target {}", target.name));
    }
    if req.force {
        detail.push(format!("force rules={}", forced.join(",")));
    }
    // `host`·`max` VM의 교차 CPU 옮기기는 막지 않고 감사에 남긴다(계획 63 §10).
    if let Some(w) = cpu_warning {
        detail.push(format!("cpu-warning: {w}"));
    }
    if !detail.is_empty() {
        audit.detail(detail.join("; "));
    }
    Ok((StatusCode::ACCEPTED, Json(task)).into_response())
}

/// 대상을 주지 않은 마이그레이션의 대상: 비우기가 이 VM 하나를 옮길 때 고를 노드([`crate::tasks::drain::target`]).
/// 없으면 409 `no_capacity`(까닭 — 노드 이름이 들어 있을 수 있어 `sees`가 아니면 뺀다).
pub(crate) async fn pick_migration_target(
    state: &AppState,
    vm: &Vm,
    sees: bool,
) -> Result<Node, ApiError> {
    let no_node = |why: String| {
        let message = if sees {
            format!("no node can take VM {:?}: {why}", vm.name)
        } else {
            format!("no node can take VM {:?}", vm.name)
        };
        ApiError::conflict("no_capacity", message)
    };
    let Some(source) = vm.spec.node else {
        return Err(ApiError::conflict(
            "vm_not_running",
            format!("VM {:?} is not running", vm.name),
        ));
    };
    let scoring = score::scorer(state, true).await;
    let mut inv = Inventory::load(&state.cluster)?;
    let hypervisor = inv
        .nodes
        .iter()
        .find(|n| n.id == source)
        .map(|n| n.status.hypervisor.clone())
        .unwrap_or_default();
    // 지금 도는 노드는 후보가 아니다.
    inv.nodes.retain(|n| n.id != source);
    let moves = disk_moves(&vm.spec, &inv, None);
    let target = crate::tasks::drain::target(
        std::slice::from_ref(vm),
        &inv,
        &[moves],
        &scoring.scorer(),
        source,
        &hypervisor,
    )
    .map_err(|b| {
        let mut e = no_node(b.message);
        if let Some(code) = b.code.filter(|_| sees) {
            e.details = Some(serde_json::json!({ "blocked": code }));
        }
        e
    })?;
    lookup::<NodeSpec>(&state.cluster, &target.to_string())
}

/// 도는 VM을 지금 다른 노드로 라이브 마이그레이션할 수 없는 까닭
pub(crate) async fn migration_refusal(state: &AppState, vm: &Vm) -> Option<ApiError> {
    let to = match pick_migration_target(state, vm, true).await {
        Ok(to) => to.id,
        Err(e) => return Some(e),
    };
    let (pools, rules) = (BTreeMap::new(), RuleCheck::Enforce);
    let checked = check_migration(state, vm.id, to, None, &pools, None, rules).await;
    checked.err()
}

/// `POST /vms/{key}/move`의 요청(계획 94-5)
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VmMoveRequest {
    /// 옮겨 갈 노드(이름이나 id)
    pub node: String,
    /// 끄고 옮겨 켠다. 지금은 `true`만 받는다(라이브는 `POST /vms/{key}/migrate`).
    #[serde(default)]
    pub cold: bool,
}

/// VM을 끄고 노드 `node`로 옮겨 다시 켤 Task(`vm-move-cold`)를 이 노드에 만든다(202, 계획 94-5). GPU VM처럼 라이브로 옮길 수
/// 없는 VM을 옮기는 길이다. 꺼진 VM은 노드만 바꾼다. `cold`가 아니면 400, 모든 노드가 `gpu`를 알아야 하고(409
/// `cluster_upgrading`), 템플릿은 409 `vm_is_template`, 이미 그 노드면 400, 바쁘면 409 `vm_busy`, 노드 로컬 풀 디스크가 있으면
/// 409 `migration_unsupported`(공유 디스크만 옮긴다), 노드 로컬 풀의 ISO가 CD에 있으면 409 `cdrom_local`, 대상이 켤 수 없으면
/// 409(GPU 자리 `insufficient_gpu` 같은 까닭 코드, 그 밖은 `no_capacity`), hard 배치 규칙을 어기면 409 `placement_rule`이다.
/// Task는 대상에서 켜지 못하면 원래 노드에서 다시 켜고 실패한다.
#[utoipa::path(post, path = "/vms/{key}/move", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    request_body = VmMoveRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn move_vm(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<VmMoveRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    if !req.cold {
        return Err(ApiError::bad_request(
            "only cold moves are supported here (cold: true); use POST /vms/{key}/migrate to migrate live",
        ));
    }
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let target = lookup::<NodeSpec>(&state.cluster, &req.node)?;
    let task = start_cold_move(&state, vm.id, target.id, state.node).await?;
    audit.detail(format!("cold move to {}", target.name));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// [`move_vm`]의 확인을 하고 꺼서 옮기기 Task를 노드 `runner`에 만든다(비우기·HA 되돌아가기도 쓴다 — 권한은 보지 않는다).
pub(crate) async fn start_cold_move(
    state: &AppState,
    vm: Uuid,
    target: Uuid,
    runner: Uuid,
) -> Result<Task, ApiError> {
    let _lock = state.vm_lock.lock().await;
    require_feature(&state.cluster, orbivisor_types::node::GPU)?;
    let vm = lookup::<VmSpec>(&state.cluster, &vm.to_string())?;
    check_not_template(&vm)?;
    if vm.status.fleet_held() {
        return Err(ApiError::conflict(
            "vm_busy",
            format!("VM {:?} is moving to or from another cluster", vm.name),
        ));
    }
    let target = lookup::<NodeSpec>(&state.cluster, &target.to_string())?;
    if vm.spec.node == Some(target.id) {
        return Err(ApiError::bad_request(format!(
            "VM {:?} is already on node {:?}",
            vm.name, target.name
        )));
    }
    check_not_busy(state, &vm)?;
    check_no_snapshot_task(state, &vm)?;
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    if tasks.iter().any(|t| {
        t.spec.target == vm.id
            && !t.status.state.is_finished()
            && matches!(t.spec.op, TaskOp::VmMoveCold { .. } | TaskOp::VmHotplug)
    }) {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "VM {:?} is being moved or changed; try again when the task has finished",
                vm.name
            ),
        ));
    }
    let inv = Inventory::load(&state.cluster)?;
    if !disk_moves(&vm.spec, &inv, None).is_empty() {
        return Err(ApiError::conflict(
            "migration_unsupported",
            format!(
                "VM {:?} has disks on node-local pools; a cold move moves only VMs on shared storage",
                vm.name
            ),
        ));
    }
    if let Some(message) = local_cdrom(&vm, &inv) {
        return Err(ApiError::conflict("cdrom_local", message));
    }
    cold_move_fits(&vm, &inv, target.id)?;
    create_task(
        &state.cluster,
        TaskOp::VmMoveCold { node: target.id },
        vm.id,
        runner,
    )
    .await
}

/// 꺼서 옮길 VM을 노드 `target`에서 켤 수 있는지(켤 때와 같은 노드 조건 — GPU 자리·노드 그룹·아끼기 포함 — 과 hard 배치
/// 규칙). 아니면 409(까닭 코드, 그 밖의 노드 조건은 `no_capacity`, 규칙은 `placement_rule`)다. 꺼서 옮기기 Task도 끈 뒤 다시
/// 본다.
pub(crate) fn cold_move_fits(vm: &Vm, inv: &Inventory, target: Uuid) -> Result<(), ApiError> {
    let Some(node) = inv.nodes.iter().find(|n| n.id == target) else {
        return Err(ApiError::not_found(format!("node {target} not found")));
    };
    crate::scheduler::vm_fits_why(vm, inv, node, &Assign::default()).map_err(|e| {
        let code = match &e {
            crate::scheduler::FitError::Other(_) => "no_capacity",
            e => e.code(),
        };
        ApiError::conflict(code, format!("cannot move VM {:?}: {e}", vm.name))
    })?;
    let broken = hard_violations(vm, node, inv, &Assign::default());
    if !broken.is_empty() {
        return Err(ApiError::conflict(
            "placement_rule",
            format!(
                "cannot move VM {:?} to node {:?}: placement rule {}",
                vm.name,
                node.name,
                broken.join(", ")
            ),
        ));
    }
    Ok(())
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VmReplicateRequest {
    /// 복제할 대상 노드(이름이나 id). VM의 복제 대상이 하나면 생략할 수 있다.
    #[serde(default)]
    pub node: Option<String>,
}

/// 실행 중인 VM의 노드 로컬 풀 디스크를 복제 대상 노드 하나로 지금 복제할 Task(`vm-replicate`)를 VM이 도는 노드에
/// 만든다(202). 결과는 `GET /vms/{key}`의 `status.replication`에 남는다. 대상이 둘 이상이면 `node`가 있어야 하고(400),
/// `node`가 VM의 복제 대상이 아니면 400, 모든 노드가 복제를 알아야 하고(409 `cluster_upgrading`), VM이 실행 중이어야
/// 하며(409 `vm_not_running`, 옮기는 중이면 409 `vm_busy`), 같은 대상의 복제 Task가 끝나지 않았으면 409 `vm_busy`다.
/// 템플릿은 409 `vm_is_template`이다.
#[utoipa::path(post, path = "/vms/{key}/replicate", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    request_body = VmReplicateRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn replicate_vm(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
    Json(req): Json<VmReplicateRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    check_not_template(&vm)?;
    let node = match &req.node {
        Some(node) => lookup::<NodeSpec>(&state.cluster, node)?.id,
        None => match vm.spec.replication.as_slice() {
            [one] => one.node,
            [] => {
                return Err(ApiError::bad_request(format!(
                    "VM {:?} has no replication targets",
                    vm.name
                )));
            }
            _ => {
                return Err(ApiError::bad_request(format!(
                    "VM {:?} has several replication targets; choose one with node",
                    vm.name
                )));
            }
        },
    };
    let task = start_replication(&state, vm.id, node, false).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// [`migrate_vm`]의 확인을 하고 VM `vm`을 노드 `target`(로컬 디스크는 그 노드의 풀 `pool`)으로 옮길
/// `VmMigrate` Task를 원본 노드에 만든다. 노드 비우기 Task도 쓴다. 오류는 [`migrate_vm`]과 같다. `source`가
/// 있으면(비우기) VM이 아직 그 노드에 있는지도 보고, 아니면 409 `vm_moved`다(이미 다른 데로 갔다). 배치 규칙은
/// `rules`대로 보고, Task와 함께 대상 노드에서 어기는 hard 규칙(넘은 규칙, `Force`일 때만 빌 수 없음)을 돌려준다.
/// `host`·`max` VM의 교차 CPU 경고([`host_cpu_warning`])는 로그에만 남긴다.
pub(crate) async fn start_migration(
    state: &AppState,
    vm: Uuid,
    target: Uuid,
    pool: Option<String>,
    source: Option<Uuid>,
    rules: RuleCheck,
) -> Result<(Task, Vec<String>), ApiError> {
    let (task, forced, _) =
        start_migration_warned(state, vm, target, pool, &BTreeMap::new(), source, rules).await?;
    Ok((task, forced))
}

/// [`start_migration`]과 같되 `host`·`max` VM의 교차 CPU 경고도 돌려준다(마이그레이션 API가 감사에 남긴다).
pub(crate) async fn start_migration_warned(
    state: &AppState,
    vm: Uuid,
    target: Uuid,
    pool: Option<String>,
    pools: &BTreeMap<String, String>,
    source: Option<Uuid>,
    rules: RuleCheck,
) -> Result<(Task, Vec<String>, Option<String>), ApiError> {
    // 두 요청이 함께 검사를 지나 Task를 둘 만들지 않게 한다.
    let _lock = state.vm_lock.lock().await;
    let checked = check_migration(state, vm, target, pool, pools, source, rules).await?;
    let task = create_task(&state.cluster, checked.op, checked.vm, checked.source).await?;
    if let Some(w) = &checked.cpu_warning {
        tracing::warn!(vm = %checked.vm_name, task = %task.id, "migrating a host-CPU VM: {w}");
    }
    Ok((task, checked.broken, checked.cpu_warning))
}

/// 검사를 지난 마이그레이션([`check_migration`])
pub(crate) struct MigrationChecked {
    vm: Uuid,
    vm_name: String,
    /// VM이 지금 도는 노드(Task가 도는 곳)
    source: Uuid,
    op: TaskOp,
    /// 대상 노드에서 어기는 hard 배치 규칙(`Force`일 때만 빌 수 없음)
    broken: Vec<String>,
    cpu_warning: Option<String>,
    /// `cpu_warning`의 빠진 플래그(미리 보기 경고의 `flags` — 화면이 제 언어로 그린다)
    cpu_lacks: Vec<String>,
    disks_copied: usize,
}

/// [`migrate_vm`]의 확인 모두. 아무것도 쓰지 않는다 — 옮기기([`start_migration_warned`], `vm_lock` 안에서)와 미리 보기
/// (`dry_run`)가 같은 검사를 지난다.
async fn check_migration(
    state: &AppState,
    vm: Uuid,
    target: Uuid,
    pool: Option<String>,
    pools: &BTreeMap<String, String>,
    source: Option<Uuid>,
    rules: RuleCheck,
) -> Result<MigrationChecked, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &vm.to_string())?;
    check_not_template(&vm)?;
    // GPU VM(계획 94-4)은 vfio 장치 상태를 옮길 수 없어, 기밀 VM(계획 106 §6)은 SNP·TDX 이주가 없어 라이브로 옮기지 않는다.
    match crate::scheduler::cold_only(&vm) {
        Some("has GPUs") => {
            return Err(ApiError::conflict(
                "gpu_live_migration_unsupported",
                format!(
                    "VM {:?} has GPUs and cannot be migrated live; stop the VM and start it on another node, or use `vm move --cold`",
                    vm.name
                ),
            ));
        }
        Some("container") => crate::containers::refuse(&vm, "live migration")?,
        Some(_) => return Err(confidential_live_migration(&vm, "`vm move --cold`")),
        None => {}
    }
    let target = lookup::<NodeSpec>(&state.cluster, &target.to_string())?;
    if let Some(source) = source
        && vm.spec.node != Some(source)
    {
        return Err(ApiError::conflict(
            "vm_moved",
            format!("VM {:?} is no longer on node {source}", vm.name),
        ));
    }
    if vm.spec.node == Some(target.id) {
        return Err(ApiError::bad_request(format!(
            "VM {:?} is already on node {:?}",
            vm.name, target.name
        )));
    }
    // 이미 옮기는 중인 VM은 아래의 vm_busy로 거절한다.
    let source = vm.spec.node.filter(|_| {
        vm.spec.power == PowerState::Running
            && matches!(vm.status.phase, VmPhase::Running | VmPhase::Migrating)
    });
    let Some(source) = source else {
        return Err(ApiError::conflict(
            "vm_not_running",
            format!("VM {:?} is not running", vm.name),
        ));
    };
    check_not_busy(state, &vm)?;
    // HA 검사(`restart_elsewhere`)가 원본 노드에 끄라고 한 VM: 옮기는 동안 꺼지면 어긋난다.
    if vm.status.ha.as_ref().is_some_and(|ha| ha.evict.is_some()) {
        return Err(ApiError::conflict(
            "vm_busy",
            "the VM is being restarted elsewhere by an HA check",
        ));
    }
    check_no_snapshot_task(state, &vm)?;
    // 대상은 원본이 도는 하드웨어로 켜므로 장치가 바뀌는 중에는 옮기지 않는다.
    check_no_hotplug_task(state, &vm)?;
    // 대상은 스펙의 디스크·NIC로 켠다. 원본 QEMU의 장치와 다르면(실패한 핫플러그, 게스트가 아직 내려 주지 않은
    // 장치) 옮기지 않는다.
    if let Some(hw) = &vm.status.hardware
        && !hotplug::devices_match(&vm.spec, hw)
    {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "cannot migrate VM {:?}: the VM's devices do not match the running hardware; run `vm hotplug` or restart it",
                vm.name
            ),
        ));
    }
    // 대상은 cloud-init 씨앗을 지금 스펙으로 다시 만든다: 실행 중 바꾼 cloud-init(또는 호스트 이름 없는 VM의 새
    // 이름)은 게스트가 다른 씨앗을 보게 한다. 기다려도 풀리지 않으므로 `vm_busy`가 아니다(비우기·HA가 그 문구를 보임).
    if let Some(hw) = &vm.status.hardware
        && !hotplug::seed_matches(vm.id, &vm.name, &vm.spec, hw)
    {
        return Err(ApiError::conflict(
            "restart_required",
            format!(
                "cannot migrate VM {:?}: cloud-init changed while running; restart the VM before migrating it",
                vm.name
            ),
        ));
    }
    // 게스트 도구 CD(계획 96 §4.3)는 설치하는 동안 이 노드의 ISO가 들어 있고 대상에서는 빈 드라이브가 된다: 설치가 끝나거나
    // 실패할 때까지(길어야 20분) 옮기지 않는다.
    if vm.status.hardware.as_ref().is_some_and(|hw| hw.tools_cd)
        && vm
            .status
            .guest_tools
            .as_ref()
            .is_some_and(|t| t.state == orbivisor_types::guest_tools::GuestToolsState::Installing)
    {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "cannot migrate VM {:?}: the guest agent is being installed from the guest tools CD; try again when it has finished",
                vm.name
            ),
        ));
    }
    let inv = Inventory::load(&state.cluster)?;
    // CD의 매체는 옮겨 주지 않는다: 노드 로컬 풀의 ISO는 대상 노드에 없다.
    if let Some(message) = local_cdrom(&vm, &inv) {
        return Err(ApiError::conflict("cdrom_local", message));
    }
    check_no_resize_task(state, &inv, &vm)?;
    // 노드 로컬 풀의 디스크는 대상 노드에 복사한다(같은 이름의 풀 또는 `pool`). 대상이 복제 대상이면 그 복제본에 바뀐
    // 것만 보낸다(계획 55).
    let mut moves = disk_moves(&vm.spec, &inv, None);
    let pool_spec =
        match &pool {
            Some(name) => {
                if moves.is_empty() {
                    return Err(ApiError::bad_request(format!(
                        "VM {:?} has no disks on node-local pools; pool applies only to them",
                        vm.name
                    )));
                }
                Some(inv.pools.iter().find(|p| &p.name == name).ok_or_else(|| {
                    ApiError::not_found(format!("storage pool {name:?} not found"))
                })?)
            }
            None => None,
        };
    if !moves.is_empty() {
        moves = migration_moves(&vm, &inv, target.id, pool_spec)
            .map_err(|e| ApiError::conflict("migration_unsupported", e))?;
    }
    // 디스크별 대상 풀(계획 121): 키(볼륨 이름·id)를 VM 디스크의 볼륨 id로 풀고 복사 계획에 얹는다.
    let mut by_volume = BTreeMap::new();
    for (key, name) in pools {
        let Some(volume) = inv.volumes.iter().find(|v| {
            (v.name == *key || v.id.to_string() == *key)
                && vm.spec.disks.iter().any(|d| d.volume == v.name)
        }) else {
            return Err(ApiError::bad_request(format!(
                "VM {:?} has no disk {key:?}",
                vm.name
            )));
        };
        if !inv.pools.iter().any(|p| &p.name == name) {
            return Err(ApiError::not_found(format!(
                "storage pool {name:?} not found"
            )));
        }
        by_volume.insert(volume.id, name.clone());
    }
    override_pools(&mut moves, &inv, &by_volume).map_err(ApiError::bad_request)?;
    if let Some(first) = moves.first() {
        require_feature(&state.cluster, "storage-migration")?;
        if first.existing {
            require_feature(&state.cluster, NODE_REPLICATION)?;
        }
        // 볼륨 스냅샷(계획 88)도 옮기지 않는다(태그가 디스크에 딸려 있다).
        let (_, volume_snapshots) = state
            .cluster
            .list::<orbivisor_types::storage::VolumeSnapshotSpec>()?;
        if let Some(m) = moves
            .iter()
            .find(|m| volume_snapshots.iter().any(|s| s.spec.volume == m.volume))
        {
            let volume = inv.volumes.iter().find(|v| v.id == m.volume);
            return Err(ApiError::conflict(
                "migration_unsupported",
                format!(
                    "disk {:?} of VM {:?} has volume snapshots and is on node-local pool {:?}; volume snapshots are not copied, delete them first",
                    volume.map_or("", |v| v.name.as_str()),
                    vm.name,
                    volume.map_or("", |v| v.spec.pool.as_str()),
                ),
            ));
        }
        if count_snapshots(state, vm.id)? > 0 {
            let volume = inv.volumes.iter().find(|v| v.id == first.volume);
            return Err(ApiError::conflict(
                "migration_unsupported",
                format!(
                    "VM {:?} has snapshots and disk {:?} is on node-local pool {:?}; snapshots are not copied, delete them first",
                    vm.name,
                    volume.map_or("", |v| v.name.as_str()),
                    volume.map_or("", |v| v.spec.pool.as_str()),
                ),
            ));
        }
    }
    for node in [Some(&target), inv.nodes.iter().find(|n| n.id == source)]
        .into_iter()
        .flatten()
    {
        // HVF는 이 노드의 hypervisor 이름으로만 알 수 있다(macOS 노드).
        if node.status.hypervisor == "qemu-hvf" {
            return Err(ApiError::conflict(
                "migration_unsupported",
                format!(
                    "node {:?} runs macOS (HVF), which cannot migrate VMs",
                    node.name
                ),
            ));
        }
    }
    check_not_witness(&target)?;
    check_ha_capable(&target, &vm.spec)?;
    if !target.status.online || target.spec.maintenance {
        return Err(ApiError::conflict(
            "node_unavailable",
            format!("node {:?} is offline or in maintenance", target.name),
        ));
    }
    if target.status.shutdown.is_some() {
        return Err(ApiError::conflict(
            "node_unavailable",
            format!("node {:?} is shutting down", target.name),
        ));
    }
    check_node_arch(&target, &vm.spec)?;
    // 대상은 원본과 같은 장치(핫플러그 배치·붙인 vCPU·virtio-mem)로 켜야 한다.
    hotplug::can_receive(vm.status.hardware.as_ref(), &target).map_err(|e| {
        ApiError::conflict(
            "migration_unsupported",
            format!("cannot migrate VM {:?}: {e}", vm.name),
        )
    })?;
    // 라이브 마이그레이션을 막는 CPU 플래그(`+invtsc`, 관리자만 켠다)로 도는 VM은 QEMU가 옮기지 못한다(리뷰 2 #3).
    if let Some(r) = vm
        .status
        .hardware
        .as_ref()
        .and_then(|h| h.cpu_resolved.as_ref())
    {
        let blockers = r.migration_blockers();
        if !blockers.is_empty() {
            return Err(ApiError::conflict(
                "migration_unsupported",
                format!(
                    "cannot migrate VM {:?}: {}",
                    vm.name,
                    crate::scheduler::migration_blocked(&blockers)
                ),
            ));
        }
    }
    // 계획 64: 대상이 켤 때 기록한 NUMA 모양(전용 CPU·hugepages·호스트 노드)을 받을 수 없으면 옮길 수 없다.
    numa_receives(&vm, &inv, &target)
        .map_err(|e| ApiError::conflict("migration_unsupported", e))?;
    // 계획 86: 대상의 오버커밋 한도(설정이 있을 때만 — 노드 조건도 보지만 409 코드를 한도의 것으로)
    room_receives(&vm, &inv, &target).map_err(|r| ApiError::conflict(r.code(), r.to_string()))?;
    // CPU는 켤 때 기록한 것으로 본다(받는 쪽은 그대로 켠다).
    migration_fits(&vm, &inv, &target, &moves).map_err(|e| ApiError::conflict("no_capacity", e))?;
    // hugepages VM은 풀에서 쓴다(계획 64 §7 — 페이지는 위 NUMA 맞춤이 본다).
    let free = inv.free_memory_mib(&target, vm.id);
    if free < i64::from(crate::scheduler::vm_small_mib(&vm)) {
        return Err(ApiError::conflict(
            "no_capacity",
            format!(
                "node {:?} has {free} MiB of unassigned memory{}, but VM {:?} needs {} MiB",
                target.name,
                crate::scheduler::reserve_note(&target),
                vm.name,
                vm.spec.memory_mib
            ),
        ));
    }
    // 노드 조건과 메모리가 맞은 뒤의 hard 배치 규칙. 묶음은 대상 노드에 함께 있다고 본다.
    let mut assign = Assign::default();
    if let RuleCheck::Group(members) = &rules {
        for m in members {
            assign.place(*m, target.id);
        }
    }
    let broken = hard_violations(&vm, &target, &inv, &assign);
    if !broken.is_empty() && rules != RuleCheck::Force {
        return Err(placement_rule(
            format!(
                "moving VM {:?} to node {:?} breaks placement rules: {} (VMs kept together by an affinity rule move together only when their node is drained)",
                vm.name,
                target.name,
                broken.join(", ")
            ),
            broken,
        ));
    }
    let op = TaskOp::VmMigrate {
        pools: by_volume,
        node: target.id,
        pool,
    };
    let from = inv.nodes.iter().find(|n| n.id == source);
    let cpu_warning = from.and_then(|from| host_cpu_warning(&vm, &inv, from, &target));
    let cpu_lacks = from
        .and_then(|from| host_cpu_lacks(&vm, &inv, from, &target))
        .unwrap_or_default();
    Ok(MigrationChecked {
        vm: vm.id,
        vm_name: vm.name,
        source,
        op,
        broken,
        cpu_warning,
        cpu_lacks,
        disks_copied: moves.len(),
    })
}

/// VM 디스크의 크기 늘리기·공간 회수·평탄화 Task가 끝나지 않았으면 409 `vm_busy`. 실행 중인 VM의 디스크는 QMP로
/// 늘리므로 원본 QEMU가 사라지면 안 되고, 평탄화하는 디스크는 그동안 쓰이면 안 된다(계획 58).
fn check_no_resize_task(state: &AppState, inv: &Inventory, vm: &Vm) -> Result<(), ApiError> {
    let disks: BTreeSet<Uuid> = inv
        .volumes
        .iter()
        .filter(|v| vm.spec.disks.iter().any(|d| d.volume == v.name))
        .map(|v| v.id)
        .collect();
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let doing = tasks
        .iter()
        .filter(|t| disks.contains(&t.spec.target) && !t.status.state.is_finished())
        .find_map(|t| match t.spec.op {
            TaskOp::VolumeResize { .. } | TaskOp::VolumeReclaim { .. } => Some("resized"),
            TaskOp::VolumeFlatten => Some("flattened"),
            _ => None,
        });
    if let Some(doing) = doing {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "a disk of VM {:?} is being {doing}; try again when the task has finished",
                vm.name
            ),
        ));
    }
    Ok(())
}

/// spec을 읽고 바꿔 revision을 확인하며 쓴다. reconciler의 status 쓰기와 부딪치면 다시 읽는다.
/// 읽은 VM이 마이그레이션 중이면 409 `vm_busy`다(호출자의 검사 뒤에 시작한 마이그레이션). 이 쓰기가
/// 먼저 적용되면 마이그레이션 Task가 바뀐 spec을 보고 그만둔다.
pub(crate) async fn modify_spec(
    state: &AppState,
    id: Uuid,
    f: impl Fn(&mut VmSpec) -> Result<(), ApiError>,
) -> Result<Vm, ApiError> {
    for _ in 0..10 {
        let vm = state
            .cluster
            .get::<VmSpec>(id)?
            .ok_or_else(|| ApiError::not_found(format!("vm {id} not found")))?;
        check_not_migrating(&vm)?;
        let mut spec = vm.spec.clone();
        f(&mut spec)?;
        if spec == vm.spec {
            return Ok(vm);
        }
        // 꺼진 VM을 켤 때 고른 노드는 기록이 따라간다.
        let mut picked = spec.clone();
        picked.node = vm.spec.node;
        crate::ft_api::check_edit(&vm, &picked)?;
        match state
            .cluster
            .update_spec(id, Some(vm.revision), vm.labels.clone(), &spec)
            .await
        {
            Ok(_) => {}
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
        }
        return state
            .cluster
            .get::<VmSpec>(id)?
            .ok_or_else(|| ApiError::not_found(format!("vm {id} not found")));
    }
    Err(ApiError::conflict(
        "busy",
        "the VM kept changing while being updated; try again",
    ))
}

#[cfg(test)]
mod tests {
    use orbivisor_types::numa::HostResource;

    use super::*;

    /// Raft 장부의 거절(409 `no_capacity`)에서 다시 고를 때 뺄 노드를 읽는다. 다른 `no_capacity`는 아니다.
    #[test]
    fn host_full_reads_the_node_of_a_ledger_refusal() {
        let node = Uuid::from_u128(7);
        let e = ApiError::from(ClusterError::Rejected(Rejection::HostResourcesExceeded {
            node,
            resource: HostResource::DedicatedCpus,
            limit: 4,
            used: 5,
        }));
        assert_eq!(host_full(&e), Some(node));
        assert_eq!(
            e.message,
            format!("node {node} would use 5 of 4 dedicated CPUs")
        );
        assert_eq!(host_full(&ApiError::conflict("no_capacity", "full")), None);
        assert_eq!(host_full(&ApiError::conflict("no_node", "none")), None);
    }

    /// 계획 135: PUT의 감사 설명은 활성 HA를 켜고 끈 것을 남긴다(`ignored`는 꺼짐).
    #[test]
    fn audit_notes_ha_on_and_off() {
        let off: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt"
        }))
        .unwrap();
        let mut on = off.clone();
        on.ha = Some(VmHa::default());
        assert_eq!(ha_note(&on, Some(&off)).as_deref(), Some("ha=on"));
        assert_eq!(ha_note(&off, Some(&on)).as_deref(), Some("ha=off"));
        assert_eq!(ha_note(&on, Some(&on)), None);
        let mut ignored = on.clone();
        ignored.ha = Some(VmHa {
            state: HaState::Ignored,
            ..VmHa::default()
        });
        assert_eq!(ha_note(&ignored, Some(&on)).as_deref(), Some("ha=off"));
    }

    /// 목록 ⋯ 메뉴의 vCPU·메모리만 바꾼 PUT도 감사 설명이 남는다.
    #[test]
    fn audit_notes_size_changes() {
        let small: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt"
        }))
        .unwrap();
        let mut big = small.clone();
        big.memory_mib = 512;
        assert_eq!(
            size_note(&big, Some(&small)).as_deref(),
            Some("memory_mib=256→512")
        );
        big.cpu.cores = 2;
        big.max_memory_mib = Some(1024);
        assert_eq!(
            size_note(&big, Some(&small)).as_deref(),
            Some("vcpus=1→2 memory_mib=256→512 max_memory_mib=none→1024")
        );
        assert_eq!(size_note(&small, Some(&small)), None);
        assert_eq!(size_note(&small, None), None);
    }

    /// 미리 확인(`crypt` 거짓)은 평문 비밀번호를 해시하지 않지만 가린 값은 만들기처럼 400이다(리뷰 1 4).
    #[test]
    fn previews_do_not_hash_passwords() {
        let mut spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt",
            "cloud_init": { "password": "secret-1" }
        }))
        .unwrap();
        let password = |spec: &VmSpec| spec.cloud_init.as_ref().unwrap().password.clone().unwrap();
        hash_password(&mut spec, None, false).unwrap();
        assert_eq!(password(&spec), "secret-1");
        hash_password(&mut spec, None, true).unwrap();
        assert!(is_crypt_hash(&password(&spec)), "{}", password(&spec));
        spec.cloud_init.as_mut().unwrap().password = Some(PASSWORD_MASK.into());
        hash_password(&mut spec, None, false).unwrap_err();
    }

    /// NIC 주소와 그 전환은 핫플러그 장치 변경이 아니다(계획 65 — 켜진 VM의 주소 바꾸기는 `ip_transition::apply`, 계획 128).
    #[test]
    fn addresses_are_not_hotplug_changes() {
        let vm: Vm = Resource::new(
            "web",
            serde_json::from_value(serde_json::json!({
                "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt", "power": "running",
                "nics": [{ "network": "tenant", "model": "virtio", "mac": "52:54:00:00:00:01",
                           "ips": ["10.0.0.5"] }]
            }))
            .unwrap(),
        );
        assert!(!hotplug::hardware_changed(&vm.spec, &{
            let mut s = vm.spec.clone();
            s.nics[0].ips.clear();
            s
        }));
    }
}

/// 라이브 복원 취소 본문
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelLiveRestoreRequest {
    /// 게스트가 라이브 복원 뒤 쓴 것을 버린다는 확인(참이어야 한다)
    #[serde(default)]
    pub discard: bool,
}

/// 라이브 복원을 취소한다(202, 계획 68 §11.4): VM을 끄고 VM·대상 볼륨·오버레이를 지운다 — 게스트가 쓴 것을 버리므로
/// `discard: true`가 없으면 400. 라이브 복원 중이 아니면 409 `vm_not_restoring`. 취소를 하는 Task(라이브 복원 Task)를
/// 돌려준다.
#[utoipa::path(post, path = "/vms/{key}/live-restore/cancel", tag = "vms",
    params(("key" = String, Path, description = "VM id or name")),
    request_body = CancelLiveRestoreRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn cancel_live_restore(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<CancelLiveRestoreRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, orbivisor_types::node::BACKUP_STORE)?;
    if !req.discard {
        return Err(ApiError::bad_request(
            "cancelling a live restore deletes the VM and what the guest wrote; confirm with discard: true",
        ));
    }
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    if vm.status.live_restore.is_none() {
        return Err(ApiError::conflict(
            "vm_not_restoring",
            format!("VM {:?} is not being live-restored", vm.name),
        ));
    }
    let id = crate::tasks::live_restore::request_cancel(&state.cluster, vm.id)
        .await
        .map_err(|e| ApiError::conflict("vm_not_restoring", e))?;
    audit.detail(format!("vm live-restore cancel {} (discard)", vm.name));
    let task = state
        .cluster
        .get::<TaskSpec>(id)?
        .ok_or_else(|| ApiError::internal("the cancelling task vanished"))?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}
