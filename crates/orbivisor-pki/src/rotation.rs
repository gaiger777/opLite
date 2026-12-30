//! CA 교체(계획 171 §6)에서 노드가 디스크에 하는 일: 옛 CA의 서명 확인, 믿는 CA 바꾸기, 바깥 API의 옛 인증서 지키기, 되돌리기.
//! 모두 다시 불러도 같고, 믿는 CA와 노드 인증서는 데몬을 다시 시작해야 쓴다.

use std::path::Path;

use orbivisor_types::audit_sign::{KeyCert, LineSigner, SignError};

use crate::{
    API_FILE, ApiTls, CA_FILE, CERT_FILE, ClusterCa, KEY_FILE, NodeTls, PkiError, certs,
    drop_pending_key, fingerprint, read_optional, replace_file,
};

/// 새 CA가 낸 API 인증서. 끝낼 때까지 바깥 API는 옛 것을 쓴다.
const NEXT_API_FILE: &str = "api-next.pem";
/// 새 CA가 낸 S3 게이트웨이의 인증서(계획 195)
const NEXT_S3_FILE: &str = "s3-next.pem";
/// 새 CA로 바꾸기 전의 노드 인증서와 키. 되돌릴 때 다시 쓴다.
const OLD_NODE_FILE: &str = "node-old.pem";
/// root가 `orbivisord trust-ca`로 확인한 새 CA의 지문
const CONFIRMED_FILE: &str = "confirmed-ca";

/// 옛 CA가 새 CA를 이어받게 한다고 하는 서명
pub fn cross_sign(old: &ClusterCa, new_ca_pem: &str) -> Result<String, SignError> {
    let body = fingerprint(new_ca_pem).map_err(|_| SignError::NotACertificate)?;
    LineSigner::new(&old.key_pem, &old.cert_pem)?.sign_ca(body.as_bytes())
}

/// `signature`가 `old_ca_pem`의 CA가 `new_ca_pem`에 한 서명인지
pub fn cross_signed(old_ca_pem: &str, new_ca_pem: &str, signature: &str) -> bool {
    let (Ok(old), Ok(new)) = (KeyCert::parse(old_ca_pem), fingerprint(new_ca_pem)) else {
        return false;
    };
    old.verify_ca(new.as_bytes(), signature)
}

/// 새 CA로 쓸 만한지: CA 인증서 하나이고, 옛 CA와 키도 이름도 다르다. 이름이 같은 CA 둘을 함께 믿으면 OpenSSL과 GnuTLS가 한쪽을
/// 거절한다.
pub fn check_next_ca(old_ca_pem: &str, new_ca_pem: &str) -> Result<(), PkiError> {
    let bad = |why: &str| PkiError::Pem(format!("the new CA {why}"));
    if certs(new_ca_pem)?.len() != 1 || KeyCert::parse(new_ca_pem).is_err() {
        return Err(bad("must be one P-256 certificate"));
    }
    let (old, new) = (
        crate::first_cert(old_ca_pem)?,
        crate::first_cert(new_ca_pem)?,
    );
    let parse = |der| {
        x509_parser::parse_x509_certificate(der)
            .map(|(_, cert)| cert)
            .map_err(|e| PkiError::Pem(e.to_string()))
    };
    let (old, new) = (parse(&old)?, parse(&new)?);
    if !new.is_ca() || new.verify_signature(None).is_err() {
        return Err(bad("is not a self-signed CA certificate"));
    }
    if old.subject() == new.subject() || old.public_key().raw == new.public_key().raw {
        return Err(bad("must have its own name and key"));
    }
    Ok(())
}

/// 묶음에 든 CA마다의 지문
pub fn fingerprints(ca_pem: &str) -> Result<Vec<String>, PkiError> {
    split(ca_pem)?.iter().map(|pem| fingerprint(pem)).collect()
}

pub(crate) fn split(ca_pem: &str) -> Result<Vec<String>, PkiError> {
    const END: &str = "-----END CERTIFICATE-----";
    certs(ca_pem)?;
    Ok(ca_pem
        .split_inclusive(END)
        .filter(|part| part.contains(END))
        .map(|part| format!("{}\n", part.trim()))
        .collect())
}

