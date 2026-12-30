//! SAML 영역의 핵심(계획 193 설계 §4): IdP 메타데이터 읽기, 로그인 요청(AuthnRequest) 만들기, 응답 확인, 우리 쪽 메타데이터. 서명과
//! XML은 [`crate::saml_xml`]이 본다. 이름·그룹·조건은 서명을 확인한 바이트에서만 읽는다.

use std::io::Write;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use orbivisor_types::realm::{MAX_SAML_CERTIFICATES, SamlRealm};
use roxmltree::Node;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

use crate::realms::{RealmTestResult, RealmTestStep};
use crate::saml_xml::{
    DS, Reason, VerifyKey, children, escape_attribute, only, parse, text, verified,
};

const PROTOCOL: &str = "urn:oasis:names:tc:SAML:2.0:protocol";
const ASSERTION: &str = "urn:oasis:names:tc:SAML:2.0:assertion";
const METADATA: &str = "urn:oasis:names:tc:SAML:2.0:metadata";
const SUCCESS: &str = "urn:oasis:names:tc:SAML:2.0:status:Success";
const BEARER: &str = "urn:oasis:names:tc:SAML:2.0:cm:bearer";
const TRANSIENT: &str = "urn:oasis:names:tc:SAML:2.0:nameid-format:transient";
const REDIRECT: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect";
const POST: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST";

/// 풀기 전 응답(base64)과 메타데이터의 최대 크기
pub(crate) const MAX_XML: usize = 256 * 1024;
/// IdP와 우리 시계의 차(초)
const CLOCK_SKEW: i64 = 180;
/// 한 사용자의 그룹 최대 수
const MAX_GROUPS: usize = 2_000;

/// 로그인 요청의 id: XML의 ID는 글자나 `_`로 시작해야 한다.
pub(crate) fn request_id(state: &str) -> String {
    format!("_{state}")
}

/// 응답이 답한 요청의 상태 값([`request_id`]의 반대)
pub(crate) fn state_of(request_id: &str) -> &str {
    request_id.strip_prefix('_').unwrap_or_default()
}

/// 로그인 요청을 담은 IdP 주소(HTTP-Redirect 바인딩: DEFLATE → base64 → 쿼리)
pub(crate) fn redirect_url(
    saml: &SamlRealm,
    sp_entity_id: &str,
    acs: &str,
    request_id: &str,
    now: i64,
) -> Result<String, Reason> {
    let attribute = |v: &str| {
        let mut out = String::new();
        escape_attribute(&mut out, v);
        out
    };
    let issued = OffsetDateTime::from_unix_timestamp(now)
        .ok()
        .and_then(|t| t.format(&Rfc3339).ok())
        .ok_or("the clock is out of range")?;
    let xml = format!(
        "<samlp:AuthnRequest xmlns:samlp=\"{PROTOCOL}\" xmlns:saml=\"{ASSERTION}\" ID=\"{}\" \
         Version=\"2.0\" IssueInstant=\"{issued}\" Destination=\"{}\" ProtocolBinding=\"{POST}\" \
         AssertionConsumerServiceURL=\"{}\"><saml:Issuer>{}</saml:Issuer></samlp:AuthnRequest>",
        attribute(request_id),
        attribute(&saml.sso_url),
        attribute(acs),
        attribute(sp_entity_id),
    );
    let mut deflate =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    let packed = deflate
        .write_all(xml.as_bytes())
        .and_then(|()| deflate.finish())
        .map_err(|e| e.to_string())?;
    let mut url = reqwest::Url::parse(&saml.sso_url).map_err(|e| format!("sso_url: {e}"))?;
    url.query_pairs_mut()
        .append_pair("SAMLRequest", &STANDARD.encode(packed));
    Ok(url.into())
}

