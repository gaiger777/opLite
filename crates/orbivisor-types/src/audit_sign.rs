//! 감사 로그 줄의 노드 키 서명(계획 151-1). 서명은 사슬 칸까지 넣은 줄 `B0`(`sig`·`hash` 없음)를 덮는다:
//! `base64url(ECDSA-P256-SHA256("orbivisor-audit-v1\n" ‖ B0))`. 앞말은 같은 키의 TLS 서명과 섞이지 않게 한다. 인증서는
//! 로그 안의 `audit.signing-key` 항목에서 읽으므로 믿지 않는 입력이다 — 크기와 알고리즘을 먼저 거른다.

use data_encoding::BASE64URL_NOPAD;
use ring::rand::SystemRandom;
use ring::signature::{
    ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA256_FIXED, ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair,
    UnparsedPublicKey,
};
use uuid::Uuid;
use x509_parser::prelude::{FromDer, X509Certificate};
use zeroize::Zeroizing;

/// 서명하는 바이트의 앞말
const DOMAIN: &[u8] = b"orbivisor-audit-v1\n";
/// 서명의 글자 수(r‖s 64바이트의 base64url)
pub const SIGNATURE_LEN: usize = 86;
/// 키 알림에 담는 인증서 PEM의 최대 크기(이름이 많은 노드도 들어간다)
pub const MAX_CERT_PEM: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignError {
    #[error("the certificate is larger than {MAX_CERT_PEM} bytes")]
    TooLarge,
    #[error("not exactly one PEM certificate")]
    NotACertificate,
    #[error("not an ECDSA P-256 key")]
    UnsupportedKey,
    #[error("the private key does not match the certificate")]
    KeyMismatch,
    #[error("the certificate is not signed by the cluster CA")]
    UnknownIssuer,
    #[error("the certificate belongs to another node or purpose")]
    WrongNode,
    #[error("the certificate was not valid at that time")]
    NotValidThen,
    #[error("cannot sign")]
    Sign,
}

/// 사용량 보고서 서명의 앞말(형식 2 — 계획 171)
const REPORT_DOMAIN: &[u8] = b"orbivisor-usage-report-v2\n";

/// 인증서 서명 요청의 앞말(계획 171)
const REQUEST_DOMAIN: &[u8] = b"orbivisor-sign-request-v1\n";

/// 옛 CA가 새 CA에 하는 서명의 앞말
const CA_DOMAIN: &[u8] = b"orbivisor-next-ca-v1\n";

/// OVN 인증서 보증의 앞말(계획 173)
const OVN_PIN_DOMAIN: &[u8] = b"orbivisor-ovn-pin-v1\n";

/// 복구 증명 보고서의 앞말(계획 202)
const PROOF_DOMAIN: &[u8] = b"orbivisor-recovery-proof-v1\n";

fn message(domain: &[u8], body: &[u8]) -> Vec<u8> {
    [domain, body].concat()
}

/// PEM 하나의 DER. 뒤에 다른 것이 있거나 이름표가 다르면 오류
fn single_pem(pem: &str, label: &str) -> Option<Vec<u8>> {
    let (rest, pem) = x509_parser::pem::parse_x509_pem(pem.trim().as_bytes()).ok()?;
    (rest.iter().all(u8::is_ascii_whitespace) && pem.label == label).then_some(pem.contents)
}

/// 노드 키로 줄에 서명한다.
pub struct LineSigner {
    key: EcdsaKeyPair,
    rng: SystemRandom,
    cert_pem: String,
    fingerprint: String,
}

