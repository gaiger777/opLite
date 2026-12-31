//! 받는 쪽 예약(계획 90 설계 §8.3·§8.8·§8.9, 90-5): `POST /fleet/incoming`(검사 차례 1~6, `dry_run`이면 미리 보기, 통과하면
//! VM·볼륨 기록 `incoming` + IPAM(스펙의 주소 — Raft가 겹침을 막는다) + 통로 표), `GET /fleet/incoming/{vm}`·`renew`·
//! `wait`·`commit`·`abort`. 이 단계의 `wait`·`commit`은 기록 전이만 한다 — 대상 노드의 받는 QEMU는 90-7이 잇는다.
//! 예약 응답의 `endpoints`는 대상 노드의 API 주소, 표는 통로 끝점(`fleet_tunnel.rs`, 90-6)이 확인한다. 90-7부터 라이브
//! 예약은 대상 노드에 받는 QEMU를 띄우고(`prepare_target`), `wait`는 그 QEMU를 기다리고, `abort`는 그것을 끈다.
//! 임대가 지난 예약은 리더 정리([`upkeep`])가 되돌린다. 확정과 되돌림의 첫 쓰기는 같은 VM 기록을 revision 확인으로
//! 다투므로 둘 중 하나만 이긴다.
//!
//! 권한(설계 §8.10): 토큰 주인이 대상 폴더의 `vm.fleet_move`·`vm.create`, 대상 풀의 `storage.allocate`, 대상 네트워크의
//! `network.assign`. 예약 뒤의 호출은 그 VM의 `vm.fleet_move`와 예약한 Task.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_peer::{IncomingError, IncomingMigration, MigrateIncomingRequest, Transport};
use orbivisor_types::authz::Privilege;
use orbivisor_types::fleet_move::{
    self as fm, FleetDiskMode, FleetIncoming, FleetIncomingRequest, FleetIncomingState,
    FleetIncomingStatus, FleetIncomingTask, FleetMigratePreview, FleetPreviewDisk, FleetPreviewNic,
    FleetReservation, IncomingDisk, IncomingRefusal, L2, NetworkL2,
};
use orbivisor_types::network::{NetworkSpec, USER_NETWORK};
use orbivisor_types::node::{FLEET_MIGRATE, LVM_SHARED_IDENTITY, NodeSpec, all_have};
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::security_group::SecurityGroupSpec;
use orbivisor_types::storage::{
    PoolBackend, PoolIdentityInput, StoragePool, StoragePoolSpec, Volume, VolumePhase, VolumeSpec,
    VolumeStatus, default_pool_format, is_shared, pool_formats, pool_identity, pool_lock_host_ids,
    pool_state_on, pool_usable_on,
};
use orbivisor_types::vm::{Firmware, PowerState, Vm, VmPhase, VmSpec, VmStatus};
use ring::{hkdf, hmac};
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Principal, unix_now};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;

/// 표 서명 키의 HKDF info(계획 72 내려받기 링크와 같은 방법, 다른 info)
const TICKET_KEY_INFO: &[u8] = b"orbivisor fleet tunnel ticket v1";

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct IncomingQuery {
    /// 검사만 하고 미리 보기를 돌려준다(아무것도 쓰지 않는다)
    #[serde(default)]
    pub dry_run: bool,
}

fn conflict(r: IncomingRefusal) -> ApiError {
    ApiError::conflict(r.code, r.message)
}

// ---------------------------------------------------------------------------------------------------------------
// 통로 표(HMAC)
// ---------------------------------------------------------------------------------------------------------------

/// 표 서명 키(클러스터 공용 비밀에서 — 모든 노드가 같다)
pub(crate) fn ticket_key(state: &AppState) -> Result<hmac::Key, ApiError> {
    let info = crate::cluster::cluster_info(state)?;
    Ok(ticket_key_from(crate::cluster::shared_secret(&info)?))
}

/// [`ticket_key`]와 같되 저장소에서 바로(대상 노드의 통로 받기 — 계획 90-6). 클러스터 정보가 없으면 없음.
pub(crate) fn ticket_key_of(cluster: &Cluster) -> Option<hmac::Key> {
    let (_, infos) = cluster
        .list::<orbivisor_types::cluster::ClusterSpec>()
        .ok()?;
    infos.first()?.spec.shared_secret().map(ticket_key_from)
}

fn ticket_key_from(secret: &[u8]) -> hmac::Key {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &[]).extract(secret);
    let okm = prk
        .expand(&[TICKET_KEY_INFO], hmac::HMAC_SHA256)
        .expect("HKDF-SHA256 expands to one HMAC key");
    hmac::Key::from(okm)
}

/// 표가 여는 채널 접두(라이브: QEMU 메모리·NBD, 꺼진 채: NBD·파일)
fn channels_for(live: bool) -> &'static str {
    if live { "migration,nbd" } else { "nbd,file:" }
}

fn ticket_message(vm: Uuid, task: Uuid, ticket: Uuid, channels: &str, expires: u64) -> String {
    format!("{vm}.{task}.{ticket}.{channels}.{expires}")
}

/// 표 `v1.{만료 초}.{표 id}.{채널 접두}.{HMAC}`(설계 §8.2 — VM·Task·채널 접두·만료에 묶임)
pub(crate) fn sign_ticket(
    key: &hmac::Key,
    vm: Uuid,
    task: Uuid,
    ticket: Uuid,
    channels: &str,
    expires: u64,
) -> String {
    use base64::Engine as _;
    let tag = hmac::sign(
        key,
        ticket_message(vm, task, ticket, channels, expires).as_bytes(),
    );
    format!(
        "v1.{expires}.{}.{channels}.{}",
        ticket.simple(),
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(tag.as_ref())
    )
}

/// 표를 확인하고 표 id를 돌려준다: 서명이 맞고(그 VM·Task), 지나지 않았고, `channel`이 표의 채널 접두 하나로
/// 시작해야 한다. 아니면 `None`(통로가 403으로 답한다). 표 id가 VM 기록의 `ticket_id`와 같은지는 부르는 쪽이 본다.
pub(crate) fn check_ticket(
    key: &hmac::Key,
    ticket: &str,
    vm: Uuid,
    task: Uuid,
    channel: &str,
    now: u64,
) -> Option<Uuid> {
    use base64::Engine as _;
    let parts: Vec<&str> = ticket.split('.').collect();
    let [version, expires, id, channels, tag] = parts[..] else {
        return None;
    };
    if version != "v1" {
        return None;
    }
    let expires = expires.parse::<u64>().ok()?;
    let id = Uuid::try_parse(id).ok()?;
    let tag = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(tag)
        .ok()?;
    hmac::verify(
        key,
        ticket_message(vm, task, id, channels, expires).as_bytes(),
        &tag,
    )
    .ok()?;
    if expires <= now || !channels.split(',').any(|p| channel.starts_with(p)) {
        return None;
    }
    Some(id)
}

// ---------------------------------------------------------------------------------------------------------------
// 예약 검사
// ---------------------------------------------------------------------------------------------------------------

/// 검사를 통과한 예약(아직 쓰지 않음)
struct Planned {
    vm: Vm,
    volumes: Vec<Volume>,
    preview: FleetMigratePreview,
    target: Uuid,
    disks: Vec<IncomingDisk>,
}

