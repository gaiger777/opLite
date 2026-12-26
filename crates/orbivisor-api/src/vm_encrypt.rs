//! 꺼진 VM을 암호화 VM으로 바꾸거나 풀기(계획 103 §7): `POST /vms/{key}/encrypt`·`/decrypt`(권한 `vm.config`). 검사 뒤
//! `vm-encrypt`·`vm-decrypt` Task를 VM 디스크의 노드에 만든다(디스크 옮기기는 Task — `tasks/encrypt.rs`).

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_types::node::DISK_ENCRYPTION;
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::{Vm, VmSpec};
use serde::Deserialize;
use utoipa::ToSchema;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::snapshots::{check_no_snapshot_task, check_not_busy, count_snapshots, template_node};
use crate::state::AppState;
use crate::tasks::create_task;
use crate::vms::is_stopped;

/// `POST /vms/{key}/encrypt` 본문
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EncryptVmRequest {
    /// 키 공급자 이름(없으면 기본 공급자)
    #[serde(default)]
    #[schema(nullable = false)]
    pub provider: Option<String>,
}

/// 바꾸기 전 검사: 기능, 꺼짐(409 `vm_running`), 바쁨(409 `vm_busy`), 스냅샷 없음(409 `vm_has_snapshots`), 템플릿 아님(400)
fn check(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    require_feature(&state.cluster, DISK_ENCRYPTION)?;
    if vm.spec.template {
        return Err(ApiError::bad_request(format!(
            "VM {:?} is a template; convert it back to a VM first",
            vm.name
        )));
    }
    if !is_stopped(vm) {
        return Err(ApiError::conflict(
            "vm_running",
            format!("VM {:?} is running; stop it first", vm.name),
        ));
    }
    check_not_busy(state, vm)?;
    check_no_snapshot_task(state, vm)?;
    let snapshots = count_snapshots(state, vm.id)?;
    if snapshots > 0 {
        return Err(ApiError::conflict(
            "vm_has_snapshots",
            format!(
                "VM {:?} has {snapshots} snapshot(s); delete them before changing its encryption",
                vm.name
            ),
        ));
    }
    Ok(())
}

/// 꺼진 평문 VM을 암호화 VM으로 바꿀 Task(`vm-encrypt`, 202): 디스크마다 같은 풀에 새 DEK의 암호화 볼륨으로 옮기고 vTPM도
/// 암호화한다. 이미 암호화 VM이면 409 `vm_encrypted`, 공급자가 없으면 400 `no_key_provider`.
#[utoipa::path(post, path = "/vms/{key}/encrypt", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    request_body = EncryptVmRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn encrypt_vm(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<EncryptVmRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let _lock = state.vm_lock.lock().await;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    crate::containers::refuse(&vm, "encryption")?;
    check(&state, &vm)?;
    if vm.spec.encryption.is_some() {
        return Err(ApiError::conflict(
            "vm_encrypted",
            format!("VM {:?} is already encrypted", vm.name),
        ));
    }
    let provider = crate::encryption::provider(&state, req.provider.as_deref().unwrap_or(""))?;
    // KEK가 닿는지 먼저 본다(Task가 디스크를 옮긴 뒤에 실패하지 않게).
    crate::encryption::kek(&state, &provider.spec.kek_id).await?;
    let op = TaskOp::VmEncrypt {
        provider: provider.name.clone(),
    };
    let task = create_task(&state.cluster, op, vm.id, template_node(&state, &vm)).await?;
    audit.detail(format!("vm encrypt {} provider {}", vm.name, provider.name));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 꺼진 암호화 VM을 평문으로 바꿀 Task(`vm-decrypt`, 202): 디스크를 평문 볼륨으로 옮기고 vTPM 상태도 평문으로 바꾼다.
/// 암호화 VM이 아니면 409 `vm_not_encrypted`, 강화 VM이면 400 `hardened_requires`(먼저 `hardened`를 끈다, 계획 104).
#[utoipa::path(post, path = "/vms/{key}/decrypt", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn decrypt_vm(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let _lock = state.vm_lock.lock().await;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    check(&state, &vm)?;
    if vm.spec.encryption.is_none() {
        return Err(ApiError::conflict(
            "vm_not_encrypted",
            format!("VM {:?} is not encrypted", vm.name),
        ));
    }
    // 강화 VM(계획 104 §5)은 암호화를 요구한다: 먼저 `hardened`를 끈다.
    if vm.spec.hardened {
        return Err(crate::vms::hardened_requires(
            format!(
                "VM {:?} is hardened and needs encryption; turn off hardened first",
                vm.name
            ),
            &["encryption"],
        ));
    }
    let task = create_task(
        &state.cluster,
        TaskOp::VmDecrypt,
        vm.id,
        template_node(&state, &vm),
    )
    .await?;
    audit.detail(format!("vm decrypt {}", vm.name));
    Ok((StatusCode::ACCEPTED, Json(task)))
}