/// root가 이 새 CA를 확인했다.
pub fn confirm_ca(dir: &Path, ca_fingerprint: &str) -> Result<(), PkiError> {
    replace_file(dir, CONFIRMED_FILE, ca_fingerprint, 0o600)
}

fn confirmed(dir: &Path, ca_fingerprint: &str) -> Result<bool, PkiError> {
    Ok(read_optional(&dir.join(CONFIRMED_FILE))?.is_some_and(|f| f.trim() == ca_fingerprint))
}

/// 새 CA를 믿어도 되는지: 이미 믿는 CA의 서명이 있거나 root가 이 노드에서 확인했다. 클러스터 상태에 적혔다는 것만으로는 믿지
/// 않는다.
pub fn may_trust(
    dir: &Path,
    trusted_pem: &str,
    new_ca_pem: &str,
    signature: Option<&str>,
) -> Result<bool, PkiError> {
    let new = fingerprint(new_ca_pem)?;
    if confirmed(dir, &new)? {
        return Ok(true);
    }
    let old = split(trusted_pem)?;
    Ok(signature.is_some_and(|sig| old.iter().any(|ca| cross_signed(ca, new_ca_pem, sig))))
}

/// 믿는 CA에 `new_ca_pem`을 더한다. 옛 CA가 앞이다.
pub fn add_trust(dir: &Path, new_ca_pem: &str) -> Result<(), PkiError> {
    let now = std::fs::read_to_string(dir.join(CA_FILE))?;
    let new = fingerprint(new_ca_pem)?;
    if fingerprints(&now)?.contains(&new) {
        return Ok(());
    }
    let both = format!("{}\n{}\n", now.trim(), new_ca_pem.trim());
    replace_file(dir, CA_FILE, &both, 0o644)
}

/// `ca_pem` 하나만 믿는다. 아직 믿지 않는 CA로는 바꾸지 않는다. 바꾸었으면 true.
pub fn keep_only(dir: &Path, ca_pem: &str) -> Result<bool, PkiError> {
    let now = fingerprints(&std::fs::read_to_string(dir.join(CA_FILE))?)?;
    let want = fingerprint(ca_pem)?;
    if !now.contains(&want) {
        return Err(PkiError::Pem(format!(
            "this node does not trust the cluster CA {want}"
        )));
    }
    if now.len() == 1 {
        return Ok(false);
    }
    replace_file(dir, CA_FILE, ca_pem, 0o644)?;
    Ok(true)
}

/// 새 CA가 낸 노드 인증서를 끼우기 앞서 옛 것을 남긴다. `serve_old`(API 이름이 없어 바깥 API가 노드 인증서를 쓴다)거나 남긴 API
/// 인증서가 없으면 바깥 API도 옛 노드 인증서를 계속 쓰게 한다.
pub fn keep_old(dir: &Path, tls: &NodeTls, serve_old: bool) -> Result<(), PkiError> {
    let old = ApiTls {
        cert_pem: tls.cert_pem.clone(),
        key_pem: tls.key_pem.clone(),
    };
    if read_optional(&dir.join(OLD_NODE_FILE))?.is_none() {
        old.save_as(dir, OLD_NODE_FILE)?;
    }
    if serve_old || ApiTls::load(dir)?.is_none() {
        old.save(dir)?;
    }
    Ok(())
}

/// 옛 노드 인증서로 되돌린다. 바꾼 적이 있어 다시 시작해야 하면 true.
pub fn restore_old(dir: &Path) -> Result<bool, PkiError> {
    remove(dir, NEXT_API_FILE)?;
    remove(dir, NEXT_S3_FILE)?;
    for purpose in [
        orbivisor_types::ca::CertPurpose::Node,
        orbivisor_types::ca::CertPurpose::Api,
        orbivisor_types::ca::CertPurpose::S3,
    ] {
        drop_pending_key(dir, purpose)?;
    }
    let Some(old) = ApiTls::load_from(dir, OLD_NODE_FILE)? else {
        return Ok(false);
    };
    // 도중에 죽으면 짝이 어긋나지만 `NodeTls::load`가 이 파일을 보고 마저 한다. 그래서 `node-old.pem`은 끝에 지운다.
    replace_file(dir, KEY_FILE, &old.key_pem, 0o600)?;
    replace_file(dir, CERT_FILE, &old.cert_pem, 0o644)?;
    remove(dir, OLD_NODE_FILE)?;
    Ok(true)
}

