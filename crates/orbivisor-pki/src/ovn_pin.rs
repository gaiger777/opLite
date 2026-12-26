//! 노드가 스스로 서명한 OVN 인증서(계획 173). 클러스터에 OVN CA가 없다: 노드 신원으로 보증한 인증서를 서로 고정한다.

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use orbivisor_types::audit_sign::{KeyCert, LineSigner, SignError};
use orbivisor_types::sdn::pin::OvnPin;
use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::rotation::split;
use crate::{
    ApiTls, NODE_DAYS, NodeTls, OVN_CERT_OU, OVN_RENEW_DAYS, PkiError, cert_names, certs,
    first_cert, random_serial, set_validity, signed_node_cert,
};

/// 지금 내미는(또는 내밀) OVN 인증서와 키
const OWN_FILE: &str = "ovn.pem";
/// 갈 때의 다음 것
const NEXT_FILE: &str = "ovn-next.pem";
/// [`short_fingerprint`]의 글자 수
const SHORT_LEN: usize = 16;

/// 새 키와 스스로 서명한 인증서. 이름(subject)에 무작위 `serialNumber`를 넣는다: 가는 동안 옛것과 이름이 겹치면 OpenSSL이 한쪽만 본다.
pub fn generate(node: Uuid, names: &[String]) -> Result<ApiTls, PkiError> {
    sign_self(params(node, names)?)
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

fn sign_self(params: CertificateParams) -> Result<ApiTls, PkiError> {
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

/// 끝나는 때(유닉스 초)
pub fn expires_at(cert_pem: &str) -> Result<u64, PkiError> {
    let der = first_cert(cert_pem)?;
    let (_, cert) =
        x509_parser::parse_x509_certificate(&der).map_err(|e| PkiError::Pem(e.to_string()))?;
    Ok(cert.validity().not_after.timestamp().max(0) as u64)
}

/// `days`일 안에 끝나는지(이미 끝난 것도)
pub fn expires_within(cert_pem: &str, days: i64) -> Result<bool, PkiError> {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    Ok((expires_at(cert_pem)? as i64) - now < days * 86400)
}

/// 노드 상태에 싣는 짧은 지문: DER SHA-256의 앞 16글자(16진수)
pub fn short_fingerprint(cert_pem: &str) -> Result<String, PkiError> {
    let digest = Sha256::digest(first_cert(cert_pem)?);
    Ok(hex::encode(digest)[..SHORT_LEN].to_string())
}

/// CN이 노드 `node`인지. 읽지 못하면 거짓
pub fn names_node(cert_pem: &str, node: Uuid) -> bool {
    first_cert(cert_pem).is_ok_and(|der| {
        x509_parser::parse_x509_certificate(&der).is_ok_and(|(_, cert)| {
            let mut names = cert.subject().iter_common_name();
            names.any(|n| n.as_str().ok() == Some(node.to_string().as_str()))
        })
    })
}

/// 스스로 서명한 인증서인지(고정하는 것은 그렇고, CA가 낸 것은 아니다)
pub fn self_signed(cert_pem: &str) -> Result<bool, PkiError> {
    issued_by(cert_pem, cert_pem)
}

/// `cert_pem`을 `ca_pem`이 냈는지(서명까지)
pub fn issued_by(cert_pem: &str, ca_pem: &str) -> Result<bool, PkiError> {
    let text = |e: x509_parser::nom::Err<_>| PkiError::Pem(e.to_string());
    let (der, ca_der) = (first_cert(cert_pem)?, first_cert(ca_pem)?);
    let (_, cert) = x509_parser::parse_x509_certificate(&der).map_err(text)?;
    let (_, ca) = x509_parser::parse_x509_certificate(&ca_der).map_err(text)?;
    Ok(cert.issuer() == ca.subject() && cert.verify_signature(Some(ca.public_key())).is_ok())
}

/// 보증을 믿지 않는 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PinError {
    #[error("its node certificate was not issued to this node by the cluster CA")]
    NodeCert,
    #[error("its OVN certificate is not signed with the node key")]
    Signature,
    #[error("its OVN certificate is not one P-256 certificate")]
    NotACertificate,
    #[error("its OVN certificate names another node or purpose")]
    Subject,
    #[error("its OVN certificate could issue other certificates")]
    Issuer,
    #[error("its OVN certificate is not valid now")]
    Expired,
}

fn body(cluster: Uuid, node: Uuid, der: &[u8]) -> String {
    format!("{cluster}\n{node}\n{}", hex::encode(Sha256::digest(der)))
}

/// 노드 신원 키로 OVN 인증서를 보증한다.
pub fn endorse(
    tls: &NodeTls,
    cluster: Uuid,
    node: Uuid,
    cert_pem: &str,
) -> Result<OvnPin, SignError> {
    let der = first_cert(cert_pem).map_err(|_| SignError::NotACertificate)?;
    let signer = LineSigner::new(&tls.key_pem, &tls.cert_pem)?;
    Ok(OvnPin {
        cert_pem: cert_pem.trim().to_string(),
        node_cert_pem: signer.cert_pem().to_string(),
        sig: signer.sign_ovn_pin(body(cluster, node, &der).as_bytes())?,
    })
}

/// 노드 `node`가 올린 보증을 확인하고 믿을 인증서를 돌려준다. `ca_pem`은 이 노드의 디스크에 있는 CA이고 묶음일 수 있다(어느
/// 하나가 냈으면 된다). 노드 인증서의 기간은 보지 않는다: 갱신이 막힌 노드의 OVN까지 끊지 않는다. 돌려주는 PEM은 확인한 DER로
/// 다시 만든 것이다 — 올린 글에 끼워 넣은 것이 OpenSSL이 읽는 묶음에 들어가지 않는다.
pub fn check_pin(
    ca_pem: &str,
    cluster: Uuid,
    node: Uuid,
    pin: &OvnPin,
) -> Result<String, PinError> {
    let signer = KeyCert::parse(&pin.node_cert_pem).map_err(|_| PinError::NodeCert)?;
    let issued = split(ca_pem).is_ok_and(|cas| {
        cas.iter()
            .any(|ca| signed_node_cert(ca, &pin.node_cert_pem, node))
    });
    if !issued {
        return Err(PinError::NodeCert);
    }
    let der = match certs(&pin.cert_pem).as_deref() {
        Ok([der]) => der.clone(),
        _ => return Err(PinError::NotACertificate),
    };
    let cert_pem = to_pem(&der);
    KeyCert::parse(&cert_pem).map_err(|_| PinError::NotACertificate)?;
    if !signer.verify_ovn_pin(body(cluster, node, &der).as_bytes(), &pin.sig) {
        return Err(PinError::Signature);
    }
    check_cert(&der, node)?;
    Ok(cert_pem)
}

fn check_cert(der: &[u8], node: Uuid) -> Result<(), PinError> {
    let (_, cert) =
        x509_parser::parse_x509_certificate(der).map_err(|_| PinError::NotACertificate)?;
    let subject = cert.subject();
    let cn: Vec<_> = subject
        .iter_common_name()
        .map(|n| n.as_str().ok())
        .collect();
    let ou: Vec<_> = subject
        .iter_organizational_unit()
        .map(|n| n.as_str().ok())
        .collect();
    if cn != [Some(node.to_string().as_str())] || ou != [Some(OVN_CERT_OU)] {
        return Err(PinError::Subject);
    }
    // 기본 제한이 아예 없으면 OpenSSL은 키 용도만 보고 CA로 받아 주므로 `CA:FALSE`가 적혀 있어야 한다.
    let leaf = matches!(cert.basic_constraints(), Ok(Some(c)) if !c.value.ca)
        && matches!(cert.key_usage(), Ok(Some(u)) if !u.value.key_cert_sign())
        && cert.issuer() == subject
        && cert.verify_signature(None).is_ok();
    if !leaf {
        return Err(PinError::Issuer);
    }
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let validity = cert.validity();
    if now < validity.not_before.timestamp() || now >= validity.not_after.timestamp() {
        return Err(PinError::Expired);
    }
    Ok(())
}

fn to_pem(der: &[u8]) -> String {
    let text = BASE64.encode(der);
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in text.as_bytes().chunks(64) {
        pem.extend(line.iter().map(|b| char::from(*b)));
        pem.push('\n');
    }
    pem + "-----END CERTIFICATE-----\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClusterCa, node_id_of, node_key_and_csr};
    use rcgen::BasicConstraints;

    fn node_tls(ca: &ClusterCa, node: Uuid) -> NodeTls {
        let (key_pem, csr) = node_key_and_csr().unwrap();
        NodeTls {
            ca_pem: ca.cert_pem.clone(),
            cert_pem: ca.sign_node(&csr, node, &names()).unwrap(),
            key_pem,
        }
    }

    struct World {
        ca: ClusterCa,
        cluster: Uuid,
        node: Uuid,
        tls: NodeTls,
    }

    impl World {
        fn new() -> Self {
            let (ca, node) = (ClusterCa::generate("prod").unwrap(), Uuid::now_v7());
            let tls = node_tls(&ca, node);
            Self {
                ca,
                cluster: Uuid::now_v7(),
                node,
                tls,
            }
        }

        fn endorse(&self, cert_pem: &str) -> OvnPin {
            endorse(&self.tls, self.cluster, self.node, cert_pem).unwrap()
        }

        fn check(&self, pin: &OvnPin) -> Result<String, PinError> {
            check_pin(&self.ca.cert_pem, self.cluster, self.node, pin)
        }

        /// 이 노드가 스스로 보증한, `change`로 바꾼 인증서
        fn altered(&self, change: impl Fn(&mut CertificateParams)) -> Result<String, PinError> {
            let mut params = params(self.node, &names()).unwrap();
            change(&mut params);
            self.check(&self.endorse(&sign_self(params).unwrap().cert_pem))
        }
    }

    #[test]
    fn an_endorsed_cert_is_trusted_even_while_the_ca_is_replaced() {
        let w = World::new();
        let own = generate(w.node, &names()).unwrap();
        let pin = w.endorse(&own.cert_pem);
        let got = w.check(&pin).unwrap();
        assert_eq!(
            first_cert(&got).unwrap(),
            first_cert(&own.cert_pem).unwrap()
        );
        let other = ClusterCa::generate("prod").unwrap();
        let both = format!("{}\n{}", other.cert_pem, w.ca.cert_pem);
        assert!(check_pin(&both, w.cluster, w.node, &pin).is_ok());
        assert_eq!(
            check_pin(&other.cert_pem, w.cluster, w.node, &pin),
            Err(PinError::NodeCert)
        );
    }

    #[test]
    fn a_pin_binds_the_node_the_cluster_and_the_purpose() {
        let w = World::new();
        let own = generate(w.node, &names()).unwrap().cert_pem;
        let pin = w.endorse(&own);
        // 다른 노드가 이 노드의 이름으로 낸 것
        let thief = node_tls(&w.ca, Uuid::now_v7());
        let forged = endorse(&thief, w.cluster, w.node, &own).unwrap();
        assert_eq!(w.check(&forged), Err(PinError::NodeCert));
        let mut mixed = forged.clone();
        mixed.node_cert_pem = pin.node_cert_pem.clone();
        assert_eq!(w.check(&mixed), Err(PinError::Signature));
        // 다른 클러스터의 것
        let elsewhere = endorse(&w.tls, Uuid::now_v7(), w.node, &own).unwrap();
        assert_eq!(w.check(&elsewhere), Err(PinError::Signature));
        // 같은 내용에 한 감사 줄의 서명
        let der = first_cert(&own).unwrap();
        let mut audit = pin.clone();
        audit.sig = LineSigner::new(&w.tls.key_pem, &w.tls.cert_pem)
            .unwrap()
            .sign(body(w.cluster, w.node, &der).as_bytes())
            .unwrap();
        assert_eq!(w.check(&audit), Err(PinError::Signature));
        // 보증하지 않은 인증서
        let mut swapped = pin.clone();
        swapped.cert_pem = generate(w.node, &names()).unwrap().cert_pem;
        assert_eq!(w.check(&swapped), Err(PinError::Signature));
        // OVN CA가 낸 인증서를 노드 인증서 자리에
        let (key_pem, csr) = node_key_and_csr().unwrap();
        let ovn_tls = NodeTls {
            ca_pem: w.ca.cert_pem.clone(),
            cert_pem: w.ca.sign_ovn(&csr, w.node, &names()).unwrap(),
            key_pem,
        };
        let from_ovn = endorse(&ovn_tls, w.cluster, w.node, &own).unwrap();
        assert_eq!(w.check(&from_ovn), Err(PinError::NodeCert));
    }

    #[test]
    fn a_node_cannot_pin_a_cert_that_names_another_or_could_issue_one() {
        let w = World::new();
        assert!(w.altered(|_| ()).is_ok());
        let subject = |cn: String, ou: &'static str| {
            move |p: &mut CertificateParams| {
                p.distinguished_name.push(DnType::CommonName, cn.clone());
                p.distinguished_name
                    .push(DnType::OrganizationalUnitName, ou);
            }
        };
        let (me, other) = (w.node.to_string(), Uuid::now_v7().to_string());
        assert_eq!(
            w.altered(subject(other, OVN_CERT_OU)),
            Err(PinError::Subject)
        );
        assert_eq!(w.altered(subject(me, "x")), Err(PinError::Subject));
        assert_eq!(
            w.altered(|p| p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained)),
            Err(PinError::Issuer)
        );
        // 기본 제한이 없으면 OpenSSL은 키 용도만 보고 CA로 받아 준다.
        assert_eq!(
            w.altered(|p| {
                p.is_ca = IsCa::NoCa;
                p.key_usages.push(KeyUsagePurpose::KeyCertSign);
            }),
            Err(PinError::Issuer)
        );
        assert_eq!(
            w.altered(|p| p.key_usages.push(KeyUsagePurpose::KeyCertSign)),
            Err(PinError::Issuer)
        );
        assert_eq!(
            w.altered(|p| set_validity(p, 0)),
            Err(PinError::Expired),
            "ended"
        );
    }

    #[test]
    fn only_the_checked_cert_reaches_the_bundle() {
        let w = World::new();
        let own = generate(w.node, &names()).unwrap().cert_pem;
        let extra = ClusterCa::generate("evil").unwrap().cert_pem;
        let mut pin = w.endorse(&own);
        pin.cert_pem = format!("{own}\n{extra}");
        assert_eq!(w.check(&pin), Err(PinError::NotACertificate));
        // 인증서로 세지 않는 이름표도 묶음으로 새지 않는다.
        let hidden = extra.replace("CERTIFICATE", "TRUSTED CERTIFICATE");
        pin.cert_pem = format!("{hidden}\n{own}");
        if let Ok(got) = w.check(&pin) {
            assert_eq!(got.matches("BEGIN").count(), 1, "{got}");
        }
        pin.cert_pem = "x".into();
        assert_eq!(w.check(&pin), Err(PinError::NotACertificate));
    }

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
        let soon = sign_self(soon).unwrap().cert_pem;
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