/// 우리 쪽(SP) 메타데이터. IdP에 이것을 넣으면 entityID와 ACS 주소가 채워진다.
pub(crate) fn sp_metadata(sp_entity_id: &str, acs: &str) -> String {
    let mut entity = String::new();
    escape_attribute(&mut entity, sp_entity_id);
    let mut location = String::new();
    escape_attribute(&mut location, acs);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <md:EntityDescriptor xmlns:md=\"{METADATA}\" entityID=\"{entity}\">\
         <md:SPSSODescriptor AuthnRequestsSigned=\"false\" WantAssertionsSigned=\"true\" \
         protocolSupportEnumeration=\"{PROTOCOL}\">\
         <md:AssertionConsumerService Binding=\"{POST}\" Location=\"{location}\" index=\"0\" isDefault=\"true\"/>\
         </md:SPSSODescriptor></md:EntityDescriptor>\n"
    )
}

/// IdP 메타데이터에서 읽은 값
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct IdpMetadata {
    pub entity_id: String,
    pub sso_url: String,
    /// PEM
    pub certificates: Vec<String>,
}

/// IdP 메타데이터(XML)를 읽는다. 관리자가 준 파일이라 그 서명은 보지 않는다. IdP가 여럿이면 거절한다.
pub(crate) fn idp_metadata(xml: &str) -> Result<IdpMetadata, Reason> {
    if xml.len() > MAX_XML {
        return Err(format!("the metadata is larger than {MAX_XML} bytes"));
    }
    let doc = parse(xml.trim_start_matches('\u{feff}').trim_start())?;
    let mut entities = doc.descendants().filter(|n| {
        n.has_tag_name((METADATA, "EntityDescriptor"))
            && children(*n, METADATA, "IDPSSODescriptor").next().is_some()
    });
    let entity = entities
        .next()
        .ok_or("the metadata has no identity provider (IDPSSODescriptor)")?;
    if entities.next().is_some() {
        return Err("the metadata has more than one identity provider".into());
    }
    let idp = only(entity, METADATA, "IDPSSODescriptor")?;
    let sso_url = children(idp, METADATA, "SingleSignOnService")
        .find(|s| s.attribute("Binding") == Some(REDIRECT))
        .and_then(|s| s.attribute("Location"))
        .ok_or("the identity provider has no HTTP-Redirect sign-in address")?;
    let mut certificates: Vec<String> = Vec::new();
    for key in children(idp, METADATA, "KeyDescriptor")
        .filter(|k| k.attribute("use").is_none_or(|u| u == "signing"))
    {
        for cert in key
            .descendants()
            .filter(|n| n.has_tag_name((DS, "X509Certificate")))
        {
            let pem = pem(&text(cert)?);
            if !certificates.contains(&pem) {
                certificates.push(pem);
            }
        }
    }
    if !(1..=MAX_SAML_CERTIFICATES).contains(&certificates.len()) {
        return Err(format!(
            "the metadata has {} signing certificates; 1-{MAX_SAML_CERTIFICATES} are supported",
            certificates.len()
        ));
    }
    Ok(IdpMetadata {
        entity_id: entity
            .attribute("entityID")
            .unwrap_or_default()
            .trim()
            .to_string(),
        sso_url: sso_url.trim().to_string(),
        certificates,
    })
}

/// base64 본문 → PEM(64자씩)
fn pem(body: &str) -> String {
    let body: Vec<char> = body.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let lines: Vec<String> = body.chunks(64).map(|l| l.iter().collect()).collect();
    format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----",
        lines.join("\n")
    )
}

/// 인증서의 만료 시각(유닉스 초)
pub(crate) fn certificate_expiry(pem: &str) -> Option<i64> {
    let (_, block) = x509_parser::pem::parse_x509_pem(pem.as_bytes()).ok()?;
    let cert = block.parse_x509().ok()?;
    Some(cert.validity().not_after.timestamp())
}

/// 응답과 견줄 값
pub(crate) struct Expect<'a> {
    pub saml: &'a SamlRealm,
    /// 영역 id(우리 쪽 entityID의 기본값)
    pub realm: Uuid,
    /// 로그인을 시작할 때 IdP에 알린 ACS 주소
    pub acs: &'a str,
    pub request_id: &'a str,
    pub now: i64,
}

/// 확인한 로그인
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Login {
    pub name_id: String,
    /// `username_attribute`의 값, 없으면 NameID
    pub username: String,
    pub groups: Vec<String>,
    /// IdP가 그룹 대신 주소를 보냈다(Entra ID는 그룹이 150개를 넘으면 그렇게 한다).
    pub groups_omitted: bool,
    /// 세션이 끝나야 하는 때(유닉스 초, `SessionNotOnOrAfter`)
    pub session_until: Option<i64>,
}

