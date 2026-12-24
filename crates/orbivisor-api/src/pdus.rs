//! 스마트 PDU 등록 `/api/v1/pdus`(계획 123 §9): 목록·보기·만들기·바꾸기·지우기, 연결 시험, Redfish 인증서 지문 재기. PDU는
//! 계정 종류다 — 읽기·바꾸기 모두 `cluster.admin`(자격 증명을 든다). 비밀번호는 Raft 스펙에만 있고 보기·watch·감사에는
//! 없다([`PduView`]). 빠진 비밀번호는 같은 곳(프로토콜·주소·판·인증·지문·사용자)일 때만 저장된 것을 쓴다.
//!
//! 시험·지문 재기는 이 API 노드에서 바로 한다(PDU마다 자물쇠 — 폴러와 겹치지 않게). PDU id·주소마다 5초에 한 번이다(429
//! `rate_limited`). 주소는 호스트[:포트]만 받는다(스킴·경로·사용자 정보 없음) — 관리자가 넣은 곳 밖으로는 가지 않는다.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_types::node::PDU_POWER;
use orbivisor_types::node_hardware::NodeHardwareSpec;
use orbivisor_types::pdu::{
    Pdu, PduCredential, PduProtocol, PduSpec, PduStatus, PduVendor, SnmpAuthProtocol, SnmpVersion,
    split_address,
};
use orbivisor_types::resource::Resource;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::pdu::{OutletReading, PduReading};
use crate::resources::{CreateRequest, List, UpdateRequest, check_name, if_match, lookup};
use crate::state::AppState;
use crate::vmware::http;

// ---- 보기 ----

/// 비밀번호를 뺀 자격 증명
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PduCredentialView {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    pub has_password: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_priv_password: bool,
}

/// 비밀번호를 뺀 PDU 스펙
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PduSpecView {
    pub address: String,
    pub protocol: PduProtocol,
    pub vendor: PduVendor,
    pub snmp_version: SnmpVersion,
    pub auth: SnmpAuthProtocol,
    pub read: PduCredentialView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub rack_pdu: Option<String>,
    pub allow_legacy: bool,
    pub poll_secs: u32,
    /// 콘센트 제어 자격 증명(없으면 제어하지 않음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub control: Option<PduCredentialView>,
    /// 매핑한 콘센트(노드 이름 → 콘센트 id)
    pub mapped: BTreeMap<String, Vec<String>>,
}

pub type PduView = Resource<PduSpecView, PduStatus>;

fn credential_view(c: &PduCredential) -> PduCredentialView {
    PduCredentialView {
        user: c.user.clone(),
        has_password: c.password.is_some(),
        has_priv_password: c.priv_password.is_some(),
    }
}

fn mapped(state: &AppState, name: &str) -> Result<BTreeMap<String, Vec<String>>, ApiError> {
    let (_, hardware) = state.cluster.list::<NodeHardwareSpec>()?;
    let (_, nodes) = state.cluster.list::<orbivisor_types::node::NodeSpec>()?;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for h in &hardware {
        let Some(power) = &h.spec.power else { continue };
        for o in power.outlets.iter().filter(|o| o.pdu == name) {
            let node = nodes
                .iter()
                .find(|n| n.id == h.id)
                .map_or_else(|| h.id.to_string(), |n| n.name.clone());
            out.entry(node).or_default().push(o.outlet.clone());
        }
    }
    Ok(out)
}

/// 비밀번호를 뺀 보기
pub(crate) fn view(state: &AppState, pdu: &Pdu) -> Result<PduView, ApiError> {
    let s = &pdu.spec;
    Ok(Resource {
        id: pdu.id,
        name: pdu.name.clone(),
        labels: pdu.labels.clone(),
        revision: pdu.revision,
        spec: PduSpecView {
            address: s.address.clone(),
            protocol: s.protocol,
            vendor: s.vendor,
            snmp_version: s.snmp_version,
            auth: s.auth,
            read: credential_view(&s.read),
            fingerprint: s.fingerprint.clone(),
            rack_pdu: s.rack_pdu.clone(),
            allow_legacy: s.allow_legacy,
            poll_secs: s.poll_secs,
            control: s.control.as_ref().map(credential_view),
            mapped: mapped(state, &pdu.name)?,
        },
        status: pdu.status.clone(),
    })
}

