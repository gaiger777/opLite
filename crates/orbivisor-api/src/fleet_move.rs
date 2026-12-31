//! 보내는 쪽 클러스터 사이 옮기기(계획 90 설계 §8.1 1, 90-5): `POST /vms/{key}/fleet-migrate?dry_run=true` — 원본 쪽
//! 검사(실행 중·바쁨·템플릿·스냅샷·볼륨 스냅샷·복제·핫플러그) 뒤 대상 클러스터의 `POST /fleet/incoming?dry_run=true`를
//! 원격 토큰으로 불러 대상 쪽 막힘을 그대로 돌려준다(409 `remote_rejected{code, message}`). 대상이 `fleet-migrate`를
//! 모르면 409 `remote_upgrading`. `dry_run`이 아니면 VM을 잠그고 옮기기 Task(`vm-fleet-migrate`, 90-7)를 만든다.
//! `in_doubt` 풀기는 `POST /vms/{key}/fleet-migrate/resolve`(90-7).

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use orbivisor_types::authz::Privilege;
use orbivisor_types::backup::BackupSpec;
use orbivisor_types::cpu::{CpuSource, ResolvedCpu};
use orbivisor_types::fleet_move::{
    self as fm, FleetIncomingDisk, FleetIncomingRequest, FleetIncomingVm, FleetMigratePreview,
    FleetMigrateRequest, FleetMove, FleetMoveState, FleetOrigin, FleetSourceCpu,
};
use orbivisor_types::network::{NetworkSpec, USER_NETWORK};
use orbivisor_types::node::{FLEET_MIGRATE, LVM_SHARED_IDENTITY, NodeSpec};
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::security_group::SecurityGroupSpec;
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{
    PoolBackend, PoolIdentityInput, StoragePoolSpec, VolumeSnapshotSpec, VolumeSpec, pool_identity,
    pool_lock_host_ids, pool_state_on,
};
use orbivisor_types::task::TaskOp;
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::fleet_incoming::{IncomingQuery, rules_hash};
use crate::remote_client::{RemoteClient, RemoteError};
use crate::remotes::remote_unreachable;
use crate::resources::lookup;
use crate::state::AppState;

/// 원격 JSON 답의 최대 크기
const MAX_REMOTE_JSON: usize = 4 << 20;

/// 원격에 JSON 요청 하나를 보내고 (상태, 본문 JSON)을 돌려준다. 본문이 JSON이 아니면 `Null`.
pub(crate) async fn remote_json(
    client: &RemoteClient,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> Result<(StatusCode, Value), RemoteError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::ACCEPT,
        HeaderValue::from_static("application/json"),
    );
    let bytes = match body {
        Some(b) => {
            headers.insert(
                axum::http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            Bytes::from(serde_json::to_vec(b).expect("JSON"))
        }
        None => Bytes::new(),
    };
    let response = client
        .request(method, path, headers, Full::new(bytes))
        .await?;
    let status = response.status();
    let collected = Limited::new(response.into_body(), MAX_REMOTE_JSON)
        .collect()
        .await
        .map_err(|e| RemoteError::Unreachable(e.to_string()))?;
    let value = serde_json::from_slice(&collected.to_bytes()).unwrap_or(Value::Null);
    Ok((status, value))
}

/// 원격이 막은 답을 409 `remote_rejected{code, message}`로(403이면 code `forbidden` — 원격 토큰 주인의 권한이 모자람)
pub(crate) fn remote_rejected(remote: &str, status: StatusCode, body: &Value) -> ApiError {
    let code = match status {
        StatusCode::FORBIDDEN => "forbidden".to_string(),
        _ => body["code"].as_str().unwrap_or("error").to_string(),
    };
    let message = body["message"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| status.canonical_reason().unwrap_or("error").to_string());
    let mut e = ApiError::conflict(
        "remote_rejected",
        format!("remote cluster {remote:?} refused ({code}): {message}"),
    );
    e.details = Some(json!({ "remote": remote, "code": code, "message": message }));
    e
}

/// 켤 때 해석한 CPU(계획 63 전 기록이면 `host`·`max`를 플래그 없이 편 것으로 — `cpu::pending_change`와 같은 규칙)
fn resolved_cpu(vm: &Vm) -> Option<ResolvedCpu> {
    let hw = vm.status.hardware.as_ref()?;
    if let Some(r) = &hw.cpu_resolved {
        return Some(r.clone());
    }
    (hw.cpu.model.is_host_or_max() && hw.cpu.flags.is_empty()).then(|| ResolvedCpu {
        model: hw.cpu.model.to_string(),
        flags: BTreeMap::new(),
        enforce: false,
        source: CpuSource::Spec,
        dropped_mask: Vec::new(),
    })
}

