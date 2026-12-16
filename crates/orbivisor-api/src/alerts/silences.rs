//! 경보 무음 API(계획 111-2). 읽기는 경보 규칙과 같고(`alert.read`), 만들기·끝내기는 `alert.manage`다. 모든 노드가
//! `alert-silence`를 알 때만 만든다(옛 노드는 무음을 모른 채 알림을 보낸다). 목록·하나 읽기는 `resources.rs`의
//! `list_alert_silences`·`get_alert_silence`.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_types::alert::silence::{AlertSilence, AlertSilenceSpec, AlertSilenceStatus};
use orbivisor_types::clock::{Clock, SystemClock};
use orbivisor_types::node::ALERT_SILENCE;
use orbivisor_types::resource::{Resource, ResourceSpec};

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{CreateRequest, check_name, lookup};
use crate::state::AppState;

/// 경보 무음을 만든다. 정한 시간(`starts_at`~`ends_at`, 유닉스 ms, 30일까지) 동안 맞는 경보(규칙·대상 종류·대상·노드 — 빈
/// 칸은 모두)의 알림을 보내지 않는다. 경보는 화면에 그대로 보이고(`silenced_by`), 무음이 끝났을 때 아직 울리면 곧바로
/// 알린다. 까닭(`comment`)은 반드시 적는다.
#[utoipa::path(post, path = "/alert-silences", tag = "alerts",
    request_body = CreateRequest<AlertSilenceSpec>,
    responses((status = 201, body = Resource<AlertSilenceSpec, AlertSilenceStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_alert_silence(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateRequest<AlertSilenceSpec>>,
) -> Result<(StatusCode, Json<AlertSilence>), ApiError> {
    state.authorize(&principal, Action::Write, AlertSilenceSpec::KIND)?;
    check_name(&req.name)?;
    audit.detail(format!("alert-silence create {}", req.name));
    require_feature(&state.cluster, ALERT_SILENCE)?;
    req.spec
        .validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let mut silence: AlertSilence = Resource::new(req.name, req.spec);
    silence.labels = req.labels;
    silence.status.created_by = Some(principal.name.clone());
    silence.revision = state.cluster.create(&silence).await?;
    Ok((StatusCode::CREATED, Json(silence)))
}

/// 무음을 끝낸다: 켜진 무음은 지금 끝나게 하고(목록에 7일 남는다), 아직 시작하지 않았거나 이미 끝난 무음은 지운다.
/// 끝낸 뒤 아직 울리는 경보는 다음 평가에서 곧바로 알린다.
#[utoipa::path(delete, path = "/alert-silences/{key}", tag = "alerts",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 204, description = "Ended"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn end_alert_silence(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    audit: AuditNote,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, AlertSilenceSpec::KIND)?;
    let silence = lookup::<AlertSilenceSpec>(&state.cluster, &key)?;
    audit.detail(format!("alert-silence end {}", silence.name));
    let now = SystemClock.now_ms();
    if silence.spec.active_at(now) {
        let mut spec = silence.spec.clone();
        spec.ends_at = now;
        state
            .cluster
            .update_spec(
                silence.id,
                Some(silence.revision),
                silence.labels.clone(),
                &spec,
            )
            .await?;
    } else {
        state
            .cluster
            .delete::<AlertSilenceSpec>(silence.id, Some(silence.revision))
            .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}
