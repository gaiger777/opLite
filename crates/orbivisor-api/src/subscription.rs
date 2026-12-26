//! 라이선스(계획 119) `GET /license`, `POST /license/keys`(·`/preview`), `DELETE /license/keys/{key}`,
//! `GET /license/join-check`, `GET /license/report`와 옛 경로 `GET/PUT/DELETE /api/v1/subscription`. 키 문자열은
//! 설정(`Settings.spec.licenses`, 옛 칸 `subscription`)에 두고, API는 읽을 때 계산한 상태만 보인다.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::license::{
    self, AddError, CountedNode, Input, JoinCheck, KeyState, LicensePreview, LicenseStatus,
    NodeCount,
};
use orbivisor_types::node::{LICENSE_KEYS, NodeSpec};
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::settings::{Settings, SettingsSpec};
use orbivisor_types::subscription::{self, Metric, SubscriptionInfo, SubscriptionState};
use orbivisor_types::version;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::backups::now;
use crate::error::{ApiError, Json};
use crate::settings::{current, write};
use crate::state::AppState;

/// 넣을 키
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SubscriptionKey {
    /// `opl2.<payload>.<signature>`(옛 `opl1`도 된다)
    pub key: String,
}

/// 상태 계산에 드는 클러스터 쪽 값(노드와 클러스터 ID). 설정을 쓰는 클로저 밖에서 읽어 둔다.
pub(crate) struct LicenseContext {
    pub nodes: Vec<CountedNode>,
    pub cluster_id: String,
}

/// 노드와 클러스터 ID를 읽는다. 클러스터가 아직 없으면 클러스터 ID는 비어 있다(묶인 키는 맞지 않는다).
pub(crate) fn context(cluster: &Cluster) -> Result<LicenseContext, ClusterError> {
    let nodes = cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .map(|n| {
            let (sockets, cores) = license::node_cores(n.status.topology.as_ref(), n.status.cpus);
            CountedNode {
                joined_at: license::joined_at(n.id),
                name: n.name,
                witness: n.spec.witness,
                sockets,
                cores,
            }
        })
        .collect();
    let cluster_id = cluster
        .list::<ClusterSpec>()?
        .1
        .first()
        .and_then(|c| orbivisor_peer::pki::cluster_identity(&c.spec).ok())
        .and_then(|f| subscription::normalize_cluster_id(&f))
        .unwrap_or_default();
    Ok(LicenseContext { nodes, cluster_id })
}

/// 설정 `spec`에 저장된 키의 지금 상태
pub(crate) fn status_of(spec: &SettingsSpec, ctx: &LicenseContext) -> LicenseStatus {
    status_with(&spec.license_keys(), ctx)
}

fn status_with(keys: &[String], ctx: &LicenseContext) -> LicenseStatus {
    license::evaluate(&input(keys, ctx, &subscription::license_keys()))
}

fn input<'a>(
    keys: &'a [String],
    ctx: &'a LicenseContext,
    public: &'a [subscription::PublicKey],
) -> Input<'a> {
    Input {
        keys,
        public,
        cluster_id: &ctx.cluster_id,
        nodes: &ctx.nodes,
        now: now(),
        build_date: license::build_date(),
    }
}

/// 클러스터의 지금 라이선스 상태
pub(crate) fn status(cluster: &Cluster) -> Result<LicenseStatus, ClusterError> {
    let settings = current(cluster)?;
    Ok(status_of(&settings.spec, &context(cluster)?))
}

/// enterprise 채널 APT 인증에 쓰는 키(로그인 = 키 id, 비밀번호 = 키 문자열의 SHA-256)
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AptCredential {
    pub id: String,
    pub key: String,
}

/// APT 인증에 쓸 키: 지금 권리에 든 첫 키, 없으면 처음 쓸 수 있는 키(끝난 키도 — 유예 동안 저장소가 판단한다).
/// 업데이트가 막혔으면(유예 뒤) 없다.
pub(crate) fn apt_credential(spec: &SettingsSpec, ctx: &LicenseContext) -> Option<AptCredential> {
    let keys = spec.license_keys();
    let status = status_with(&keys, ctx);
    if status.updates_blocked {
        return None;
    }
    let pick = |want: &dyn Fn(KeyState) -> bool| {
        status
            .keys
            .iter()
            .zip(&keys)
            .find(|(v, _)| want(v.state) && v.id.is_some())
            .map(|(v, k)| AptCredential {
                id: v.id.clone().unwrap_or_default(),
                key: k.trim().to_string(),
            })
    };
    pick(&|s| s == KeyState::Active).or_else(|| {
        pick(&|s| {
            matches!(
                s,
                KeyState::Expired | KeyState::Pending | KeyState::Replaced
            )
        })
    })
}