/// 규칙 목록의 해시(보안 그룹 규칙이 양쪽에서 같은지 — 설계 §8.5)
pub(crate) fn rules_hash(spec: &SecurityGroupSpec) -> String {
    crate::auth::sha256_hex(&serde_json::to_string(&spec.rules).unwrap_or_default())
}

/// 복사 대상 풀의 형식: 풀이 담으면 원본 형식 그대로([`pool_formats`] — 파일 풀, 모든 노드가 알면 공유 LVM qcow2(계획
/// 91-2)), 아니면 그 풀의 기본(블록 풀은 raw, 설계 §8.4)
fn target_format(
    backend: &PoolBackend,
    source: ImageFormat,
    lvm_shared_qcow2: bool,
) -> ImageFormat {
    if pool_formats(backend, lvm_shared_qcow2).contains(&source) {
        source
    } else {
        default_pool_format(backend, lvm_shared_qcow2)
    }
}

/// 받는 쪽 클러스터가 원본 클러스터를 원격으로 등록했는지(같은 클러스터 id — 같은 저장소 모드의 조건, 설계 §13)
fn origin_registered(cluster: &Cluster, ca_fingerprint: &str) -> Result<bool, ApiError> {
    let want = ca_fingerprint.trim().to_ascii_lowercase();
    Ok(cluster
        .list::<RemoteSpec>()?
        .1
        .iter()
        .any(|r| r.spec.identity().eq_ignore_ascii_case(&want)))
}

/// 만들기 검사(`prepare_with`)의 오류를 예약의 오류 코드로 바꾼다(설계 §11 — `mac_conflict`·`ip_conflict`·
/// `network_not_found`·`security_group_not_found`·`ip_out_of_subnet`)
fn incoming_error(e: ApiError) -> ApiError {
    let code = match e.code {
        "mac_in_use" => "mac_conflict",
        "ip_in_use" => "ip_conflict",
        _ if e.status == StatusCode::BAD_REQUEST && e.message.starts_with("network ") => {
            "network_not_found"
        }
        _ if e.status == StatusCode::BAD_REQUEST && e.message.contains("security group") => {
            "security_group_not_found"
        }
        _ if e.status == StatusCode::BAD_REQUEST && e.message.starts_with("ips:") => {
            "ip_out_of_subnet"
        }
        _ => return e,
    };
    ApiError {
        status: StatusCode::CONFLICT,
        code,
        ..e
    }
}

