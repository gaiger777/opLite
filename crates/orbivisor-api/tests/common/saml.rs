//! 시험용 SAML IdP: 우리가 보낸 요청(HTTP-Redirect)을 읽고 서명한 응답을 만든다. 브라우저의 일(쿠키·폼)도 흉내 낸다.

use std::collections::HashMap;
use std::io::Read;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use orbivisor_api::oidc::unix_now;
use reqwest::StatusCode;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::Env;

pub const ENTITY: &str = "https://idp.example/saml";
const DS: &str = "http://www.w3.org/2000/09/xmldsig#";

pub struct SamlIdp {
    key: EcdsaKeyPair,
    pub pem: String,
}

/// 로그인할 사용자와 응답을 비트는 값
#[derive(Clone)]
pub struct Who {
    pub name_id: String,
    pub groups: Vec<String>,
    /// 지금부터 세션이 끝날 때까지(초)
    pub session_secs: Option<i64>,
}

pub fn who(name_id: &str, groups: &[&str]) -> Who {
    Who {
        name_id: name_id.into(),
        groups: groups.iter().map(|g| g.to_string()).collect(),
        session_secs: None,
    }
}

/// 리다이렉트를 따르지 않는 응답 하나
#[derive(Debug)]
pub struct Hop {
    pub status: StatusCode,
    pub location: String,
    pub cookies: Vec<String>,
}

impl Hop {
    /// `name=value`
    pub fn pair(&self, name: &str) -> Option<String> {
        self.cookies
            .iter()
            .find(|c| c.starts_with(&format!("{name}=")))
            .map(|c| c.split(';').next().unwrap().to_string())
    }

    pub async fn of(req: reqwest::RequestBuilder) -> Self {
        let resp = req.send().await.unwrap();
        let text = |v: &reqwest::header::HeaderValue| v.to_str().unwrap().to_string();
        Self {
            status: resp.status(),
            location: resp.headers().get("location").map(text).unwrap_or_default(),
            cookies: resp
                .headers()
                .get_all("set-cookie")
                .iter()
                .map(text)
                .collect(),
        }
    }
}

pub fn browser() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

fn time(at: i64) -> String {
    OffsetDateTime::from_unix_timestamp(at)
        .unwrap()
        .format(&Rfc3339)
        .unwrap()
}

impl SamlIdp {
    pub fn new() -> Self {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let pem = rcgen::CertificateParams::new(vec!["idp".to_string()])
            .unwrap()
            .self_signed(&key)
            .unwrap()
            .pem();
        let key = EcdsaKeyPair::from_pkcs8(
            &ECDSA_P256_SHA256_FIXED_SIGNING,
            &key.serialize_der(),
            &SystemRandom::new(),
        )
        .unwrap();
        Self { key, pem }
    }

    /// IdP가 내려 주는 메타데이터
    pub fn metadata(&self) -> String {
        let cert: String = self
            .pem
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .collect();
        format!(
            r#"<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" entityID="{ENTITY}"><md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol"><md:KeyDescriptor use="signing"><ds:KeyInfo xmlns:ds="{DS}"><ds:X509Data><ds:X509Certificate>{cert}</ds:X509Certificate></ds:X509Data></ds:KeyInfo></md:KeyDescriptor><md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="https://idp.example/sso"/></md:IDPSSODescriptor></md:EntityDescriptor>"#
        )
    }

    /// 메타데이터로 만드는 영역의 본문. opl-admins는 admin, opl-viewers는 viewer
    pub fn realm(&self, name: &str) -> Value {
        json!({
            "name": name,
            "backend": { "kind": "saml", "metadata_xml": self.metadata() },
            "roles": { "groups": [
                { "group": "opl-admins", "role": "admin" },
                { "group": "opl-viewers", "role": "viewer" }
            ] }
        })
    }

