//! 클러스터 CA와 노드 인증서.
//!
//! 노드는 자기 키를 직접 만들고 CSR만 보낸다. CA를 가진 노드는 CSR에서 공개키만 쓰고, 이름과 용도와
//! 기간은 스스로 정해 서명한다(CSR이 CA 권한을 요청해도 따르지 않는다). 노드 인증서의 CN은 노드 id다.

pub mod bundle;
pub mod lock;
pub mod ovn_pin;
pub mod request;
pub mod rotation;

use std::fmt;
use std::io::Write;
use std::net::IpAddr;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use orbivisor_types::cluster::ClusterSpec;
use rcgen::{
    BasicConstraints, CertificateParams, CertificateSigningRequestParams, DnType,
    ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose, PublicKeyData, SerialNumber,
};
use rustls_pki_types::CertificateDer;
use rustls_pki_types::pem::PemObject;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use x509_parser::extensions::GeneralName;

/// CA 인증서의 유효 기간(일)
const CA_DAYS: i64 = 365 * 20;
/// 노드 인증서의 유효 기간(일). macOS는 유효 기간이 825일을 넘는 TLS 서버 인증서를 거부한다
/// (시작 하루 전부터 유효하므로 하루를 뺀다). 만료 전에 갱신해야 한다.
const NODE_DAYS: i64 = 824;

/// API 인증서([`api_cert`])의 CN
pub const API_CERT_CN: &str = "orbivisor-api";

/// OVN 전용 인증서([`ovn_tls`])의 OU. CN은 노드 id(OVN SB RBAC가 chassis 이름과 맞춰 본다)이지만 이 OU가 있으면
/// [`node_id_of`]가 None이라 노드 간 mTLS(peer)에 쓸 수 없다(계획 79 리뷰 1 — RHEL은 OVS 사용자가 이 키를 읽는다).
pub const OVN_CERT_OU: &str = "orbivisor-ovn";
/// OVN 전용 인증서가 이만큼(일) 안에 끝나면 새로 받는다.
const OVN_RENEW_DAYS: i64 = 30;

/// 데이터 디렉터리 아래 노드 TLS 자료를 두는 디렉터리
pub const PKI_DIR: &str = "pki";
const CA_FILE: &str = "ca.crt";
const CERT_FILE: &str = "node.crt";
const KEY_FILE: &str = "node.key";
/// API 인증서와 키를 함께 두는 파일(짝이 어긋나지 않게 하나로)
const API_FILE: &str = "api.pem";
/// S3 게이트웨이(계획 195)의 인증서와 키. 클러스터 CA가 낸 것만 여기 둔다.
const S3_FILE: &str = "s3.pem";
/// 합류 묶음이 알려 준 클러스터 태그
const TAG_FILE: &str = "cluster-tag";
/// 새 인증서를 기다리는 키(`pending-<쓰임>.key`)
const PENDING_NODE_KEY: &str = "pending-node.key";
const PENDING_API_KEY: &str = "pending-api.key";
const PENDING_S3_KEY: &str = "pending-s3.key";
/// 노드·API 인증서를 만료 며칠 전부터 다시 받는지
const RENEW_DAYS: i64 = 60;
const KEY_BEGIN: &str = "-----BEGIN PRIVATE KEY-----";

