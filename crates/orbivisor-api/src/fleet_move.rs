//! 보내는 쪽 클러스터 사이 옮기기(계획 90 설계 §8.1 1, 90-5): `POST /vms/{key}/fleet-migrate?dry_run=true` — 원본 쪽
//! 검사(실행 중·바쁨·템플릿·스냅샷·볼륨 스냅샷·복제·핫플러그) 뒤 대상 클러스터의 `POST /fleet/incoming?dry_run=true`를
//! 원격 토큰으로 불러 대상 쪽 막힘을 그대로 돌려준다(409 `remote_rejected{code, message}`). 대상이 `fleet-migrate`를
//! 모르면 409 `remote_upgrading`. 실제 옮기기 Task(`vm-fleet-migrate`)는 90-7이 붙인다.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use orbivisor_types::authz::Privilege;
use orbivisor_types::backup::BackupSpec;
use orbivisor_types::cpu::{CpuSource, ResolvedCpu};
use orbivisor_types::fleet_move::{
    self as fm, FleetIncomingDisk, FleetIncomingRequest, FleetIncomingVm, FleetMigratePreview,
    FleetMigrateRequest, FleetOrigin, FleetSourceCpu,
};
use orbivisor_types::network::{NetworkSpec, USER_NETWORK};
use orbivisor_types::node::{FLEET_MIGRATE, NodeSpec};
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::security_group::SecurityGroupSpec;
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{
    StoragePoolSpec, VolumeSnapshotSpec, VolumeSpec, pool_identity, pool_state_on,
};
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
async fn remote_json(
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
fn remote_rejected(remote: &str, status: StatusCode, body: &Value) -> ApiError {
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
fn incoming_request(
    state: &AppState,
    principal: &Principal,
    vm: &Vm,
    req: &FleetMigrateRequest,
    task: Uuid,
) -> Result<FleetIncomingRequest, ApiError> {
    let cluster = &state.cluster;
    let info = crate::cluster::cluster_info(state)?;
    let ca_fingerprint =
        orbivisor_peer::pki::fingerprint(&info.spec.ca_cert_pem).map_err(ApiError::internal)?;
    let node = vm
        .spec
        .node
        .and_then(|id| cluster.get::<NodeSpec>(id).ok().flatten())
        .ok_or_else(|| ApiError::conflict("vm_not_running", "the VM has no node"))?;
    let (_, volumes) = cluster.list::<VolumeSpec>()?;
    let (_, pools) = cluster.list::<StoragePoolSpec>()?;
    let mut disks = Vec::new();
    for d in &vm.spec.disks {
        let v = volumes.iter().find(|v| v.name == d.volume).ok_or_else(|| {
            ApiError::conflict(
                "volume_not_found",
                format!("volume {:?} not found", d.volume),
            )
        })?;
        let pool = pools.iter().find(|p| p.name == v.spec.pool);
        let identity = pool.and_then(|p| {
            let fsid = pool_state_on(p, &node).and_then(|s| s.ceph_fsid.as_deref());
            pool_identity(&p.spec.backend, fsid)
        });
        disks.push(FleetIncomingDisk {
            volume: v.id,
            name: v.name.clone(),
            size_bytes: v.spec.size_bytes,
            format: v.spec.format,
            pool_identity: identity,
            target_pool: fm::mapped(&req.pools, &v.spec.pool).to_string(),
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
    Ok(FleetIncomingRequest {
        protocol: fm::INCOMING_PROTOCOL,
        from: FleetOrigin {
            cluster: info.name.clone(),
            cluster_id: info.id,
            ca_fingerprint,
            vm: vm.id,
            task,
            user: principal.name.clone(),
        },
        vm: FleetIncomingVm {
            id: vm.id,
            name: req.name.clone().unwrap_or_else(|| vm.name.clone()),
            spec: vm.spec.clone(),
            labels: vm.labels.clone(),
        },
        node: req.node.clone(),
        folder: req.folder,
        disks,
        networks: req.networks.clone(),
        security_groups: req.security_groups.clone(),
        network_l2,
        security_group_rules,
        cpu_resolved: Some(cpu_resolved),
        source_cpu: Some(FleetSourceCpu {
            qemu: node_cpu.qemu,
            accel: node_cpu.accel,
            catalog: node_cpu.catalog,
        }),
        force_cpu: req.force_cpu,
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

/// 실행 중인 VM을 다른 클러스터로 라이브로 옮긴다(설계 §8). 이 단계는 `dry_run=true`만 받는다 — 원본 쪽 검사(템플릿 409
/// `vm_is_template`, 바쁨 409 `vm_busy`, 꺼짐 409 `vm_not_running`, 스냅샷·볼륨 스냅샷 409 `migration_unsupported`,
/// 복제 409 `vm_replicated`)와 원격 기능(409 `remote_upgrading`) 뒤 대상의 미리 보기를 불러 200
/// `FleetMigratePreview`(대상이 막으면 409 `remote_rejected`, 닿지 않으면 502 `remote_unreachable`). 로컬에
/// `fleet-migrate`가 없으면 409 `cluster_upgrading`. 권한은 VM의 `vm.fleet_move`, `force_cpu`는 admin.
#[utoipa::path(post, path = "/vms/{key}/fleet-migrate", tag = "vms",
    params(("key" = String, Path, description = "id or name"), IncomingQuery),
    request_body = FleetMigrateRequest,
    responses((status = 200, description = "Preview (dry run)", body = FleetMigratePreview),
              (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn fleet_migrate_vm(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(query): Query<IncomingQuery>,
    Json(req): Json<FleetMigrateRequest>,
) -> Result<Json<FleetMigratePreview>, ApiError> {
    let cluster = &state.cluster;
    let vm = lookup::<VmSpec>(cluster, &key)?;
    require_feature(cluster, FLEET_MIGRATE)?;
    if req.force_cpu {
        state
            .authz
            .require_root(&principal, Privilege::ClusterAdmin)?;
    }
    if !query.dry_run {
        return Err(ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "not_implemented",
            "live migration to another cluster is not available yet; use dry_run=true to preview it",
        ));
    }
    audit.quiet();
    state.authorize(&principal, Action::Read, RemoteSpec::KIND)?;
    let remote = lookup::<RemoteSpec>(cluster, &req.remote)?;
    check_source_vm(&state, &vm)?;
    let body = incoming_request(&state, &principal, &vm, &req, Uuid::nil())?;
    let client = RemoteClient::new(&remote.spec.url, &remote.spec.ca_pem, &remote.spec.token)
        .map_err(remote_unreachable)?;
    // 원격 기능(설계 §10.1 — 원격의 모든 노드가 알아야)
    let (status, features) = remote_json(&client, Method::GET, "/cluster/features", None)
        .await
        .map_err(remote_unreachable)?;
    if !status.is_success() {
        return Err(remote_rejected(&remote.name, status, &features));
    }
    let knows = features["features"]
        .as_array()
        .is_some_and(|f| f.iter().any(|x| x.as_str() == Some(FLEET_MIGRATE)));
    if !knows {
        let mut e = ApiError::conflict(
            "remote_upgrading",
            format!(
                "remote cluster {:?} does not support moving VMs between clusters yet; upgrade it first",
                remote.name
            ),
        );
        e.details = Some(json!({ "remote": remote.name, "feature": FLEET_MIGRATE }));
        return Err(e);
    }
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
    Ok(Json(preview))
}