/// 폼의 `SAMLResponse`(base64) → XML
pub(crate) fn decode(value: &str) -> Result<String, Reason> {
    if value.len() > MAX_XML {
        return Err(format!("the response is larger than {MAX_XML} bytes"));
    }
    let compact: String = value.split_ascii_whitespace().collect();
    let xml = STANDARD
        .decode(compact)
        .map_err(|_| "the response is not base64")?;
    String::from_utf8(xml).map_err(|_| "the response is not UTF-8".into())
}

/// 응답이 답한 요청의 id(확인하지 않은 값 — 쿠키와 견주기만 한다). 없으면 IdP에서 시작한 로그인이다.
pub(crate) fn in_response_to(xml: &str) -> Result<Option<String>, Reason> {
    let doc = parse(xml)?;
    let root = doc.root_element();
    if !root.has_tag_name((PROTOCOL, "Response")) {
        return Err("not a SAML 2.0 Response".into());
    }
    Ok(root
        .attribute("InResponseTo")
        .or_else(|| {
            doc.descendants()
                .filter(|n| n.has_tag_name((ASSERTION, "SubjectConfirmationData")))
                .find_map(|n| n.attribute("InResponseTo"))
        })
        .map(str::to_string))
}

/// 응답을 확인하고 사용자를 읽는다.
pub(crate) fn check(xml: &str, expect: &Expect<'_>) -> Result<Login, Reason> {
    let keys = expect
        .saml
        .certificates
        .iter()
        .map(|pem| VerifyKey::from_pem(pem))
        .collect::<Result<Vec<_>, _>>()?;
    let doc = parse(xml)?;
    let root = doc.root_element();
    if !root.has_tag_name((PROTOCOL, "Response")) || root.attribute("Version") != Some("2.0") {
        return Err("not a SAML 2.0 Response".into());
    }
    status(root)?;
    if children(root, ASSERTION, "EncryptedAssertion")
        .next()
        .is_some()
    {
        return Err(
            "the assertion is encrypted; turn off assertion encryption for this application at the identity provider"
                .into(),
        );
    }
    let assertion = only(root, ASSERTION, "Assertion")?;
    // 서명한 쪽의 정규화 바이트를 다시 파싱해 그것만 읽는다.
    if let Some(signed) = verified(&doc, root, &keys)? {
        let doc = parse(&signed)?;
        let root = doc.root_element();
        response_attributes(root, expect)?;
        return read(only(root, ASSERTION, "Assertion")?, expect);
    }
    response_attributes(root, expect)?;
    let signed = verified(&doc, assertion, &keys)?.ok_or(
        "neither the response nor the assertion is signed; turn on signing at the identity provider",
    )?;
    read(parse(&signed)?.root_element(), expect)
}

fn status(root: Node<'_, '_>) -> Result<(), Reason> {
    let status = only(root, PROTOCOL, "Status")?;
    let code = only(status, PROTOCOL, "StatusCode")?;
    let value = code.attribute("Value").unwrap_or_default();
    if value == SUCCESS {
        return Ok(());
    }
    let detail = children(code, PROTOCOL, "StatusCode")
        .next()
        .and_then(|c| c.attribute("Value"))
        .unwrap_or_default();
    let message = children(status, PROTOCOL, "StatusMessage")
        .next()
        .and_then(|m| text(m).ok())
        .unwrap_or_default();
    Err(format!(
        "the identity provider refused the sign-in: {value:?} {detail:?} {message:?}"
    ))
}

/// Response의 칸은 서명 밖일 수 있다. 적혀 있으면 맞아야 하지만, 여기에 기대지는 않는다(같은 값을 Assertion에서 다시 본다).
fn response_attributes(root: Node<'_, '_>, expect: &Expect<'_>) -> Result<(), Reason> {
    if let Some(d) = root.attribute("Destination").filter(|d| *d != expect.acs) {
        return Err(format!(
            "the response is for {d:?}, not for {:?}",
            expect.acs
        ));
    }
    if root
        .attribute("InResponseTo")
        .is_some_and(|id| id != expect.request_id)
    {
        return Err("the response answers another sign-in request".into());
    }
    if let Some(issuer) = children(root, ASSERTION, "Issuer").next() {
        same_issuer(issuer, expect)?;
    }
    Ok(())
}

