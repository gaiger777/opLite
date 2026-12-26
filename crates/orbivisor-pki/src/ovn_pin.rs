//! 노드가 스스로 서명한 OVN 인증서(계획 173). 클러스터에 OVN CA가 없다: 노드 신원으로 보증한 인증서를 서로 고정한다.

use std::path::Path;

use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    ApiTls, NODE_DAYS, OVN_CERT_OU, OVN_RENEW_DAYS, PkiError, cert_names, first_cert,
    random_serial, set_validity,
};

/// 지금 내미는(또는 내밀) OVN 인증서와 키
const OWN_FILE: &str = "ovn.pem";
/// 갈 때의 다음 것
const NEXT_FILE: &str = "ovn-next.pem";
/// [`short_fingerprint`]의 글자 수
const SHORT_LEN: usize = 16;

/// 새 키와 스스로 서명한 인증서. 이름(subject)에 무작위 `serialNumber`를 넣는다: 가는 동안 옛것과 이름이 겹치면 OpenSSL이 한쪽만 본다.
pub fn generate(node: Uuid, names: &[String]) -> Result<ApiTls, PkiError> {
    self_signed(params(node, names)?)
}

fn params(node: Uuid, names: &[String]) -> Result<CertificateParams, PkiError> {
    let mut params = CertificateParams::new(names.to_vec())?;
    // 확장을 적지 않으면 OpenSSL이 CA로 받아 줄 수 있다: `CA:FALSE`를 분명히 적는다.
    params.is_ca = IsCa::ExplicitNoCa;
    let mut tail = [0u8; 8];
    getrandom::fill(&mut tail).expect("system random source");
    let subject = &mut params.distinguished_name;
    subject.push(DnType::CommonName, node.to_string());
    subject.push(DnType::OrganizationalUnitName, OVN_CERT_OU);
    subject.push(DnType::CustomDnType(vec![2, 5, 4, 5]), hex::encode(tail));
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::ServerAuth,
        ExtendedKeyUsagePurpose::ClientAuth,
    ];
    set_validity(&mut params, NODE_DAYS);
    params.serial_number = Some(random_serial());
    Ok(params)
}

fn self_signed(params: CertificateParams) -> Result<ApiTls, PkiError> {
    let key = KeyPair::generate()?;
    Ok(ApiTls {
        cert_pem: params.self_signed(&key)?.pem(),
        key_pem: key.serialize_pem(),
    })
}

/// 지금 것. 없거나 인증서와 키가 짝이 아니면 None
pub fn load(dir: &Path) -> Result<Option<ApiTls>, PkiError> {
    ApiTls::load_from(dir, OWN_FILE)
}

/// 다음 것
pub fn load_next(dir: &Path) -> Result<Option<ApiTls>, PkiError> {
    ApiTls::load_from(dir, NEXT_FILE)
}

pub fn save(dir: &Path, own: &ApiTls) -> Result<(), PkiError> {
    own.save_as(dir, OWN_FILE)
}

pub fn save_next(dir: &Path, next: &ApiTls) -> Result<(), PkiError> {
    next.save_as(dir, NEXT_FILE)
}