/// 새 CA가 낸 API 인증서를 끝낼 때까지 둔다.
pub fn save_next_api(dir: &Path, api: &ApiTls) -> Result<(), PkiError> {
    api.save_as(dir, NEXT_API_FILE)
}

pub fn next_api(dir: &Path) -> Result<Option<ApiTls>, PkiError> {
    ApiTls::load_from(dir, NEXT_API_FILE)
}

/// 새 CA가 낸 S3 게이트웨이의 인증서를 끝낼 때까지 둔다(계획 195). API처럼 그때까지는 옛 CA의 것을 쓴다.
pub fn save_next_s3(dir: &Path, s3: &ApiTls) -> Result<(), PkiError> {
    s3.save_as(dir, NEXT_S3_FILE)
}

pub fn next_s3(dir: &Path) -> Result<Option<ApiTls>, PkiError> {
    ApiTls::load_from(dir, NEXT_S3_FILE)
}

pub(crate) fn remove_s3(dir: &Path) -> Result<(), PkiError> {
    remove(dir, crate::S3_FILE)?;
    remove(dir, NEXT_S3_FILE)
}

/// 교체가 끝났거나 되돌렸다. 새 노드 인증서를 쓰고 있으면(옛 것이 남아 있다) 바깥 API도 새 인증서로 바꾼다(없으면 남긴 옛 것을
/// 지운다). 옛 노드 인증서는 끝에 지우므로 도중에 죽어도 다시 부르면 된다.
pub fn settle(dir: &Path) -> Result<(), PkiError> {
    if dir.join(OLD_NODE_FILE).try_exists()? {
        if next_api(dir)?.is_some() {
            std::fs::rename(dir.join(NEXT_API_FILE), dir.join(API_FILE))?;
        } else if let Some(old) = ApiTls::load_from(dir, OLD_NODE_FILE)?
            && ApiTls::load(dir)? == Some(old)
        {
            // 바깥 API가 옛 노드 인증서를 쓰고 있었다.
            remove(dir, API_FILE)?;
        }
        if next_s3(dir)?.is_some() {
            std::fs::rename(dir.join(NEXT_S3_FILE), dir.join(crate::S3_FILE))?;
        }
    }
    for name in [NEXT_API_FILE, NEXT_S3_FILE, CONFIRMED_FILE, OLD_NODE_FILE] {
        remove(dir, name)?;
    }
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

fn remove(dir: &Path, name: &str) -> Result<(), PkiError> {
    match std::fs::remove_file(dir.join(name)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::ca::CertPurpose;
    use uuid::Uuid;

    use super::*;
    use crate::{csr_for_key, node_key_and_csr, pending_key, signed_node_cert};

    fn node(ca: &ClusterCa, id: Uuid) -> NodeTls {
        let (key_pem, csr) = node_key_and_csr().unwrap();
        NodeTls {
            ca_pem: ca.cert_pem.clone(),
            cert_pem: ca.sign_node(&csr, id, &["127.0.0.1".into()]).unwrap(),
            key_pem,
        }
    }

    fn saved(ca: &ClusterCa, id: Uuid) -> (tempfile::TempDir, std::path::PathBuf, NodeTls) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("pki");
        let tls = node(ca, id);
        tls.save(&dir).unwrap();
        (root, dir, tls)
    }

    fn two() -> (ClusterCa, ClusterCa) {
        (
            ClusterCa::generate("c").unwrap(),
            ClusterCa::generate("c").unwrap(),
        )
    }

    #[test]
    fn only_a_signed_or_confirmed_ca_is_trusted() {
        let (old, new) = two();
        let (_root, dir, tls) = saved(&old, Uuid::now_v7());
        let sig = cross_sign(&old, &new.cert_pem).unwrap();
        let may = |new: &ClusterCa, sig: Option<&str>| {
            may_trust(&dir, &tls.ca_pem, &new.cert_pem, sig).unwrap()
        };
        assert!(may(&new, Some(&sig)));
        // 서명 없음, 다른 CA의 서명, 다른 새 CA에 옮겨 붙인 서명, 깨진 서명
        assert!(!may(&new, None));
        let forged = cross_sign(&new, &new.cert_pem).unwrap();
        assert!(!may(&new, Some(&forged)));
        let other = ClusterCa::generate("c").unwrap();
        assert!(!may(&other, Some(&sig)));
        assert!(!may(&new, Some("x")));
        // root가 확인한 것 하나만
        confirm_ca(&dir, &fingerprint(&new.cert_pem).unwrap()).unwrap();
        assert!(may(&new, None));
        assert!(!may(&other, None));
    }

    #[test]
    fn the_next_ca_has_its_own_name_and_key() {
        let (old, new) = two();
        check_next_ca(&old.cert_pem, &new.cert_pem).unwrap();
        let leaf = node(&old, Uuid::now_v7()).cert_pem;
        let both = format!("{}{}", old.cert_pem, new.cert_pem);
        for bad in [&old.cert_pem, &leaf, &both, &String::new()] {
            assert!(check_next_ca(&old.cert_pem, bad).is_err());
        }
    }

    #[test]
    fn trust_grows_and_shrinks_only_to_a_trusted_ca() {
        let (old, new) = two();
        let (_root, dir, _) = saved(&old, Uuid::now_v7());
        let trusted = || {
            let tls = NodeTls::load(&dir).unwrap().unwrap();
            fingerprints(&tls.ca_pem).unwrap()
        };
        let fp = |ca: &ClusterCa| fingerprint(&ca.cert_pem).unwrap();
        assert!(keep_only(&dir, &new.cert_pem).is_err());
        assert!(!keep_only(&dir, &old.cert_pem).unwrap());
        add_trust(&dir, &new.cert_pem).unwrap();
        add_trust(&dir, &new.cert_pem).unwrap();
        assert_eq!(trusted(), [fp(&old), fp(&new)]);
        assert!(keep_only(&dir, &new.cert_pem).unwrap());
        assert_eq!(trusted(), [fp(&new)]);
    }

    /// 새 노드 인증서를 끼우고, 되돌리거나 끝낸다. 그동안 바깥 API는 옛 인증서를 쓴다.
    #[test]
    fn a_new_certificate_can_be_undone_or_settled() {
        let (old, new) = two();
        let id = Uuid::now_v7();
        for finish in [false, true] {
            let (_root, dir, tls) = saved(&old, id);
            add_trust(&dir, &new.cert_pem).unwrap();
            let key = pending_key(&dir, CertPurpose::Node).unwrap();
            let csr = csr_for_key(&key).unwrap();
            let cert = new.sign_node(&csr, id, &["127.0.0.1".into()]).unwrap();
            keep_old(&dir, &tls, true).unwrap();
            NodeTls::install(&dir, &cert).unwrap();
            let now = NodeTls::load(&dir).unwrap().unwrap();
            assert!(signed_node_cert(&new.cert_pem, &now.cert_pem, id));
            // 새 인증서를 끼운 뒤 다시 불러도 옛 것을 덮지 않는다.
            keep_old(&dir, &now, false).unwrap();
            let outside = ApiTls::load(&dir).unwrap().unwrap();
            assert_eq!(outside.cert_pem.trim(), tls.cert_pem.trim());
            let next = ApiTls {
                cert_pem: now.cert_pem.clone(),
                key_pem: now.key_pem.clone(),
            };
            save_next_api(&dir, &next).unwrap();
            if finish {
                assert!(keep_only(&dir, &new.cert_pem).unwrap());
                settle(&dir).unwrap();
                settle(&dir).unwrap();
                let outside = ApiTls::load(&dir).unwrap().unwrap();
                assert_eq!(outside.cert_pem.trim(), now.cert_pem.trim());
                assert!(!restore_old(&dir).unwrap());
            } else {
                assert!(restore_old(&dir).unwrap());
                let back = NodeTls::load(&dir).unwrap().unwrap();
                assert_eq!(back.cert_pem.trim(), tls.cert_pem.trim());
                assert_eq!(back.key_pem.trim(), tls.key_pem.trim());
                assert!(!restore_old(&dir).unwrap());
                settle(&dir).unwrap();
                assert!(next_api(&dir).unwrap().is_none());
            }
        }
    }

    /// S3의 새 인증서는 교체가 끝날 때 바뀌고, 되돌리면 버린다.
    #[test]
    fn the_s3_certificate_changes_only_when_the_rotation_ends() {
        let (old, new) = two();
        let id = Uuid::now_v7();
        let names = ["s3.example.com".to_string()];
        for finish in [false, true] {
            let (_root, dir, tls) = saved(&old, id);
            let first = crate::s3_cert(&old, &names).unwrap();
            first.save_s3(&dir).unwrap();
            let next = crate::s3_cert(&new, &names).unwrap();
            save_next_s3(&dir, &next).unwrap();
            let key = pending_key(&dir, CertPurpose::Node).unwrap();
            let csr = csr_for_key(&key).unwrap();
            let cert = new.sign_node(&csr, id, &["127.0.0.1".into()]).unwrap();
            keep_old(&dir, &tls, true).unwrap();
            NodeTls::install(&dir, &cert).unwrap();
            let served = || ApiTls::load_s3(&dir).unwrap().unwrap().cert_pem;
            assert_eq!(served().trim(), first.cert_pem.trim());
            if finish {
                settle(&dir).unwrap();
                assert_eq!(served().trim(), next.cert_pem.trim());
            } else {
                restore_old(&dir).unwrap();
                settle(&dir).unwrap();
                assert_eq!(served().trim(), first.cert_pem.trim());
            }
            assert!(next_s3(&dir).unwrap().is_none());
            pending_key(&dir, CertPurpose::S3).unwrap();
            ApiTls::remove_s3(&dir).unwrap();
            let left: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|f| f.unwrap().file_name().into_string().unwrap())
                .filter(|f| f.contains("s3"))
                .collect();
            assert!(left.is_empty(), "{left:?}");
        }
    }

    #[test]
    fn an_interrupted_undo_is_finished_when_the_node_starts() {
        let (old, new) = two();
        let id = Uuid::now_v7();
        let (_root, dir, tls) = saved(&old, id);
        let key = pending_key(&dir, CertPurpose::Node).unwrap();
        let csr = csr_for_key(&key).unwrap();
        keep_old(&dir, &tls, true).unwrap();
        NodeTls::install(
            &dir,
            &new.sign_node(&csr, id, &["127.0.0.1".into()]).unwrap(),
        )
        .unwrap();
        // 키만 되돌리고 죽었다.
        replace_file(&dir, KEY_FILE, &tls.key_pem, 0o600).unwrap();
        let back = NodeTls::load(&dir).unwrap().unwrap();
        assert_eq!(back.cert_pem.trim(), tls.cert_pem.trim());
        assert_eq!(back.key_pem.trim(), tls.key_pem.trim());
    }

    /// 두 CA의 묶음으로 옛 인증서와 새 인증서를 모두 확인한다 — QEMU가 쓰는 OpenSSL·GnuTLS 그대로. 두 CA의 이름이 같으면 한쪽이
    /// 거절된다. 도구가 없는 곳에서는 건너뛴다.
    #[test]
    fn openssl_and_gnutls_take_both_certificates() {
        use std::process::Command;
        let (old, new) = two();
        let id = Uuid::now_v7();
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let both = format!("{}{}", old.cert_pem, new.cert_pem);
        std::fs::write(path("ca"), both).unwrap();
        for (name, ca) in [("old", &old), ("new", &new)] {
            std::fs::write(path(name), node(ca, id).cert_pem).unwrap();
        }
        let mut ran = 0;
        for name in ["old", "new"] {
            let mut openssl = Command::new("openssl");
            openssl.arg("verify").arg("-CAfile").arg(path("ca"));
            openssl.arg(path(name));
            let gnutls = ["gnutls-certtool", "certtool"].map(|tool| {
                let mut c = Command::new(tool);
                c.arg("--verify").arg("--load-ca-certificate");
                c.arg(path("ca")).arg("--infile").arg(path(name));
                c
            });
            for mut tool in std::iter::once(openssl).chain(gnutls) {
                // macOS의 `certtool`은 이름만 같은 다른 도구다.
                if cfg!(target_os = "macos") && tool.get_program() == "certtool" {
                    continue;
                }
                let Ok(out) = tool.output() else { continue };
                ran += 1;
                assert!(out.status.success(), "{tool:?}: {out:?}");
            }
        }
        eprintln!("checked with {ran} runs");
    }
}