#[derive(Debug, thiserror::Error)]
pub enum PkiError {
    #[error("certificate: {0}")]
    Cert(#[from] rcgen::Error),
    #[error("invalid PEM: {0}")]
    Pem(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// 클러스터 CA
pub struct ClusterCa {
    pub cert_pem: String,
    pub key_pem: String,
}

impl fmt::Debug for ClusterCa {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClusterCa").finish_non_exhaustive()
    }
}

impl ClusterCa {
    /// 새 CA를 만든다(ECDSA P-256). 이름에 무작위 꼬리를 붙인다: 교체하는 동안 이름이 같은 CA 둘을 함께 믿으면 OpenSSL과
    /// GnuTLS가 한쪽이 낸 인증서를 거절한다(계획 171 §6).
    pub fn generate(cluster_name: &str) -> Result<Self, PkiError> {
        let mut tail = [0u8; 4];
        getrandom::fill(&mut tail).expect("system random source");
        let tail = u32::from_be_bytes(tail);
        Self::generate_named(&format!("Orbivisor cluster {cluster_name} CA {tail:08x}"))
    }

    /// 클러스터의 OVN 전용 CA를 만든다(계획 79 리뷰 2). 노드 간 통신·QEMU는 이 CA를 믿지 않는다.
    pub fn generate_ovn(cluster_name: &str) -> Result<Self, PkiError> {
        Self::generate_named(&format!("Orbivisor cluster {cluster_name} OVN CA"))
    }

    fn generate_named(common_name: &str) -> Result<Self, PkiError> {
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params
            .distinguished_name
            .push(DnType::CommonName, common_name);
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        set_validity(&mut params, CA_DAYS);
        params.serial_number = Some(random_serial());
        let cert = params.self_signed(&key)?;
        Ok(Self {
            cert_pem: cert.pem(),
            key_pem: key.serialize_pem(),
        })
    }

    /// 노드의 CSR에 서명한다. `sans`는 노드에 닿는 호스트 이름과 IP다.
    pub fn sign_node(
        &self,
        csr_pem: &str,
        node: Uuid,
        sans: &[String],
    ) -> Result<String, PkiError> {
        self.sign(
            csr_pem,
            &node.to_string(),
            None,
            sans,
            vec![
                ExtendedKeyUsagePurpose::ServerAuth,
                ExtendedKeyUsagePurpose::ClientAuth,
            ],
        )
    }

    /// OVN 전용 CSR에 서명한다: CN은 노드 id, OU는 [`OVN_CERT_OU`](peer가 받지 않는다), 서버·클라이언트 인증(중앙
    /// OVSDB가 서버, ovn-controller·Raft가 클라이언트)
    pub fn sign_ovn(&self, csr_pem: &str, node: Uuid, sans: &[String]) -> Result<String, PkiError> {
        self.sign(
            csr_pem,
            &node.to_string(),
            Some(OVN_CERT_OU),
            sans,
            vec![
                ExtendedKeyUsagePurpose::ServerAuth,
                ExtendedKeyUsagePurpose::ClientAuth,
            ],
        )
    }

    /// 외부 API의 CSR에 서명한다. 서버 인증만 되고 CN은 노드 id가 아니므로([`API_CERT_CN`]) 키가 새어도 노드
    /// 간 mTLS에 쓸 수 없다.
    pub fn sign_api(&self, csr_pem: &str, sans: &[String]) -> Result<String, PkiError> {
        self.sign(
            csr_pem,
            API_CERT_CN,
            None,
            sans,
            vec![ExtendedKeyUsagePurpose::ServerAuth],
        )
    }

    fn sign(
        &self,
        csr_pem: &str,
        common_name: &str,
        unit: Option<&str>,
        sans: &[String],
        extended_key_usages: Vec<ExtendedKeyUsagePurpose>,
    ) -> Result<String, PkiError> {
        let csr = CertificateSigningRequestParams::from_pem(csr_pem)?;
        let mut params = CertificateParams::new(sans.to_vec())?;
        params
            .distinguished_name
            .push(DnType::CommonName, common_name);
        if let Some(unit) = unit {
            params
                .distinguished_name
                .push(DnType::OrganizationalUnitName, unit);
        }
        // QEMU 8.2(GnuTLS)는 키 용도가 critical이면 마이그레이션 TLS에 keyEncipherment도 요구한다.
        params.key_usages = vec![
            KeyUsagePurpose::DigitalSignature,
            KeyUsagePurpose::KeyEncipherment,
        ];
        params.extended_key_usages = extended_key_usages;
        set_validity(&mut params, NODE_DAYS);
        params.serial_number = Some(random_serial());
        let issuer = Issuer::from_ca_cert_pem(&self.cert_pem, KeyPair::from_pem(&self.key_pem)?)?;
        let cert = CertificateSigningRequestParams {
            params,
            public_key: csr.public_key,
        }
        .signed_by(&issuer)?;
        Ok(cert.pem())
    }
}

/// 하루 전부터 `days`일 뒤까지 유효하다. 노드 시계가 조금 어긋나도 바로 쓸 수 있다.
fn set_validity(params: &mut CertificateParams, days: i64) {
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(days);
}

/// 무작위 128비트 일련번호. 같은 키에 두 번 서명해도 일련번호가 겹치지 않는다. 맨 윗비트를 지워 양수로
/// 만든다(RFC 5280).
fn random_serial() -> SerialNumber {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("system random source");
    bytes[0] &= 0x7f;
    SerialNumber::from_slice(&bytes)
}

/// 노드 키와 CSR(PEM)을 만든다. 이름은 서명하는 쪽이 정하므로 CSR에는 넣지 않는다.
pub fn node_key_and_csr() -> Result<(String, String), PkiError> {
    let key = KeyPair::generate()?;
    let csr = CertificateParams::default().serialize_request(&key)?;
    Ok((key.serialize_pem(), csr.pem()?))
}

/// 이미 있는 노드 키(PEM)의 CSR(PEM). 같은 키로 인증서를 다시 받을 때(이름을 더할 때) 쓴다.
pub fn csr_for_key(key_pem: &str) -> Result<String, PkiError> {
    let key = KeyPair::from_pem(key_pem)?;
    Ok(CertificateParams::default()
        .serialize_request(&key)?
        .pem()?)
}

/// PEM의 첫 인증서
pub fn first_cert(pem: &str) -> Result<CertificateDer<'static>, PkiError> {
    CertificateDer::from_pem_slice(pem.as_bytes()).map_err(|e| PkiError::Pem(e.to_string()))
}

/// PEM의 모든 인증서. 하나도 없으면 오류다.
pub fn certs(pem: &str) -> Result<Vec<CertificateDer<'static>>, PkiError> {
    let certs = CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| PkiError::Pem(e.to_string()))?;
    if certs.is_empty() {
        return Err(PkiError::Pem("no certificate".into()));
    }
    Ok(certs)
}

/// 인증서(PEM)의 SHA-256 지문. `sha256:<16진수>` 형식이다. 노드가 합류할 때 CA를 확인하는 데 쓴다.
pub fn fingerprint(cert_pem: &str) -> Result<String, PkiError> {
    let der = first_cert(cert_pem)?;
    Ok(format!("sha256:{}", hex::encode(Sha256::digest(&der))))
}

/// 클러스터 태그의 길이(16진수 글자 수)
const TAG_LEN: usize = 12;

/// 클러스터 id(`sha256:<16진수>`): 굳힌 값, 없으면 지금 CA의 지문. TLS로 고정할 지문이 아니다 — CA를 교체하면 둘이 다르다.
pub fn cluster_identity(spec: &ClusterSpec) -> Result<String, PkiError> {
    match &spec.identity {
        Some(id) => Ok(id.clone()),
        None => fingerprint(&spec.ca_cert_pem),
    }
}

/// 클러스터 태그: 굳힌 값, 없으면 지금 CA 지문(16진수)의 앞 12자
pub fn cluster_tag(spec: &ClusterSpec) -> Result<String, PkiError> {
    match &spec.tag {
        Some(tag) => Ok(tag.clone()),
        None => ca_tag(&spec.ca_cert_pem),
    }
}

/// CA 인증서(PEM) 지문(16진수)의 앞 12자
pub fn ca_tag(ca_pem: &str) -> Result<String, PkiError> {
    let fingerprint = fingerprint(ca_pem)?;
    let hex = fingerprint.trim_start_matches("sha256:");
    Ok(hex[..TAG_LEN].to_string())
}

