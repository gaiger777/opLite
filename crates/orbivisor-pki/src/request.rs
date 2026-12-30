//! 노드가 올리는 서명 요청(계획 171 §5): 만들기, 확인하기, 서명하기.

use orbivisor_types::audit_sign::{KeyCert, LineSigner, SignError};
use orbivisor_types::ca::{CertPurpose, SignRequest};
use orbivisor_types::host::{same_host, valid_host};
use rcgen::{CertificateSigningRequestParams, PublicKeyData};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{ClusterCa, NodeTls, PkiError, cert_names, csr_for_key, first_cert, signed_node_cert};

/// 요청 하나의 이름 수
const MAX_NAMES: usize = 100;
/// 까닭의 글자 수
const MAX_REASON: usize = 500;

#[derive(Debug, thiserror::Error)]
pub enum RequestError {
    #[error("the request is not signed by the key of the node it names")]
    NotFromTheNode,
    #[error("the request has bad names, reason or certificate signing request")]
    Malformed,
    #[error("{name} is an address of node {owner}")]
    TakenName { name: String, owner: String },
    #[error("{0} is not the S3 host name or an S3 address of the cluster")]
    NotS3(String),
    #[error(transparent)]
    Pki(#[from] PkiError),
}

/// 클러스터의 노드와 그 호스트들. 남의 주소가 든 요청을 가려낸다.
#[derive(Debug, Clone)]
pub struct NodeHosts {
    pub id: Uuid,
    pub name: String,
    pub hosts: Vec<String>,
}

/// 노드 `node`가 새 키 `key_pem`으로 받을 인증서의 요청. 지금 노드 키(`tls`)로 서명한다.
pub fn sign_request(
    tls: &NodeTls,
    node: Uuid,
    purpose: CertPurpose,
    key_pem: &str,
    names: Vec<String>,
    reason: String,
) -> Result<SignRequest, RequestError> {
    let mut req = SignRequest {
        node,
        purpose,
        csr_pem: csr_for_key(key_pem)?,
        names,
        reason,
        cert_pem: tls.cert_pem.clone(),
        signature: String::new(),
    };
    let bad_key = |e: SignError| PkiError::Pem(e.to_string());
    req.signature = LineSigner::new(&tls.key_pem, &tls.cert_pem)
        .and_then(|s| s.sign_request(&req.signed_bytes()))
        .map_err(bad_key)?;
    Ok(req)
}

/// `req`를 `req.node`가 올렸는지(`ca_pem`의 CA가 그 노드에게 낸 인증서의 키로 서명함)와 칸의 꼴을 본다.
pub fn check(req: &SignRequest, ca_pem: &str) -> Result<(), RequestError> {
    let ours = signed_node_cert(ca_pem, &req.cert_pem, req.node)
        && KeyCert::parse(&req.cert_pem)
            .is_ok_and(|c| c.verify_request(&req.signed_bytes(), &req.signature));
    if !ours {
        return Err(RequestError::NotFromTheNode);
    }
    // S3는 버킷 이름이 앞에 붙은 이름(`버킷.host`)으로도 불리므로 와일드카드가 하나 든다(계획 195).
    let plain = |n: &str| match n.strip_prefix("*.") {
        Some(rest) if req.purpose == CertPurpose::S3 => valid_host(rest),
        _ => valid_host(n),
    };
    let names_ok = (1..=MAX_NAMES).contains(&req.names.len()) && req.names.iter().all(|n| plain(n));
    let reason_ok =
        req.reason.chars().count() <= MAX_REASON && !req.reason.chars().any(char::is_control);
    if !names_ok || !reason_ok || CertificateSigningRequestParams::from_pem(&req.csr_pem).is_err() {
        return Err(RequestError::Malformed);
    }
    Ok(())
}

/// CSR의 공개 키 지문(`sha256:<16진수>`). 관리자가 요청의 키를 노드에서 본 것과 견준다.
pub fn csr_key(csr_pem: &str) -> Result<String, PkiError> {
    let csr = CertificateSigningRequestParams::from_pem(csr_pem)?;
    let key = csr.public_key.subject_public_key_info();
    Ok(format!("sha256:{}", hex::encode(Sha256::digest(key))))
}

/// 루프백은 어느 노드에나 있다.
fn loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

/// `name`이 `req`의 노드 말고 다른 노드의 주소면 그 노드
fn owner<'a>(req: &SignRequest, nodes: &'a [NodeHosts], name: &str) -> Option<&'a NodeHosts> {
    nodes
        .iter()
        .filter(|n| n.id != req.node)
        .find(|n| n.hosts.iter().any(|h| same_host(h, name)))
}

