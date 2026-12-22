//! 취약점 권고 파일(계획 143-5b): `POST /advisories`(서명 확인 뒤 `advisories/default`에 둠), `GET /advisories`(요약),
//! `GET /advisories/findings`(노드 구성 요소 판과 맞춘 결과 — 저장하지 않고 그때그때 셈). 모두 루트 `cluster.admin`(경로표).
//!
//! 확인 키는 이 노드의 것([`AppState::advisory_key`]): 빌드에 박은 `ORBIVISOR_TOOLS_PUBKEY` 또는 설정
//! `[security] advisory_public_key`. 둘 다 없으면 가져오기를 409 `no_advisory_key`로 거절한다. 서명이 맞지 않으면 아무것도 쓰지
//! 않는다(400). 지금 둔 파일보다 `generated_at`이 이른 파일은 서명이 맞아도 409 `advisories_older`로 거절한다(옛 서명 파일로 새
//! 권고를 덮어 숨기지 못하게).

use std::sync::Arc;

use axum::extract::State;
use orbivisor_types::advisory::{
    ADVISORIES_NAME, Advisories, AdvisoriesSpec, AdvisoryError, Finding, findings, verify_and_parse,
};
use orbivisor_types::node::{NodeSpec, SECURITY_ADVISORIES};
use orbivisor_types::resource::Resource;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::audit::AuditNote;
use crate::error::{ApiError, Json};
use crate::state::AppState;

/// 가져오기 요청
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportAdvisoriesRequest {
    /// 서명한 `advisories.json` 그대로(1 MiB까지)
    pub json: String,
    /// `advisories.json.sig`(Ed25519 64바이트)의 16진
    pub signature: String,
}

/// 권고 파일 요약
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AdvisoriesSummary {
    /// 이 노드에 확인 키가 있는지(없으면 가져오기를 거절한다)
    pub key: bool,
    /// 마지막으로 가져온 때(유닉스 초). 가져온 적이 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub imported_at: Option<u64>,
    /// 항목 수
    pub count: u32,
}

/// 권고 대조 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AdvisoryFindings {
    /// 마지막으로 가져온 때(유닉스 초). 가져온 적이 없으면 없고 `items`는 빈다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub imported_at: Option<u64>,
    /// 노드 이름 → 심각도 높은 것부터 → id 순
    pub items: Vec<Finding>,
}

fn current(state: &AppState) -> Result<Option<Advisories>, ApiError> {
    Ok(state
        .cluster
        .get_by_name::<AdvisoriesSpec>(ADVISORIES_NAME)?)
}

fn summary(state: &AppState, stored: Option<&Advisories>) -> AdvisoriesSummary {
    AdvisoriesSummary {
        key: state.advisory_key.is_some(),
        imported_at: stored.map(|a| a.spec.imported_at),
        count: stored.map_or(0, |a| a.spec.count),
    }
}

/// 서명된 권고 파일을 가져온다. 서명을 이 노드의 릴리스 키로 확인한 뒤에만 쓰고(앞 파일을 바꾼다), 크기 1 MiB·항목 5000개를
/// 넘으면 거절한다. 지금 파일보다 `generated_at`이 이르면 409 `advisories_older`. 모든 노드가 `security-advisories`를 알기 전에는 409 `cluster_upgrading`, 키가 없으면 409 `no_advisory_key`.
#[utoipa::path(post, path = "/advisories", tag = "settings",
    request_body = ImportAdvisoriesRequest,
    responses((status = 200, body = AdvisoriesSummary), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn import_advisories(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Json(req): Json<ImportAdvisoriesRequest>,
) -> Result<Json<AdvisoriesSummary>, ApiError> {
    crate::cluster::require_feature(&state.cluster, SECURITY_ADVISORIES)?;
    let Some(key) = state.advisory_key else {
        return Err(ApiError::conflict(
            "no_advisory_key",
            "no advisory public key: this build has no release key and [security] advisory_public_key is not set",
        ));
    };
    let file = verify_and_parse(req.json.as_bytes(), &req.signature, &key).map_err(|e| {
        let code = match e {
            AdvisoryError::TooLarge | AdvisoryError::TooMany => "advisories_too_large",
            AdvisoryError::BadSignatureFormat | AdvisoryError::BadSignature => "bad_signature",
            AdvisoryError::Parse(_) | AdvisoryError::BadTime(_) | AdvisoryError::Invalid { .. } => {
                "invalid_advisories"
            }
        };
        ApiError::bad_request(e.to_string()).with_code(code)
    })?;
    let spec = AdvisoriesSpec {
        json: req.json,
        signature: req.signature.trim().to_ascii_lowercase(),
        imported_at: crate::auth::unix_now(),
        count: file.items.len() as u32,
    };
    match current(&state)? {
        Some(old) => {
            let generated = file.generated_unix();
            if let Some(old_file) = old.spec.file()
                && old_file.generated_unix() > generated
            {
                return Err(ApiError::conflict(
                    "advisories_older",
                    format!(
                        "this advisory file was generated at {} but the imported one at {}; import a newer file",
                        file.generated_at, old_file.generated_at
                    ),
                ));
            }
            state
                .cluster
                .update_spec(old.id, Some(old.revision), old.labels, &spec)
                .await?;
        }
        None => {
            state
                .cluster
                .create(&Resource::new(ADVISORIES_NAME, spec.clone()))
                .await?;
        }
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, spec.json.as_bytes());
    audit.detail(format!(
        "advisories import count={} sha256={}",
        spec.count,
        hex::encode(digest.as_ref())
    ));
    let stored = current(&state)?;
    Ok(Json(summary(&state, stored.as_ref())))
}

/// 마지막으로 가져온 권고 파일의 요약과 이 노드에 확인 키가 있는지
#[utoipa::path(get, path = "/advisories", tag = "settings",
    responses((status = 200, body = AdvisoriesSummary), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_advisories(
    State(state): State<Arc<AppState>>,
) -> Result<Json<AdvisoriesSummary>, ApiError> {
    let stored = current(&state)?;
    Ok(Json(summary(&state, stored.as_ref())))
}

/// 노드(위트니스 빼고)마다 알린 구성 요소 판을 권고 범위와 맞춘 결과. 읽지 못하는 판은 대조하지 않는다.
#[utoipa::path(get, path = "/advisories/findings", tag = "settings",
    responses((status = 200, body = AdvisoryFindings), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_advisory_findings(
    State(state): State<Arc<AppState>>,
) -> Result<Json<AdvisoryFindings>, ApiError> {
    let Some(stored) = current(&state)? else {
        return Ok(Json(AdvisoryFindings {
            imported_at: None,
            items: Vec::new(),
        }));
    };
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    Ok(Json(AdvisoryFindings {
        imported_at: Some(stored.spec.imported_at),
        items: findings(&stored.spec.advisories(), &nodes),
    }))
}