/// 인증서(PEM)의 키 용도가 keyEncipherment를 허용하는지(키 용도 확장이 없으면 허용). 계획 20 전에
/// 서명한 노드 인증서에는 없다. QEMU 8.2(GnuTLS)의 마이그레이션 TLS는 그것을 요구한다.
pub fn allows_key_encipherment(cert_pem: &str) -> Result<bool, PkiError> {
    let der = first_cert(cert_pem)?;
    let (_, cert) =
        x509_parser::parse_x509_certificate(&der).map_err(|e| PkiError::Pem(e.to_string()))?;
    match cert.key_usage() {
        Ok(Some(usage)) => Ok(usage.value.key_encipherment()),
        Ok(None) => Ok(true),
        Err(e) => Err(PkiError::Pem(e.to_string())),
    }
}

/// 인증서(PEM)의 대체 이름(DNS 이름과 IP)을 인증서에 적힌 순서대로 돌려준다.
pub fn cert_names(cert_pem: &str) -> Result<Vec<String>, PkiError> {
    let der = first_cert(cert_pem)?;
    let (_, cert) =
        x509_parser::parse_x509_certificate(&der).map_err(|e| PkiError::Pem(e.to_string()))?;
    let sans = cert
        .subject_alternative_name()
        .map_err(|e| PkiError::Pem(e.to_string()))?;
    let mut names = Vec::new();
    for name in sans.iter().flat_map(|s| &s.value.general_names) {
        match name {
            GeneralName::DNSName(dns) => names.push(dns.to_string()),
            GeneralName::IPAddress(bytes) => {
                if let Ok(v4) = <[u8; 4]>::try_from(*bytes) {
                    names.push(IpAddr::from(v4).to_string());
                } else if let Ok(v6) = <[u8; 16]>::try_from(*bytes) {
                    names.push(IpAddr::from(v6).to_string());
                }
            }
            _ => {}
        }
    }
    Ok(names)
}