/// 검사 차례(설계 §8.3 1~6). 통과하면 쓸 VM·볼륨 기록과 미리 보기.
async fn plan(
    state: &AppState,
    principal: &Principal,
    req: &FleetIncomingRequest,
    scoring: &crate::score::Scoring,
) -> Result<Planned, ApiError> {
    let cluster = &state.cluster;
    // 1. 기능·규약 판·권한
    require_feature(cluster, FLEET_MIGRATE)?;
    if req.protocol != fm::INCOMING_PROTOCOL {
        return Err(ApiError::conflict(
            "fleet_protocol_unsupported",
            format!(
                "this cluster speaks fleet protocol {}, the request {}",
                fm::INCOMING_PROTOCOL,
                req.protocol
            ),
        ));
    }
    if req.from.vm != req.vm.id {
        return Err(ApiError::bad_request("from.vm and vm.id differ"));
    }
    // 라이브 예약의 받는 QEMU는 원본 QEMU의 모양으로 켠다(90-7) — 그 기록이 있어야 기다리고 끈다.
    if req.cpu_resolved.is_some() && req.hardware.is_none() {
        return Err(ApiError::bad_request(
            "a live reservation needs the hardware of the running VM",
        ));
    }
    crate::resources::check_name(&req.vm.name)?;
    if req.folder.is_some() {
        require_feature(cluster, orbivisor_types::node::FOLDERS)?;
    }
    for privilege in [Privilege::VmFleetMove, Privilege::VmCreate] {
        state
            .authz
            .require_new(principal, privilege, Kind::Vm, req.folder)?;
    }
    for d in &req.disks {
        state.authz.require_pool(principal, &d.target_pool)?;
    }
    // 2. id·이름
    if cluster.get::<VmSpec>(req.vm.id)?.is_some() {
        return Err(ApiError::conflict(
            "vm_exists",
            format!("a VM with id {} already exists in this cluster", req.vm.id),
        ));
    }
    if cluster.get_by_name::<VmSpec>(&req.vm.name)?.is_some() {
        return Err(ApiError::conflict(
            "name_conflict",
            format!(
                "a VM named {:?} already exists in this cluster; give another name",
                req.vm.name
            ),
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for d in &req.disks {
        if !seen.insert(d.volume) || !req.vm.spec.disks.iter().any(|x| x.volume == d.name) {
            return Err(ApiError::bad_request(format!(
                "disk {:?} is listed twice or is not a disk of the VM",
                d.name
            )));
        }
        if cluster.get::<VolumeSpec>(d.volume)?.is_some()
            || cluster.get_by_name::<VolumeSpec>(&d.name)?.is_some()
        {
            return Err(ApiError::conflict(
                "vm_exists",
                format!(
                    "a volume {:?} ({}) already exists in this cluster",
                    d.name, d.volume
                ),
            ));
        }
    }
    if req.vm.spec.disks.len() != req.disks.len() {
        return Err(ApiError::bad_request(
            "every disk of the VM must be listed in disks",
        ));
    }
    // 컨테이너의 루트는 이 클러스터가 만든 것이어야 한다(계획 175 §7).
    if req.vm.spec.container.is_some() {
        return Err(ApiError::conflict(
            "container_unsupported",
            "containers cannot be moved between clusters",
        ));
    }
    // 진행 중 예약 상한(설계 §13)
    let (_, vms) = cluster.list::<VmSpec>()?;
    if vms.iter().filter(|v| v.status.incoming.is_some()).count() >= fm::MAX_INCOMING {
        return Err(ApiError::conflict(
            "fleet_busy",
            format!(
                "this cluster already receives {} VMs; try again when one has finished",
                fm::MAX_INCOMING
            ),
        ));
    }
    // 3·4. 맵 적용, 노드
    let node = match &req.node {
        Some(key) => Some(lookup::<NodeSpec>(cluster, key)?.id),
        None => None,
    };
    let live = req.cpu_resolved.is_some();
    let (mut spec, mut warnings) = fm::apply_maps(
        &req.vm.spec,
        &req.networks,
        &req.security_groups,
        node,
        req.folder,
    );
    // 꺼진 채 옮기기의 `new_ips`(계획 90-8): SDN NIC 주소를 비워 이 클러스터 IPAM이 새로 주게 한다(라이브는 주소를 바꿀
    // 수 없다).
    if req.new_ips {
        if live {
            return Err(ApiError::bad_request(
                "new_ips applies only to moving a stopped VM",
            ));
        }
        spec.nics.iter_mut().for_each(|n| n.ips.clear());
    }
    // 암호화 VM(계획 103 §7): 원본의 감싼 DEK는 이 클러스터 KEK로 풀리지 않는다 — 이 클러스터의 기본 공급자로 VM(vTPM)과
    // 볼륨마다 새 DEK를 만든다. 공급자가 없으면 409 `no_key_provider`.
    let provider = match spec.encryption.take() {
        Some(_) => {
            require_feature(cluster, orbivisor_types::node::DISK_ENCRYPTION)?;
            // vTPM 상태는 원본 클러스터의 vTPM DEK로 암호화돼 있어 이 클러스터의 새 DEK로 읽지 못한다.
            if spec.tpm {
                return Err(ApiError::conflict(
                    "vtpm_encrypted",
                    "moving an encrypted VM with a vTPM to another cluster is not supported yet",
                ));
            }
            let p = crate::encryption::provider(state, "").map_err(|e| ApiError {
                status: StatusCode::CONFLICT,
                ..e
            })?;
            spec.encryption = Some(
                crate::encryption::fresh(
                    state,
                    &p,
                    req.vm.id,
                    orbivisor_types::disk_key::Purpose::Tpm,
                )
                .await?,
            );
            Some(p)
        }
        None => None,
    };
    // 배치·과다 할당 검사는 켜질 VM으로 한다(꺼진 채 옮겨도 대상 노드가 받는다 — 노드가 있어야 한다).
    spec.power = PowerState::Running;
    crate::vms::check_attachments(state, principal, &spec, None)?;
    let (_, pools) = cluster.list::<StoragePoolSpec>()?;
    let lvm_shared_qcow2 = crate::volumes::lvm_shared_qcow2(cluster)?;
    let mut planned_volumes = Vec::new();
    for d in &req.disks {
        let pool = pools
            .iter()
            .find(|p| p.name == d.target_pool)
            .ok_or_else(|| {
                ApiError::conflict(
                    "pool_not_found",
                    format!("storage pool {:?} not found", d.target_pool),
                )
            })?;
        let mut v: Volume = Resource::new(
            d.name.clone(),
            VolumeSpec {
                shared: false,
                encryption: None,
                pool: pool.name.clone(),
                size_bytes: d.size_bytes,
                format: target_format(&pool.spec.backend, d.format, lvm_shared_qcow2),
                content: Default::default(),
                base: None,
                replica_of: None,
            },
        );
        v.id = d.volume;
        if let Some(p) = &provider {
            v.spec.encryption = Some(
                crate::encryption::fresh(state, p, v.id, orbivisor_types::disk_key::Purpose::Disk)
                    .await?,
            );
        }
        v.status = VolumeStatus {
            phase: VolumePhase::Ready,
            incoming: true,
            ..VolumeStatus::default()
        };
        planned_volumes.push(v);
    }
    let mut vm: Vm = Resource::new(req.vm.name.clone(), spec);
    vm.id = req.vm.id;
    vm.labels = req.vm.labels.clone();
    orbivisor_types::recovery_check::drop_test_labels(&Default::default(), &mut vm.labels);
    // 로컬 풀의 복사 볼륨은 대상 노드에 생긴다: 노드를 주지 않았으면 그 풀들을 쓸 수 있는 노드를 차례로 놓아 본다
    // (배치는 볼륨이 있는 노드만 고른다 — 같은 노드가 정해진다). 공유 풀뿐이면 배치가 고른다.
    let local: Vec<&StoragePool> = req
        .disks
        .iter()
        .filter_map(|d| pools.iter().find(|p| p.name == d.target_pool))
        .filter(|p| !is_shared(p))
        .collect();
    let candidates: Vec<Option<Uuid>> = match node {
        Some(n) => vec![Some(n)],
        None if local.is_empty() => vec![None],
        None => cluster
            .list::<NodeSpec>()?
            .1
            .iter()
            .filter(|n| local.iter().all(|p| pool_usable_on(p, n)))
            .map(|n| Some(n.id))
            .collect(),
    };
    let mut last = ApiError::conflict(
        "pool_unavailable",
        "no node can use the target storage pools of the disks",
    );
    let mut placed = None;
    for candidate in candidates {
        for v in &mut planned_volumes {
            v.status.node = local
                .iter()
                .any(|p| p.name == v.spec.pool)
                .then_some(candidate)
                .flatten();
        }
        let planned = crate::vms::Planned {
            unplaced: Default::default(),
            volumes: planned_volumes.clone(),
            rules: Vec::new(),
            vms: Vec::new(),
            preview: true,
            system: false,
        };
        let mut attempt = vm.clone();
        match crate::vms::prepare_with(state, &mut attempt, &scoring.scorer(), &planned) {
            Ok(()) => {
                placed = Some(attempt);
                break;
            }
            Err(e) => last = incoming_error(e),
        }
    }
    let mut vm = placed.ok_or(last)?;
    // 미리 확인처럼 놓아 봤으므로 평문 cloud-init 비밀번호가 그대로다. 저장할 모양(crypt 해시)으로 바꾼다(Q-546).
    crate::vms::hash_password(&mut vm.spec, None, true)?;
    if !live {
        vm.spec.power = PowerState::Stopped;
    }
    let target = vm
        .spec
        .node
        .ok_or_else(|| ApiError::conflict("no_node", "no node can take the VM"))?;
    let target_node = cluster
        .get::<NodeSpec>(target)?
        .ok_or_else(|| ApiError::conflict("no_node", "the target node is gone"))?;
    // 6. 폴더 할당량(디스크 포함)
    let sizes: BTreeMap<String, u64> = req
        .disks
        .iter()
        .map(|d| (d.name.clone(), d.size_bytes))
        .collect();
    crate::quota::precheck_new_vm(cluster, &vm.spec, &sizes)?;
    // 4. CPU·QEMU·가속기·펌웨어(라이브만)
    if let Some(resolved) = &req.cpu_resolved {
        let source = req
            .source_cpu
            .as_ref()
            .ok_or_else(|| ApiError::bad_request("source_cpu is required with cpu_resolved"))?;
        let target_cpu = target_node.status.cpu.clone().unwrap_or_default();
        let catalog = (!target_cpu.catalog.is_empty())
            .then(|| {
                cluster
                    .get_by_name::<orbivisor_types::cpu::CpuCatalogSpec>(&target_cpu.catalog)
                    .ok()
                    .flatten()
            })
            .flatten();
        fm::fleet_cpu_check(
            resolved,
            source,
            &target_cpu,
            catalog.as_ref().map(|c| &c.spec),
            req.force_cpu,
        )
        .map_err(|r| ApiError::conflict(r.code, r.message))?;
    }
    let caps = target_node.status.firmware_caps.unwrap_or_default();
    if (vm.spec.tpm && !caps.tpm) || (vm.spec.secure_boot && !caps.secure_boot) {
        return Err(ApiError::conflict(
            "firmware_mismatch",
            format!(
                "node {:?} lacks the {} the VM needs",
                target_node.name,
                if vm.spec.tpm && !caps.tpm {
                    "TPM (swtpm)"
                } else {
                    "Secure Boot firmware"
                }
            ),
        ));
    }
    // 5. 디스크: 대상 노드에서 쓸 수 있는 풀, 같은 저장소 판정, 남은 공간
    let trusted = origin_registered(cluster, &req.from.ca_fingerprint)?;
    let all_nodes = cluster.list::<NodeSpec>()?.1;
    let identity_feature = all_have(&all_nodes, LVM_SHARED_IDENTITY);
    let mut disks = Vec::new();
    let mut preview_disks = Vec::new();
    let mut need: BTreeMap<String, u64> = BTreeMap::new();
    for (d, v) in req.disks.iter().zip(&planned_volumes) {
        let pool = pools
            .iter()
            .find(|p| p.name == d.target_pool)
            .expect("checked");
        if !pool_usable_on(pool, &target_node) {
            return Err(ApiError::conflict(
                "pool_unavailable",
                format!(
                    "storage pool {:?} is not usable on node {:?}",
                    pool.name, target_node.name
                ),
            ));
        }
        let state = pool_state_on(pool, &target_node);
        let mine = pool_identity(&pool.spec.backend, PoolIdentityInput::of(state));
        // 계획 91-4 §9.3: 대상 풀이 원본과 같은 공유 VG면(VG UUID — 잠금 종류와 상관없이) 같은 저장소로 넘기거나 분명한
        // 409로 막는다(복사는 같은 VG에 같은 이름 LV를 만들려다 부딪친다).
        let my_vg = state
            .and_then(|s| s.shared_vg.as_ref())
            .filter(|_| matches!(pool.spec.backend, PoolBackend::LvmShared { .. }));
        if let (Some(vg), Some(theirs)) = (my_vg, d.volume_group_uuid.as_deref())
            && vg.uuid == theirs
        {
            let PoolBackend::LvmShared { vg: vg_name, .. } = &pool.spec.backend else {
                unreachable!("filtered above");
            };
            let target_hosts = pool_lock_host_ids(pool, &all_nodes, &vg.uuid);
            let mode = fm::same_vg_mode(&fm::SameVgCheck {
                disk: &d.name,
                vg: vg_name,
                identity_matches: mine.is_some() && d.pool_identity == mine,
                trusted,
                feature: identity_feature,
                source_hosts: d.lock_host_ids.as_deref(),
                target_hosts: target_hosts.as_deref(),
            })
            .map_err(conflict)?;
            disks.push(IncomingDisk {
                volume: d.volume,
                mode,
            });
            // 같은 LV를 넘기므로 형식도 원본 그대로다.
            preview_disks.push(FleetPreviewDisk {
                volume: d.volume,
                mode,
                pool: pool.name.clone(),
                format: d.format,
                bytes: 0,
            });
            continue;
        }
        let mode = match (&d.pool_identity, &mine) {
            (Some(a), Some(b)) if a == b && trusted => FleetDiskMode::Shared,
            (Some(a), Some(b)) if a == b => {
                warnings.push(format!(
                    "disk {:?}: both clusters seem to use the same storage, but this cluster has not registered the \
                     source as a remote; if it is the same storage the move will be refused and the disk left alone; \
                     register the source cluster as a remote to move without copying",
                    d.name
                ));
                FleetDiskMode::Copy
            }
            _ => FleetDiskMode::Copy,
        };
        if mode == FleetDiskMode::Copy {
            *need.entry(pool.name.clone()).or_default() += d.size_bytes;
        }
        disks.push(IncomingDisk {
            volume: d.volume,
            mode,
        });
        preview_disks.push(FleetPreviewDisk {
            volume: d.volume,
            mode,
            pool: pool.name.clone(),
            format: v.spec.format,
            bytes: if mode == FleetDiskMode::Copy {
                d.size_bytes
            } else {
                0
            },
        });
    }
    for (name, bytes) in &need {
        let pool = pools.iter().find(|p| &p.name == name).expect("checked");
        if let Some(s) = pool_state_on(pool, &target_node)
            && s.total_bytes > 0
            && s.available_bytes < *bytes
        {
            return Err(ApiError::new(
                StatusCode::INSUFFICIENT_STORAGE,
                "insufficient_storage",
                format!(
                    "storage pool {name:?} has {} bytes free on node {:?}; the disks need {bytes}",
                    s.available_bytes, target_node.name
                ),
            ));
        }
    }
    // L2 이어짐·보안 그룹 규칙(경고만)
    let (_, networks) = cluster.list::<NetworkSpec>()?;
    let (_, groups) = cluster.list::<SecurityGroupSpec>()?;
    let mut nics = Vec::new();
    for (index, (src, dst)) in req.vm.spec.nics.iter().zip(&vm.spec.nics).enumerate() {
        let to = fm::network_l2(
            (dst.network != USER_NETWORK)
                .then(|| networks.iter().find(|n| n.name == dst.network))
                .flatten()
                .map(|n| &n.spec),
        );
        let l2 = match req.network_l2.get(&src.network) {
            Some(from) => fm::l2_continuity(*from, to),
            None if src.network == USER_NETWORK => fm::l2_continuity(NetworkL2::User, to),
            None => L2::Unknown,
        };
        match l2 {
            L2::Same => {}
            L2::Unknown => warnings.push(format!(
                "NIC {index}: network {:?} — cannot tell whether it is the same L2 as {:?} in the source",
                dst.network, src.network
            )),
            L2::Different => warnings.push(format!(
                "NIC {index}: network {:?} is a separate L2; peers in the source cluster will not reach \
                 the guest without routing",
                dst.network
            )),
        }
        nics.push(FleetPreviewNic {
            index,
            network: dst.network.clone(),
            l2,
            ip_kept: !dst.ips.is_empty(),
        });
    }
    for (src, dst) in req
        .vm
        .spec
        .nics
        .iter()
        .flat_map(|n| &n.security_groups)
        .zip(vm.spec.nics.iter().flat_map(|n| &n.security_groups))
    {
        if let (Some(theirs), Some(ours)) = (
            req.security_group_rules.get(src),
            groups.iter().find(|g| &g.name == dst),
        ) && *theirs != rules_hash(&ours.spec)
        {
            let w = format!("security group {dst:?}: rules differ from {src:?} in the source");
            if !warnings.contains(&w) {
                warnings.push(w);
            }
        }
    }
    let preview = FleetMigratePreview {
        target_node: Some(target),
        target_node_name: Some(target_node.name.clone()),
        disks: preview_disks,
        nics,
        warnings,
        blocked: Vec::new(),
    };
    let volumes = planned_volumes
        .into_iter()
        .zip(disks.iter().zip(&req.disks))
        .map(|(mut v, (d, from))| {
            // 로컬 풀 볼륨의 노드는 위에서 대상 노드로 놓았다(공유 풀은 없음). 복사 모드의 이미지는 대상 노드가 만든다(90-7) — 그때까지 준비되지 않음.
            if d.mode == FleetDiskMode::Copy {
                v.status.phase = VolumePhase::Pending;
            } else {
                // 같은 저장소는 같은 이미지를 넘긴다 — 형식도 원본 그대로(공유 LVM qcow2, 계획 91).
                v.spec.format = from.format;
            }
            v
        })
        .collect();
    Ok(Planned {
        vm,
        volumes,
        preview,
        target,
        disks,
    })
}

/// 쓰기 오류를 예약의 오류 코드로(그새 다른 쪽이 같은 id·이름·MAC·주소를 잡음)
fn write_error(e: ClusterError) -> ApiError {
    match &e {
        ClusterError::Rejected(Rejection::AlreadyExists { .. }) => {
            ApiError::conflict("vm_exists", e.to_string())
        }
        ClusterError::Rejected(Rejection::NameTaken { .. }) => {
            ApiError::conflict("name_conflict", e.to_string())
        }
        ClusterError::Rejected(Rejection::InUse { field, .. }) if field == "ip" => {
            ApiError::conflict("ip_conflict", e.to_string())
        }
        ClusterError::Rejected(Rejection::InUse { field, .. }) if field == "mac" => {
            ApiError::conflict("mac_conflict", e.to_string())
        }
        _ => e.into(),
    }
}

/// 예약의 기록(VM·볼륨)을 지운다. 볼륨 기록만 지운다 — 백엔드 이미지는 대상 노드가 지운다(복사 모드만, 90-7).
/// 같은 저장소 모드의 이미지는 어떤 길에서도 지우지 않는다. 볼륨 기록을 먼저 지운다: VM 기록이 먼저 사라지면 그 사이
/// 대상 노드의 정리가 이 노드·풀이 적힌 받는 볼륨을 진짜 디스크로 보고 기록 파일만 잊어 복사한 사본이 영영 남았다(VM
/// 예약이 있는 동안은 그 Task가 기록을 붙든다 — `fleet_commit::remove_records`와 같은 순서).
async fn remove_records(cluster: &Cluster, vm: Uuid, volumes: &[Uuid]) -> Result<(), ApiError> {
    for id in volumes {
        if let Some(v) = cluster.get::<VolumeSpec>(*id)?
            && v.status.incoming
        {
            match cluster.delete::<VolumeSpec>(*id, None).await {
                Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    if let Some(v) = cluster.get::<VmSpec>(vm)?
        && v.status.incoming.is_some()
    {
        match cluster.delete::<VmSpec>(vm, Some(v.revision)).await {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// 대상 노드 부르기(90-7): 이 노드가 대상 노드면 바로(`AppState.fleet_receiver`), 아니면 노드 사이 RPC
// ---------------------------------------------------------------------------------------------------------------

/// 대상 노드 `node`의 마이그레이션 받기를 부른다.
enum TargetCall {
    Incoming(MigrateIncomingRequest),
    Wait(IncomingMigration),
    Abort(IncomingMigration),
}

async fn call_target(state: &AppState, node: Uuid, call: TargetCall) -> Result<(), IncomingError> {
    if node == state.node
        && let Some(receiver) = &state.fleet_receiver
    {
        return match call {
            TargetCall::Incoming(req) => receiver.incoming(req).await.map(drop),
            TargetCall::Wait(req) => receiver.wait(req).await,
            TargetCall::Abort(req) => receiver.abort(req).await,
        };
    }
    let peers = state
        .peers
        .as_ref()
        .ok_or_else(|| IncomingError::Unavailable("this node cannot reach other nodes".into()))?;
    let addr = state
        .cluster
        .members()
        .addr(orbivisor_cluster::types::NodeId(node))
        .map(str::to_string)
        .ok_or_else(|| {
            IncomingError::Unavailable(format!("node {node} is not a cluster member"))
        })?;
    match call {
        TargetCall::Incoming(req) => peers.migrate_incoming(&addr, req).await.map(drop),
        TargetCall::Wait(req) => peers.migrate_incoming_wait(&addr, req).await,
        TargetCall::Abort(req) => peers.migrate_incoming_abort(&addr, req).await,
    }
}

/// 대상 노드의 거절·실패를 예약의 오류로(원본에는 409 `remote_rejected{code}`로 간다)
fn target_error(e: IncomingError) -> ApiError {
    match e {
        IncomingError::Incompatible(m) => ApiError::conflict("migration_incompatible", m),
        IncomingError::Rejected(m) if m.starts_with(crate::incoming::SHARED_VOLUME_MISSING) => {
            ApiError::conflict("shared_volume_missing", m)
        }
        IncomingError::Rejected(m) => ApiError::conflict("target_refused", m),
        IncomingError::Failed(m) => ApiError::conflict("target_failed", m),
        IncomingError::Unavailable(m) => {
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "target_unavailable", m)
        }
    }
}

/// 대상 노드가 받을 준비를 한다(설계 §8.3 — 90-7): 라이브 예약이면 대상 노드에 `MigrateIncoming`(통로 모드 — 받는
/// QEMU를 `-incoming defer`로 띄우고 유닉스 소켓에서 듣고, 복사 모드 볼륨을 만들어 NBD로 내보내고, 같은 저장소 모드
/// 이미지가 보이는지 본다)을 보낸다. 꺼진 채 예약(`cpu_resolved` 없음)은 여기서 할 것이 없다(90-8이 정한다).
async fn prepare_target(
    state: &AppState,
    vm: &Vm,
    req: &FleetIncomingRequest,
    target: Uuid,
    disks: &[IncomingDisk],
) -> Result<(), ApiError> {
    let Some(source) = req
        .source_cpu
        .as_ref()
        .filter(|_| req.cpu_resolved.is_some())
    else {
        return Ok(());
    };
    let copies = disks
        .iter()
        .filter(|d| d.mode == FleetDiskMode::Copy)
        .map(|d| {
            let size_bytes = req
                .disks
                .iter()
                .find(|x| x.volume == d.volume)
                .map_or(0, |x| x.size_bytes);
            orbivisor_peer::IncomingDisk {
                volume: d.volume,
                size_bytes,
                base_synced_at: None,
            }
        })
        .collect();
    let call = TargetCall::Incoming(MigrateIncomingRequest {
        vm: vm.id,
        task: req.from.task,
        qemu_version: source.qemu.clone(),
        disks: copies,
        transport: Transport::Tunnel,
        machine: None,
        usb: vec![],
    });
    call_target(state, target, call).await.map_err(target_error)
}

/// 다른 클러스터에서 옮겨 올 VM을 예약한다(설계 §8.3). 검사 차례: 기능·규약 판·권한 → id·이름(409 `vm_exists`·
/// `name_conflict`)·진행 중 상한(409 `fleet_busy`) → 맵 적용(409 `network_not_found`·`security_group_not_found`·
/// `mac_conflict`·`ip_conflict`·`ip_out_of_subnet`) → 노드(배치·CPU 409 `cpu_incompatible`·QEMU 409
/// `migration_incompatible`·가속기 409 `migration_unsupported`·펌웨어 409 `firmware_mismatch`) → 디스크(풀·같은
/// 저장소·공간) → 폴더 할당량(409 `quota_exceeded`). `dry_run`이면 200 미리 보기, 아니면 VM 기록(`phase: incoming`)·
/// 볼륨 기록(`incoming`)을 만들고 201 예약(통로 표·임대 120초).
#[utoipa::path(post, path = "/fleet/incoming", tag = "fleet", params(IncomingQuery),
    request_body = FleetIncomingRequest,
    responses((status = 200, description = "Preview (dry run)", body = FleetMigratePreview),
              (status = 201, body = FleetReservation),
              (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn reserve_incoming(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Query(query): Query<IncomingQuery>,
    Json(req): Json<FleetIncomingRequest>,
) -> Result<Response, ApiError> {
    // 점수 부하는 잠그기 전에 읽는다(`score::scorer`).
    let scoring = crate::score::scorer(&state, req.node.is_none()).await;
    let _lock = state.vm_lock.lock().await;
    let planned = plan(&state, &principal, &req, &scoring).await?;
    if query.dry_run {
        audit.quiet();
        return Ok(Json(planned.preview).into_response());
    }
    let cluster = &state.cluster;
    let now = unix_now();
    let ticket_id = Uuid::now_v7();
    let mut vm = planned.vm;
    vm.status = VmStatus {
        phase: VmPhase::Incoming,
        node: Some(planned.target),
        incoming: Some(FleetIncoming {
            from: req.from.clone(),
            lease_until: now + fm::LEASE_SECS,
            ticket_id,
            disks: planned.disks.clone(),
            state: FleetIncomingState::Preparing,
        }),
        // 받는 QEMU는 원본 QEMU의 모양으로 켠다(90-7 — 맵을 적용한 하드웨어 기록).
        hardware: req
            .hardware
            .as_ref()
            .map(|hw| fm::map_hardware(hw, &req.networks, &req.security_groups)),
        ..VmStatus::default()
    };
    let mut made = Vec::new();
    for v in &planned.volumes {
        if let Err(e) = cluster.create(v).await {
            remove_records(cluster, vm.id, &made).await.ok();
            return Err(write_error(e));
        }
        made.push(v.id);
    }
    if let Err(e) = cluster.create(&vm).await {
        remove_records(cluster, vm.id, &made).await.ok();
        return Err(write_error(e));
    }
    // 대상 노드 준비(90-7) → `ready`. 실패하면 만든 것을 스스로 지운다(설계 §8.9 3).
    let ready = async {
        prepare_target(&state, &vm, &req, planned.target, &planned.disks).await?;
        let current = cluster
            .get::<VmSpec>(vm.id)?
            .ok_or_else(|| ApiError::conflict("incoming_aborted", "the reservation is gone"))?;
        let mut status = current.status.clone();
        match &mut status.incoming {
            Some(i) if i.state == FleetIncomingState::Preparing => {
                i.state = FleetIncomingState::Ready
            }
            _ => {
                return Err(ApiError::conflict(
                    "incoming_aborted",
                    "the reservation is gone",
                ));
            }
        }
        cluster
            .update_status_checked::<VmSpec>(vm.id, current.revision, &status)
            .await?;
        Ok::<_, ApiError>(())
    };
    if let Err(e) = ready.await {
        // 대상 노드가 무엇을 했는지 모를 수 있다(시간 초과) — 받는 QEMU·만든 볼륨을 먼저 치우게 한다(닿지 않으면 그 노드의 정리가).
        if req.cpu_resolved.is_some() {
            let abort = TargetCall::Abort(IncomingMigration {
                vm: vm.id,
                task: req.from.task,
            });
            if let Err(e) = call_target(&state, planned.target, abort).await {
                tracing::warn!(vm = %vm.id, error = %e, "cannot abort the receiving side of a failed reservation");
            }
        }
        remove_records(cluster, vm.id, &made).await.ok();
        return Err(e);
    }
    audit.detail(format!(
        "vm.fleet_migrate.in vm {} from={}/{} task={} user={} node={} disks={}",
        vm.name,
        req.from.cluster,
        req.from.vm,
        req.from.task,
        req.from.user,
        planned.target,
        planned
            .disks
            .iter()
            .map(|d| format!("{}:{:?}", d.volume, d.mode).to_lowercase())
            .collect::<Vec<_>>()
            .join(",")
    ));
    audit.folders([vm.spec.folder]);
    let target_node = cluster.get::<NodeSpec>(planned.target)?;
    let key = ticket_key(&state)?;
    let ticket = sign_ticket(
        &key,
        vm.id,
        req.from.task,
        ticket_id,
        channels_for(req.cpu_resolved.is_some()),
        now + fm::TICKET_SECS,
    );
    let body = FleetReservation {
        ticket,
        endpoints: target_node
            .as_ref()
            .and_then(target_endpoint)
            .into_iter()
            .collect(),
        target_node: planned.target,
        disks: planned.disks,
        lease_secs: fm::LEASE_SECS,
        warnings: planned.preview.warnings,
    };
    Ok((StatusCode::CREATED, Json(body)).into_response())
}

/// 대상 노드의 API 주소(`NodeSpec.address`, `host:port`)를 통로 주소로 — 원본이 사이트 사이에서 그 노드가 보이면 한 단계
/// 줄인다(설계 §8.2). `host:port` 꼴이 아니면 없음.
fn target_endpoint(node: &orbivisor_types::node::Node) -> Option<String> {
    let address = node.spec.address.trim();
    (!address.contains("://") && crate::cluster::host_of(address).is_some())
        .then(|| format!("https://{address}"))
}

/// 예약 뒤 호출의 VM: 그 VM의 `vm.fleet_move`가 있어야 한다(없는 VM은 `None` — 상태 읽기는 `absent`로 답한다).
fn reserved_vm(state: &AppState, principal: &Principal, id: Uuid) -> Result<Option<Vm>, ApiError> {
    require_feature(&state.cluster, FLEET_MIGRATE)?;
    let Some(vm) = state.cluster.get::<VmSpec>(id)? else {
        return Ok(None);
    };
    state
        .authz
        .require(principal, Privilege::VmFleetMove, &vm)?;
    Ok(Some(vm))
}

fn status_of(id: Uuid, vm: Option<&Vm>) -> FleetIncomingStatus {
    let incoming = vm.and_then(|v| v.status.incoming.as_ref());
    FleetIncomingStatus {
        vm: id,
        phase: fm::incoming_phase(vm.map(|v| &v.status)),
        task: incoming.map(|i| i.from.task),
        lease_until: incoming.map(|i| i.lease_until),
    }
}

/// 예약의 지금 모습(설계 §8.9 — 원본이 commit 응답을 모를 때 되풀이해 묻는다): 준비 중·준비됨·되돌리는 중·확정됨·없음
#[utoipa::path(get, path = "/fleet/incoming/{vm}", tag = "fleet",
    params(("vm" = Uuid, Path, description = "VM id")),
    responses((status = 200, body = FleetIncomingStatus), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_incoming(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(id): Path<Uuid>,
) -> Result<Json<FleetIncomingStatus>, ApiError> {
    let vm = reserved_vm(&state, &principal, id)?;
    Ok(Json(status_of(id, vm.as_ref())))
}

/// revision 확인 쓰기 하나로 예약 전이를 한다(그새 바뀌면 다시 읽어 다시 판정 — 세 번까지)
async fn transition(
    state: &AppState,
    principal: &Principal,
    id: Uuid,
    decide: impl Fn(&Vm) -> Result<Option<VmStatus>, IncomingRefusal>,
) -> Result<Option<Vm>, ApiError> {
    for _ in 0..3 {
        let Some(vm) = reserved_vm(state, principal, id)? else {
            return Ok(None);
        };
        let Some(next) = decide(&vm).map_err(conflict)? else {
            return Ok(Some(vm));
        };
        match state
            .cluster
            .update_status_checked::<VmSpec>(id, vm.revision, &next)
            .await
        {
            Ok(revision) => {
                return Ok(Some(Vm {
                    revision,
                    status: next,
                    ..vm
                }));
            }
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the reservation kept changing; try again",
    ))
}

fn absent(id: Uuid) -> ApiError {
    ApiError::conflict(
        "incoming_aborted",
        format!("there is no reservation for VM {id} (it was aborted or never made)"),
    )
}

/// 임대를 늘린다(120초 — 원본이 30초마다). 되돌리는 중이면 409 `incoming_aborted`, 지났으면 409 `lease_expired`.
#[utoipa::path(post, path = "/fleet/incoming/{vm}/renew", tag = "fleet",
    params(("vm" = Uuid, Path, description = "VM id")), request_body = FleetIncomingTask,
    responses((status = 200, body = FleetIncomingStatus), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn renew_incoming(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(id): Path<Uuid>,
    Json(body): Json<FleetIncomingTask>,
) -> Result<Json<FleetIncomingStatus>, ApiError> {
    audit.quiet();
    let now = unix_now();
    let vm = transition(&state, &principal, id, |vm| {
        fm::renew_transition(&vm.status, body.task, now).map(Some)
    })
    .await?
    .ok_or_else(|| absent(id))?;
    Ok(Json(status_of(id, Some(&vm))))
}

/// 대상 노드의 받는 QEMU가 메모리를 다 받았는지 기다린다. 90-5는 기록만 본다 — 그 Task의 예약이 `ready`면 200
/// (90-7이 대상 노드에 `MigrateIncomingWait`를 묻는다).
#[utoipa::path(post, path = "/fleet/incoming/{vm}/wait", tag = "fleet",
    params(("vm" = Uuid, Path, description = "VM id")), request_body = FleetIncomingTask,
    responses((status = 200, body = FleetIncomingStatus), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn wait_incoming(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(id): Path<Uuid>,
    Json(body): Json<FleetIncomingTask>,
) -> Result<Json<FleetIncomingStatus>, ApiError> {
    let vm = reserved_vm(&state, &principal, id)?.ok_or_else(|| absent(id))?;
    match &vm.status.incoming {
        Some(i) if i.from.task == body.task && i.state == FleetIncomingState::Ready => {
            // 대상 노드의 받는 QEMU가 메모리를 다 받았는지(90-7). 꺼진 채 예약(하드웨어 기록 없음)은 받는 QEMU가 없다.
            if vm.status.hardware.is_some() {
                let node = vm.status.node.or(vm.spec.node).unwrap_or_default();
                let wait = TargetCall::Wait(IncomingMigration {
                    vm: id,
                    task: body.task,
                });
                call_target(&state, node, wait).await.map_err(|e| match e {
                    IncomingError::Unavailable(m) => {
                        ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "target_unavailable", m)
                    }
                    e => ApiError::conflict("incoming_failed", e.to_string()),
                })?;
            }
            Ok(Json(status_of(id, Some(&vm))))
        }
        Some(i) if i.from.task == body.task && i.state == FleetIncomingState::Preparing => Err(
            ApiError::conflict("incoming_not_ready", "the target node is not ready yet"),
        ),
        _ => Err(absent(id)),
    }
}

/// 확정(설계 §8.8): 그 Task의 예약이 `ready`·임대 안이면 revision 확인 쓰기 하나로 `phase: running`(`incoming` 지움,
/// UEFI면 `firmware_node = T`) — 이 쓰기가 성공한 순간 VM은 이 클러스터의 것이다. 그다음 볼륨 기록의 `incoming`을
/// 지운다(멱등 — 다시 불러도 고친다). 이미 확정됐으면 200(멱등). 되돌리는 중이거나 없으면 409 `incoming_aborted`,
/// 임대가 지났으면 409 `lease_expired`. 90-5는 기록만 바꾼다 — 대상 노드의 `cont`는 90-7.
#[utoipa::path(post, path = "/fleet/incoming/{vm}/commit", tag = "fleet",
    params(("vm" = Uuid, Path, description = "VM id")), request_body = FleetIncomingTask,
    responses((status = 200, body = FleetIncomingStatus), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn commit_incoming(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(id): Path<Uuid>,
    Json(body): Json<FleetIncomingTask>,
) -> Result<Json<FleetIncomingStatus>, ApiError> {
    let now = unix_now();
    let mut disks = Vec::new();
    let vm = transition(&state, &principal, id, |vm| {
        if vm.status.incoming.is_none() && vm.status.phase != VmPhase::Incoming {
            // 이미 확정됨(같은 id는 예약만이 만든다) — 멱등
            return Ok(None);
        }
        let node = vm.status.node.or(vm.spec.node).unwrap_or_default();
        fm::commit_transition(
            &vm.status,
            body.task,
            node,
            vm.spec.firmware == Firmware::Uefi,
            now,
        )
        .map(|mut next| {
            // 꺼진 채 옮겨 온 VM(계획 90-8)은 꺼진 채로 확정된다.
            if vm.spec.power == PowerState::Stopped {
                next.phase = VmPhase::Stopped;
            }
            Some(next)
        })
    })
    .await?
    .ok_or_else(|| absent(id))?;
    for d in &vm.spec.disks {
        if let Some(v) = state.cluster.get_by_name::<VolumeSpec>(&d.volume)?
            && v.status.incoming
        {
            let mut status = v.status.clone();
            status.incoming = false;
            status.phase = VolumePhase::Ready;
            state
                .cluster
                .update_status::<VolumeSpec>(v.id, &status)
                .await?;
            disks.push(v.id.to_string());
        }
    }
    audit.detail(format!(
        "vm.fleet_migrate.commit vm {} task={} volumes={}",
        vm.name,
        body.task,
        disks.join(",")
    ));
    audit.folders([vm.spec.folder]);
    Ok(Json(status_of(id, Some(&vm))))
}

/// 되돌린다(설계 §8.9): 그 Task의 예약을 `aborting`으로 쓴 뒤(확정과 다투는 첫 쓰기) VM·볼륨 기록을 지운다(IPAM은 VM
/// 기록과 함께 풀린다). 없으면 200(멱등 — `absent`), 이미 확정됐으면 409 `incoming_committed`.
#[utoipa::path(post, path = "/fleet/incoming/{vm}/abort", tag = "fleet",
    params(("vm" = Uuid, Path, description = "VM id")), request_body = FleetIncomingTask,
    responses((status = 200, body = FleetIncomingStatus), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn abort_incoming(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(id): Path<Uuid>,
    Json(body): Json<FleetIncomingTask>,
) -> Result<Json<FleetIncomingStatus>, ApiError> {
    let now = unix_now();
    let vm = transition(&state, &principal, id, |vm| {
        if vm.status.incoming.is_none() {
            return Err(IncomingRefusal {
                code: "incoming_committed",
                message: "the VM was already committed to this cluster".into(),
            });
        }
        fm::abort_transition(&vm.status, Some(body.task), now)
    })
    .await?;
    let Some(vm) = vm else {
        audit.quiet();
        return Ok(Json(status_of(id, None)));
    };
    // 대상 노드의 받는 QEMU를 끄고 복사 모드 볼륨을 지우게 한 뒤 기록을 지운다(닿지 않으면 그 노드의 정리가 — 기록이 없는
    // 받는 QEMU를 끄고 만든 사본을 지운다).
    let node = vm.status.node.or(vm.spec.node).unwrap_or_default();
    let abort = TargetCall::Abort(IncomingMigration {
        vm: id,
        task: body.task,
    });
    if let Err(e) = call_target(&state, node, abort).await {
        tracing::warn!(vm = %id, error = %e, "cannot abort the receiving side of a fleet reservation");
    }
    roll_back(&state.cluster, &vm).await?;
    audit.detail(format!(
        "vm.fleet_migrate.abort vm {} task={}",
        vm.name, body.task
    ));
    Ok(Json(status_of(id, None)))
}

/// `aborting`인 예약의 기록을 지운다. 90-7이 그 전에 대상 노드에 `MigrateIncomingAbort`(받는 QEMU 끔·복사 모드 볼륨
/// 지움)를 보낸다.
async fn roll_back(cluster: &Cluster, vm: &Vm) -> Result<(), ApiError> {
    let volumes: Vec<Uuid> = vm
        .status
        .incoming
        .iter()
        .flat_map(|i| i.disks.iter().map(|d| d.volume))
        .collect();
    remove_records(cluster, vm.id, &volumes).await
}

/// 리더 정리(janitor tick, 설계 §8.3 임대): 임대가 지난 예약을 `aborting`으로(revision 확인 — 확정과 하나만 이김) 쓰고,
/// `aborting`인 예약의 기록을 지운다. 기능 `fleet-migrate`가 모든 노드에 없으면 할 것이 없다(예약이 생기지 않음).
pub(crate) async fn upkeep(cluster: &Cluster) {
    let Ok((_, vms)) = cluster.list::<VmSpec>() else {
        return;
    };
    let now = unix_now();
    for vm in vms.into_iter().filter(|v| v.status.incoming.is_some()) {
        let next = match fm::abort_transition(&vm.status, None, now) {
            Ok(next) => next,
            Err(_) => continue,
        };
        let vm = match next {
            Some(status) => match cluster
                .update_status_checked::<VmSpec>(vm.id, vm.revision, &status)
                .await
            {
                Ok(revision) => Vm {
                    revision,
                    status,
                    ..vm
                },
                // 그새 확정·늘림 — 다음 tick에 다시 본다.
                Err(_) => continue,
            },
            None => vm,
        };
        if let Err(e) = roll_back(cluster, &vm).await {
            tracing::warn!(vm = %vm.id, error = %e.message, "cannot roll back an expired fleet reservation");
        } else {
            tracing::info!(vm = %vm.id, name = %vm.name, "rolled back an expired fleet reservation");
        }
    }
}

/// 받는 쪽 끝점(lib.rs가 한 줄로 붙인다)
pub(crate) fn routes(
    router: utoipa_axum::router::OpenApiRouter<Arc<AppState>>,
) -> utoipa_axum::router::OpenApiRouter<Arc<AppState>> {
    use utoipa_axum::routes;
    router
        .routes(routes!(reserve_incoming))
        .routes(routes!(get_incoming))
        .routes(routes!(renew_incoming))
        .routes(routes!(wait_incoming))
        .routes(routes!(commit_incoming))
        .routes(routes!(abort_incoming))
        .routes(routes!(crate::fleet_move::fleet_migrate_vm))
        .routes(routes!(crate::fleet_move::fleet_move_vm))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tickets_round_trip_and_reject_other_vms_channels_and_expiry() {
        let key = ticket_key_from(b"ca key");
        let (vm, task, id) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let t = sign_ticket(&key, vm, task, id, channels_for(true), 1000);
        assert_eq!(check_ticket(&key, &t, vm, task, "migration", 999), Some(id));
        assert_eq!(check_ticket(&key, &t, vm, task, "nbd", 999), Some(id));
        // 라이브 표로 파일 채널은 못 연다
        assert_eq!(check_ticket(&key, &t, vm, task, "file:tpm", 999), None);
        // 만료
        assert_eq!(check_ticket(&key, &t, vm, task, "nbd", 1000), None);
        // 다른 VM·Task·키
        assert_eq!(check_ticket(&key, &t, Uuid::now_v7(), task, "nbd", 1), None);
        assert_eq!(check_ticket(&key, &t, vm, Uuid::now_v7(), "nbd", 1), None);
        assert_eq!(
            check_ticket(&ticket_key_from(b"other"), &t, vm, task, "nbd", 1),
            None
        );
        // 채널 접두를 바꾸면 서명이 틀린다
        let forged = t.replace("migration,nbd", "migration,nbd,file:");
        assert_eq!(check_ticket(&key, &forged, vm, task, "file:tpm", 1), None);
        // 꺼진 채 옮기기 표
        let off = sign_ticket(&key, vm, task, id, channels_for(false), 1000);
        assert_eq!(
            check_ticket(&key, &off, vm, task, "file:uefi-vars", 1),
            Some(id)
        );
        assert_eq!(check_ticket(&key, &off, vm, task, "migration", 1), None);
        assert_eq!(check_ticket(&key, "garbage", vm, task, "nbd", 1), None);
    }

    #[test]
    fn prepare_errors_become_reservation_codes() {
        let e = incoming_error(ApiError::conflict("mac_in_use", "MAC"));
        assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "mac_conflict"));
        let e = incoming_error(ApiError::bad_request("network \"x\" not found"));
        assert_eq!(
            (e.status, e.code),
            (StatusCode::CONFLICT, "network_not_found")
        );
        let e = incoming_error(ApiError::bad_request("security group \"x\" not found"));
        assert_eq!(e.code, "security_group_not_found");
        let e = incoming_error(ApiError::conflict("ip_in_use", "ip"));
        assert_eq!(e.code, "ip_conflict");
        let e = incoming_error(ApiError::conflict("quota_exceeded", "q"));
        assert_eq!(e.code, "quota_exceeded");
    }

    #[test]
    fn target_formats() {
        let dir = PoolBackend::Dir { path: "/p".into() };
        assert_eq!(
            target_format(&dir, ImageFormat::Qcow2, false),
            ImageFormat::Qcow2
        );
        let zfs = PoolBackend::Zfs {
            dataset: "t".into(),
        };
        assert_eq!(
            target_format(&zfs, ImageFormat::Qcow2, true),
            ImageFormat::Raw
        );
        // 계획 91-2: 공유 LVM으로 복사하는 qcow2는 모든 노드가 공유 LVM qcow2를 알면 qcow2 그대로, 아니면 raw
        let shared = PoolBackend::LvmShared {
            vg: "v".into(),
            iscsi: None,
            nvme: None,
        };
        assert_eq!(
            target_format(&shared, ImageFormat::Qcow2, true),
            ImageFormat::Qcow2
        );
        assert_eq!(
            target_format(&shared, ImageFormat::Qcow2, false),
            ImageFormat::Raw
        );
        assert_eq!(
            target_format(&shared, ImageFormat::Raw, true),
            ImageFormat::Raw
        );
    }

    #[test]
    fn channels_by_kind() {
        assert_eq!(channels_for(true), "migration,nbd");
        assert_eq!(channels_for(false), "nbd,file:");
        let _ = orbivisor_types::fleet_move::FleetIncomingDisk {
            volume: Uuid::nil(),
            name: "d".into(),
            size_bytes: 1,
            format: ImageFormat::Raw,
            pool_identity: None,
            target_pool: "p".into(),
            lock_host_ids: None,
            volume_group_uuid: None,
        };
    }
}