/// 감사 글(비밀 없음)
fn summary(s: &PduSpec) -> String {
    let mut out = format!("{} {}", s.protocol.as_str(), s.address);
    if s.protocol == PduProtocol::Snmp {
        out.push_str(match s.snmp_version {
            SnmpVersion::V3 => " v3",
            SnmpVersion::V2c => " v2c",
        });
        if s.snmp_version == SnmpVersion::V3 {
            out.push(' ');
            out.push_str(s.auth.as_str());
        }
        out.push(' ');
        out.push_str(s.vendor.as_str());
    }
    if s.control.is_some() {
        out.push_str(", control on");
    }
    if s.allow_legacy {
        out.push_str(", legacy allowed");
    }
    out
}

// ---- 요청 ----

/// 연결 시험의 답
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PduTestResult {
    /// 시험한 API 노드
    pub tested_from: String,
    /// 쓴 프로필
    pub vendor: PduVendor,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub model: Option<String>,
    pub outlets: Vec<OutletReading>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub inlet_w: Option<f64>,
    /// 쓰기 자격 증명으로도 읽었다(제어 자격 증명이 있을 때만 — 쓰기는 하지 않는다)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub control_ok: Option<bool>,
}

/// 지문 재기 본문
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PduProbeRequest {
    /// 호스트[:포트] (기본 443)
    pub address: String,
}

/// 지문 재기의 답
#[derive(Debug, Serialize, ToSchema)]
pub struct PduProbeResult {
    /// 서버 인증서의 SHA-256 지문(확인하고 `fingerprint`에 넣는다)
    pub fingerprint: String,
}

// ---- 도움 ----

fn invalid(e: impl std::fmt::Display) -> ApiError {
    ApiError::bad_request(e.to_string()).with_code("invalid_pdu")
}

fn rate_limited() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "rate_limited",
        "this PDU was asked a moment ago; try again in a few seconds",
    )
}

fn password_required(field: &str) -> ApiError {
    ApiError::bad_request(format!(
        "{field}: give the password again when changing the protocol, address, SNMP version, authentication, fingerprint or user"
    ))
    .with_code("password_required")
}

/// 빠진 비밀번호를 같은 곳의 저장된 것으로 채운다(다른 곳이면 400 `password_required`). 빈 문자열은 지운다.
fn merge_secrets(spec: &mut PduSpec, stored: Option<&PduSpec>) -> Result<(), ApiError> {
    fn fill(
        new: &mut Option<String>,
        old: Option<&String>,
        same: bool,
        field: &str,
    ) -> Result<(), ApiError> {
        *new = match new.take() {
            Some(p) if p.is_empty() => None,
            Some(p) => Some(p),
            None => match old {
                Some(o) if same => Some(o.clone()),
                Some(_) => return Err(password_required(field)),
                None => None,
            },
        };
        Ok(())
    }
    let same_read = stored.is_some_and(|s| spec.same_target(s, true));
    let old_read = stored.map(|s| &s.read);
    fill(
        &mut spec.read.password,
        old_read.and_then(|c| c.password.as_ref()),
        same_read,
        "read.password",
    )?;
    fill(
        &mut spec.read.priv_password,
        old_read.and_then(|c| c.priv_password.as_ref()),
        same_read,
        "read.priv_password",
    )?;
    let same_control = stored.is_some_and(|s| spec.same_target(s, false));
    let old_control = stored.and_then(|s| s.control.as_ref());
    if let Some(c) = spec.control.as_mut() {
        fill(
            &mut c.password,
            old_control.and_then(|c| c.password.as_ref()),
            same_control,
            "control.password",
        )?;
        fill(
            &mut c.priv_password,
            old_control.and_then(|c| c.priv_password.as_ref()),
            same_control,
            "control.priv_password",
        )?;
    }
    Ok(())
}