/// 원본 쪽 VM 검사(설계 §8.1 1)
fn check_source_vm(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    if vm.spec.template {
        return Err(ApiError::conflict(
            "vm_is_template",
            format!("VM {:?} is a template", vm.name),
        ));
    }
    crate::snapshots::check_not_busy(state, vm)?;
    crate::ransomware::refuse_contained(&state.cluster, vm, "moving it to another cluster")?;
    crate::containers::refuse(vm, "live migration to another cluster")?;
    crate::usb::refuse(vm, "live migration to another cluster")?;
    crate::shares::refuse(vm, "live migration to another cluster")?;
    // 계획 94-5·106: GPU VM·기밀 VM은 라이브로 옮기지 않는다(꺼서 `fleet-move`로 옮긴다).
    match crate::scheduler::cold_only(vm) {
        Some("has GPUs") => {
            return Err(ApiError::conflict(
                "gpu_live_migration_unsupported",
                format!(
                    "VM {:?} has GPUs and cannot be migrated live; stop it and move it with fleet-move",
                    vm.name
                ),
            ));
        }
        Some(_) => return Err(crate::vms::confidential_live_migration(vm, "fleet-move")),
        None => {}
    }
    if vm.spec.power != PowerState::Running || vm.status.phase != VmPhase::Running {
        return Err(ApiError::conflict(
            "vm_not_running",
            format!(
                "VM {:?} is not running; move a stopped VM with fleet-move",
                vm.name
            ),
        ));
    }
    crate::snapshots::check_no_hotplug_task(state, vm)?;
    crate::snapshots::check_no_snapshot_task(state, vm)?;
    check_movable(state, vm)
}

/// 다른 클러스터로 가져가지 못하는 것(설계 §8.12 — 라이브·꺼진 채 함께): 스냅샷·볼륨 스냅샷 409 `migration_unsupported`,
/// 복제 409 `vm_replicated`
fn check_movable(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    let cluster = &state.cluster;
    if cluster
        .list::<SnapshotSpec>()?
        .1
        .iter()
        .any(|s| s.spec.vm == vm.id)
    {
        return Err(ApiError::conflict(
            "migration_unsupported",
            format!(
                "VM {:?} has snapshots; snapshots do not move to another cluster — delete snapshots first",
                vm.name
            ),
        ));
    }
    let (_, volumes) = cluster.list::<VolumeSpec>()?;
    let disk_ids: Vec<Uuid> = volumes
        .iter()
        .filter(|v| vm.spec.disks.iter().any(|d| d.volume == v.name))
        .map(|v| v.id)
        .collect();
    if cluster
        .list::<VolumeSnapshotSpec>()?
        .1
        .iter()
        .any(|s| disk_ids.contains(&s.spec.volume))
    {
        return Err(ApiError::conflict(
            "migration_unsupported",
            format!(
                "a disk of VM {:?} has volume snapshots; delete snapshots first",
                vm.name
            ),
        ));
    }
    if !vm.spec.replication.is_empty() {
        return Err(ApiError::conflict(
            "vm_replicated",
            format!(
                "VM {:?} is replicated to other nodes; turn replication off before moving it to another cluster",
                vm.name
            ),
        ));
    }
    Ok(())
}

/// 예약 요청을 만든다(원본 쪽 기록에서). `task`는 옮기기 Task(미리 보기는 nil).
pub(crate) fn incoming_request(
    state: &AppState,
    principal: &Principal,
    vm: &Vm,
    req: &FleetMigrateRequest,
    task: Uuid,
) -> Result<FleetIncomingRequest, ApiError> {
    let node = vm
        .spec
        .node
        .and_then(|id| state.cluster.get::<NodeSpec>(id).ok().flatten())
        .ok_or_else(|| ApiError::conflict("vm_not_running", "the VM has no node"))?;
    let mut body = base_incoming_request(state, &principal.name, vm, req, task, &node)?;
    let cpu_resolved = resolved_cpu(vm).ok_or_else(|| {
        ApiError::conflict(
            "cpu_incompatible",
            format!(
                "VM {:?} was started before CPU models were recorded; restart it before moving it live",
                vm.name
            ),
        )
    })?;
    let node_cpu = node.status.cpu.clone().ok_or_else(|| {
        ApiError::conflict(
            "cpu_incompatible",
            format!("node {:?} has not reported its CPU yet", node.name),
        )
    })?;
    body.cpu_resolved = Some(cpu_resolved);
    body.source_cpu = Some(FleetSourceCpu {
        qemu: node_cpu.qemu,
        accel: node_cpu.accel,
        catalog: node_cpu.catalog,
    });
    body.force_cpu = req.force_cpu;
    body.hardware = vm.status.hardware.clone();
    Ok(body)
}

