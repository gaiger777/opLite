//! TPM 제조사 확인(계획 168 §4): EK 인증서가 관리자가 넣은 CA([`HostTrustSettings::tpm_ca_pem`])로 이어지고 그 키가 노드의 EK인지.
//!
//! 넣은 인증서는 저마다 신뢰 뿌리다(중간 CA도 된다). 체인·기간·기본 제약은 `rustls-webpki`가 본다.
//!
//! [`HostTrustSettings::tpm_ca_pem`]: orbivisor_types::host_trust::HostTrustSettings

use std::time::Duration;

use orbivisor_types::tpm_identity::MAX_EK_CERT;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, SignatureVerificationAlgorithm, UnixTime};
use webpki::{EndEntityCert, KeyUsage, anchor_from_trusted_cert, ring as algs};

/// CA 묶음의 크기 상한
pub(crate) const MAX_CA_PEM: usize = 64 * 1024;
/// CA 묶음의 인증서 수 상한
const MAX_CAS: usize = 64;
/// `tcg-kp-EKCertificate`(2.23.133.8.1)의 DER 값
const EK_CERTIFICATE_USAGE: &[u8] = &[0x67, 0x81, 0x05, 0x08, 0x01];
/// 제조사 인증서의 서명 방식(SHA-1 없음)
const ALGORITHMS: &[&dyn SignatureVerificationAlgorithm] = &[
    algs::ECDSA_P256_SHA256,
    algs::ECDSA_P256_SHA384,
    algs::ECDSA_P384_SHA256,
    algs::ECDSA_P384_SHA384,
    algs::RSA_PKCS1_2048_8192_SHA256,
    algs::RSA_PKCS1_2048_8192_SHA384,
    algs::RSA_PKCS1_2048_8192_SHA512,
];

/// CA 묶음(PEM)을 풀고 모두 CA 인증서인지 본다.
pub(crate) fn parse_ca_pem(pem: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    if pem.len() > MAX_CA_PEM {
        return Err(format!("at most {} KiB", MAX_CA_PEM / 1024));
    }
    // 설정은 설정을 읽을 수 있는 사람 모두에게 보인다.
    if pem.contains("PRIVATE KEY-----") {
        return Err("the bundle holds a private key; give certificates only".into());
    }
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<_, _>>()
        .map_err(|e| format!("not a PEM certificate bundle: {e}"))?;
    if certs.is_empty() {
        return Err("no certificate in the PEM bundle".into());
    }
    if certs.len() > MAX_CAS {
        return Err(format!(
            "at most {MAX_CAS} certificates (got {})",
            certs.len()
        ));
    }
    for (i, der) in certs.iter().enumerate() {
        let n = i + 1;
        let (_, cert) = x509_parser::parse_x509_certificate(der)
            .map_err(|e| format!("certificate {n} is malformed: {e}"))?;
        if !cert.is_ca() {
            return Err(format!(
                "certificate {n} ({}) is not a CA certificate",
                cert.subject()
            ));
        }
        anchor_from_trusted_cert(der)
            .map_err(|e| format!("certificate {n} cannot be a trust anchor: {e}"))?;
    }
    Ok(certs)
}