/// Redfish인데 지문이 없으면 재서 409 `untrusted_certificate`(`details.fingerprint`)로 알려 준다.
async fn require_fingerprint(state: &AppState, spec: &PduSpec) -> Result<(), ApiError> {
    if spec.protocol != PduProtocol::Redfish || spec.fingerprint.is_some() {
        return Ok(());
    }
    let (host, port) = spec.host_port().map_err(invalid)?;
    if !state.pdu.allow(&format!("probe {host}:{port}")) {
        return Err(rate_limited());
    }
    let cert = probe(&host, port).await?;
    let mut e = ApiError::conflict(
        "untrusted_certificate",
        "verify the PDU certificate fingerprint and send it as fingerprint",
    );
    e.details = Some(serde_json::json!({ "fingerprint": cert }));
    Err(e)
}

async fn probe(host: &str, port: u16) -> Result<String, ApiError> {
    match tokio::time::timeout(
        crate::pdu::redfish::REQUEST_TIMEOUT,
        http::probe(host, port),
    )
    .await
    {
        Ok(Ok(c)) => Ok(c.sha256),
        Ok(Err(_)) | Err(_) => Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "pdu_unreachable",
            "cannot reach the PDU over TLS",
        )),
    }
}

/// 노드 강제 차단의 `pdu` 방법이 이 PDU의 콘센트를 끄면 쓰기 계정을 빼거나 다른 PDU를 가리키게 하지 못한다(409
/// `pdu_in_fencing`, 계획 154): 이름이 같아도 다른 PDU면 다른 서버의 콘센트를 끄고 이 노드가 꺼졌다고 하게 된다.
fn check_not_fencing(state: &AppState, name: &str) -> Result<(), ApiError> {
    let (_, hardware) = state.cluster.list::<NodeHardwareSpec>()?;
    for h in &hardware {
        let fed = h
            .spec
            .power
            .as_ref()
            .is_some_and(|p| p.outlets.iter().any(|o| o.pdu == name));
        if fed && crate::node_fence::uses_pdu(state, h.id)? {
            return Err(ApiError::conflict(
                "pdu_in_fencing",
                format!(
                    "power fencing of node {:?} switches outlets of pdu {name:?}; remove its pdu method before you remove the control credential or change the address, protocol, vendor or rack_pdu",
                    h.name
                ),
            ));
        }
    }
    Ok(())
}

fn check(spec: &mut PduSpec) -> Result<(), ApiError> {
    spec.tidy();
    spec.validate().map_err(invalid)
}

// ---- 핸들러 ----

#[utoipa::path(get, path = "/pdus", tag = "pdus",
    responses((status = 200, body = List<Resource<PduSpecView, PduStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_pdus(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
) -> Result<Json<List<PduView>>, ApiError> {
    let (revision, pdus) = state.cluster.list::<PduSpec>()?;
    let items = pdus
        .iter()
        .map(|p| view(&state, p))
        .collect::<Result<_, _>>()?;
    Ok(Json(List { revision, items }))
}

#[utoipa::path(get, path = "/pdus/{key}", tag = "pdus",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<PduSpecView, PduStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_pdu(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<PduView>, ApiError> {
    Ok(Json(view(
        &state,
        &lookup::<PduSpec>(&state.cluster, &key)?,
    )?))
}

/// PDU를 등록한다(201). SNMP는 v3 authPriv(SHA-256 이상·AES)가 기본이고 v2c·SHA-1은 `allow_legacy`가 있어야 한다. Redfish는
/// 서버 인증서 지문이 있어야 한다 — 없으면 재서 409 `untrusted_certificate`(`details.fingerprint`). 연결은 하지 않는다(리더
/// 폴러가 읽고 `status`에 적는다 — 미리 보려면 `/pdus/{key}/test`). 모든 노드가 `pdu-power`를 알아야 한다(409
/// `cluster_upgrading`).
#[utoipa::path(post, path = "/pdus", tag = "pdus",
    request_body = CreateRequest<PduSpec>,
    responses((status = 201, body = Resource<PduSpecView, PduStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 502, body = crate::error::ErrorBody)))]