/// 예약 요청의 CPU 밖 부분(라이브·꺼진 채 옮기기가 함께 — 꺼진 채는 CPU를 싣지 않는다, 계획 90-8). `node`는 원본 디스크를
/// 보는 노드(RBD 풀의 Ceph fsid), `user`는 요청한 사람이다.
pub(crate) fn base_incoming_request(
    state: &AppState,
    user: &str,
    vm: &Vm,
    req: &FleetMigrateRequest,
    task: Uuid,
    node: &orbivisor_types::node::Node,
) -> Result<FleetIncomingRequest, ApiError> {
    let cluster = &state.cluster;
    let info = crate::cluster::cluster_info(state)?;
    let ca_fingerprint =
        orbivisor_peer::pki::cluster_identity(&info.spec).map_err(ApiError::internal)?;
    let (_, volumes) = cluster.list::<VolumeSpec>()?;
    let (_, pools) = cluster.list::<StoragePoolSpec>()?;
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    let mut disks = Vec::new();
    for d in &vm.spec.disks {
        let v = volumes.iter().find(|v| v.name == d.volume).ok_or_else(|| {
            ApiError::conflict(
                "volume_not_found",
                format!("volume {:?} not found", d.volume),
            )
        })?;
        let pool = pools.iter().find(|p| p.name == v.spec.pool);
        let state = pool.and_then(|p| pool_state_on(p, node));
        let identity =
            pool.and_then(|p| pool_identity(&p.spec.backend, PoolIdentityInput::of(state)));
        // 계획 91-4: 공유 LVM이면 VG UUID(잠금 종류와 상관없이 — 대상이 같은 VG로 복사하기를 막는 근거)와 그 VG를 준비한
        // 이 클러스터 노드들의 host_id.
        let shared_vg = pool
            .filter(|p| matches!(p.spec.backend, PoolBackend::LvmShared { .. }))
            .and_then(|p| Some((p, state?.shared_vg.as_ref()?)));
        disks.push(FleetIncomingDisk {
            volume: v.id,
            name: v.name.clone(),
            size_bytes: v.spec.size_bytes,
            format: v.spec.format,
            pool_identity: identity,
            target_pool: fm::mapped(&req.pools, &v.spec.pool).to_string(),
            lock_host_ids: shared_vg.and_then(|(p, vg)| pool_lock_host_ids(p, &nodes, &vg.uuid)),
            volume_group_uuid: shared_vg.map(|(_, vg)| vg.uuid.clone()),
        });
    }
    let (_, networks) = cluster.list::<NetworkSpec>()?;
    let mut network_l2 = BTreeMap::new();
    for nic in &vm.spec.nics {
        let spec = (nic.network != USER_NETWORK)
            .then(|| networks.iter().find(|n| n.name == nic.network))
            .flatten()
            .map(|n| &n.spec);
        network_l2.insert(nic.network.clone(), fm::network_l2(spec));
    }
    let (_, groups) = cluster.list::<SecurityGroupSpec>()?;
    let security_group_rules = vm
        .spec
        .nics
        .iter()
        .flat_map(|n| &n.security_groups)
        .filter_map(|g| groups.iter().find(|x| &x.name == g))
        .map(|g| (g.name.clone(), rules_hash(&g.spec)))
        .collect();
    // 폴더의 신뢰된 노드 요구(계획 205)는 VM이 가지고 간다: 대상 클러스터는 이 클러스터의 폴더를 모른다.
    let mut spec = gpu_mapped(&vm.spec, &req.gpu_pools);
    let folders = cluster.list::<orbivisor_types::folder::FolderSpec>()?.1;
    orbivisor_types::host_trust::TrustFolders::new(&folders).keep(&vm.spec, &mut spec);
    Ok(FleetIncomingRequest {
        protocol: fm::INCOMING_PROTOCOL,
        from: FleetOrigin {
            cluster: info.shown_name().to_string(),
            cluster_id: info.id,
            ca_fingerprint,
            vm: vm.id,
            task,
            user: user.to_string(),
        },
        vm: FleetIncomingVm {
            id: vm.id,
            name: req.name.clone().unwrap_or_else(|| vm.name.clone()),
            spec,
            labels: vm.labels.clone(),
        },
        node: req.node.clone(),
        folder: req.folder,
        disks,
        networks: req.networks.clone(),
        security_groups: req.security_groups.clone(),
        network_l2,
        security_group_rules,
        cpu_resolved: None,
        source_cpu: None,
        force_cpu: false,
        hardware: None,
        new_ips: false,
    })
}

/// 원본 쪽 경고(설계 §8.12 — 백업은 원본 클러스터에 남음, 백업 작업·배치 규칙·HA 구성에서 빠짐)
fn source_warnings(state: &AppState, vm: &Vm) -> Result<Vec<String>, ApiError> {
    let mut out = Vec::new();
    let backups = state
        .cluster
        .list::<BackupSpec>()?
        .1
        .iter()
        .filter(|b| b.spec.vm == vm.id)
        .count();
    if backups > 0 {
        out.push(format!("{backups} backups stay in this cluster"));
    }
    if vm.spec.ha_active() {
        out.push(
            "HA protection of this cluster ends; set it up again in the target cluster".into(),
        );
    }
    Ok(out)
}