fn bad_key(message: String) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "invalid_subscription_key", message)
}

fn add_error(e: AddError) -> ApiError {
    match e {
        AddError::Key(_) | AddError::WrongCluster => bad_key(e.to_string()),
        AddError::WrongMetric { .. } => {
            ApiError::conflict("license_metric_mismatch", e.to_string())
        }
        AddError::Exists(_) => ApiError::conflict("license_exists", e.to_string()),
    }
}

/// 구독 상태(옛 모양). 로그인한 누구나 읽는다.
#[utoipa::path(get, path = "/subscription", tag = "subscription",
    responses((status = 200, body = SubscriptionInfo), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_subscription(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<SubscriptionInfo>, ApiError> {
    state.authorize(&principal, Action::Read, SettingsSpec::KIND)?;
    Ok(Json(license::legacy_info(&status(&state.cluster)?)))
}

/// 키 목록을 이 키 하나로 바꾼다(옛 경로). 형식·서명이 맞지 않거나, 만료됐거나, 다른 클러스터에 묶인 키는 400
/// `invalid_subscription_key`.
#[utoipa::path(put, path = "/subscription", tag = "subscription",
    request_body = SubscriptionKey,
    responses((status = 200, body = SubscriptionInfo), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn put_subscription(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<SubscriptionKey>,
) -> Result<Json<SubscriptionInfo>, ApiError> {
    state.authorize(&principal, Action::Write, SettingsSpec::KIND)?;
    let key = req.key.trim().to_string();
    let ctx = context(&state.cluster)?;
    let public = subscription::license_keys();
    let license = license::check_new(&input(&[], &ctx, &public), &key).map_err(add_error)?;
    crate::cluster::require_current(&state.cluster)?;
    let settings = write(&state.cluster, None, |spec| {
        spec.subscription = None;
        spec.licenses = vec![key.clone()];
        Ok(())
    })
    .await?;
    tracing::info!(id = %license.id, "license key set");
    audit.detail(format!("id={}", license.id));
    Ok(Json(license::legacy_info(&status_of(&settings.spec, &ctx))))
}

/// 모든 키를 지운다(옛 경로). 없으면 그대로 200이다.
#[utoipa::path(delete, path = "/subscription", tag = "subscription",
    responses((status = 200, body = SubscriptionInfo), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_subscription(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<SubscriptionInfo>, ApiError> {
    state.authorize(&principal, Action::Write, SettingsSpec::KIND)?;
    crate::cluster::require_current(&state.cluster)?;
    let settings = write(&state.cluster, None, |spec| {
        spec.subscription = None;
        spec.licenses.clear();
        Ok(())
    })
    .await?;
    tracing::info!("license keys removed");
    Ok(Json(license::legacy_info(&status_of(
        &settings.spec,
        &context(&state.cluster)?,
    ))))
}

/// 라이선스 상태: 기준, 사용/권리, 키 목록, 유예, 업데이트 권리, 앞으로의 부족, 노드별 세기, 클러스터 ID. 로그인한
/// 누구나 읽는다.
#[utoipa::path(get, path = "/license", tag = "subscription",
    responses((status = 200, body = LicenseStatus), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_license(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<LicenseStatus>, ApiError> {
    state.authorize(&principal, Action::Read, SettingsSpec::KIND)?;
    Ok(Json(status(&state.cluster)?))
}

/// 키를 더한다. 형식·서명이 틀리거나 끝났거나 다른 클러스터에 묶인 키는 400 `invalid_subscription_key`, 클러스터의
/// 기준과 다르면 409 `license_metric_mismatch`, 같은 id가 있으면 409 `license_exists`. 옛 노드가 있으면 409
/// `cluster_upgrading`.
#[utoipa::path(post, path = "/license/keys", tag = "subscription",
    request_body = SubscriptionKey,
    responses((status = 200, body = LicenseStatus), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn add_license_key(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<SubscriptionKey>,
) -> Result<Json<LicenseStatus>, ApiError> {
    state.authorize(&principal, Action::Write, SettingsSpec::KIND)?;
    let key = req.key.trim().to_string();
    let ctx = context(&state.cluster)?;
    let public = subscription::license_keys();
    // 넣기 전에 한 번(옛 노드 검사보다 키 오류를 먼저), 쓰는 클로저에서 그때 목록으로 다시 본다.
    let stored = current(&state.cluster)?.spec.license_keys();
    let license = license::check_new(&input(&stored, &ctx, &public), &key).map_err(add_error)?;
    crate::cluster::require_feature(&state.cluster, LICENSE_KEYS)?;
    let settings = write(&state.cluster, None, |spec| {
        let mut keys = spec.license_keys();
        license::check_new(&input(&keys, &ctx, &public), &key).map_err(add_error)?;
        keys.push(key.clone());
        spec.subscription = None;
        spec.licenses = keys;
        Ok(())
    })
    .await?;
    tracing::info!(id = %license.id, "license key added");
    audit.detail(format!("id={}", license.id));
    Ok(Json(status_of(&settings.spec, &ctx)))
}

/// "이 키를 넣으면": 넣기 전후의 권리·상태와 내릴 키. 넣을 수 없으면 `ok`가 거짓이고 까닭이 붙는다(저장하지 않는다).
#[utoipa::path(post, path = "/license/keys/preview", tag = "subscription",
    request_body = SubscriptionKey,
    responses((status = 200, body = LicensePreview), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn preview_license_key(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<SubscriptionKey>,
) -> Result<Json<LicensePreview>, ApiError> {
    state.authorize(&principal, Action::Write, SettingsSpec::KIND)?;
    let ctx = context(&state.cluster)?;
    let public = subscription::license_keys();
    let stored = current(&state.cluster)?.spec.license_keys();
    Ok(Json(license::preview(
        &input(&stored, &ctx, &public),
        req.key.trim(),
    )))
}

/// 키 하나를 지운다(`key`는 키 id나 `fingerprint`). 없으면 404.
#[utoipa::path(delete, path = "/license/keys/{key}", tag = "subscription",
    params(("key" = String, Path, description = "key id or fingerprint")),
    responses((status = 200, body = LicenseStatus), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_license_key(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<LicenseStatus>, ApiError> {
    state.authorize(&principal, Action::Write, SettingsSpec::KIND)?;
    crate::cluster::require_feature(&state.cluster, LICENSE_KEYS)?;
    let public = subscription::license_keys();
    let matches = |k: &String| {
        license::fingerprint(k) == key
            || subscription::verify(k, &public).is_ok_and(|l| l.id == key)
    };
    if !current(&state.cluster)?
        .spec
        .license_keys()
        .iter()
        .any(matches)
    {
        return Err(ApiError::not_found(format!("license key {key} not found")));
    }
    let settings: Settings = write(&state.cluster, None, |spec| {
        let keys = spec.license_keys();
        if !keys.iter().any(matches) {
            return Err(ApiError::not_found(format!("license key {key} not found")));
        }
        spec.subscription = None;
        spec.licenses = keys.into_iter().filter(|k| !matches(k)).collect();
        Ok(())
    })
    .await?;
    tracing::info!(key = %key, "license key removed");
    audit.detail(format!("key={key}"));
    Ok(Json(status_of(&settings.spec, &context(&state.cluster)?)))
}

/// `GET /license/join-check`의 조건
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct JoinCheckParams {
    /// 더할 노드가 위트니스인지(세지 않는다)
    #[serde(default)]
    pub witness: bool,
    /// 더할 노드의 CPU 소켓 수(기본 1)
    pub sockets: Option<u32>,
    /// 더할 노드의 물리 코어 수(모르면 소켓당 최소치로 센다)
    pub cores: Option<u32>,
}

/// 노드를 더하기 전 검사: 더한 뒤의 사용과 권리, 모자라는 양, 합류가 되는지(유예 안의 초과는 경고와 함께 된다).
#[utoipa::path(get, path = "/license/join-check", tag = "subscription",
    params(JoinCheckParams),
    responses((status = 200, body = JoinCheck), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn license_join_check(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(q): Query<JoinCheckParams>,
) -> Result<Json<JoinCheck>, ApiError> {
    state.authorize(&principal, Action::Read, SettingsSpec::KIND)?;
    let status = status(&state.cluster)?;
    Ok(Json(license::join_check(
        &status,
        now(),
        q.witness,
        q.sockets.unwrap_or(1),
        q.cores.unwrap_or(0),
    )))
}

/// 노드 합류를 라이선스로 막아야 하면 409 `license_exceeded`. 위트니스와 이미 있는 노드(다시 합류)는 막지 않는다.
pub(crate) fn check_join(
    cluster: &Cluster,
    node: uuid::Uuid,
    witness: bool,
) -> Result<(), ApiError> {
    if witness || cluster.get::<NodeSpec>(node)?.is_some() {
        return Ok(());
    }
    let status = status(cluster)?;
    if !status.join_blocked {
        return Ok(());
    }
    let unit = match status.metric {
        Some(Metric::Core) => "cores",
        _ => "nodes",
    };
    Err(ApiError::conflict(
        "license_exceeded",
        format!(
            "the license has been short since {} ({unit} {} / {}) and the 30-day grace period is over; add a license key before adding nodes",
            subscription::date(status.over_since.unwrap_or_default()),
            status.used,
            status.entitled,
        ),
    ))
}

/// 공급자에게 보내는 사용 보고서. `payload`는 보고 JSON의 base64다.
///
/// 형식 1(`payload.schema` 1, CA 키를 잠그지 않은 클러스터): `signature`는 그 바이트에 대한 클러스터 CA 키의 ECDSA P-256 SHA-256
/// 서명(DER)의 base64, `certificate`는 클러스터 CA 인증서(PEM)다.
///
/// 형식 2(계획 171): 만든 노드의 키로 `orbivisor-usage-report-v2\n` ‖ payload 바이트에 서명한다(r‖s의 base64url). `certificate`는 그
/// 노드의 인증서, `ca_certificate`는 그것을 낸 클러스터 CA다. 클러스터 id는 payload의 `cluster_id`에만 있다(CA 지문과 다를 수 있다).
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct UsageReport {
    pub payload: String,
    pub signature: String,
    pub certificate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub ca_certificate: Option<String>,
}

/// 사용 보고서의 내용
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct UsageReportPayload {
    pub schema: u32,
    pub cluster_id: String,
    pub cluster: String,
    pub generated_at: u64,
    pub version: String,
    pub state: SubscriptionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<Metric>,
    pub used_nodes: u32,
    pub used_cores: u32,
    pub entitled: u32,
    /// 키 id와 상태
    pub keys: Vec<UsageReportKey>,
    pub nodes: Vec<NodeCount>,
}

/// 보고서의 키 한 줄
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct UsageReportKey {
    pub id: String,
    pub state: KeyState,
}

/// 서명한 사용 보고서(admin). 폐쇄망에서 파일로 내려받아 공급자에게 보낸다(감사용).
#[utoipa::path(get, path = "/license/report", tag = "subscription",
    responses((status = 200, body = UsageReport), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn license_report(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<UsageReport>, ApiError> {
    state.authorize(&principal, Action::Write, SettingsSpec::KIND)?;
    let info = crate::cluster::cluster_info(&state)?;
    let status = status(&state.cluster)?;
    let locked = info.spec.ca_key_pem.is_empty();
    let payload = UsageReportPayload {
        schema: if locked { 2 } else { 1 },
        cluster_id: status.cluster_id.clone(),
        cluster: info.shown_name().to_string(),
        generated_at: now(),
        version: version::BUILD.to_string(),
        state: status.state,
        metric: status.metric,
        used_nodes: status.used_nodes,
        used_cores: status.used_cores,
        entitled: status.entitled,
        keys: status
            .keys
            .iter()
            .filter_map(|k| {
                Some(UsageReportKey {
                    id: k.id.clone()?,
                    state: k.state,
                })
            })
            .collect(),
        nodes: status.nodes,
    };
    let bytes = serde_json::to_vec(&payload).map_err(ApiError::internal)?;
    if locked {
        let signer = state
            .node_signer
            .as_ref()
            .ok_or_else(|| ApiError::internal("this node cannot sign with its key"))?;
        return Ok(Json(UsageReport {
            payload: STANDARD.encode(&bytes),
            signature: signer.sign_report(&bytes).map_err(ApiError::internal)?,
            certificate: signer.cert_pem().to_string(),
            ca_certificate: Some(info.spec.ca_cert_pem),
        }));
    }
    let signature = sign_with_ca(&info.spec.ca_key_pem, &bytes)?;
    Ok(Json(UsageReport {
        payload: STANDARD.encode(&bytes),
        signature: STANDARD.encode(signature),
        certificate: info.spec.ca_cert_pem.clone(),
        ca_certificate: None,
    }))
}

/// 클러스터 CA 키(ECDSA P-256)로 `bytes`에 서명한다(DER 서명).
fn sign_with_ca(ca_key_pem: &str, bytes: &[u8]) -> Result<Vec<u8>, ApiError> {
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair};
    let der = rcgen::KeyPair::from_pem(ca_key_pem)
        .map_err(ApiError::internal)?
        .serialize_der();
    let rng = ring::rand::SystemRandom::new();
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &der, &rng)
        .map_err(|e| ApiError::internal(format!("the cluster CA key is not ECDSA P-256: {e}")))?;
    Ok(pair
        .sign(&rng, bytes)
        .map_err(|e| ApiError::internal(format!("sign the usage report: {e}")))?
        .as_ref()
        .to_vec())
}