fn same_issuer(issuer: Node<'_, '_>, expect: &Expect<'_>) -> Result<(), Reason> {
    let issuer = text(issuer)?;
    if issuer.trim() == expect.saml.idp_entity_id {
        Ok(())
    } else {
        Err(format!(
            "the response is from {issuer:?}, but the realm expects {:?}",
            expect.saml.idp_entity_id
        ))
    }
}

/// `xs:dateTime` 속성(유닉스 초)
fn instant(node: Node<'_, '_>, name: &str) -> Result<Option<i64>, Reason> {
    node.attribute(name)
        .map(|v| {
            OffsetDateTime::parse(v.trim(), &Rfc3339)
                .map(|t| t.unix_timestamp())
                .map_err(|_| format!("{name} {v:?} is not a time"))
        })
        .transpose()
}

/// 확인한 Assertion에서 읽는다.
fn read(assertion: Node<'_, '_>, expect: &Expect<'_>) -> Result<Login, Reason> {
    if assertion.attribute("Version") != Some("2.0") {
        return Err("not a SAML 2.0 Assertion".into());
    }
    same_issuer(only(assertion, ASSERTION, "Issuer")?, expect)?;
    conditions(only(assertion, ASSERTION, "Conditions")?, expect)?;

    let subject = only(assertion, ASSERTION, "Subject")?;
    let mut refused = "the assertion has no bearer confirmation".to_string();
    let confirmed = children(subject, ASSERTION, "SubjectConfirmation")
        .filter(|c| c.attribute("Method") == Some(BEARER))
        .any(|c| confirmation(c, expect).map_err(|e| refused = e).is_ok());
    if !confirmed {
        return Err(refused);
    }
    let name_id = only(subject, ASSERTION, "NameID")?;
    if name_id.attribute("Format") == Some(TRANSIENT) {
        return Err(
            "the identity provider sends a transient NameID, which changes at every sign-in; use persistent or emailAddress"
                .into(),
        );
    }
    let name_id = text(name_id)?.trim().to_string();
    if name_id.is_empty() {
        return Err("the NameID is empty".into());
    }

    let mut session_until = None;
    let mut statements = 0;
    for statement in children(assertion, ASSERTION, "AuthnStatement") {
        statements += 1;
        if let Some(until) = instant(statement, "SessionNotOnOrAfter")? {
            if until <= expect.now {
                return Err("the session at the identity provider has ended".into());
            }
            session_until = Some(session_until.map_or(until, |s: i64| s.min(until)));
        }
    }
    if statements == 0 {
        return Err("the assertion does not say that the user signed in (AuthnStatement)".into());
    }

    let attributes: Vec<Node<'_, '_>> = children(assertion, ASSERTION, "AttributeStatement")
        .flat_map(|s| children(s, ASSERTION, "Attribute"))
        .collect();
    let values = |wanted: &str| -> Result<Vec<String>, Reason> {
        attributes
            .iter()
            .filter(|a| {
                a.attribute("Name") == Some(wanted) || a.attribute("FriendlyName") == Some(wanted)
            })
            .flat_map(|a| children(*a, ASSERTION, "AttributeValue"))
            .map(|v| text(v).map(|t| t.trim().to_string()))
            .filter(|v| v.as_ref().map_or(true, |t| !t.is_empty()))
            .collect()
    };
    let username = match &expect.saml.username_attribute {
        None => name_id.clone(),
        Some(name) => {
            let mut found = values(name)?;
            match (found.pop(), found.is_empty()) {
                (Some(one), true) => one,
                (None, _) => {
                    let names: Vec<&str> = attributes
                        .iter()
                        .filter_map(|a| a.attribute("Name"))
                        .collect();
                    return Err(format!(
                        "there is no attribute {name:?} (the response has {names:?})"
                    ));
                }
                _ => return Err(format!("attribute {name:?} has more than one value")),
            }
        }
    };
    let groups = values(&expect.saml.groups_attribute)?;
    if groups.len() > MAX_GROUPS {
        return Err(format!("the user has more than {MAX_GROUPS} groups"));
    }
    let groups_omitted = groups.is_empty()
        && attributes.iter().any(|a| {
            a.attribute("Name")
                .is_some_and(|n| n.ends_with("/claims/groups.link"))
        });
    Ok(Login {
        name_id,
        username,
        groups,
        groups_omitted,
        session_until,
    })
}