/// 실행 중인 VM을 다른 클러스터로 라이브로 옮긴다(설계 §8). 원본 쪽 검사(템플릿 409 `vm_is_template`, 바쁨 409 `vm_busy`,
/// 꺼짐 409 `vm_not_running`, 스냅샷·볼륨 스냅샷 409 `migration_unsupported`, 복제 409 `vm_replicated`)와 원격 기능(409
/// `remote_upgrading`) 뒤 `dry_run`이면 대상의 미리 보기를 불러 200 `FleetMigratePreview`(대상이 막으면 409 `remote_rejected`,
/// 닿지 않으면 502 `remote_unreachable`). 아니면 VM을 잠그고(`Migrating` + 옮기기 표시 `reserving`) 원본 노드에서 도는 202
/// Task `vm-fleet-migrate`(예약·통로·디스크·메모리·확정·원본 정리 — `tasks/fleet_migrate.rs`). 로컬에 `fleet-migrate`가
/// 없으면 409 `cluster_upgrading`. 권한은 VM의 `vm.fleet_move`, `force_cpu`는 admin.
#[utoipa::path(post, path = "/vms/{key}/fleet-migrate", tag = "vms",
    params(("key" = String, Path, description = "id or name"), IncomingQuery),
    request_body = FleetMigrateRequest,
    responses((status = 200, description = "Preview (dry run)", body = FleetMigratePreview),
              (status = 202, description = "The move started", body = orbivisor_types::task::Task),
              (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn fleet_migrate_vm(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(query): Query<IncomingQuery>,
    Json(req): Json<FleetMigrateRequest>,
) -> Result<Response, ApiError> {
    let cluster = &state.cluster;
    let vm = lookup::<VmSpec>(cluster, &key)?;
    crate::containers::refuse(&vm, "moving to another cluster")?;
    crate::usb::refuse(&vm, "moving to another cluster")?;
    crate::shares::refuse(&vm, "moving to another cluster")?;
    require_feature(cluster, FLEET_MIGRATE)?;
    if req.force_cpu {
        state
            .authz
            .require_root(&principal, Privilege::ClusterAdmin)?;
    }
    state.authorize(&principal, Action::Read, RemoteSpec::KIND)?;
    let remote = lookup::<RemoteSpec>(cluster, &req.remote)?;
    check_source_vm(&state, &vm)?;
    let body = incoming_request(&state, &principal, &vm, &req, Uuid::nil())?;
    require_identity_feature(&state, &body)?;
    let client = RemoteClient::new(&remote.spec.url, &remote.spec.ca_pem, &remote.spec.token)
        .map_err(remote_unreachable)?;
    check_remote_feature(&client, &remote.name, &body).await?;
    if !query.dry_run {
        let task = start_fleet_migrate(&state, &vm, &remote, &req).await?;
        let mut detail = format!(
            "vm.fleet_migrate.start vm {} to={} task={}",
            vm.name, remote.name, task.id
        );
        for (from, to) in req.networks.iter().chain(&req.security_groups) {
            detail.push_str(&format!(" map {from}={to}"));
        }
        if req.force_cpu {
            detail.push_str("; force cpu");
        }
        audit.detail(detail);
        audit.folders([vm.spec.folder]);
        return Ok((StatusCode::ACCEPTED, Json(task)).into_response());
    }
    audit.quiet();
    let value = serde_json::to_value(&body).map_err(ApiError::internal)?;
    let (status, answer) = remote_json(
        &client,
        Method::POST,
        "/fleet/incoming?dry_run=true",
        Some(&value),
    )
    .await
    .map_err(remote_unreachable)?;
    if !status.is_success() {
        return Err(remote_rejected(&remote.name, status, &answer));
    }
    let mut preview: FleetMigratePreview = serde_json::from_value(answer).map_err(|e| {
        remote_unreachable(format!(
            "the remote cluster answered an invalid preview: {e}"
        ))
    })?;
    let mut warnings = source_warnings(&state, &vm)?;
    warnings.append(&mut preview.warnings);
    preview.warnings = warnings;
    Ok(Json(preview).into_response())
}

/// VM을 잠그고(설계 §8.1 2 — `Migrating` + 옮기기 표시 `reserving`, revision 확인) 원본 노드의 Task를 만든다. 잠근 뒤 다시
/// 검사한다(검사와 쓰기 사이에 시작한 동작). Task를 만들지 못하면 표시를 푼다.
async fn start_fleet_migrate(
    state: &AppState,
    vm: &Vm,
    remote: &orbivisor_types::remote::Remote,
    req: &FleetMigrateRequest,
) -> Result<orbivisor_types::task::Task, ApiError> {
    let cluster = &state.cluster;
    let id = Uuid::now_v7();
    let mut current = vm.clone();
    let node = loop {
        check_source_vm(state, &current)?;
        let node = current
            .spec
            .node
            .ok_or_else(|| ApiError::conflict("vm_not_running", "the VM has no node"))?;
        let mut status = current.status.clone();
        status.phase = VmPhase::Migrating;
        status.fleet_move = Some(fm::FleetMove {
            remote: remote.name.clone(),
            cluster: remote
                .status
                .cluster_name
                .clone()
                .unwrap_or_else(|| remote.name.clone()),
            task: id,
            state: fm::FleetMoveState::Reserving,
            target_node: None,
            started_at: crate::backups::now(),
        });
        match cluster
            .update_status_checked::<VmSpec>(current.id, current.revision, &status)
            .await
        {
            Ok(_) => break node,
            Err(orbivisor_cluster::ClusterError::Rejected(
                orbivisor_cluster::types::Rejection::RevisionMismatch { .. },
            )) => {
                current = cluster
                    .get::<VmSpec>(vm.id)?
                    .ok_or_else(|| ApiError::not_found("VM was deleted"))?;
            }
            Err(e) => return Err(e.into()),
        }
    };
    let op = orbivisor_types::task::TaskOp::VmFleetMigrate {
        remote: remote.id,
        request: req.clone(),
    };
    match crate::tasks::create_task_with_id(cluster, id, op, vm.id, node).await {
        Ok(task) => Ok(task),
        Err(e) => {
            if let Err(e) = crate::fleet_commit::release(cluster, vm.id, id).await {
                tracing::warn!(vm = %vm.id, error = %e, "cannot release the fleet move mark");
            }
            Err(e)
        }
    }
}

/// `in_doubt`인(또는 Task가 끝났는데 확정을 보냈을 수 있는 단계에 남은) 옮기기를 푼다(설계 §8.9 — 라이브 `vm-fleet-migrate`·
/// 꺼진 채 `vm-fleet-move` 함께, 표시만 본다): 대상에 다시 물어 확정됐으면
/// 원본 기록을 지우고(`committed` — 원본 노드가 멈춘 원본 QEMU를 끄고 복사한 원본 디스크를 지운다), 확정되지 않았으면(예약이
/// 아직 이 Task의 것이면 먼저 되돌림을 보낸다) 표시를 지운다(`rolled-back` — 원본 노드의 reconciler가 원본을 이어서
/// 실행한다). 대상에 닿지 않으면 409 `fleet_commit_unknown`. `force: "keep-source"`(admin)는 묻지 않고 원본을 다시 돌린다 —
/// 대상이 확정했다면 두 벌이 돈다. 옮기기가 아직 돌면 409 `vm_busy`, 옮기는 중이 아니면 409 `fleet_not_in_doubt`.
#[utoipa::path(post, path = "/vms/{key}/fleet-migrate/resolve", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    request_body = fm::FleetResolveRequest,
    responses((status = 200, body = fm::FleetResolveResult),
              (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn resolve_fleet_migrate(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<fm::FleetResolveRequest>,
) -> Result<Json<fm::FleetResolveResult>, ApiError> {
    let cluster = &state.cluster;
    let vm = lookup::<VmSpec>(cluster, &key)?;
    let Some(mark) = vm.status.fleet_move.clone() else {
        return Err(ApiError::conflict(
            "fleet_not_in_doubt",
            format!("VM {:?} is not being moved to another cluster", vm.name),
        ));
    };
    let running = cluster
        .get::<orbivisor_types::task::TaskSpec>(mark.task)?
        .is_some_and(|t| !t.status.state.is_finished());
    if running {
        return Err(ApiError::conflict(
            "vm_busy",
            format!(
                "the move of VM {:?} is still running (task {})",
                vm.name, mark.task
            ),
        ));
    }
    let outcome = match req.force.as_deref() {
        Some(fm::FORCE_KEEP_SOURCE) => {
            state
                .authz
                .require_root(&principal, Privilege::ClusterAdmin)?;
            crate::fleet_commit::release(cluster, vm.id, mark.task)
                .await
                .map_err(ApiError::internal)?;
            "kept-source"
        }
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "force must be {:?}, not {other:?}",
                fm::FORCE_KEEP_SOURCE
            )));
        }
        None => {
            let remote = lookup::<RemoteSpec>(cluster, &mark.remote)?;
            let client =
                RemoteClient::new(&remote.spec.url, &remote.spec.ca_pem, &remote.spec.token)
                    .map_err(remote_unreachable)?;
            let unknown = |why: String| {
                ApiError::conflict(
                    "fleet_commit_unknown",
                    format!(
                        "cannot tell whether remote cluster {:?} committed VM {:?}: {why}; try again, or force keep-source",
                        remote.name, vm.name
                    ),
                )
            };
            let status = crate::fleet_commit::status(&client, vm.id)
                .await
                .map_err(unknown)?;
            match fm::commit_verdict(Some(&status), mark.task) {
                fm::CommitVerdict::Committed => {
                    crate::fleet_commit::set_state(
                        cluster,
                        vm.id,
                        mark.task,
                        fm::FleetMoveState::Finalizing,
                        None,
                    )
                    .await
                    .map_err(ApiError::internal)?;
                    crate::fleet_commit::remove_records(cluster, &vm)
                        .await
                        .map_err(ApiError::internal)?;
                    "committed"
                }
                fm::CommitVerdict::NotCommitted => {
                    if matches!(
                        status.phase,
                        fm::FleetIncomingPhase::Ready | fm::FleetIncomingPhase::Preparing
                    ) {
                        crate::fleet_commit::call(&client, vm.id, mark.task, "abort")
                            .await
                            .map_err(unknown)?;
                    }
                    crate::fleet_commit::release(cluster, vm.id, mark.task)
                        .await
                        .map_err(ApiError::internal)?;
                    "rolled-back"
                }
                fm::CommitVerdict::Unknown => {
                    return Err(unknown(
                        "the remote cluster holds another reservation for this VM".into(),
                    ));
                }
            }
        }
    };
    audit.detail(format!(
        "vm.fleet_migrate.resolve vm {} task={} outcome={outcome}",
        vm.name, mark.task
    ));
    audit.folders([vm.spec.folder]);
    Ok(Json(fm::FleetResolveResult {
        vm: vm.id,
        outcome: outcome.into(),
    }))
}