pub async fn create_pdu(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateRequest<PduSpec>>,
) -> Result<(StatusCode, Json<PduView>), ApiError> {
    require_feature(&state.cluster, PDU_POWER)?;
    check_name(&req.name)?;
    let mut spec = req.spec;
    merge_secrets(&mut spec, None)?;
    spec.tidy();
    require_fingerprint(&state, &spec).await?;
    check(&mut spec)?;
    audit.detail(format!("pdu create {} ({})", req.name, summary(&spec)));
    let mut pdu: Pdu = Resource::new(req.name, spec);
    pdu.labels = req.labels;
    pdu.revision = state.cluster.create(&pdu).await?;
    Ok((StatusCode::CREATED, Json(view(&state, &pdu)?)))
}

/// PDU를 바꾼다(스펙 전체). 빠진 비밀번호는 같은 곳이면 저장된 것을 쓴다 — 프로토콜·주소·SNMP 판·인증·지문·사용자를 바꾸면
/// 다시 줘야 한다(400 `password_required`). 빈 문자열은 지운다. `If-Match`로 revision을 볼 수 있다.
#[utoipa::path(put, path = "/pdus/{key}", tag = "pdus",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = UpdateRequest<PduSpec>,
    responses((status = 200, body = Resource<PduSpecView, PduStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 502, body = crate::error::ErrorBody)))]
pub async fn put_pdu(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateRequest<PduSpec>>,
) -> Result<Json<PduView>, ApiError> {
    require_feature(&state.cluster, PDU_POWER)?;
    let pdu = lookup::<PduSpec>(&state.cluster, &key)?;
    let expected = if_match(&headers)?.unwrap_or(pdu.revision);
    let mut spec = req.spec;
    spec.tidy();
    merge_secrets(&mut spec, Some(&pdu.spec))?;
    require_fingerprint(&state, &spec).await?;
    check(&mut spec)?;
    audit.detail(format!("pdu update {} ({})", pdu.name, summary(&spec)));
    let target = |s: &PduSpec| (s.address.clone(), s.protocol, s.vendor, s.rack_pdu.clone());
    if (pdu.spec.control.is_some() && spec.control.is_none()) || target(&pdu.spec) != target(&spec)
    {
        check_not_fencing(&state, &pdu.name)?;
    }
    state
        .cluster
        .update_spec::<PduSpec>(pdu.id, Some(expected), req.labels, &spec)
        .await?;
    let updated = lookup::<PduSpec>(&state.cluster, &pdu.id.to_string())?;
    Ok(Json(view(&state, &updated)?))
}

/// PDU를 지운다(204). 노드가 그 콘센트를 쓰면 409 `pdu_in_use`.
#[utoipa::path(delete, path = "/pdus/{key}", tag = "pdus",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_pdu(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let pdu = lookup::<PduSpec>(&state.cluster, &key)?;
    audit.detail(format!("pdu delete {}", pdu.name));
    let users = mapped(&state, &pdu.name)?;
    if !users.is_empty() {
        return Err(ApiError::conflict(
            "pdu_in_use",
            format!(
                "pdu {:?} powers node(s) {}; remove the outlet mapping first",
                pdu.name,
                users.keys().cloned().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    state
        .cluster
        .delete::<PduSpec>(pdu.id, if_match(&headers)?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 이 API 노드에서 PDU를 한 번 읽는다(모든 콘센트). 제어 자격 증명이 있으면 그것으로도 한 번 읽어 본다(쓰지는 않는다).
/// PDU마다 5초에 한 번(429 `rate_limited`). 읽지 못하면 502 `pdu_unreachable`(일반 이유만).
#[utoipa::path(post, path = "/pdus/{key}/test", tag = "pdus",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = PduTestResult), (status = "4XX", body = crate::error::ErrorBody),
        (status = 502, body = crate::error::ErrorBody)))]
pub async fn test_pdu(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<PduTestResult>, ApiError> {
    require_feature(&state.cluster, PDU_POWER)?;
    let pdu = lookup::<PduSpec>(&state.cluster, &key)?;
    audit.detail(format!("pdu test {}", pdu.name));
    if !state.pdu.allow(&pdu.id.to_string()) {
        return Err(rate_limited());
    }
    let unreachable = |e: String| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "pdu_unreachable",
            format!("cannot read pdu {:?}: {e}", pdu.name),
        )
    };
    let lock = state.pdu.lock(pdu.id);
    let _guard = lock.lock().await;
    let reading: PduReading = state
        .pdu
        .client(&pdu.spec, false)
        .map_err(invalid)?
        .read(&[])
        .await
        .map_err(unreachable)?;
    let control_ok = match &pdu.spec.control {
        Some(_) => Some(
            state
                .pdu
                .client(&pdu.spec, true)
                .map_err(invalid)?
                .read(&[])
                .await
                .is_ok(),
        ),
        None => None,
    };
    let tested_from = state
        .cluster
        .get::<orbivisor_types::node::NodeSpec>(state.node)?
        .map_or_else(|| state.node.to_string(), |n| n.name);
    Ok(Json(PduTestResult {
        tested_from,
        vendor: reading.vendor,
        model: reading.model,
        outlets: reading.outlets,
        inlet_w: reading.inlet_w,
        control_ok,
    }))
}

/// Redfish PDU 서버 인증서의 SHA-256 지문을 잰다(자격 증명은 보내지 않는다). 주소마다 5초에 한 번.
#[utoipa::path(post, path = "/pdus/probe", tag = "pdus",
    request_body = PduProbeRequest,
    responses((status = 200, body = PduProbeResult), (status = "4XX", body = crate::error::ErrorBody),
        (status = 502, body = crate::error::ErrorBody)))]