fn conditions(node: Node<'_, '_>, expect: &Expect<'_>) -> Result<(), Reason> {
    if instant(node, "NotBefore")?.is_some_and(|t| expect.now + CLOCK_SKEW < t) {
        return Err("the assertion is not valid yet; check the clocks".into());
    }
    if instant(node, "NotOnOrAfter")?.is_some_and(|t| expect.now - CLOCK_SKEW >= t) {
        return Err("the assertion has expired; check the clocks".into());
    }
    let ours = expect.saml.sp_entity_id(expect.realm);
    let mut restricted = false;
    for condition in node.children().filter(|c| c.is_element()) {
        let name = condition.tag_name();
        match (name.namespace(), name.name()) {
            (Some(ASSERTION), "AudienceRestriction") => {
                restricted = true;
                let audiences = children(condition, ASSERTION, "Audience")
                    .map(text)
                    .collect::<Result<Vec<_>, _>>()?;
                if !audiences.iter().any(|a| a.trim() == ours) {
                    return Err(format!(
                        "the response is for {audiences:?}, not for {ours:?}; check the entity ID (audience) at the identity provider"
                    ));
                }
            }
            (Some(ASSERTION), "OneTimeUse" | "ProxyRestriction") => {}
            (_, other) => return Err(format!("condition {other:?} is not supported")),
        }
    }
    if restricted {
        Ok(())
    } else {
        Err("the assertion names no audience".into())
    }
}

fn confirmation(node: Node<'_, '_>, expect: &Expect<'_>) -> Result<(), Reason> {
    let data = only(node, ASSERTION, "SubjectConfirmationData")?;
    match data.attribute("Recipient") {
        Some(r) if r == expect.acs => {}
        r => {
            return Err(format!(
                "the assertion is for recipient {:?}, not for {:?}",
                r.unwrap_or_default(),
                expect.acs
            ));
        }
    }
    if data.attribute("InResponseTo") != Some(expect.request_id) {
        return Err("the assertion answers another sign-in request".into());
    }
    if data.has_attribute("NotBefore") {
        return Err("a bearer confirmation must not have NotBefore".into());
    }
    match instant(data, "NotOnOrAfter")? {
        Some(t) if expect.now - CLOCK_SKEW < t => Ok(()),
        Some(_) => Err("the assertion has expired; check the clocks".into()),
        None => Err("the bearer confirmation has no expiry".into()),
    }
}

/// 영역 시험: 인증서마다의 키와 기한. 노드는 IdP에 연결하지 않으므로(브라우저가 오간다) 여기서 볼 것은 이것뿐이다.
pub(crate) fn test(saml: &SamlRealm) -> RealmTestResult {
    let now = crate::oidc::unix_now();
    let certificates = saml
        .certificates
        .iter()
        .map(|pem| {
            VerifyKey::from_pem(pem)?;
            let until = certificate_expiry(pem).ok_or("the certificate has no expiry")?;
            let day = OffsetDateTime::from_unix_timestamp(until)
                .map(|t| t.date().to_string())
                .unwrap_or_default();
            // 만료된 인증서로 한 서명도 받는다(등록한 키만 믿는다). 다만 IdP가 곧 바꿀 것이므로 알린다.
            Ok(if until <= now {
                format!("expired on {day}")
            } else {
                format!("valid until {day}")
            })
        })
        .collect::<Result<Vec<String>, Reason>>()
        .map(|c| c.join(", "));
    RealmTestResult {
        steps: vec![RealmTestStep {
            name: "certificates".into(),
            ok: certificates.is_ok(),
            message: certificates.unwrap_or_else(|e| e),
        }],
        dn: None,
        groups: Vec::new(),
        role: None,
    }
}

#[cfg(test)]
#[path = "saml_tests.rs"]
mod tests;