/// 클러스터 설정의 API 이름 `api_names`를 바라는 API 인증서인지
fn is_api_name(req: &SignRequest, api_names: &[String], name: &str) -> bool {
    req.purpose == CertPurpose::Api && api_names.iter().any(|n| same_host(n, name))
}

/// 다른 노드의 주소를 달라는 요청인지. 자기 설정에 남의 주소를 적은 노드도 거절한다. 모든 노드가 함께 쓰는 API 이름은 노드의
/// 주소여도 된다([`new_names`]가 알린다). S3 게이트웨이(계획 195)의 요청은 `s3_names`의 이름만 된다. 거기 있어도 노드(제 노드도)의
/// 주소와 API 이름은 거절한다: 게이트웨이가 쥔 키로 관리 API를 흉내 낼 수 있게 된다.
pub fn check_names(
    req: &SignRequest,
    nodes: &[NodeHosts],
    api_names: &[String],
    s3_names: &[String],
) -> Result<(), RequestError> {
    if req.purpose == CertPurpose::S3 {
        let has = |list: &[String], name: &str| list.iter().any(|n| same_host(n, name));
        for name in &req.names {
            if let Some(owner) = nodes.iter().find(|n| has(&n.hosts, name)) {
                return Err(RequestError::TakenName {
                    name: name.clone(),
                    owner: owner.name.clone(),
                });
            }
            if loopback(name) || has(api_names, name) || !has(s3_names, name) {
                return Err(RequestError::NotS3(name.clone()));
            }
        }
        return Ok(());
    }
    for name in req.names.iter().filter(|n| !loopback(n)) {
        if let Some(owner) = owner(req, nodes, name)
            && !is_api_name(req, api_names, name)
        {
            return Err(RequestError::TakenName {
                name: name.clone(),
                owner: owner.name.clone(),
            });
        }
    }
    Ok(())
}

/// 지금 노드 인증서에 없는 이름. 노드가 스스로 적은 것이라 관리자가 봐야 한다. 클러스터 설정의 API 이름은 다른 노드의 주소일 때만
/// 든다. S3 게이트웨이의 이름은 모두 클러스터 설정의 것이라([`check_names`]가 다른 것을 거절한다) 들지 않는다.
pub fn new_names(
    req: &SignRequest,
    nodes: &[NodeHosts],
    api_names: &[String],
) -> Result<Vec<String>, PkiError> {
    if req.purpose == CertPurpose::S3 {
        return Ok(Vec::new());
    }
    let have = cert_names(&req.cert_pem)?;
    Ok(req
        .names
        .iter()
        .filter(|name| {
            let expected = is_api_name(req, api_names, name) && owner(req, nodes, name).is_none();
            !loopback(name) && !expected && !have.iter().any(|h| same_host(h, name))
        })
        .cloned()
        .collect())
}

/// 확인한 요청에 서명한다.
pub fn issue(ca: &ClusterCa, req: &SignRequest) -> Result<String, PkiError> {
    match req.purpose {
        CertPurpose::Node => ca.sign_node(&req.csr_pem, req.node, &req.names),
        CertPurpose::Api | CertPurpose::S3 => ca.sign_api(&req.csr_pem, &req.names),
    }
}