pub async fn probe_pdu(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Json(req): Json<PduProbeRequest>,
) -> Result<Json<PduProbeResult>, ApiError> {
    require_feature(&state.cluster, PDU_POWER)?;
    let (host, port) = split_address(req.address.trim()).map_err(invalid)?;
    let port = port.unwrap_or(PduProtocol::Redfish.default_port());
    audit.detail(format!("pdu probe {host}:{port}"));
    if !state.pdu.allow(&format!("probe {host}:{port}")) {
        return Err(rate_limited());
    }
    Ok(Json(PduProbeResult {
        fingerprint: probe(&host, port).await?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> PduSpec {
        serde_json::from_value(serde_json::json!({
            "address": "pdu1.lab", "protocol": "snmp",
            "read": { "user": "orbi", "password": "authpass1", "priv_password": "privpass1" },
            "control": { "user": "orbi-rw", "password": "authpass2", "priv_password": "privpass2" }
        }))
        .unwrap()
    }

    #[test]
    fn keeps_secrets_only_for_the_same_target() {
        let stored = spec();
        let mut new = spec();
        new.read.password = None;
        new.read.priv_password = None;
        new.control.as_mut().unwrap().password = None;
        new.poll_secs = 25;
        merge_secrets(&mut new, Some(&stored)).unwrap();
        assert_eq!(new.read.password.as_deref(), Some("authpass1"));
        assert_eq!(
            new.control.as_ref().unwrap().password.as_deref(),
            Some("authpass2")
        );
        // 주소를 바꾸면 다시 줘야 한다.
        let mut moved = spec();
        moved.address = "evil.example".into();
        moved.read.password = None;
        let e = merge_secrets(&mut moved, Some(&stored)).unwrap_err();
        assert_eq!(e.code, "password_required");
        // 쓰기 사용자만 바꿔도 쓰기 비밀번호는 다시
        let mut other = spec();
        other.control.as_mut().unwrap().user = "admin".into();
        other.control.as_mut().unwrap().password = None;
        assert!(merge_secrets(&mut other, Some(&stored)).is_err());
        // 빈 문자열은 지운다.
        let mut cleared = spec();
        cleared.read.password = Some(String::new());
        merge_secrets(&mut cleared, Some(&stored)).unwrap();
        assert_eq!(cleared.read.password, None);
    }

    #[test]
    fn summaries_carry_no_secrets() {
        let s = summary(&spec());
        assert_eq!(s, "snmp pdu1.lab v3 sha256 auto, control on");
        assert!(!s.contains("pass"));
    }
}
