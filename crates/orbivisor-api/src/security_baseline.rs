//! 보안 기준 점검 `GET /security-baseline`(계획 104 §4.1): 저장하지 않고 Raft 상태로 그때그때 셈한다(계획 71 `vm-checks`와
//! 같은 꼴). 셈은 [`orbivisor_types::baseline::evaluate`]가 하고, 여기서는 묻는 주체가 볼 수 있는 것만 넣는다.

use std::sync::Arc;

use axum::extract::State;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::baseline::{BaselineInput, SecurityBaseline, evaluate};
use orbivisor_types::key_provider::KeyProviderSpec;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::vm::VmSpec;

use crate::auth::Principal;
use crate::error::{ApiError, Json};
use crate::state::AppState;

/// 보안 기준 점검. 클러스터·노드 항목은 루트 `cluster.read`가 있을 때만, VM 항목은 볼 수 있는 VM만(템플릿 빼고) 넣는다.
/// `unknown` 항목은 점수에서 빠진다.
#[utoipa::path(get, path = "/security-baseline", tag = "settings",
    responses((status = 200, body = SecurityBaseline), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_security_baseline(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<SecurityBaseline>, ApiError> {
    let cluster_items = state
        .authz
        .allows(&principal, Privilege::ClusterRead, AuthzTarget::Root);
    let settings = state
        .cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)?
        .map(|s| s.spec)
        .unwrap_or_default();
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let key_providers = state.cluster.list::<KeyProviderSpec>()?.1;
    let pdus = state.cluster.list::<orbivisor_types::pdu::PduSpec>()?.1;
    let mut vms = state.cluster.list::<VmSpec>()?.1;
    // 프록시 VM(계획 178)은 사용자가 고칠 수 없다.
    vms.retain(|v| !v.spec.template && v.spec.appliance.is_none());
    let vms = crate::resources::visible(&state, &principal, vms)?;
    // 호스트 신뢰 판정(`NodeTrust`, 계획 105) — 리더가 아직 본 적 없는 노드는 모름
    let trust = crate::host_trust::verdicts(&state.cluster)?;
    Ok(Json(evaluate(&BaselineInput {
        settings: &settings,
        nodes: &nodes,
        key_providers: &key_providers,
        cluster_items,
        vms: &vms,
        trust: &trust,
        tokens_without_expiry: state
            .cluster
            .list::<orbivisor_types::auth::ApiTokenSpec>()?
            .1
            .iter()
            .filter(|t| t.spec.expires_at.is_none())
            .count(),
        pdus: &pdus,
        secrets_sealed: state
            .cluster
            .list::<orbivisor_types::cluster::ClusterSpec>()?
            .1
            .iter()
            .any(|c| {
                // 평문 CA 키가 있으면 위트니스도 비밀의 키를 받아 갈 수 있다.
                c.spec.ca_key_pem.is_empty()
                    && c.spec.secrets.as_ref().is_some_and(|s| s.current.is_some())
            })
            && !state.cluster.secret_key_use()?.contains_key(""),
        now: crate::auth::unix_now(),
    })))
}
