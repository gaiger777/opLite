//! 복구 보류(계획 143-3). `orbivisord restore-state`로 되살린 클러스터는 `ClusterSpec.restore_hold`를 켠 채 시작한다. 백업은 최대
//! 하루 옛 상태라 그 뒤 옮기거나 지운 VM의 자리가 틀릴 수 있다 — 되살린 리더가 바로 VM을 켜거나 옮기면 한 디스크를 두 노드에서
//! 돌릴 수 있다. 그래서 보류 중에는 HA 다시 켜기·자동 시작(노드가 원하는 상태대로 켜기)·자동 배치/균형·전원 관리·예약 작업(VM
//! 백업·스냅숏 일정·상태 백업·복제·복구 시험·DR 실행)을 하지 않는다. 관리자가 손으로 켜는 VM은 켠다(`started`에 적는다).
//! 관리자가 확인하면(`POST /cluster/restore-confirm`, 감사) 지운다. 리더는 보류를 처음 볼 때 감사 `cluster.restore`를 한 번 남긴다.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::authz::Action;
use orbivisor_types::cluster::{ClusterSpec, RestoreHold};
use orbivisor_types::resource::ResourceSpec;
use uuid::Uuid;

use crate::audit::{AuditNote, system_entry};
use crate::auth::Principal;
use crate::error::ApiError;
use crate::state::AppState;

/// 보류 중인지. 읽지 못하면 보류로 본다(움직이지 않는 쪽이 안전하다).
pub fn active(cluster: &Cluster) -> bool {
    cluster.restore_hold().map_or(true, |h| h.is_some())
}

/// 보류를 고쳐 쓴다(그사이 바뀌었으면 다시 읽어 다시). `f`가 거짓을 돌려주면 쓰지 않는다. 쓴 뒤의 보류를 돌려준다.
async fn modify(
    cluster: &Cluster,
    f: impl Fn(&mut Option<RestoreHold>) -> bool,
) -> Result<Option<RestoreHold>, ClusterError> {
    for _ in 0..10 {
        let Some(info) = cluster.list::<ClusterSpec>()?.1.into_iter().next() else {
            return Ok(None);
        };
        let mut spec = info.spec.clone();
        if !f(&mut spec.restore_hold) {
            return Ok(spec.restore_hold);
        }
        match cluster
            .update_spec(info.id, Some(info.revision), info.labels.clone(), &spec)
            .await
        {
            Ok(_) => return Ok(spec.restore_hold),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(e),
        }
    }
    Err(ClusterError::Raft(
        "the cluster record kept changing".into(),
    ))
}

/// 리더의 회차마다(백업 작업 스케줄러): 보류 중인지 돌려주고, 처음 보면 감사 `cluster.restore`를 한 번 남긴다(표시를 먼저 쓰고
/// 쓴 뒤에만 남겨 두 번 남지 않는다).
pub(crate) async fn leader_tick(state: &AppState) -> bool {
    let cluster = &state.cluster;
    match cluster.restore_hold() {
        Ok(None) => false,
        Ok(Some(hold)) if hold.audited => true,
        Ok(Some(_)) => {
            let written = modify(cluster, |h| match h {
                Some(h) if !h.audited => {
                    h.audited = true;
                    true
                }
                _ => false,
            })
            .await;
            match written {
                Ok(Some(hold)) => {
                    let name = cluster
                        .list::<ClusterSpec>()
                        .ok()
                        .and_then(|(_, l)| l.into_iter().next())
                        .map(|c| c.name)
                        .unwrap_or_default();
                    state.audit.record(system_entry(
                        "cluster.restore",
                        AuditTarget {
                            kind: "cluster".into(),
                            key: name,
                        },
                        describe(&hold),
                    ));
                }
                Ok(None) => {}
                Err(e) => tracing::warn!(error = %e, "cannot record the restore audit"),
            }
            true
        }
        Err(_) => true,
    }
}

fn describe(h: &RestoreHold) -> String {
    format!(
        "restored from {} (made at {}, restored at {}){}",
        h.file,
        h.created_at,
        h.restored_at,
        h.as_node
            .as_deref()
            .map(|n| format!(", this machine took over node {n}"))
            .unwrap_or_default()
    )
}

/// 보류 중 관리자가 손으로 켜는 VM을 적는다(노드가 그 VM은 켠다). 보류가 아니면 아무것도 하지 않는다.
pub(crate) async fn allow_start(cluster: &Cluster, vm: Uuid) -> Result<(), ApiError> {
    modify(cluster, |h| match h {
        Some(h) if !h.started.contains(&vm) => {
            h.started.push(vm);
            true
        }
        _ => false,
    })
    .await?;
    Ok(())
}

/// 복구 보류를 푼다: 관리자가 VM의 실제 자리를 확인했다. 그 뒤 HA·자동 시작·배치·예약 작업이 다시 돈다. 보류가 아니면 409
/// `not_in_restore_hold`.
#[utoipa::path(post, path = "/cluster/restore-confirm", tag = "cluster",
    responses((status = 204, description = "The restore hold is lifted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn confirm_restore(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, ClusterSpec::KIND)?;
    let Some(hold) = state.cluster.restore_hold()? else {
        return Err(ApiError::conflict(
            "not_in_restore_hold",
            "the cluster is not in restore hold",
        ));
    };
    modify(&state.cluster, |h| h.take().is_some()).await?;
    audit.detail(format!("restore-confirm: {}", describe(&hold)));
    Ok(StatusCode::NO_CONTENT)
}