/// 대상에 보낼 스펙(계획 94-5): GPU 청구의 풀 이름을 `gpu_pools`로 바꾸고(없는 이름은 같은 이름) 수동 고정 장치(`device`)는
/// 뺀다(다른 클러스터의 장치다).
fn gpu_mapped(spec: &VmSpec, gpu_pools: &BTreeMap<String, String>) -> VmSpec {
    let mut spec = spec.clone();
    for g in &mut spec.gpus {
        g.pool = fm::mapped(gpu_pools, &g.pool).to_string();
        g.device = None;
    }
    spec
}

/// 원격 기능(설계 §10.1 — 원격의 모든 노드가 `fleet-migrate`를 알아야): 모르면 409 `remote_upgrading{remote, feature}`,
/// 원격이 막으면 409 `remote_rejected`, 닿지 않으면 502 `remote_unreachable`
async fn check_remote_feature(
    client: &RemoteClient,
    remote: &str,
    body: &FleetIncomingRequest,
) -> Result<(), ApiError> {
    let (status, features) = remote_json(client, Method::GET, "/cluster/features", None)
        .await
        .map_err(remote_unreachable)?;
    if !status.is_success() {
        return Err(remote_rejected(remote, status, &features));
    }
    let knows = |feature: &str| {
        features["features"]
            .as_array()
            .is_some_and(|f| f.iter().any(|x| x.as_str() == Some(feature)))
    };
    let upgrading = |feature: &str, what: &str| {
        let mut e = ApiError::conflict(
            "remote_upgrading",
            format!("remote cluster {remote:?} does not support {what} yet; upgrade it first"),
        );
        e.details = Some(json!({ "remote": remote, "feature": feature }));
        e
    };
    if !knows(FLEET_MIGRATE) {
        return Err(upgrading(FLEET_MIGRATE, "moving VMs between clusters"));
    }
    // 계획 91-4 §9.3 3: 공유 LVM 디스크의 새 칸은 옛 대상이 풀지 못하고(`deny_unknown_fields`), 같은 VG면 복사가 부딪친다.
    if body.disks.iter().any(|d| d.volume_group_uuid.is_some()) && !knows(LVM_SHARED_IDENTITY) {
        return Err(upgrading(
            LVM_SHARED_IDENTITY,
            "moving disks of shared LVM pools between clusters",
        ));
    }
    // 계획 94-5: GPU 청구는 `gpu`를 모르는 대상이 풀지 못한다.
    if !body.vm.spec.gpus.is_empty() && !knows(orbivisor_types::node::GPU) {
        return Err(upgrading(orbivisor_types::node::GPU, "VMs with GPUs"));
    }
    // 계획 106: 기밀 VM 칸은 `confidential-vm`을 모르는 대상이 풀지 못한다.
    if body.vm.spec.confidential.is_some() && !knows(orbivisor_types::node::CONFIDENTIAL_VM) {
        return Err(upgrading(
            orbivisor_types::node::CONFIDENTIAL_VM,
            "confidential VMs",
        ));
    }
    Ok(())
}

