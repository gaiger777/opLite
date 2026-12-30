//! 올린 TLS 인증서 API(계획 178-3 설계 §8.1): `/tls-certificates`. 네트워크 폴더의 객체이고 쓰기는 `network.config`다. 저장하기
//! 전에 사슬과 키가 짝인지 보고, 개인 키는 응답·watch·감사·이력에 내지 않는다. 쓰는 부하 분산기가 있으면 지우지 못한다.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_types::acme::Secret;
use orbivisor_types::authz::Privilege;
use orbivisor_types::lb_proxy::LbCertRef;
use orbivisor_types::node::LB_TLS;
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::tls_certificate::{
    MAX_CHAIN, MAX_KEY, MAX_TLS_CERTIFICATES, TlsCertificate, TlsCertificateSpec,
    TlsCertificateStatus,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::acme::{ari, fmt_time, jws};
use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{CreateRequest, check_name, if_match, lookup};
use crate::state::AppState;

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::bad_request(message).with_code("invalid_tls_certificate")
}

/// 올린 인증서와 거기서 읽은 것
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TlsCertificateView {
    #[serde(flatten)]
    pub certificate: Resource<TlsCertificateSpec, TlsCertificateStatus>,
    /// 인증서의 이름들(SAN)
    pub names: Vec<String>,
    /// 유효 기간의 처음(유닉스 초)
    pub not_before: i64,
    /// 끝나는 때(유닉스 초)
    pub not_after: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TlsCertificateList {
    pub revision: u64,
    pub items: Vec<TlsCertificateView>,
}

/// 개인 키를 뺀 보기
fn view(mut certificate: TlsCertificate) -> TlsCertificateView {
    certificate.spec.key_pem = Secret::default();
    let leaf = ari::leaf(&certificate.spec.chain_pem).ok();
    TlsCertificateView {
        not_before: leaf.as_ref().map_or(0, |l| l.not_before),
        not_after: leaf.as_ref().map_or(0, |l| l.not_after),
        names: leaf.map(|l| l.names).unwrap_or_default(),
        certificate,
    }
}

/// 사슬에서 인증서만 남긴다(사이의 설명 글과, 함께 붙여 넣은 개인 키를 저장하지 않는다).
pub(crate) fn clean_chain(text: &str) -> String {
    let ders = ari::chain_ders(text);
    ders.iter().map(|d| jws::pem("CERTIFICATE", d)).collect()
}

/// 저장할 꼴로 다듬고 본다: 크기, 사슬과 키의 짝, 끝난 날
pub(crate) fn check(spec: &mut TlsCertificateSpec) -> Result<(), ApiError> {
    if spec.chain_pem.len() > MAX_CHAIN || spec.key_pem.expose().len() > MAX_KEY {
        return Err(invalid(format!(
            "chain_pem can be at most {} KiB and key_pem at most {} KiB",
            MAX_CHAIN >> 10,
            MAX_KEY >> 10
        )));
    }
    spec.chain_pem = clean_chain(&spec.chain_pem);
    let leaf = ari::leaf(&spec.chain_pem).map_err(|e| invalid(format!("chain_pem: {e}")))?;
    // HAProxy는 읽지 못하는 중간 인증서가 있으면 그 뒤의 설정을 모두 거절한다.
    for der in ari::chain_ders(&spec.chain_pem) {
        ari::leaf_of_der(&der).map_err(|e| invalid(format!("chain_pem: {e}")))?;
    }
    // 이름은 경보와 터미널에 그대로 나간다.
    let plain = |n: &String| {
        let ok = |b: u8| b.is_ascii_alphanumeric() || b"-._*:".contains(&b);
        n.len() <= 253 && n.bytes().all(ok)
    };
    if !leaf.names.iter().all(plain) {
        return Err(invalid(
            "the certificate names something that is not a host name",
        ));
    }
    let key = spec.key_pem.expose().trim();
    if key.contains("ENCRYPTED") {
        return Err(invalid(
            "key_pem is protected by a passphrase; give the key without one",
        ));
    }
    // 까닭의 글에 올린 것이 섞이지 않게 우리 말로만 답한다.
    orbivisor_peer::tls::check_pair(&spec.chain_pem, key).map_err(|_| {
        invalid(
            "key_pem is not the private key of the first certificate in chain_pem (PEM, RSA, ECDSA or Ed25519)",
        )
    })?;
    if leaf.not_after <= crate::backups::now() as i64 {
        return Err(invalid(format!(
            "the certificate expired at {}",
            fmt_time(leaf.not_after)
        )));
    }
    spec.key_pem = Secret::new(format!("{key}\n"));
    Ok(())
}

/// 볼 수 있는 올린 인증서들. 개인 키는 없다.
#[utoipa::path(get, path = "/tls-certificates", tag = "load-balancers",
    responses((status = 200, body = TlsCertificateList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_tls_certificates(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<TlsCertificateList>, ApiError> {
    let (revision, items) = state.cluster.list::<TlsCertificateSpec>()?;
    let mut items = state.authz.filter(&principal, items)?;
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(TlsCertificateList {
        revision,
        items: items.into_iter().map(view).collect(),
    }))
}

#[utoipa::path(get, path = "/tls-certificates/{key}", tag = "load-balancers",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = TlsCertificateView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_tls_certificate(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<TlsCertificateView>, ApiError> {
    // 경로표가 이 인증서를 읽을 수 있는지 봤다.
    Ok(Json(view(lookup(&state.cluster, &key)?)))
}

/// 인증서를 올린다(201): 폴더의 `network.config`. 사슬과 키가 짝이 아니거나 끝난 인증서면 400 `invalid_tls_certificate`.
#[utoipa::path(post, path = "/tls-certificates", tag = "load-balancers",
    request_body = CreateRequest<TlsCertificateSpec>,
    responses((status = 201, body = TlsCertificateView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_tls_certificate(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateRequest<TlsCertificateSpec>>,
) -> Result<(StatusCode, Json<TlsCertificateView>), ApiError> {
    require_feature(&state.cluster, LB_TLS)?;
    check_name(&req.name)?;
    let mut spec = req.spec;
    state.authz.require_new(
        &principal,
        Privilege::NetworkConfig,
        Kind::TlsCertificate,
        spec.folder,
    )?;
    check(&mut spec)?;
    if state.cluster.list::<TlsCertificateSpec>()?.1.len() >= MAX_TLS_CERTIFICATES {
        return Err(ApiError::conflict(
            "too_many_tls_certificates",
            format!("a cluster can have at most {MAX_TLS_CERTIFICATES} TLS certificates"),
        ));
    }
    let mut cert = Resource::new(req.name, spec);
    cert.labels = req.labels;
    cert.revision = state.cluster.create(&cert).await?;
    let view = view(cert);
    audit.detail(note("create", &view));
    Ok((StatusCode::CREATED, Json(view)))
}

fn note(what: &str, v: &TlsCertificateView) -> String {
    format!(
        "tls-certificate {what} {} ({}, until {})",
        v.certificate.name,
        v.names.join(" "),
        fmt_time(v.not_after)
    )
}

/// 새 인증서(갱신). 사슬과 키를 함께 준다.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TlsCertificatePatch {
    pub chain_pem: String,
    #[schema(write_only)]
    pub key_pem: String,
}

/// 사슬과 키를 바꾼다. 쓰는 부하 분산기는 연결을 끊지 않고 새 인증서로 옮긴다.
#[utoipa::path(patch, path = "/tls-certificates/{key}", tag = "load-balancers",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = TlsCertificatePatch,
    responses((status = 200, body = TlsCertificateView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_tls_certificate(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<TlsCertificatePatch>,
) -> Result<Json<TlsCertificateView>, ApiError> {
    let mut cert = lookup::<TlsCertificateSpec>(&state.cluster, &key)?;
    cert.spec.chain_pem = req.chain_pem;
    cert.spec.key_pem = Secret::new(req.key_pem);
    check(&mut cert.spec)?;
    let names = view(cert.clone()).names;
    let used = LbCertRef::Uploaded(cert.id);
    crate::ceph_s3::check_replaced(&state.cluster, used, &names)?;
    let expected = if_match(&headers)?.unwrap_or(cert.revision);
    cert.revision = state
        .cluster
        .update_spec(cert.id, Some(expected), cert.labels.clone(), &cert.spec)
        .await?;
    let view = view(cert);
    audit.detail(note("update", &view));
    Ok(Json(view))
}

/// 인증서를 지운다(204). 쓰는 부하 분산기가 있으면 409 `certificate_in_use`.
#[utoipa::path(delete, path = "/tls-certificates/{key}", tag = "load-balancers",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_tls_certificate(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let cert = lookup::<TlsCertificateSpec>(&state.cluster, &key)?;
    crate::load_balancers::tls::refuse_used(&state, &principal, LbCertRef::Uploaded(cert.id))?;
    state
        .cluster
        .delete::<TlsCertificateSpec>(cert.id, if_match(&headers)?)
        .await?;
    crate::permissions::drop_orphans(&state.cluster).await;
    audit.detail(format!("tls-certificate delete {}", cert.name));
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (String, String) {
        let c = rcgen::generate_simple_self_signed(["a.example.com".into()]).unwrap();
        (c.cert.pem(), c.signing_key.serialize_pem())
    }

    fn spec(chain: &str, key: &str) -> TlsCertificateSpec {
        TlsCertificateSpec {
            folder: None,
            chain_pem: chain.into(),
            key_pem: Secret::new(key),
        }
    }

    #[test]
    fn only_a_matching_pair_is_stored_and_the_chain_keeps_only_certificates() {
        let (chain, key) = pair();
        // 개인 키까지 사슬 칸에 붙여 넣어도 사슬에는 남지 않는다(사슬은 보기에 나온다).
        let mut ok = spec(&format!("subject=a\r\n{chain}{key}"), &format!("\n{key}"));
        check(&mut ok).unwrap();
        assert_eq!(clean_chain(&chain), ok.chain_pem);
        assert!(!ok.chain_pem.contains("PRIVATE") && !ok.chain_pem.contains("subject"));
        assert_eq!(ok.key_pem.expose(), format!("{}\n", key.trim()));

        let (_, other) = pair();
        for (chain, key) in [
            (chain.as_str(), other.as_str()),
            (chain.as_str(), "MARK"),
            ("", key.as_str()),
        ] {
            let e = check(&mut spec(chain, key)).unwrap_err();
            assert_eq!(e.code, "invalid_tls_certificate");
            assert!(!e.message.contains("MARK"));
        }
        let long = "x".repeat(MAX_CHAIN + 1);
        assert!(check(&mut spec(&long, &key)).is_err());
    }

    #[test]
    fn an_expired_certificate_is_refused_and_the_view_has_no_key() {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(["b.example.com".into()]).unwrap();
        params.not_after = rcgen::date_time_ymd(2020, 1, 1);
        let old = params.self_signed(&key).unwrap().pem();
        let e = check(&mut spec(&old, &key.serialize_pem())).unwrap_err();
        assert!(e.message.contains("expired at 2020-01-01"), "{}", e.message);

        let (chain, key) = pair();
        let v = view(Resource::new("web", spec(&chain, &key)));
        assert_eq!(v.names, ["a.example.com"]);
        assert!(!serde_json::to_string(&v).unwrap().contains("key_pem"));
    }
}