/// 다음 것을 지금 것으로
pub fn promote(dir: &Path) -> Result<(), PkiError> {
    std::fs::rename(dir.join(NEXT_FILE), dir.join(OWN_FILE))?;
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

/// 새로 만들 때가 됐는지: 30일 안에 끝나거나 이름이 노드 인증서와 다르다.
pub fn needs_new(cert_pem: &str, node_cert_pem: &str) -> Result<bool, PkiError> {
    let (mut names, mut want) = (cert_names(cert_pem)?, cert_names(node_cert_pem)?);
    names.sort();
    want.sort();
    Ok(names != want || expires_within(cert_pem, OVN_RENEW_DAYS)?)
}

/// `days`일 안에 끝나는지(이미 끝난 것도)
pub fn expires_within(cert_pem: &str, days: i64) -> Result<bool, PkiError> {
    let der = first_cert(cert_pem)?;
    let (_, cert) =
        x509_parser::parse_x509_certificate(&der).map_err(|e| PkiError::Pem(e.to_string()))?;
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    Ok(cert.validity().not_after.timestamp() - now < days * 86400)
}

/// 노드 상태에 싣는 짧은 지문: DER SHA-256의 앞 16글자(16진수)
pub fn short_fingerprint(cert_pem: &str) -> Result<String, PkiError> {
    let digest = Sha256::digest(first_cert(cert_pem)?);
    Ok(hex::encode(digest)[..SHORT_LEN].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node_id_of;

    fn names() -> Vec<String> {
        vec!["10.0.0.5".into(), "node-a".into()]
    }

    #[test]
    fn a_pinned_cert_names_the_node_and_can_never_issue_another() {
        let node = Uuid::now_v7();
        let own = generate(node, &names()).unwrap();
        let der = first_cert(&own.cert_pem).unwrap();
        // 노드 간 통신에는 쓸 수 없다.
        assert_eq!(node_id_of(&der), None);
        let (_, cert) = x509_parser::parse_x509_certificate(&der).unwrap();
        let cn: Vec<_> = cert.subject().iter_common_name().collect();
        assert_eq!(cn.len(), 1);
        assert_eq!(cn[0].as_str().unwrap(), node.to_string());
        let ou = cert.subject().iter_organizational_unit().next().unwrap();
        assert_eq!(ou.as_str().unwrap(), OVN_CERT_OU);
        // 확장이 없으면 OpenSSL이 CA로 받아 줄 수 있어 `CA:FALSE`를 적는다.
        assert!(!cert.basic_constraints().unwrap().unwrap().value.ca);
        assert!(!cert.key_usage().unwrap().unwrap().value.key_cert_sign());
        let eku = cert.extended_key_usage().unwrap().unwrap().value;
        assert!(eku.server_auth && eku.client_auth);
        assert!(cert.verify_signature(None).is_ok());
        let v = cert.validity();
        let days = (v.not_after.timestamp() - v.not_before.timestamp()) / 86400;
        assert!(days <= 825, "{days} days");
        assert_eq!(cert_names(&own.cert_pem).unwrap(), names());
        assert!(!format!("{own:?}").contains("PRIVATE"));
    }

    #[test]
    fn two_certs_of_one_node_have_different_subjects() {
        let node = Uuid::now_v7();
        let subject = || {
            let own = generate(node, &names()).unwrap();
            let der = first_cert(&own.cert_pem).unwrap();
            let (_, cert) = x509_parser::parse_x509_certificate(&der).unwrap();
            cert.subject().to_string()
        };
        assert_ne!(subject(), subject());
    }

    #[test]
    fn the_next_cert_becomes_the_current_one() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        assert!(load(dir).unwrap().is_none() && load_next(dir).unwrap().is_none());
        let node = Uuid::now_v7();
        let (own, next) = (
            generate(node, &names()).unwrap(),
            generate(node, &names()).unwrap(),
        );
        save(dir, &own).unwrap();
        save_next(dir, &next).unwrap();
        assert!(load(dir).unwrap() == Some(own.clone()));
        promote(dir).unwrap();
        assert!(load(dir).unwrap() == Some(next.clone()));
        assert!(load_next(dir).unwrap().is_none());
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join(OWN_FILE)).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
        // 짝이 어긋난 파일은 없는 것이다.
        let mixed = ApiTls {
            cert_pem: own.cert_pem,
            key_pem: next.key_pem,
        };
        save(dir, &mixed).unwrap();
        assert!(load(dir).unwrap().is_none());
    }

    #[test]
    fn a_new_cert_is_due_when_the_names_change_or_the_end_is_near() {
        let node = Uuid::now_v7();
        let like = |names: &[&str]| {
            let names: Vec<_> = names.iter().map(|n| n.to_string()).collect();
            generate(node, &names).unwrap().cert_pem
        };
        let cert = like(&["10.0.0.5", "node-a"]);
        assert!(!needs_new(&cert, &like(&["node-a", "10.0.0.5"])).unwrap());
        assert!(needs_new(&cert, &like(&["node-a", "10.0.0.6"])).unwrap());
        let mut soon = params(node, &names()).unwrap();
        set_validity(&mut soon, 20);
        let soon = self_signed(soon).unwrap().cert_pem;
        assert!(needs_new(&soon, &cert).unwrap());
        assert!(expires_within(&soon, 21).unwrap() && !expires_within(&soon, 19).unwrap());
    }

    #[test]
    fn the_short_fingerprint_is_the_start_of_the_full_one() {
        let own = generate(Uuid::now_v7(), &names()).unwrap();
        let short = short_fingerprint(&own.cert_pem).unwrap();
        assert_eq!(short.len(), 16);
        let full = crate::fingerprint(&own.cert_pem).unwrap();
        assert!(full.starts_with(&format!("sha256:{short}")));
    }
}
