//! Orbivisor 클라이언트 키 교체(계획 131-3): `POST /ceph/keys/rotate`(새 세대 이름·키를 만들어 모든 노드가 키링에 쓴 뒤 바꿈)와
//! `POST /ceph/keys/revoke`(옛 이름으로 붙은 mon 세션이 없을 때 옛 키를 지움). 키는 Raft에만 있고 응답·감사·로그에 나가지 않는다.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_types::ceph::{CephKeyRevokeRequest, client_id};
use orbivisor_types::node::CEPH_KEY_ROTATION;
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::ceph::{busy, pool_node, require_ceph, require_ready, unfinished};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::state::AppState;
use crate::tasks::create_task;

/// 다른 키 Task나 파일 시스템 만들기(키 권한을 좁힌다)가 돌고 있으면 409 `ceph_busy`
fn key_task_running(state: &AppState, ceph: uuid::Uuid) -> Result<(), ApiError> {
    if let Some(t) = unfinished(&state.cluster, ceph)?.into_iter().find(|t| {
        matches!(
            t.spec.op,
            TaskOp::CephKeyRotate { .. }
                | TaskOp::CephKeyRevoke { .. }
                | TaskOp::CephFsCreate { .. }
        )
    }) {
        return Err(busy(&state.cluster, t.id, t.spec.node)?);
    }
    Ok(())
}

/// Orbivisor 클라이언트 키를 새 세대(`client.orbivisor-N`)로 바꾸는 `ceph-key-rotate` Task(202, mon 노드). 새 키를 Ceph에 넣고
/// 온라인 노드가 모두 키링에 쓴 뒤 바꾸며 관리 RBD 풀의 사용자를 새 이름으로 바꾼다. 켜져 있는 VM은 옛 이름으로 그대로 돈다.
#[utoipa::path(post, path = "/ceph/keys/rotate", tag = "ceph",
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn rotate_key(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_KEY_ROTATION)?;
    let ceph = require_ceph(&state.cluster)?;
    require_ready(&ceph)?;
    key_task_running(&state, ceph.id)?;
    let generation = ceph.spec.keys.client_gen + 1;
    let node = pool_node(&state, &ceph)?;
    audit.detail(format!("ceph key rotate client.{}", client_id(generation)));
    let task = create_task(
        &state.cluster,
        TaskOp::CephKeyRotate { generation },
        ceph.id,
        node,
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 바꾼 뒤 남은 옛 클라이언트 키를 지우는 `ceph-key-revoke` Task(202, mon 노드). mon마다 옛 이름으로 붙은 세션이 있으면 그 Task가
/// 실패한다(그 VM을 다시 켜거나 옮긴 뒤 다시). `force`는 세션 확인을 넘긴다(감사 기록). 옛 키가 없으면 409 `ceph_no_old_key`.
#[utoipa::path(post, path = "/ceph/keys/revoke", tag = "ceph",
    request_body = CephKeyRevokeRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn revoke_key(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephKeyRevokeRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_KEY_ROTATION)?;
    let ceph = require_ceph(&state.cluster)?;
    require_ready(&ceph)?;
    let old = &ceph.spec.keys.client_old;
    if old.is_empty() {
        return Err(ApiError::conflict(
            "ceph_no_old_key",
            "there is no old Ceph client key to revoke",
        ));
    }
    key_task_running(&state, ceph.id)?;
    let node = pool_node(&state, &ceph)?;
    let names: Vec<String> = old
        .iter()
        .map(|o| format!("client.{}", client_id(o.generation)))
        .collect();
    audit.detail(format!(
        "ceph key revoke {}{}",
        names.join(", "),
        if req.force { " force" } else { "" }
    ));
    let task = create_task(
        &state.cluster,
        TaskOp::CephKeyRevoke { force: req.force },
        ceph.id,
        node,
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}
