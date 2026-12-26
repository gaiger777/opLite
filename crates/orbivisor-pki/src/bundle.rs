//! 합류 토큰이 나르는 노드 묶음(계획 171 §4).
//!
//! 관리자의 CLI나 브라우저가 새 노드의 키와 인증서를 만들어 토큰의 비밀로 감싸 서버에 맡긴다. 서버는 비밀에서 뽑은 확인
//! 값의 해시만 가져, 토큰을 확인할 수는 있어도 묶음을 풀지는 못한다.

use std::fmt;

use orbivisor_types::ca::WrappedBundle;
use ring::hkdf;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::lock::{aead_key, open, seal};
use crate::{ClusterCa, NodeTls, PkiError, fingerprint, node_key_and_csr, signed_node_cert};

/// 미리 서명한 토큰의 머리. 옛 토큰(`oplj_`)은 비밀을 서버에 보내고 서버가 서명한다.
pub const TOKEN_PREFIX: &str = "oplk_";
const SECRET_BYTES: usize = 32;
const CHECK_INFO: &[u8] = b"orbivisor-join-check-v2";
const WRAP_INFO: &[u8] = b"orbivisor-join-wrap-v2";

#[derive(Debug, thiserror::Error)]
pub enum BundleError {
    #[error("this is not a join token")]
    BadToken,
    #[error("the join token does not open the node certificate bundle")]
    WrongToken,
    #[error("the node certificate bundle is not signed by the cluster CA in the join URL")]
    NotThisCluster,
    #[error(transparent)]
    Pki(#[from] PkiError),
}

/// 새 노드 하나가 클러스터 구성원으로 뜨는 데 필요한 것 전부
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeBundle {
    pub node: Uuid,
    pub name: String,
    pub cert_pem: String,
    pub key_pem: String,
    pub api_cert_pem: String,
    pub api_key_pem: String,
    pub ca_pem: String,
    /// 클러스터 태그(VXLAN 장치의 주인 표시). 새 노드가 클러스터 정보를 받기 전에 쓴다.
    pub tag: String,
}

impl fmt::Debug for NodeBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeBundle")
            .field("node", &self.node)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Drop for NodeBundle {
    fn drop(&mut self) {
        self.key_pem.zeroize();
        self.api_key_pem.zeroize();
    }
}

impl NodeBundle {
    /// 새 노드의 키 둘을 만들어 `ca`로 서명한다. `names`는 노드에 닿는 호스트·IP, `api_names`는 API 인증서에 더할 이름이다.
    pub fn issue(
        ca: &ClusterCa,
        node: Uuid,
        name: &str,
        names: &[String],
        api_names: &[String],
        tag: &str,
    ) -> Result<Self, PkiError> {
        let (key_pem, csr) = node_key_and_csr()?;
        let cert_pem = ca.sign_node(&csr, node, names)?;
        let (api_cert_pem, api_key_pem) = crate::api_cert(ca, &cert_pem, api_names)?;
        Ok(Self {
            node,
            name: name.to_string(),
            cert_pem,
            key_pem,
            api_cert_pem,
            api_key_pem,
            ca_pem: ca.cert_pem.clone(),
            tag: tag.to_string(),
        })
    }

    pub fn tls(&self) -> NodeTls {
        NodeTls {
            ca_pem: self.ca_pem.clone(),
            cert_pem: self.cert_pem.clone(),
            key_pem: self.key_pem.clone(),
        }
    }

    /// 조인 URL이 가리키는 CA(`ca_fingerprint`)가 이 묶음의 노드에게 낸 인증서인지, 키가 짝인지 본다.
    fn check(&self, ca_fingerprint: &str) -> Result<(), BundleError> {
        let ours = fingerprint(&self.ca_pem)? == ca_fingerprint
            && signed_node_cert(&self.ca_pem, &self.cert_pem, self.node)
            && crate::key_matches(&self.cert_pem, &self.key_pem) == Some(true)
            && crate::key_matches(&self.api_cert_pem, &self.api_key_pem) == Some(true);
        if ours {
            Ok(())
        } else {
            Err(BundleError::NotThisCluster)
        }
    }
}

/// 토큰의 비밀. 조인 URL에만 있고 서버로 보내지 않는다.
pub struct TokenSecret(Zeroizing<[u8; SECRET_BYTES]>);

impl fmt::Debug for TokenSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenSecret(<redacted>)")
    }
}

impl TokenSecret {
    pub fn generate() -> Self {
        let mut secret = Zeroizing::new([0u8; SECRET_BYTES]);
        getrandom::fill(secret.as_mut()).expect("system random source");
        Self(secret)
    }