/// 외부 API 인증서와 키(PEM)를 새로 만든다. 이름은 노드 인증서의 이름에 `extra`를 더한 것이다(겹친 것은
/// 하나로). 서버 인증만 되고 노드 id를 담지 않는다([`ClusterCa::sign_api`]). 노드 간 mTLS는 노드 인증서를
/// 그대로 쓴다.
pub fn api_cert(
    ca: &ClusterCa,
    node_cert_pem: &str,
    extra: &[String],
) -> Result<(String, String), PkiError> {
    let mut names = cert_names(node_cert_pem)?;
    for name in extra {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    let (key_pem, csr) = node_key_and_csr()?;
    Ok((ca.sign_api(&csr, &names)?, key_pem))
}

/// S3 게이트웨이(계획 195)의 인증서와 키를 새로 만든다. API 인증서와 같은 꼴이지만 이름은 `names`뿐이다: 노드의 이름을 넣지 않는다.
pub fn s3_cert(ca: &ClusterCa, names: &[String]) -> Result<ApiTls, PkiError> {
    let (key_pem, csr) = node_key_and_csr()?;
    Ok(ApiTls {
        cert_pem: ca.sign_api(&csr, names)?,
        key_pem,
    })
}

/// 노드 인증서(DER)의 CN에 담긴 노드 id. OVN 전용 인증서(OU [`OVN_CERT_OU`])는 CN이 노드 id여도 None이다.
pub fn node_id_of(cert_der: &[u8]) -> Option<Uuid> {
    let (_, cert) = x509_parser::parse_x509_certificate(cert_der).ok()?;
    if cert
        .subject()
        .iter_organizational_unit()
        .any(|ou| ou.as_str().ok() == Some(OVN_CERT_OU))
    {
        return None;
    }
    let cn = cert.subject().iter_common_name().next()?;
    Uuid::try_parse(cn.as_str().ok()?).ok()
}

/// `cert_pem`이 `ca_pem`의 CA가 노드 `node`에게 낸 노드 인증서인지(서명과 CN. 기간은 보지 않는다)
pub fn signed_node_cert(ca_pem: &str, cert_pem: &str, node: Uuid) -> bool {
    signed_as(ca_pem, cert_pem, |der| node_id_of(der) == Some(node))
}

/// `cert_pem`이 `ca_pem`의 CA가 낸 API 인증서인지
pub fn signed_api_cert(ca_pem: &str, cert_pem: &str) -> bool {
    signed_as(ca_pem, cert_pem, |der| {
        x509_parser::parse_x509_certificate(der).is_ok_and(|(_, cert)| {
            let mut names = cert.subject().iter_common_name();
            names.next().and_then(|cn| cn.as_str().ok()) == Some(API_CERT_CN)
        })
    })
}

fn signed_as(ca_pem: &str, cert_pem: &str, subject: impl Fn(&[u8]) -> bool) -> bool {
    let signed = || -> Option<bool> {
        let (der, ca_der) = (first_cert(cert_pem).ok()?, first_cert(ca_pem).ok()?);
        let (_, cert) = x509_parser::parse_x509_certificate(&der).ok()?;
        let (_, ca) = x509_parser::parse_x509_certificate(&ca_der).ok()?;
        Some(
            subject(&der)
                && cert.issuer() == ca.subject()
                && cert.verify_signature(Some(ca.public_key())).is_ok(),
        )
    };
    signed().unwrap_or(false)
}

/// 노드 인증서에 넣을 이름: 노드에 닿는 호스트들(겹친 것은 하나로)과 이 노드 자신
pub fn node_names(hosts: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for host in hosts
        .iter()
        .copied()
        .chain(["localhost", "127.0.0.1", "::1"])
    {
        if !names.iter().any(|n| n == host) {
            names.push(host.to_string());
        }
    }
    names
}

/// 새 OVN 인증서와 키(PEM): `ca`(OVN CA — 옮기는 동안은 클러스터 CA)가 내고, CN은 노드 id, OU [`OVN_CERT_OU`], 이름은 노드
/// 인증서와 같다(Orbivisor의 OVSDB 클라이언트가 중앙의 이름을 본다).
pub fn ovn_cert(
    ca: &ClusterCa,
    node_cert_pem: &str,
    node: Uuid,
) -> Result<(String, String), PkiError> {
    let (key_pem, csr) = node_key_and_csr()?;
    Ok((
        ca.sign_ovn(&csr, node, &cert_names(node_cert_pem)?)?,
        key_pem,
    ))
}

/// 개인 키(PEM)가 인증서(PEM)의 공개 키와 짝인지. 둘 중 하나라도 읽지 못하면 None
pub(crate) fn key_matches(cert_pem: &str, key_pem: &str) -> Option<bool> {
    let der = first_cert(cert_pem).ok()?;
    let (_, cert) = x509_parser::parse_x509_certificate(&der).ok()?;
    let key = KeyPair::from_pem(key_pem).ok()?;
    Some(key.subject_public_key_info() == cert.public_key().raw)
}

/// `cert_pem`·`key_pem`이 이 노드의 쓸 만한 OVN 인증서인지: `issuer_pem`(CA)이 서명했고(서명 확인), OU [`OVN_CERT_OU`],
/// CN `node`, 이름이 노드 인증서(`node_cert_pem`)와 같고, [`OVN_RENEW_DAYS`]일 넘게 남았고, 키가 맞는다. 아니면(옛 판이 둔
/// 노드 인증서 사본·다른 CA·이름 더함·곧 끝남) 새로 받는다.
pub fn ovn_cert_fits(
    cert_pem: &str,
    key_pem: &str,
    issuer_pem: &str,
    node_cert_pem: &str,
    node: Uuid,
) -> bool {
    let fits = || -> Option<bool> {
        let der = first_cert(cert_pem).ok()?;
        let (_, cert) = x509_parser::parse_x509_certificate(&der).ok()?;
        let ca_der = first_cert(issuer_pem).ok()?;
        let (_, ca) = x509_parser::parse_x509_certificate(&ca_der).ok()?;
        let ovn = cert
            .subject()
            .iter_organizational_unit()
            .any(|ou| ou.as_str().ok() == Some(OVN_CERT_OU));
        let cn = cert.subject().iter_common_name().next()?.as_str().ok()?;
        let left = cert.validity().not_after.timestamp()
            - time::OffsetDateTime::now_utc().unix_timestamp();
        let mut want = cert_names(node_cert_pem).ok()?;
        let mut names = cert_names(cert_pem).ok()?;
        want.sort();
        names.sort();
        Some(
            ovn && cn == node.to_string()
                && cert.issuer() == ca.subject()
                && cert.verify_signature(Some(ca.public_key())).is_ok()
                && left > OVN_RENEW_DAYS * 86400
                && names == want
                && key_matches(cert_pem, key_pem)?,
        )
    };
    fits().unwrap_or(false)
}

/// `dir`의 파일 `name`을 통째로 바꾼다. 옆 임시 파일에 다 쓴 뒤 이름을 바꾸므로 도중에 죽어도 옛것이나 새것 하나가 남는다.
fn replace_file(dir: &Path, name: &str, content: &str, mode: u32) -> Result<(), PkiError> {
    let tmp = dir.join(format!("{name}.tmp"));
    if tmp.exists() {
        std::fs::remove_file(&tmp)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)?;
    file.write_all(content.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&tmp, dir.join(name))?;
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

fn read_optional(path: &Path) -> Result<Option<String>, PkiError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// 서명을 기다리는 새 키. 처음이면 만들어 `dir`에 둔다 — 데몬을 다시 켜도 같은 키라 관리자의 서명을 버리지 않는다.
pub fn pending_key(
    dir: &Path,
    purpose: orbivisor_types::ca::CertPurpose,
) -> Result<zeroize::Zeroizing<String>, PkiError> {
    let name = pending_file(purpose);
    if let Some(key) = read_optional(&dir.join(name))?
        && KeyPair::from_pem(&key).is_ok()
    {
        return Ok(zeroize::Zeroizing::new(key));
    }
    let key = zeroize::Zeroizing::new(KeyPair::generate()?.serialize_pem());
    replace_file(dir, name, &key, 0o600)?;
    Ok(key)
}

/// 기다리던 키를 지운다.
pub fn drop_pending_key(
    dir: &Path,
    purpose: orbivisor_types::ca::CertPurpose,
) -> Result<(), PkiError> {
    match std::fs::remove_file(dir.join(pending_file(purpose))) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

fn pending_file(purpose: orbivisor_types::ca::CertPurpose) -> &'static str {
    match purpose {
        orbivisor_types::ca::CertPurpose::Node => PENDING_NODE_KEY,
        orbivisor_types::ca::CertPurpose::Api => PENDING_API_KEY,
        orbivisor_types::ca::CertPurpose::S3 => PENDING_S3_KEY,
    }
}

/// 다시 받을 때가 됐는지: [`RENEW_DAYS`]일 안에 만료되거나 이미 만료됐다.
pub fn needs_renewal(cert_pem: &str) -> Result<bool, PkiError> {
    let der = first_cert(cert_pem)?;
    let (_, cert) =
        x509_parser::parse_x509_certificate(&der).map_err(|e| PkiError::Pem(e.to_string()))?;
    let left =
        cert.validity().not_after.timestamp() - time::OffsetDateTime::now_utc().unix_timestamp();
    Ok(left < RENEW_DAYS * 86400)
}

/// 합류 묶음이 알려 준 클러스터 태그를 노드 TLS 자료 옆에 둔다.
pub fn save_tag(dir: &Path, tag: &str) -> Result<(), PkiError> {
    replace_file(dir, TAG_FILE, tag, 0o644)
}

/// [`save_tag`]가 둔 태그
pub fn load_tag(dir: &Path) -> Result<Option<String>, PkiError> {
    Ok(read_optional(&dir.join(TAG_FILE))?.map(|t| t.trim().to_string()))
}

/// 내부 CA가 낸 API 인증서와 키. 노드가 CA 키로 스스로 서명할 수 없으므로(계획 171) 디스크에 두고 다시 쓴다.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiTls {
    pub cert_pem: String,
    pub key_pem: String,
}

impl fmt::Debug for ApiTls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiTls").finish_non_exhaustive()
    }
}