impl LineSigner {
    /// `key_pem`은 PKCS#8 노드 키, `cert_pem`은 그 키의 노드 인증서
    pub fn new(key_pem: &str, cert_pem: &str) -> Result<Self, SignError> {
        let der =
            Zeroizing::new(single_pem(key_pem, "PRIVATE KEY").ok_or(SignError::UnsupportedKey)?);
        let rng = SystemRandom::new();
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &rng)
            .map_err(|_| SignError::UnsupportedKey)?;
        let cert = KeyCert::parse(cert_pem)?;
        if ring::signature::KeyPair::public_key(&key).as_ref() != cert.public_key {
            return Err(SignError::KeyMismatch);
        }
        Ok(Self {
            key,
            rng,
            cert_pem: cert_pem.trim().to_string(),
            fingerprint: cert.fingerprint,
        })
    }

    pub fn sign(&self, body: &[u8]) -> Result<String, SignError> {
        self.sign_as(DOMAIN, body)
    }

    /// 사용량 보고서(형식 2)의 서명. 감사 줄의 서명으로 쓸 수 없게 앞말이 다르다.
    pub fn sign_report(&self, body: &[u8]) -> Result<String, SignError> {
        self.sign_as(REPORT_DOMAIN, body)
    }

    /// 인증서 서명 요청([`crate::ca::SignRequest`])의 서명
    pub fn sign_request(&self, body: &[u8]) -> Result<String, SignError> {
        self.sign_as(REQUEST_DOMAIN, body)
    }

    /// 옛 CA가 새 CA의 지문에 하는 서명(계획 171 §6)
    pub fn sign_ca(&self, body: &[u8]) -> Result<String, SignError> {
        self.sign_as(CA_DOMAIN, body)
    }

    /// OVN 인증서의 보증([`crate::sdn::pin::OvnPin`])
    pub fn sign_ovn_pin(&self, body: &[u8]) -> Result<String, SignError> {
        self.sign_as(OVN_PIN_DOMAIN, body)
    }

    /// 복구 증명 보고서([`crate::recovery_proof::report`])의 서명
    pub fn sign_proof(&self, body: &[u8]) -> Result<String, SignError> {
        self.sign_as(PROOF_DOMAIN, body)
    }

    fn sign_as(&self, domain: &[u8], body: &[u8]) -> Result<String, SignError> {
        let sig = self
            .key
            .sign(&self.rng, &message(domain, body))
            .map_err(|_| SignError::Sign)?;
        Ok(BASE64URL_NOPAD.encode(sig.as_ref()))
    }

    /// 공개 키(SPKI)의 지문 `sha256:<16진수>`. 인증서를 다시 받아도 키가 같으면 같다.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }
}

/// 키 알림에서 읽은 인증서
#[derive(Debug, Clone)]
pub struct KeyCert {
    der: Vec<u8>,
    public_key: Vec<u8>,
    fingerprint: String,
}

impl KeyCert {
    pub fn parse(pem: &str) -> Result<Self, SignError> {
        if pem.len() > MAX_CERT_PEM {
            return Err(SignError::TooLarge);
        }
        let der = single_pem(pem, "CERTIFICATE").ok_or(SignError::NotACertificate)?;
        let (rest, cert) =
            X509Certificate::from_der(&der).map_err(|_| SignError::NotACertificate)?;
        if !rest.is_empty() {
            return Err(SignError::NotACertificate);
        }
        let spki = cert.public_key();
        let public_key = spki.subject_public_key.data.to_vec();
        // 압축하지 않은 P-256 점
        if public_key.len() != 65 || public_key[0] != 4 || !is_p256(spki) {
            return Err(SignError::UnsupportedKey);
        }
        let fingerprint = format!("sha256:{}", crate::audit_chain::sha256_hex(spki.raw));
        Ok(Self {
            public_key,
            fingerprint,
            der,
        })
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// `sig`가 이 키로 `body`에 한 서명인지
    pub fn verify(&self, body: &[u8], sig: &str) -> bool {
        self.verify_as(DOMAIN, body, sig)
    }

    /// `sig`가 이 키로 사용량 보고서 `body`에 한 서명인지
    pub fn verify_report(&self, body: &[u8], sig: &str) -> bool {
        self.verify_as(REPORT_DOMAIN, body, sig)
    }

    /// `sig`가 이 키로 인증서 서명 요청 `body`에 한 서명인지
    pub fn verify_request(&self, body: &[u8], sig: &str) -> bool {
        self.verify_as(REQUEST_DOMAIN, body, sig)
    }

    /// `sig`가 이 키(옛 CA)로 새 CA의 지문 `body`에 한 서명인지
    pub fn verify_ca(&self, body: &[u8], sig: &str) -> bool {
        self.verify_as(CA_DOMAIN, body, sig)
    }

    /// `sig`가 이 키로 OVN 인증서 `body`를 보증한 서명인지
    pub fn verify_ovn_pin(&self, body: &[u8], sig: &str) -> bool {
        self.verify_as(OVN_PIN_DOMAIN, body, sig)
    }

    /// `sig`가 이 키로 복구 증명 보고서 `body`에 한 서명인지
    pub fn verify_proof(&self, body: &[u8], sig: &str) -> bool {
        self.verify_as(PROOF_DOMAIN, body, sig)
    }

    fn verify_as(&self, domain: &[u8], body: &[u8], sig: &str) -> bool {
        BASE64URL_NOPAD.decode(sig.as_bytes()).is_ok_and(|sig| {
            UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &self.public_key)
                .verify(&message(domain, body), &sig)
                .is_ok()
        })
    }