/// 공유 LVM 디스크를 싣는 예약 요청은 이 클러스터의 모든 노드가 `lvm-shared-identity`를 알 때만(계획 91-4 §9.3 3 — 원본
/// 노드가 활성화를 넘긴다). 아니면 409 `cluster_upgrading`.
fn require_identity_feature(state: &AppState, body: &FleetIncomingRequest) -> Result<(), ApiError> {
    if body.disks.iter().any(|d| d.volume_group_uuid.is_some()) {
        require_feature(&state.cluster, LVM_SHARED_IDENTITY)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// 꺼진 채 옮기기(계획 90-8 — 설계 §9)
// ---------------------------------------------------------------------------------------------------------------

#[derive(Debug, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FleetMoveQuery {
    /// 검사만 하고 미리 보기를 돌려준다(아무것도 쓰지 않는다)
    #[serde(default)]
    pub dry_run: bool,
    /// 켜진 VM이면 먼저 ACPI로 끈다(없으면 켜진 VM은 409 `vm_running`)
    #[serde(default)]
    pub shutdown: bool,
}

/// 꺼진 채 옮길 VM의 원본 쪽 검사(설계 §9): 템플릿 409 `vm_is_template`, 바쁨 409 `vm_busy`, 켜져 있으면(`shutdown`이 아니면)
/// 409 `vm_running`, 스냅샷 Task·핫플러그, 스냅샷·볼륨 스냅샷 409 `migration_unsupported`, 복제 409 `vm_replicated`.
fn check_cold_source(state: &AppState, vm: &Vm, shutdown: bool) -> Result<(), ApiError> {
    if vm.spec.template {
        return Err(ApiError::conflict(
            "vm_is_template",
            format!("VM {:?} is a template", vm.name),
        ));
    }
    crate::snapshots::check_not_busy(state, vm)?;
    crate::ransomware::refuse_contained(&state.cluster, vm, "moving it to another cluster")?;
    if !crate::vms::is_stopped(vm) && !shutdown {
        return Err(ApiError::conflict(
            "vm_running",
            format!(
                "VM {:?} is running; stop it first, pass shutdown=true, or move it live with fleet-migrate",
                vm.name
            ),
        ));
    }
    crate::snapshots::check_no_hotplug_task(state, vm)?;
    crate::snapshots::check_no_snapshot_task(state, vm)?;
    check_movable(state, vm)
}

/// 꺼진 채 옮기기 Task가 돌 노드: 로컬 풀 디스크가 있는 노드(모두 같아야), 없으면 VM의 노드, 없으면 이 노드. 온라인이어야
/// 한다(409 `node_offline`).
fn cold_source_node(state: &AppState, vm: &Vm) -> Result<orbivisor_types::node::Node, ApiError> {
    let cluster = &state.cluster;
    let (_, volumes) = cluster.list::<VolumeSpec>()?;
    let (_, pools) = cluster.list::<StoragePoolSpec>()?;
    let mut local = None;
    for d in &vm.spec.disks {
        let Some(v) = volumes.iter().find(|v| v.name == d.volume) else {
            continue;
        };
        let shared = pools
            .iter()
            .find(|p| p.name == v.spec.pool)
            .is_some_and(orbivisor_types::storage::is_shared);
        if let (false, Some(n)) = (shared, v.status.node) {
            if local.is_some_and(|l| l != n) {
                return Err(ApiError::conflict(
                    "migration_unsupported",
                    format!(
                        "the disks of VM {:?} are on different nodes; move them to one node first",
                        vm.name
                    ),
                ));
            }
            local = Some(n);
        }
    }
    let id = local
        .or(vm.spec.node)
        .or(vm.status.node)
        .unwrap_or(state.node);
    let node = cluster
        .get::<NodeSpec>(id)?
        .ok_or_else(|| ApiError::conflict("node_offline", format!("node {id} is gone")))?;
    if !node.status.online {
        return Err(ApiError::conflict(
            "node_offline",
            format!("node {:?} holding VM {:?} is offline", node.name, vm.name),
        ));
    }
    Ok(node)
}

/// 보내는 쪽 옮기기 표시(`VmStatus.fleet_move`)를 바꾼다: 지금 표시가 `task`의 것(또는 `task`가 nil이면 없음)일 때만,
/// revision 확인 쓰기로(reconciler의 상태 쓰기와 다투면 다시). 표시가 다른 것이면 오류. 꺼진 채 옮기기가 표시를 처음 쓸
/// 때만 쓴다(그 뒤의 단계·풀기는 `fleet_commit`).
async fn write_fleet_move(
    cluster: &orbivisor_cluster::Cluster,
    id: Uuid,
    task: Uuid,
    change: impl Fn(&mut Option<FleetMove>),
) -> Result<(), String> {
    for _ in 0..20 {
        let vm = cluster
            .get::<VmSpec>(id)
            .map_err(|e| e.to_string())?
            .ok_or("VM was deleted")?;
        let ours = match &vm.status.fleet_move {
            None => task.is_nil(),
            Some(m) => m.task == task,
        };
        if !ours {
            return Err(format!("VM {:?} is being moved by another task", vm.name));
        }
        let mut status = vm.status.clone();
        change(&mut status.fleet_move);
        if status == vm.status {
            return Ok(());
        }
        match cluster
            .update_status_checked::<VmSpec>(id, vm.revision, &status)
            .await
        {
            Ok(_) => return Ok(()),
            Err(orbivisor_cluster::ClusterError::Rejected(
                orbivisor_cluster::types::Rejection::RevisionMismatch { .. },
            )) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("the VM record kept changing".into())
}

/// 꺼진 VM을 다른 클러스터로 옮긴다(설계 §9): 원본 쪽 검사(템플릿·바쁨·켜짐 409 `vm_running` — `shutdown=true`면 먼저
/// ACPI로 끈다·스냅샷·볼륨 스냅샷 409 `migration_unsupported`·복제 409 `vm_replicated`), 원격 기능(409 `remote_upgrading`),
/// 대상의 미리 보기(막으면 409 `remote_rejected`, 닿지 않으면 502 `remote_unreachable`). `dry_run`이면 200
/// `FleetMigratePreview`, 아니면 VM에 옮기기 표시를 쓰고 202 Task `vm-fleet-move`(디스크가 있는 노드에서 돈다 — 예약·디스크
/// 복사·UEFI 변수·TPM·확정·원본 정리, `start`면 대상에서 켬). QEMU 판·CPU가 달라도 옮긴다(CPU는 대상이 켤 때 새로
/// 해석). 로컬에 `fleet-migrate`가 없으면 409 `cluster_upgrading`. 권한은 VM의 `vm.fleet_move`.
#[utoipa::path(post, path = "/vms/{key}/fleet-move", tag = "vms",
    params(("key" = String, Path, description = "id or name"), FleetMoveQuery),
    request_body = FleetMigrateRequest,
    responses((status = 200, description = "Preview (dry run)", body = FleetMigratePreview),
              (status = 202, body = orbivisor_types::task::Task),
              (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn fleet_move_vm(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(query): Query<FleetMoveQuery>,
    Json(req): Json<FleetMigrateRequest>,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;
    let cluster = &state.cluster;
    let vm = lookup::<VmSpec>(cluster, &key)?;
    crate::containers::refuse(&vm, "moving to another cluster")?;
    crate::usb::refuse(&vm, "moving to another cluster")?;
    crate::shares::refuse(&vm, "moving to another cluster")?;
    require_feature(cluster, FLEET_MIGRATE)?;
    if req.force_cpu {
        return Err(ApiError::bad_request(
            "force_cpu applies only to live migration; a stopped VM resolves its CPU when it starts",
        ));
    }
    state.authorize(&principal, Action::Read, RemoteSpec::KIND)?;
    let remote = lookup::<RemoteSpec>(cluster, &req.remote)?;
    check_cold_source(&state, &vm, query.shutdown)?;
    let node = cold_source_node(&state, &vm)?;
    let client = RemoteClient::new(&remote.spec.url, &remote.spec.ca_pem, &remote.spec.token)
        .map_err(remote_unreachable)?;
    let mut body = base_incoming_request(&state, &principal.name, &vm, &req, Uuid::nil(), &node)?;
    body.new_ips = req.new_ips;
    require_identity_feature(&state, &body)?;
    check_remote_feature(&client, &remote.name, &body).await?;
    let value = serde_json::to_value(&body).map_err(ApiError::internal)?;
    let (status, answer) = remote_json(
        &client,
        Method::POST,
        "/fleet/incoming?dry_run=true",
        Some(&value),
    )
    .await
    .map_err(remote_unreachable)?;
    if !status.is_success() {
        return Err(remote_rejected(&remote.name, status, &answer));
    }
    let mut preview: FleetMigratePreview = serde_json::from_value(answer).map_err(|e| {
        remote_unreachable(format!(
            "the remote cluster answered an invalid preview: {e}"
        ))
    })?;
    let mut warnings = source_warnings(&state, &vm)?;
    warnings.append(&mut preview.warnings);
    preview.warnings = warnings;
    if query.dry_run {
        audit.quiet();
        return Ok(Json(preview).into_response());
    }
    // 잠금: 검사와 표시 쓰기 사이에 다른 동작이 끼지 않게(`start_migration`과 같은 잠금)
    let _lock = state.vm_lock.lock().await;
    let vm = lookup::<VmSpec>(cluster, &vm.id.to_string())?;
    check_cold_source(&state, &vm, query.shutdown)?;
    if !crate::vms::is_stopped(&vm) {
        crate::vms::modify_spec(&state, vm.id, |spec| {
            spec.power = PowerState::Stopped;
            Ok(())
        })
        .await?;
    }
    let task_id = Uuid::now_v7();
    let mark = FleetMove {
        remote: remote.name.clone(),
        cluster: remote
            .status
            .cluster_name
            .clone()
            .unwrap_or_else(|| remote.name.clone()),
        task: task_id,
        state: FleetMoveState::Reserving,
        target_node: preview.target_node,
        started_at: crate::auth::unix_now(),
    };
    write_fleet_move(cluster, vm.id, Uuid::nil(), |m| *m = Some(mark.clone()))
        .await
        .map_err(|e| ApiError::conflict("vm_busy", e))?;
    let op = TaskOp::VmFleetMove {
        remote: remote.id,
        request: req.clone(),
    };
    let task = match crate::tasks::create_task_with_id(cluster, task_id, op, vm.id, node.id).await {
        Ok(t) => t,
        Err(e) => {
            if let Err(e) = crate::fleet_commit::release(cluster, vm.id, task_id).await {
                tracing::warn!(vm = %vm.id, error = %e, "cannot release the fleet move mark");
            }
            return Err(e);
        }
    };
    audit.detail(format!(
        "vm.fleet_move.start vm {} to={}/{} node={} new_ips={} start={} shutdown={}",
        vm.name,
        remote.name,
        preview.target_node_name.as_deref().unwrap_or("-"),
        node.name,
        req.new_ips,
        req.start,
        query.shutdown
    ));
    audit.folders([vm.spec.folder]);
    Ok((StatusCode::ACCEPTED, Json(task)).into_response())
}

#[cfg(test)]
mod tests {
    use orbivisor_types::gpu::GpuRequest;

    use super::*;

    /// 계획 94-5: 대상에 보낼 GPU 청구는 풀 맵대로(없는 이름은 같은 이름) 바뀌고 수동 고정 장치는 빠진다.
    #[test]
    fn gpu_claims_follow_the_pool_map_without_devices() {
        let spec: VmSpec = serde_json::from_value(json!({
            "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt",
            "gpus": [ { "pool": "a100", "device": "0000:40:00.0" }, { "pool": "l4" } ]
        }))
        .unwrap();
        let map = BTreeMap::from([("a100".to_string(), "h100".to_string())]);
        assert_eq!(
            gpu_mapped(&spec, &map).gpus,
            vec![GpuRequest::new("h100"), GpuRequest::new("l4")]
        );
    }
}