impl ApiTls {
    /// 노드 TLS 자료의 디렉터리 `dir`에서 읽는다. 없거나 인증서와 키가 짝이 아니면 `None`이다.
    pub fn load(dir: &Path) -> Result<Option<Self>, PkiError> {
        Self::load_from(dir, API_FILE)
    }

    pub(crate) fn load_from(dir: &Path, name: &str) -> Result<Option<Self>, PkiError> {
        let Some(text) = read_optional(&dir.join(name))? else {
            return Ok(None);
        };
        let Some(at) = text.find(KEY_BEGIN) else {
            return Ok(None);
        };
        let (cert, key) = text.split_at(at);
        Ok((key_matches(cert, key) == Some(true)).then(|| Self {
            cert_pem: cert.to_string(),
            key_pem: key.to_string(),
        }))
    }

    pub fn save(&self, dir: &Path) -> Result<(), PkiError> {
        self.save_as(dir, API_FILE)
    }

    /// 클러스터 CA가 낸 S3 게이트웨이의 인증서(계획 195). 없으면 `None`이다.
    pub fn load_s3(dir: &Path) -> Result<Option<Self>, PkiError> {
        Self::load_from(dir, S3_FILE)
    }

    pub fn save_s3(&self, dir: &Path) -> Result<(), PkiError> {
        self.save_as(dir, S3_FILE)
    }

    /// 게이트웨이를 뺀 노드에서 S3의 인증서와 키를 모두 지운다.
    pub fn remove_s3(dir: &Path) -> Result<(), PkiError> {
        rotation::remove_s3(dir)?;
        drop_pending_key(dir, orbivisor_types::ca::CertPurpose::S3)
    }

    pub(crate) fn save_as(&self, dir: &Path, name: &str) -> Result<(), PkiError> {
        let text = zeroize::Zeroizing::new(format!("{}\n{}", self.cert_pem.trim(), self.key_pem));
        replace_file(dir, name, &text, 0o600)
    }
}

/// 노드가 디스크에 두는 TLS 자료: 클러스터 CA 인증서, 자기 인증서와 키
#[derive(Clone)]
pub struct NodeTls {
    pub ca_pem: String,
    pub cert_pem: String,
    pub key_pem: String,
}

impl fmt::Debug for NodeTls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeTls").finish_non_exhaustive()
    }
}

impl NodeTls {
    /// `dir`이 없으면 `None`이다(아직 클러스터에 속하지 않은 노드).
    pub fn load(dir: &Path) -> Result<Option<Self>, PkiError> {
        if !dir.try_exists()? {
            return Ok(None);
        }
        let read = |name: &str| std::fs::read_to_string(dir.join(name));
        let (mut cert_pem, mut key_pem) = (read(CERT_FILE)?, read(KEY_FILE)?);
        // [`install`](Self::install)이 인증서만 바꾸고 죽었으면 마저 한다.
        if key_matches(&cert_pem, &key_pem) == Some(false)
            && let Some(pending) = read_optional(&dir.join(PENDING_NODE_KEY))?
            && key_matches(&cert_pem, &pending) == Some(true)
        {
            std::fs::rename(dir.join(PENDING_NODE_KEY), dir.join(KEY_FILE))?;
            key_pem = pending;
        }
        // [`rotation::restore_old`]가 키만 되돌리고 죽었으면 마저 한다.
        if key_matches(&cert_pem, &key_pem) == Some(false) && rotation::restore_old(dir)? {
            (cert_pem, key_pem) = (read(CERT_FILE)?, read(KEY_FILE)?);
        }
        Ok(Some(Self {
            ca_pem: read(CA_FILE)?,
            cert_pem,
            key_pem,
        }))
    }

    /// 기다리던 키([`pending_key`])로 받은 노드 인증서를 그 키와 함께 끼운다. 인증서를 먼저 바꾸므로 도중에 죽어도
    /// [`load`](Self::load)가 마저 한다.
    pub fn install(dir: &Path, cert_pem: &str) -> Result<(), PkiError> {
        let pending = read_optional(&dir.join(PENDING_NODE_KEY))?.map(zeroize::Zeroizing::new);
        if pending.is_none_or(|key| key_matches(cert_pem, &key) != Some(true)) {
            return Err(PkiError::Pem(
                "the new node certificate does not match the waiting key".into(),
            ));
        }
        Self::save_cert(dir, cert_pem)?;
        std::fs::rename(dir.join(PENDING_NODE_KEY), dir.join(KEY_FILE))?;
        std::fs::File::open(dir)?.sync_all()?;
        Ok(())
    }