    /// 이 인증서를 클러스터 CA가 노드에게(`node`를 알면 그 노드에게) 냈고 `at_ms`(유닉스 밀리초)에 유효했는지. OVN 전용
    /// 인증서는 CN이 노드 id여도 OU가 있어 받지 않는다. 인증서를 낸 CA의 지문(`sha256:<16진수>`)을 돌려준다 — `ca_pem`에 여럿이 있을 수
    /// 있으므로, 사람에게 보일 지문은 `ca_pem`을 다시 읽지 말고 이것을 쓴다.
    pub fn trusted(
        &self,
        ca_pem: &str,
        node: Option<Uuid>,
        at_ms: u64,
    ) -> Result<String, SignError> {
        let (_, cert) =
            X509Certificate::from_der(&self.der).map_err(|_| SignError::NotACertificate)?;
        let issued = |ca: &X509Certificate| {
            is_p256(ca.public_key())
                && cert.issuer() == ca.subject()
                && UnparsedPublicKey::new(
                    &ECDSA_P256_SHA256_ASN1,
                    &ca.public_key().subject_public_key.data,
                )
                .verify(cert.tbs_certificate.as_ref(), &cert.signature_value.data)
                .is_ok()
        };
        // CA를 교체하는 동안에는 둘이다.
        let ours = x509_parser::pem::Pem::iter_from_buffer(ca_pem.as_bytes())
            .filter_map(Result::ok)
            .find(|pem| pem.label == "CERTIFICATE" && pem.parse_x509().is_ok_and(|ca| issued(&ca)));
        let Some(ca) = ours else {
            return Err(SignError::UnknownIssuer);
        };
        let cn = cert
            .subject()
            .iter_common_name()
            .next()
            .and_then(|cn| Uuid::try_parse(cn.as_str().ok()?).ok());
        if cert.subject().iter_organizational_unit().next().is_some()
            || cn.is_none()
            || node.is_some_and(|n| cn != Some(n))
        {
            return Err(SignError::WrongNode);
        }
        let at = (at_ms / 1000) as i64;
        let validity = cert.validity();
        if at < validity.not_before.timestamp() || at > validity.not_after.timestamp() {
            return Err(SignError::NotValidThen);
        }
        Ok(format!(
            "sha256:{}",
            crate::audit_chain::sha256_hex(&ca.contents)
        ))
    }
}

/// 키 종류가 EC이고 곡선이 P-256인지
fn is_p256(spki: &x509_parser::x509::SubjectPublicKeyInfo<'_>) -> bool {
    use x509_parser::oid_registry::{OID_EC_P256, OID_KEY_TYPE_EC_PUBLIC_KEY};
    spki.algorithm.algorithm == OID_KEY_TYPE_EC_PUBLIC_KEY
        && spki
            .algorithm
            .parameters
            .as_ref()
            .and_then(|p| p.as_oid().ok())
            .is_some_and(|curve| curve == OID_EC_P256)
}

#[cfg(test)]
pub(crate) mod testing {
    use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
    use uuid::Uuid;

    use super::LineSigner;

    pub(crate) struct Ca {
        pub pem: String,
        issuer: Issuer<'static, KeyPair>,
    }

    pub(crate) fn ca() -> Ca {
        let key = KeyPair::generate().unwrap();
        let mut p = CertificateParams::default();
        p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        p.distinguished_name.push(DnType::CommonName, "test CA");
        let pem = p.self_signed(&key).unwrap().pem();
        Ca {
            pem,
            issuer: Issuer::new(p, key),
        }
    }