/// `cert_pem`이 `ca_pem`의 CA가 `req`에 답해 낸 인증서인지: 키와 이름이 같고, 쓰임이 맞다.
pub fn answers(cert_pem: &str, req: &SignRequest, ca_pem: &str) -> bool {
    let same_key = || -> Option<bool> {
        let der = first_cert(cert_pem).ok()?;
        let (_, cert) = x509_parser::parse_x509_certificate(&der).ok()?;
        let csr = CertificateSigningRequestParams::from_pem(&req.csr_pem).ok()?;
        Some(cert.public_key().raw == csr.public_key.subject_public_key_info())
    };
    let sorted = |mut names: Vec<String>| {
        names.sort();
        names
    };
    let issued = match req.purpose {
        CertPurpose::Node => signed_node_cert(ca_pem, cert_pem, req.node),
        CertPurpose::Api | CertPurpose::S3 => crate::signed_api_cert(ca_pem, cert_pem),
    };
    issued
        && same_key() == Some(true)
        && cert_names(cert_pem).is_ok_and(|n| sorted(n) == sorted(req.names.clone()))
}

/// 같은 키와 이름을 바라는 요청인지. 데몬을 다시 켜면 CSR과 서명의 바이트는 달라진다.
pub fn same_wish(a: &SignRequest, b: &SignRequest) -> bool {
    let key = |r: &SignRequest| {
        CertificateSigningRequestParams::from_pem(&r.csr_pem)
            .ok()
            .map(|c| c.public_key.subject_public_key_info())
    };
    a.node == b.node && a.purpose == b.purpose && a.names == b.names && key(a) == key(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node_key_and_csr;

    fn node(ca: &ClusterCa, host: &str) -> (Uuid, NodeTls) {
        let id = Uuid::now_v7();
        let (key_pem, csr) = node_key_and_csr().unwrap();
        let tls = NodeTls {
            ca_pem: ca.cert_pem.clone(),
            cert_pem: ca.sign_node(&csr, id, &[host.into()]).unwrap(),
            key_pem,
        };
        (id, tls)
    }

    fn request(id: Uuid, tls: &NodeTls, purpose: CertPurpose, names: &[&str]) -> SignRequest {
        let key = node_key_and_csr().unwrap().0;
        let names = names.iter().map(|n| n.to_string()).collect();
        sign_request(tls, id, purpose, &key, names, "new address".into()).unwrap()
    }

    #[test]
    fn a_request_is_signed_and_the_certificate_answers_it() {
        let ca = ClusterCa::generate("c").unwrap();
        let (id, tls) = node(&ca, "10.0.0.1");
        for purpose in [CertPurpose::Node, CertPurpose::Api] {
            let req = request(id, &tls, purpose, &["10.0.0.9", "localhost"]);
            check(&req, &ca.cert_pem).unwrap();
            let cert = issue(&ca, &req).unwrap();
            assert!(answers(&cert, &req, &ca.cert_pem));
            // 다른 키·이름·쓰임·CA의 답은 받지 않는다.
            let other = request(id, &tls, purpose, &["10.0.0.9", "localhost"]);
            assert!(!answers(&cert, &other, &ca.cert_pem));
            let renamed = SignRequest {
                names: vec!["10.0.0.8".into()],
                ..req.clone()
            };
            assert!(!answers(&cert, &renamed, &ca.cert_pem));
            let swapped = SignRequest {
                purpose: match purpose {
                    CertPurpose::Node => CertPurpose::Api,
                    CertPurpose::Api | CertPurpose::S3 => CertPurpose::Node,
                },
                ..req.clone()
            };
            assert!(!answers(&cert, &swapped, &ca.cert_pem));
            let fake = ClusterCa::generate("c").unwrap();
            assert!(!answers(&issue(&fake, &req).unwrap(), &req, &ca.cert_pem));
            assert!(same_wish(&req, &req.clone()) && !same_wish(&req, &other));
        }
    }

    #[test]
    fn forged_or_changed_requests_are_refused() {
        let ca = ClusterCa::generate("c").unwrap();
        let (id, tls) = node(&ca, "10.0.0.1");
        let (victim, _) = node(&ca, "10.0.0.2");
        let good = request(id, &tls, CertPurpose::Node, &["10.0.0.9"]);
        let refused =
            |r: &SignRequest| matches!(check(r, &ca.cert_pem), Err(RequestError::NotFromTheNode));
        // 남의 이름으로, 이름·까닭·쓰임·CSR을 바꿔서, 옛 서명을 붙여서
        assert!(refused(&request(
            victim,
            &tls,
            CertPurpose::Node,
            &["10.0.0.9"]
        )));
        assert!(refused(&SignRequest {
            names: vec!["10.0.0.2".into()],
            ..good.clone()
        }));
        assert!(refused(&SignRequest {
            reason: "x".into(),
            ..good.clone()
        }));
        assert!(refused(&SignRequest {
            purpose: CertPurpose::Api,
            ..good.clone()
        }));
        let next = request(id, &tls, CertPurpose::Node, &["10.0.0.9"]);
        assert!(refused(&SignRequest {
            signature: good.signature.clone(),
            ..next
        }));
        // 다른 CA의 노드
        let fake = ClusterCa::generate("c").unwrap();
        let (_, fake_tls) = node(&fake, "10.0.0.1");
        assert!(refused(&request(
            id,
            &fake_tls,
            CertPurpose::Node,
            &["10.0.0.9"]
        )));
        // 이름은 호스트와 IP뿐이다. 까닭의 제어 문자는 단말을 속일 수 있다.
        let malformed =
            |r: &SignRequest| matches!(check(r, &ca.cert_pem), Err(RequestError::Malformed));
        assert!(malformed(&request(
            id,
            &tls,
            CertPurpose::Node,
            &["*.example.com"]
        )));
        assert!(malformed(&request(id, &tls, CertPurpose::Node, &[])));
        let key = node_key_and_csr().unwrap().0;
        let escape = sign_request(
            &tls,
            id,
            CertPurpose::Node,
            &key,
            vec!["h".into()],
            "\x1b[2J".into(),
        );
        assert!(malformed(&escape.unwrap()));
    }

    #[test]
    fn another_nodes_address_is_refused() {
        let ca = ClusterCa::generate("c").unwrap();
        let (id, tls) = node(&ca, "10.0.0.1");
        let hosts = |id, name: &str, host: &str| NodeHosts {
            id,
            name: name.into(),
            hosts: vec![host.into(), "127.0.0.1".into()],
        };
        let nodes = [
            hosts(id, "a", "10.0.0.1"),
            hosts(Uuid::now_v7(), "b", "fd00::2"),
        ];
        let ask = |names: &[&str]| {
            let req = request(id, &tls, CertPurpose::Node, names);
            check_names(&req, &nodes, &[], &[])
        };
        ask(&["10.0.0.1", "10.0.0.9", "localhost", "127.0.0.1", "::1"]).unwrap();
        let err = ask(&["10.0.0.1", "fd00:0::2"]).unwrap_err();
        assert!(matches!(err, RequestError::TakenName { owner, .. } if owner == "b"));
        // 자기 설정을 남의 주소로 바꿔도 남의 것이다.
        let mut moved = nodes.clone();
        moved[0].hosts.push("fd00::2".into());
        let req = request(id, &tls, CertPurpose::Node, &["fd00::2"]);
        assert!(check_names(&req, &moved, &[], &[]).is_err());
    }

    #[test]
    fn names_the_certificate_does_not_have_are_told() {
        let ca = ClusterCa::generate("c").unwrap();
        let (id, tls) = node(&ca, "10.0.0.1");
        let other = NodeHosts {
            id: Uuid::now_v7(),
            name: "b".into(),
            hosts: vec!["10.0.0.2".into()],
        };
        let nodes = [other];
        let api_names = ["vm.example.com".to_string(), "10.0.0.2".into()];
        let ask = |purpose, names: &[&str]| {
            let req = request(id, &tls, purpose, names);
            check_names(&req, &nodes, &api_names, &[])
                .map(|()| new_names(&req, &nodes, &api_names).unwrap())
        };
        let same = ["10.0.0.1", "::ffff:10.0.0.1", "localhost", "::1"];
        assert!(ask(CertPurpose::Node, &same).unwrap().is_empty());
        assert_eq!(
            ask(CertPurpose::Node, &["10.0.0.1", "vm.example.com"]).unwrap(),
            ["vm.example.com"]
        );
        // API 이름은 API 인증서에만 저절로 된다. 다른 노드의 주소면 알린다.
        assert!(
            ask(CertPurpose::Api, &["10.0.0.1", "vm.example.com"])
                .unwrap()
                .is_empty()
        );
        assert_eq!(ask(CertPurpose::Api, &["10.0.0.2"]).unwrap(), ["10.0.0.2"]);
        assert!(ask(CertPurpose::Node, &["10.0.0.2"]).is_err());
    }

    #[test]
    fn an_s3_request_may_only_name_the_s3_host_and_addresses() {
        let ca = ClusterCa::generate("c").unwrap();
        let (id, tls) = node(&ca, "10.0.0.1");
        let nodes = [NodeHosts {
            id,
            name: "a".into(),
            hosts: vec!["10.0.0.1".into()],
        }];
        let api = ["vm.example.com".to_string()];
        let s3 = ["s3.example.com", "*.s3.example.com", "10.0.0.50"].map(String::from);
        let ask = |names: &[&str], s3: &[String]| {
            let req = request(id, &tls, CertPurpose::S3, names);
            check(&req, &ca.cert_pem)?;
            check_names(&req, &nodes, &api, s3)?;
            Ok::<_, RequestError>(new_names(&req, &nodes, &api).unwrap())
        };
        let wanted: Vec<&str> = s3.iter().map(String::as_str).collect();
        assert!(ask(&wanted, &s3).unwrap().is_empty());
        let not_s3 = |e: RequestError| matches!(e, RequestError::NotS3(_));
        for name in [
            "other.example.com",
            "*.example.com",
            "10.0.0.9",
            "localhost",
        ] {
            assert!(
                not_s3(ask(&["s3.example.com", name], &s3).unwrap_err()),
                "{name}"
            );
        }
        // S3를 켜지 않은 클러스터에서는 아무 이름도 안 된다.
        assert!(not_s3(ask(&["s3.example.com"], &[]).unwrap_err()));
        // 설정에 들어 있어도 노드(제 노드도)의 주소와 API 이름은 안 된다.
        let bad = ["10.0.0.1".to_string(), "vm.example.com".into()];
        assert!(matches!(
            ask(&["10.0.0.1"], &bad),
            Err(RequestError::TakenName { .. })
        ));
        assert!(not_s3(ask(&["vm.example.com"], &bad).unwrap_err()));
        // 와일드카드는 S3의 요청에만 든다.
        for purpose in [CertPurpose::Node, CertPurpose::Api] {
            let req = request(id, &tls, purpose, &["*.s3.example.com"]);
            assert!(matches!(
                check(&req, &ca.cert_pem),
                Err(RequestError::Malformed)
            ));
        }
        let req = request(id, &tls, CertPurpose::S3, &["*.*.example.com"]);
        assert!(check(&req, &ca.cert_pem).is_err());
        // 서명한 인증서는 노드 간 mTLS에 쓸 수 없다.
        let req = request(id, &tls, CertPurpose::S3, &wanted);
        let cert = issue(&ca, &req).unwrap();
        assert!(answers(&cert, &req, &ca.cert_pem));
        assert!(!crate::signed_node_cert(&ca.cert_pem, &cert, id));
    }
}