    pub async fn add_realm(&self, env: &Env, name: &str) -> Value {
        let (status, body) = env.admin().await.post("/realms", self.realm(name)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body
    }

    /// 로그인 요청에 답하는 응답(base64). `request`가 None이면 IdP에서 시작한 로그인이다.
    pub fn respond(&self, request: Option<&Request>, audience: &str, who: &Who) -> String {
        let now = unix_now();
        let (acs, reply) = match request {
            Some(r) => (r.acs.as_str(), format!(" InResponseTo=\"{}\"", r.id)),
            None => ("https://node/acs", String::new()),
        };
        let groups: String = who
            .groups
            .iter()
            .map(|g| format!("<saml:AttributeValue>{g}</saml:AttributeValue>"))
            .collect();
        let session = who
            .session_secs
            .map(|s| format!(" SessionNotOnOrAfter=\"{}\"", time(now + s)))
            .unwrap_or_default();
        // 정규화된 꼴로 적어 그대로 해시한다.
        let assertion = format!(
            "<saml:Assertion xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" ID=\"a1\" IssueInstant=\"{now_t}\" Version=\"2.0\"><saml:Issuer>{ENTITY}</saml:Issuer>\
             <saml:Subject><saml:NameID>{name}</saml:NameID><saml:SubjectConfirmation Method=\"urn:oasis:names:tc:SAML:2.0:cm:bearer\"><saml:SubjectConfirmationData{reply} NotOnOrAfter=\"{until}\" Recipient=\"{acs}\"></saml:SubjectConfirmationData></saml:SubjectConfirmation></saml:Subject>\
             <saml:Conditions NotBefore=\"{now_t}\" NotOnOrAfter=\"{until}\"><saml:AudienceRestriction><saml:Audience>{audience}</saml:Audience></saml:AudienceRestriction></saml:Conditions>\
             <saml:AuthnStatement AuthnInstant=\"{now_t}\"{session}></saml:AuthnStatement>\
             <saml:AttributeStatement><saml:Attribute Name=\"groups\">{groups}</saml:Attribute></saml:AttributeStatement></saml:Assertion>",
            name = who.name_id,
            now_t = time(now),
            until = time(now + 300),
        );
        let digest = STANDARD.encode(ring::digest::digest(
            &ring::digest::SHA256,
            assertion.as_bytes(),
        ));
        let info = format!(
            "<ds:SignedInfo xmlns:ds=\"{DS}\"><ds:CanonicalizationMethod Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#\"></ds:CanonicalizationMethod>\
             <ds:SignatureMethod Algorithm=\"http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256\"></ds:SignatureMethod>\
             <ds:Reference URI=\"#a1\"><ds:Transforms><ds:Transform Algorithm=\"http://www.w3.org/2000/09/xmldsig#enveloped-signature\"></ds:Transform>\
             <ds:Transform Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#\"></ds:Transform></ds:Transforms>\
             <ds:DigestMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#sha256\"></ds:DigestMethod><ds:DigestValue>{digest}</ds:DigestValue></ds:Reference></ds:SignedInfo>"
        );
        let value = STANDARD.encode(
            self.key
                .sign(&SystemRandom::new(), info.as_bytes())
                .unwrap(),
        );
        let signed = assertion.replacen(
            "</saml:Issuer>",
            &format!(
                "</saml:Issuer><ds:Signature xmlns:ds=\"{DS}\">{info}<ds:SignatureValue>{value}</ds:SignatureValue></ds:Signature>"
            ),
            1,
        );
        STANDARD.encode(format!(
            "<samlp:Response xmlns:samlp=\"urn:oasis:names:tc:SAML:2.0:protocol\" Destination=\"{acs}\" ID=\"r1\"{reply} Version=\"2.0\"><samlp:Status><samlp:StatusCode Value=\"urn:oasis:names:tc:SAML:2.0:status:Success\"/></samlp:Status>{signed}</samlp:Response>"
        ))
    }

    /// 처음부터 끝까지 로그인한다(영역의 기본 entityID).
    pub async fn sign_in(&self, env: &Env, realm: &str, who: &Who) -> Hop {
        self.sign_in_at(&env.base, &audience(env, realm), realm, who)
            .await
    }

    /// `base` 노드에서 로그인한다.
    pub async fn sign_in_at(&self, base: &str, audience: &str, realm: &str, who: &Who) -> Hop {
        let (request, cookie) = start(base, realm).await;
        let response = self.respond(Some(&request), audience, who);
        post_acs(base, realm, Some(&cookie), &response).await
    }

    /// 로그인에 성공해 세션 쿠키(`orbivisor_session=…`)를 얻는다.
    pub async fn signed_in(&self, env: &Env, realm: &str, who: &Who) -> String {
        let hop = self.sign_in(env, realm, who).await;
        assert_eq!(
            (hop.status, hop.location.as_str()),
            (StatusCode::SEE_OTHER, "/"),
            "{hop:?}"
        );
        hop.pair("orbivisor_session").unwrap()
    }
}

/// 영역의 기본 entityID
pub fn audience(env: &Env, realm: &str) -> String {
    let realm = env
        .cluster
        .get_by_name::<orbivisor_types::realm::RealmSpec>(realm)
        .unwrap()
        .unwrap();
    format!("urn:orbivisor:{}", realm.id)
}

/// 우리가 보낸 로그인 요청
pub struct Request {
    pub id: String,
    pub acs: String,
}

/// 로그인을 시작해 IdP에 보낸 요청과 상태 쿠키를 얻는다.
pub async fn start(base: &str, realm: &str) -> (Request, String) {
    let hop = Hop::of(browser().get(format!("{base}/api/v1/auth/saml/{realm}/start"))).await;
    assert_eq!(hop.status, StatusCode::FOUND, "{hop:?}");
    let url = reqwest::Url::parse(&hop.location).unwrap();
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    let packed = STANDARD.decode(&query["SAMLRequest"]).unwrap();
    let mut xml = String::new();
    flate2::read::DeflateDecoder::new(&packed[..])
        .read_to_string(&mut xml)
        .unwrap();
    let attribute = |name: &str| {
        let from = xml.find(&format!(" {name}=\"")).unwrap() + name.len() + 3;
        xml[from..].split('"').next().unwrap().to_string()
    };
    (
        Request {
            id: attribute("ID"),
            acs: attribute("AssertionConsumerServiceURL"),
        },
        hop.pair("orbivisor_saml").unwrap(),
    )
}

/// 브라우저가 IdP의 폼을 보낸다(다른 사이트에서 온 POST).
pub async fn post_acs(base: &str, realm: &str, cookie: Option<&str>, response: &str) -> Hop {
    let mut req = browser()
        .post(format!("{base}/api/v1/auth/saml/{realm}/acs"))
        .header("origin", "https://idp.example")
        .header("sec-fetch-site", "cross-site")
        .form(&[
            ("SAMLResponse", response),
            ("RelayState", "https://evil.example"),
        ]);
    if let Some(cookie) = cookie {
        req = req.header("cookie", cookie);
    }
    Hop::of(req).await
}

pub async fn whoami(env: &Env, cookie: &str) -> (StatusCode, Value) {
    let resp = reqwest::Client::new()
        .get(format!("{}/api/v1/auth/whoami", env.base))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap();
    (resp.status(), resp.json().await.unwrap())
}