/// EK 인증서(DER)가 `cas` 가운데 하나로 이어지고 `ek_point`(비압축 P-256)의 것인지. NV에는 뒤가 채워져 있을 수 있어 DER
/// 길이까지만 읽는다.
pub(crate) fn verify_ek_cert(
    der: &[u8],
    ek_point: &[u8],
    cas: &[CertificateDer<'_>],
    now_ms: i64,
) -> Result<(), String> {
    if der.len() > MAX_EK_CERT {
        return Err("the EK certificate is too long".into());
    }
    let (rest, cert) = x509_parser::parse_x509_certificate(der)
        .map_err(|e| format!("the EK certificate is malformed: {e}"))?;
    if *cert.public_key().subject_public_key.data != *ek_point {
        return Err("the EK certificate is for another key".into());
    }
    let der = CertificateDer::from(&der[..der.len() - rest.len()]);
    let anchors: Vec<_> = cas
        .iter()
        .filter_map(|c| anchor_from_trusted_cert(c).ok())
        .collect();
    let now = UnixTime::since_unix_epoch(Duration::from_millis(now_ms.max(0) as u64));
    EndEntityCert::try_from(&der)
        .and_then(|c| {
            c.verify_for_usage(
                ALGORITHMS,
                &anchors,
                &[],
                now,
                KeyUsage::required(EK_CERTIFICATE_USAGE),
                None,
                None,
            )
            .map(|_| ())
        })
        .map_err(|e| format!("the EK certificate does not verify with the TPM CAs: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{
        BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa,
        KeyPair, PublicKeyData,
    };

    const NOW: i64 = 1_800_000_000_000;

    fn ca(name: &str) -> CertifiedIssuer<'static, KeyPair> {
        let mut p = CertificateParams::new(vec![]).unwrap();
        p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        p.distinguished_name
            .push(rcgen::DnType::CommonName, name.to_string());
        CertifiedIssuer::self_signed(p, KeyPair::generate().unwrap()).unwrap()
    }

    fn ek_params() -> CertificateParams {
        let mut p = CertificateParams::new(vec![]).unwrap();
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::Other(vec![2, 23, 133, 8, 1])];
        p
    }

    fn check(
        der: &[u8],
        key: &KeyPair,
        ca: &CertifiedIssuer<'static, KeyPair>,
    ) -> Result<(), String> {
        verify_ek_cert(der, key.der_bytes(), &parse_ca_pem(&ca.pem()).unwrap(), NOW)
    }

    #[test]
    fn a_manufacturer_certificate_verifies() {
        let (maker, other) = (ca("maker"), ca("other"));
        let key = KeyPair::generate().unwrap();
        let cert = ek_params().signed_by(&key, &maker).unwrap();
        check(cert.der(), &key, &maker).unwrap();
        // NV의 뒤 채움
        let mut padded = cert.der().to_vec();
        padded.extend([0xff; 100]);
        check(&padded, &key, &maker).unwrap();

        assert!(
            check(cert.der(), &key, &other)
                .unwrap_err()
                .contains("does not verify")
        );
        // 이름이 같은 다른 CA
        assert!(check(cert.der(), &key, &ca("maker")).is_err());
        let stranger = KeyPair::generate().unwrap();
        assert!(
            check(cert.der(), &stranger, &maker)
                .unwrap_err()
                .contains("another key")
        );
        assert!(verify_ek_cert(cert.der(), key.der_bytes(), &[], NOW).is_err());
        assert!(
            check(b"nope", &key, &maker)
                .unwrap_err()
                .contains("malformed")
        );
        assert!(
            check(&[0x30; MAX_EK_CERT + 1], &key, &maker)
                .unwrap_err()
                .contains("too long")
        );
    }

    #[test]
    fn usage_and_validity_are_checked() {
        let maker = ca("maker");
        let key = KeyPair::generate().unwrap();
        let mut p = ek_params();
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let cert = p.signed_by(&key, &maker).unwrap();
        assert!(check(cert.der(), &key, &maker).is_err());
        let plain = CertificateParams::new(vec![])
            .unwrap()
            .signed_by(&key, &maker)
            .unwrap();
        assert!(check(plain.der(), &key, &maker).is_err());
        let mut p = ek_params();
        p.not_after = rcgen::date_time_ymd(2020, 1, 1);
        let cert = p.signed_by(&key, &maker).unwrap();
        assert!(check(cert.der(), &key, &maker).is_err());
    }

    #[test]
    fn ca_bundles_are_checked() {
        let bundle = format!("{}\n{}", ca("a").pem(), ca("b").pem());
        assert_eq!(parse_ca_pem(&bundle).unwrap().len(), 2);
        let with_key = format!(
            "{}\n{}",
            ca("a").pem(),
            KeyPair::generate().unwrap().serialize_pem()
        );
        assert!(parse_ca_pem(&with_key).unwrap_err().contains("private key"));
        assert!(parse_ca_pem("").unwrap_err().contains("no certificate"));
        assert!(
            parse_ca_pem("hello")
                .unwrap_err()
                .contains("no certificate")
        );
        let leaf = ek_params()
            .signed_by(&KeyPair::generate().unwrap(), &ca("a"))
            .unwrap();
        assert!(parse_ca_pem(&leaf.pem()).unwrap_err().contains("not a CA"));
        assert!(
            parse_ca_pem(&"x".repeat(MAX_CA_PEM + 1))
                .unwrap_err()
                .contains("at most")
        );
        let many = ca("a").pem().repeat(MAX_CAS + 1);
        assert!(parse_ca_pem(&many).unwrap_err().contains("at most"));
    }
}