    impl Ca {
        /// `node`의 새 키와 인증서(`from`~`to`초에 유효, `ou`가 있으면 넣음)
        pub(crate) fn node(&self, node: Uuid, from: i64, to: i64, ou: Option<&str>) -> LineSigner {
            let key = KeyPair::generate().unwrap();
            let mut p = CertificateParams::default();
            p.distinguished_name
                .push(DnType::CommonName, node.to_string());
            if let Some(ou) = ou {
                p.distinguished_name
                    .push(DnType::OrganizationalUnitName, ou);
            }
            p.not_before = time::OffsetDateTime::from_unix_timestamp(from).unwrap();
            p.not_after = time::OffsetDateTime::from_unix_timestamp(to).unwrap();
            let cert = p.signed_by(&key, &self.issuer).unwrap().pem();
            LineSigner::new(&key.serialize_pem(), &cert).unwrap()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::ca;
    use super::*;

    #[test]
    fn a_signature_verifies_only_for_its_bytes_and_key() {
        let (ca, node) = (ca(), Uuid::now_v7());
        let (a, b) = (ca.node(node, 0, 100, None), ca.node(node, 0, 100, None));
        let sig = a.sign(b"{\"seq\":1}").unwrap();
        assert_eq!(sig.len(), SIGNATURE_LEN);
        let cert = KeyCert::parse(a.cert_pem()).unwrap();
        assert_eq!(cert.fingerprint(), a.fingerprint());
        assert!(cert.verify(b"{\"seq\":1}", &sig));
        assert!(!cert.verify(b"{\"seq\":2}", &sig));
        assert!(!cert.verify(b"{\"seq\":1}", "x"));
        assert!(
            !KeyCert::parse(b.cert_pem())
                .unwrap()
                .verify(b"{\"seq\":1}", &sig)
        );
    }

    #[test]
    fn only_a_node_certificate_of_the_ca_is_trusted_while_it_was_valid() {
        let (one, node) = (ca(), Uuid::now_v7());
        let cert = KeyCert::parse(one.node(node, 10, 100, None).cert_pem()).unwrap();
        let issuer = cert.trusted(&one.pem, Some(node), 50_000).unwrap();
        assert_eq!(cert.trusted(&one.pem, None, 50_000), Ok(issuer.clone()));
        // 다른 PEM 읽개가 건너뛰는 이름으로 CA를 끼워 넣어도, 지문은 이 인증서를 낸 CA의 것이다.
        let hidden = one.pem.replace("CERTIFICATE-", "CERTIFICATE-X-");
        let mixed = format!("{}{hidden}", ca().pem);
        assert_eq!(cert.trusted(&mixed, None, 50_000), Ok(issuer));
        for at in [9_000, 101_000] {
            assert_eq!(
                cert.trusted(&one.pem, Some(node), at),
                Err(SignError::NotValidThen)
            );
        }
        assert_eq!(
            cert.trusted(&one.pem, Some(Uuid::now_v7()), 50_000),
            Err(SignError::WrongNode)
        );
        // 이름이 같은 다른 CA
        assert_eq!(
            cert.trusted(&ca().pem, Some(node), 50_000),
            Err(SignError::UnknownIssuer)
        );
        let ovn =
            KeyCert::parse(one.node(node, 10, 100, Some("orbivisor-ovn")).cert_pem()).unwrap();
        assert_eq!(
            ovn.trusted(&one.pem, Some(node), 50_000),
            Err(SignError::WrongNode)
        );
    }

    #[test]
    fn untrusted_certificate_text_is_bounded() {
        let pem = ca()
            .node(Uuid::now_v7(), 0, 100, None)
            .cert_pem()
            .to_string();
        let big = format!("{pem}\n{}", " ".repeat(MAX_CERT_PEM));
        assert_eq!(KeyCert::parse(&big).unwrap_err(), SignError::TooLarge);
        assert_eq!(
            KeyCert::parse(&format!("{pem}\n{pem}")).unwrap_err(),
            SignError::NotACertificate
        );
        assert_eq!(
            KeyCert::parse("junk").unwrap_err(),
            SignError::NotACertificate
        );
        let rsa_or_other = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
        let ed = rcgen::CertificateParams::default()
            .self_signed(&rsa_or_other)
            .unwrap()
            .pem();
        assert_eq!(KeyCert::parse(&ed).unwrap_err(), SignError::UnsupportedKey);
    }
}