    /// `dir`에 쓴다. 옆의 임시 디렉터리에 다 쓴 뒤 이름을 바꾸므로, 도중에 죽으면 `dir`은 생기지
    /// 않는다. 키는 주인만 읽을 수 있다(0600).
    pub fn save(&self, dir: &Path) -> Result<(), PkiError> {
        let mut tmp = dir.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = std::path::PathBuf::from(tmp);
        if tmp.exists() {
            std::fs::remove_dir_all(&tmp)?;
        }
        std::fs::create_dir_all(&tmp)?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700))?;
        for (name, content, mode) in [
            (CA_FILE, &self.ca_pem, 0o644),
            (CERT_FILE, &self.cert_pem, 0o644),
            (KEY_FILE, &self.key_pem, 0o600),
        ] {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(tmp.join(name))?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
        }
        // 이름을 바꾼 뒤 전원이 나가도 `dir`이 남도록 임시 디렉터리와 부모 디렉터리를 디스크에 쓴다.
        std::fs::File::open(&tmp)?.sync_all()?;
        std::fs::rename(&tmp, dir)?;
        let parent = match dir.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        std::fs::File::open(parent)?.sync_all()?;
        Ok(())
    }

    /// `dir`(이미 저장한 노드 TLS 자료)의 노드 인증서만 `cert_pem`으로 바꾼다. 옆 임시 파일에 다 쓴 뒤 이름을
    /// 바꾸므로 도중에 죽어도 옛 인증서나 새 인증서 하나가 남는다.
    pub fn save_cert(dir: &Path, cert_pem: &str) -> Result<(), PkiError> {
        replace_file(dir, CERT_FILE, cert_pem, 0o644)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node_tls(ca: &ClusterCa, node: Uuid) -> NodeTls {
        let (key_pem, csr) = node_key_and_csr().unwrap();
        NodeTls {
            ca_pem: ca.cert_pem.clone(),
            cert_pem: ca.sign_node(&csr, node, &["127.0.0.1".into()]).unwrap(),
            key_pem,
        }
    }

    #[test]
    fn signed_node_cert_carries_node_id_and_is_not_a_ca() {
        let ca = ClusterCa::generate("prod").unwrap();
        let node = Uuid::now_v7();
        // CA 권한을 요청하는 CSR이어도 서명한 인증서는 CA가 아니다.
        let key = KeyPair::generate().unwrap();
        let mut greedy = CertificateParams::new(vec!["evil.example".to_string()]).unwrap();
        greedy.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let csr = greedy.serialize_request(&key).unwrap().pem().unwrap();
        let pem = ca.sign_node(&csr, node, &["10.0.0.5".into()]).unwrap();

        let der = first_cert(&pem).unwrap();
        assert_eq!(node_id_of(&der), Some(node));
        let (_, cert) = x509_parser::parse_x509_certificate(&der).unwrap();
        assert!(!cert.is_ca());
        let validity = cert.validity();
        let days = (validity.not_after.timestamp() - validity.not_before.timestamp()) / 86400;
        assert!(days <= 825, "{days} days");
        let sans = cert.subject_alternative_name().unwrap().unwrap();
        let shown = format!("{:?}", sans.value.general_names);
        assert!(
            shown.contains("10.0.0.5") || shown.contains("[10, 0, 0, 5]"),
            "{shown}"
        );
        assert!(!shown.contains("evil"), "{shown}");
        let usage = cert.key_usage().unwrap().unwrap().value;
        assert!(
            usage.digital_signature() && usage.key_encipherment(),
            "{usage:?}"
        );
    }

    #[test]
    fn key_encipherment_of_old_and_new_node_certs() {
        let ca = ClusterCa::generate("prod").unwrap();
        let tls = node_tls(&ca, Uuid::now_v7());
        assert!(allows_key_encipherment(&tls.cert_pem).unwrap());
        // 계획 20 전의 노드 인증서: digitalSignature만
        let key = KeyPair::generate().unwrap();
        let mut old = CertificateParams::new(vec!["10.0.0.5".to_string()]).unwrap();
        old.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        let pem = old.self_signed(&key).unwrap().pem();
        assert!(!allows_key_encipherment(&pem).unwrap());
        // 키 용도 확장이 없으면 막지 않는다.
        let any = CertificateParams::new(vec!["10.0.0.5".to_string()]).unwrap();
        let pem = any.self_signed(&key).unwrap().pem();
        assert!(allows_key_encipherment(&pem).unwrap());
        assert!(allows_key_encipherment("not a cert").is_err());
    }

    /// OVN 인증서: OVN CA가 내고 CN은 노드 id(OU가 있어 peer가 노드로 보지도 않는다). 노드 인증서 사본·다른 CA(이름만 같은
    /// CA 포함 — 서명 확인)·다른 노드·맞지 않는 키·이름이 달라진 것은 맞지 않아 새로 받는다.
    #[test]
    fn ovn_cert_is_issued_by_the_ovn_ca() {
        let ca = ClusterCa::generate("prod").unwrap();
        let ovn_ca = ClusterCa::generate_ovn("prod").unwrap();
        let node = Uuid::now_v7();
        let (key_pem, csr) = node_key_and_csr().unwrap();
        let node_cert = ca
            .sign_node(&csr, node, &["node-a".into(), "10.0.0.5".into()])
            .unwrap();
        let (cert, key) = ovn_cert(&ovn_ca, &node_cert, node).unwrap();
        assert_ne!(key, key_pem);
        let der = first_cert(&cert).unwrap();
        assert_eq!(node_id_of(&der), None);
        let (_, parsed) = x509_parser::parse_x509_certificate(&der).unwrap();
        let cn = parsed.subject().iter_common_name().next().unwrap();
        assert_eq!(cn.as_str().unwrap(), node.to_string());
        assert!(parsed.issuer().to_string().contains("OVN CA"));
        assert_eq!(cert_names(&cert).unwrap(), ["node-a", "10.0.0.5"]);
        let eku = parsed.extended_key_usage().unwrap().unwrap().value;
        assert!(eku.server_auth && eku.client_auth);

        assert!(ovn_cert_fits(
            &cert,
            &key,
            &ovn_ca.cert_pem,
            &node_cert,
            node
        ));
        // 다른 CA가 낸 것으로 보면 맞지 않는다(클러스터 CA, 이름이 같은 다른 OVN CA)
        assert!(!ovn_cert_fits(&cert, &key, &ca.cert_pem, &node_cert, node));
        let twin = ClusterCa::generate_ovn("prod").unwrap();
        assert!(!ovn_cert_fits(
            &cert,
            &key,
            &twin.cert_pem,
            &node_cert,
            node
        ));
        // 노드 인증서 사본, 다른 노드, 맞지 않는 키
        assert!(!ovn_cert_fits(
            &node_cert,
            &key_pem,
            &ca.cert_pem,
            &node_cert,
            node
        ));
        assert!(!ovn_cert_fits(
            &cert,
            &key,
            &ovn_ca.cert_pem,
            &node_cert,
            Uuid::now_v7()
        ));
        assert!(!ovn_cert_fits(
            &cert,
            &key_pem,
            &ovn_ca.cert_pem,
            &node_cert,
            node
        ));
        // 노드 인증서에 이름이 더해졌다
        let renamed = ca
            .sign_node(
                &csr_for_key(&key_pem).unwrap(),
                node,
                &["node-a".into(), "10.0.0.5".into(), "10.0.0.6".into()],
            )
            .unwrap();
        assert!(!ovn_cert_fits(
            &cert,
            &key,
            &ovn_ca.cert_pem,
            &renamed,
            node
        ));
        assert!(!ovn_cert_fits(
            "not a cert",
            &key,
            &ovn_ca.cert_pem,
            &node_cert,
            node
        ));
        // 옮기는 동안은 클러스터 CA가 낸 OVN 인증서도 쓴다.
        let (old, old_key) = ovn_cert(&ca, &node_cert, node).unwrap();
        assert!(ovn_cert_fits(
            &old,
            &old_key,
            &ca.cert_pem,
            &node_cert,
            node
        ));
        assert!(!ovn_cert_fits(
            &old,
            &old_key,
            &ovn_ca.cert_pem,
            &node_cert,
            node
        ));
    }

    #[test]
    fn api_cert_adds_names_to_those_of_the_node_cert() {
        let ca = ClusterCa::generate("prod").unwrap();
        let node = Uuid::now_v7();
        let (_, csr) = node_key_and_csr().unwrap();
        let node_pem = ca
            .sign_node(
                &csr,
                node,
                &["node-a".into(), "10.0.0.5".into(), "::1".into()],
            )
            .unwrap();
        assert_eq!(
            cert_names(&node_pem).unwrap(),
            ["node-a", "10.0.0.5", "::1"]
        );
        let extra = ["orbivisor.example.com".to_string(), "10.0.0.5".into()];
        let (cert_pem, key_pem) = api_cert(&ca, &node_pem, &extra).unwrap();
        assert_eq!(
            cert_names(&cert_pem).unwrap(),
            ["node-a", "10.0.0.5", "::1", "orbivisor.example.com"]
        );
        // 새 키. 노드 id가 없고 서버 인증만 된다(피어 인증서로 쓰지 못한다).
        assert!(key_pem.contains("PRIVATE KEY"));
        let der = first_cert(&cert_pem).unwrap();
        assert_eq!(node_id_of(&der), None);
        let usage = |der: &[u8]| {
            let (_, cert) = x509_parser::parse_x509_certificate(der).unwrap();
            let eku = cert.extended_key_usage().unwrap().unwrap().value;
            (eku.server_auth, eku.client_auth)
        };
        assert_eq!(usage(&der), (true, false));
        assert_eq!(usage(&first_cert(&node_pem).unwrap()), (true, true));
        assert!(cert_names("not a cert").is_err());
    }

    #[test]
    fn certs_reads_every_certificate_of_a_bundle() {
        let a = ClusterCa::generate("a").unwrap().cert_pem;
        let b = ClusterCa::generate("b").unwrap().cert_pem;
        let both = certs(&format!("{a}{b}")).unwrap();
        assert_eq!(both, vec![first_cert(&a).unwrap(), first_cert(&b).unwrap()]);
        assert!(certs("not a cert").is_err());
        assert!(certs("").is_err());
    }

    #[test]
    fn same_csr_signed_twice_gets_different_serials() {
        let ca = ClusterCa::generate("prod").unwrap();
        let (_, csr) = node_key_and_csr().unwrap();
        let node = Uuid::now_v7();
        let serial = |pem: &str| {
            let der = first_cert(pem).unwrap();
            let (_, cert) = x509_parser::parse_x509_certificate(&der).unwrap();
            cert.raw_serial().to_vec()
        };
        let a = serial(&ca.sign_node(&csr, node, &["127.0.0.1".into()]).unwrap());
        let b = serial(&ca.sign_node(&csr, node, &["127.0.0.1".into()]).unwrap());
        assert_ne!(a, b);
    }

    /// 굳힌 id와 태그가 있으면 CA를 바꿔도 그대로고, 없으면 지금 CA에서 나온다.
    #[test]
    fn identity_and_tag_survive_a_new_ca() {
        let old = ClusterCa::generate("c").unwrap();
        let mut spec = ClusterSpec {
            ca_cert_pem: old.cert_pem.clone(),
            ..Default::default()
        };
        let (id, tag) = (
            cluster_identity(&spec).unwrap(),
            cluster_tag(&spec).unwrap(),
        );
        assert_eq!(id, fingerprint(&old.cert_pem).unwrap());
        assert_eq!(id[7..19], tag);
        spec.identity = Some(id.clone());
        spec.tag = Some(tag.clone());
        spec.ca_cert_pem = ClusterCa::generate("c").unwrap().cert_pem;
        assert_eq!(cluster_identity(&spec).unwrap(), id);
        assert_eq!(cluster_tag(&spec).unwrap(), tag);
    }

    #[test]
    fn fingerprint_is_sha256_of_the_der() {
        let ca = ClusterCa::generate("prod").unwrap();
        let fp = fingerprint(&ca.cert_pem).unwrap();
        assert!(fp.starts_with("sha256:"));
        assert_eq!(fp.len(), "sha256:".len() + 64);
        assert_eq!(fingerprint(&ca.cert_pem).unwrap(), fp);
        assert_ne!(
            fingerprint(&ClusterCa::generate("prod").unwrap().cert_pem).unwrap(),
            fp
        );
        assert!(fingerprint("not a pem").is_err());
    }

    #[test]
    fn node_tls_round_trips_with_a_private_key() {
        let dir = tempfile::tempdir().unwrap();
        let pki = dir.path().join(PKI_DIR);
        assert!(NodeTls::load(&pki).unwrap().is_none());
        let ca = ClusterCa::generate("prod").unwrap();
        let tls = node_tls(&ca, Uuid::now_v7());
        tls.save(&pki).unwrap();
        let back = NodeTls::load(&pki).unwrap().unwrap();
        assert_eq!(back.cert_pem, tls.cert_pem);
        assert_eq!(back.key_pem, tls.key_pem);
        let mode = std::fs::metadata(pki.join(KEY_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        // 이미 있으면 덮어쓰지 않는다.
        assert!(tls.save(&pki).is_err());
    }

    /// 같은 키로 이름을 더해 다시 서명한다: 공개키와 CN(노드 id)은 그대로다.
    #[test]
    fn a_node_cert_is_signed_again_for_the_same_key() {
        let ca = ClusterCa::generate("prod").unwrap();
        let node = Uuid::now_v7();
        let (key_pem, csr) = node_key_and_csr().unwrap();
        let old = ca.sign_node(&csr, node, &["10.0.0.5".into()]).unwrap();
        let csr = csr_for_key(&key_pem).unwrap();
        let names = ["10.0.0.5".to_string(), "10.1.0.5".into()];
        let new = ca.sign_node(&csr, node, &names).unwrap();
        assert_eq!(cert_names(&new).unwrap(), names);
        let public_key = |pem: &str| {
            let der = first_cert(pem).unwrap();
            let (_, cert) = x509_parser::parse_x509_certificate(&der).unwrap();
            cert.public_key().raw.to_vec()
        };
        assert_eq!(public_key(&new), public_key(&old));
        assert_eq!(node_id_of(&first_cert(&new).unwrap()), Some(node));
        assert!(csr_for_key("not a key").is_err());
    }

    #[test]
    fn save_cert_replaces_only_the_node_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let pki = dir.path().join(PKI_DIR);
        let ca = ClusterCa::generate("prod").unwrap();
        let tls = node_tls(&ca, Uuid::now_v7());
        tls.save(&pki).unwrap();
        let other = node_tls(&ca, Uuid::now_v7());
        NodeTls::save_cert(&pki, &other.cert_pem).unwrap();
        let back = NodeTls::load(&pki).unwrap().unwrap();
        assert_eq!(back.cert_pem, other.cert_pem);
        assert_eq!(back.key_pem, tls.key_pem);
        assert_eq!(back.ca_pem, tls.ca_pem);
        assert!(!pki.join(format!("{CERT_FILE}.tmp")).exists());
    }

    /// API 인증서와 태그는 노드 TLS 자료 옆에 남고, 짝이 아닌 것은 쓰지 않는다.
    #[test]
    fn the_api_certificate_and_tag_are_kept_beside_the_node_certificate() {
        let dir = tempfile::TempDir::new().unwrap();
        assert_eq!(ApiTls::load(dir.path()).unwrap(), None);
        assert_eq!(load_tag(dir.path()).unwrap(), None);
        let ca = ClusterCa::generate("c").unwrap();
        let make = || {
            let (key_pem, csr) = node_key_and_csr().unwrap();
            let cert_pem = ca.sign_api(&csr, &["h".into()]).unwrap();
            ApiTls { cert_pem, key_pem }
        };
        let api = make();
        api.save(dir.path()).unwrap();
        let back = ApiTls::load(dir.path()).unwrap().unwrap();
        assert_eq!(back.cert_pem.trim(), api.cert_pem.trim());
        assert_eq!(back.key_pem, api.key_pem);
        let mode = std::fs::metadata(dir.path().join(API_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let mixed = ApiTls {
            key_pem: make().key_pem,
            ..api
        };
        mixed.save(dir.path()).unwrap();
        assert_eq!(ApiTls::load(dir.path()).unwrap(), None);
        save_tag(dir.path(), "0123456789ab").unwrap();
        assert_eq!(
            load_tag(dir.path()).unwrap().as_deref(),
            Some("0123456789ab")
        );
    }

    /// 새 키의 인증서를 끼우다 어디서 죽어도 짝이 맞는 옛것이나 새것으로 뜬다.
    #[test]
    fn a_new_node_certificate_brings_its_key() {
        use orbivisor_types::ca::CertPurpose::Node;
        let root = tempfile::TempDir::new().unwrap();
        let dir = root.path().join("pki");
        let ca = ClusterCa::generate("c").unwrap();
        let node = Uuid::now_v7();
        let (key_pem, csr) = node_key_and_csr().unwrap();
        let old = NodeTls {
            ca_pem: ca.cert_pem.clone(),
            cert_pem: ca.sign_node(&csr, node, &["a".into()]).unwrap(),
            key_pem,
        };
        old.save(&dir).unwrap();
        assert!(!needs_renewal(&old.cert_pem).unwrap());
        let pending = pending_key(&dir, Node).unwrap();
        assert_eq!(
            *pending_key(&dir, Node).unwrap(),
            *pending,
            "the key is kept"
        );
        // 다른 키의 인증서는 끼우지 않는다.
        assert!(NodeTls::install(&dir, &old.cert_pem).is_err());
        let csr = csr_for_key(&pending).unwrap();
        let new = ca.sign_node(&csr, node, &["b".into()]).unwrap();
        // 인증서만 바꾸고 죽은 때
        NodeTls::save_cert(&dir, &new).unwrap();
        let tls = NodeTls::load(&dir).unwrap().unwrap();
        assert_eq!((&tls.cert_pem, &tls.key_pem), (&new, &*pending));
        assert!(!dir.join(PENDING_NODE_KEY).exists());
        // 끝까지 간 때
        let pending = pending_key(&dir, Node).unwrap();
        let new = ca
            .sign_node(&csr_for_key(&pending).unwrap(), node, &["c".into()])
            .unwrap();
        NodeTls::install(&dir, &new).unwrap();
        let tls = NodeTls::load(&dir).unwrap().unwrap();
        assert_eq!((&tls.cert_pem, &tls.key_pem), (&new, &*pending));
    }

    #[test]
    fn debug_does_not_show_keys() {
        let ca = ClusterCa::generate("prod").unwrap();
        assert!(!format!("{ca:?}").contains("PRIVATE"));
        let tls = node_tls(&ca, Uuid::now_v7());
        assert!(!format!("{tls:?}").contains("PRIVATE"));
    }
}