    /// 조인 URL의 토큰 `oplk_<id>_<비밀 16진수>`
    pub fn token(&self, id: Uuid) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "{TOKEN_PREFIX}{}_{}",
            id.simple(),
            hex::encode(self.0.as_slice())
        ))
    }

    /// 조인 URL의 토큰에서 id와 비밀을 읽는다.
    pub fn parse(token: &str) -> Result<(Uuid, Self), BundleError> {
        let (id, secret) = token
            .strip_prefix(TOKEN_PREFIX)
            .and_then(|rest| rest.split_once('_'))
            .ok_or(BundleError::BadToken)?;
        let id = Uuid::try_parse(id).map_err(|_| BundleError::BadToken)?;
        let mut out = Zeroizing::new([0u8; SECRET_BYTES]);
        hex::decode_to_slice(secret, out.as_mut()).map_err(|_| BundleError::BadToken)?;
        Ok((id, Self(out)))
    }

    /// 서버에 토큰을 가졌음을 보이는 값(16진수). 이 값으로는 묶음을 풀 수 없다.
    pub fn check_value(&self) -> String {
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &[]).extract(self.0.as_slice());
        let info = [CHECK_INFO];
        let okm = prk
            .expand(&info, hkdf::HKDF_SHA256)
            .expect("one hash length is a valid HKDF length");
        let mut out = [0u8; 32];
        okm.fill(&mut out).expect("the length matches");
        hex::encode(out)
    }

    /// 묶음을 토큰 `id`에 묶어 감싼다.
    pub fn wrap(&self, bundle: &NodeBundle, id: Uuid) -> WrappedBundle {
        let plain =
            Zeroizing::new(serde_json::to_vec(bundle).expect("a bundle is always valid JSON"));
        let (nonce, sealed) = seal(
            &aead_key(self.0.as_slice(), WRAP_INFO),
            id.as_bytes(),
            &plain,
        );
        WrappedBundle { nonce, sealed }
    }

    /// 감싼 묶음을 풀고 조인 URL의 CA가 낸 것인지 확인한다.
    pub fn unwrap(
        &self,
        wrapped: &WrappedBundle,
        id: Uuid,
        ca_fingerprint: &str,
    ) -> Result<NodeBundle, BundleError> {
        let plain = open(
            &aead_key(self.0.as_slice(), WRAP_INFO),
            id.as_bytes(),
            &wrapped.nonce,
            &wrapped.sealed,
        )
        .ok_or(BundleError::WrongToken)?;
        let bundle: NodeBundle =
            serde_json::from_slice(&plain).map_err(|_| BundleError::WrongToken)?;
        bundle.check(ca_fingerprint)?;
        Ok(bundle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(ca: &ClusterCa) -> NodeBundle {
        let names = ["10.0.0.7".to_string()];
        let api = ["vm.example.com".to_string()];
        NodeBundle::issue(ca, Uuid::now_v7(), "node2", &names, &api, "0123456789ab").unwrap()
    }

    #[test]
    fn a_token_opens_only_its_own_bundle() {
        let ca = ClusterCa::generate("c").unwrap();
        let fp = fingerprint(&ca.cert_pem).unwrap();
        let (secret, id) = (TokenSecret::generate(), Uuid::now_v7());
        let made = bundle(&ca);
        let wrapped = secret.wrap(&made, id);
        let (back_id, back) = TokenSecret::parse(&secret.token(id)).unwrap();
        assert_eq!(back_id, id);
        let got = back.unwrap(&wrapped, id, &fp).unwrap();
        assert_eq!((got.node, &got.key_pem), (made.node, &made.key_pem));
        assert!(
            crate::cert_names(&got.api_cert_pem)
                .unwrap()
                .contains(&"vm.example.com".into())
        );

        // 다른 토큰의 묶음, 다른 비밀
        assert!(matches!(
            back.unwrap(&wrapped, Uuid::now_v7(), &fp),
            Err(BundleError::WrongToken)
        ));
        assert!(matches!(
            TokenSecret::generate().unwrap(&wrapped, id, &fp),
            Err(BundleError::WrongToken)
        ));
    }

    /// 확인 값은 서버가 본다. 그것을 비밀로 써도 풀리지 않는다.
    #[test]
    fn the_check_value_does_not_open_the_bundle() {
        let ca = ClusterCa::generate("c").unwrap();
        let fp = fingerprint(&ca.cert_pem).unwrap();
        let (secret, id) = (TokenSecret::generate(), Uuid::now_v7());
        let wrapped = secret.wrap(&bundle(&ca), id);
        let check = secret.check_value();
        assert!(!secret.token(id).contains(&check));
        let (_, server) =
            TokenSecret::parse(&format!("{TOKEN_PREFIX}{}_{check}", id.simple())).unwrap();
        assert!(server.unwrap(&wrapped, id, &fp).is_err());
    }

    /// 묶음 안이 어긋나면(다른 CA, 남의 키, 다른 노드의 인증서) 쓰지 않는다.
    #[test]
    fn a_bundle_of_another_cluster_or_node_is_refused() {
        let ca = ClusterCa::generate("c").unwrap();
        let other = ClusterCa::generate("c").unwrap();
        let fp = fingerprint(&ca.cert_pem).unwrap();
        let (secret, id) = (TokenSecret::generate(), Uuid::now_v7());
        let refused = |b: &NodeBundle| {
            matches!(
                secret.unwrap(&secret.wrap(b, id), id, &fp),
                Err(BundleError::NotThisCluster)
            )
        };
        assert!(refused(&bundle(&other)));
        let mut forged = bundle(&other);
        forged.ca_pem = ca.cert_pem.clone();
        assert!(refused(&forged), "signed by another CA");
        let mut wrong_key = bundle(&ca);
        wrong_key.key_pem = bundle(&ca).key_pem.clone();
        assert!(refused(&wrong_key));
        let mut wrong_node = bundle(&ca);
        wrong_node.node = Uuid::now_v7();
        assert!(refused(&wrong_node));
        assert!(!refused(&bundle(&ca)));
    }

    #[test]
    fn debug_hides_the_keys_and_old_tokens_are_not_parsed() {
        let ca = ClusterCa::generate("c").unwrap();
        assert!(!format!("{:?}", bundle(&ca)).contains("PRIVATE KEY"));
        assert_eq!(
            format!("{:?}", TokenSecret::generate()),
            "TokenSecret(<redacted>)"
        );
        for bad in ["oplj_x_y", "oplk_", "oplk_x_y", ""] {
            assert!(matches!(
                TokenSecret::parse(bad),
                Err(BundleError::BadToken)
            ));
        }
    }
}
