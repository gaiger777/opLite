//! CA 키가 잠긴 클러스터에서 이 노드의 인증서를 지키는 [`CertKeeper`](계획 171 §5). 노드가 스스로 서명하지 못하므로, 빠진 이름이
//! 있거나 곧 만료되면 새 키를 만들어 서명을 요청하고(노드 간 RPC `SyncCerts`) 관리자가 서명한 것을 받아 끼운다. 그동안은 옛
//! 인증서로 돈다.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::pki::request::sign_request;
use orbivisor_peer::pki::{
    ApiTls, NodeTls, PkiError, cert_names, drop_pending_key, needs_renewal, pending_key,
};
use orbivisor_peer::{CertDesk, IssuedCert, Peers};
use orbivisor_types::ca::{CaRequestSpec, CertPurpose, SignRequest};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::host::same_host;
use orbivisor_types::node::NodeSpec;
use tokio::sync::Notify;

/// 바라는 것과 서명된 것을 견주는 간격
const INTERVAL: Duration = Duration::from_secs(5);
/// 노드 하나에 거는 호출의 제한 시간
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

pub struct CertKeeper {
    pub cluster: Arc<Cluster>,
    pub peers: Arc<Peers>,
    /// 이 노드에서 바로 요청을 두는 처리. 위트니스에는 없다.
    pub desk: Option<Arc<dyn CertDesk>>,
    /// 노드 TLS 자료의 디렉터리
    pub pki: PathBuf,
    /// 지금 쓰는 노드 인증서
    pub tls: NodeTls,
    /// 설정이 바라는 노드 인증서의 이름
    pub names: Vec<String>,
    /// 새 API 인증서를 끼웠음을 `ApiCertAgent`에 알린다. API가 없거나 관리자 인증서를 쓰면 없다.
    pub api: Option<Arc<Notify>>,
    /// 새 노드 인증서를 끼웠다. 데몬을 다시 시작해야 쓴다.
    pub restart: Box<dyn Fn(String) + Send + Sync>,
}

/// 새 인증서가 필요한 까닭. 필요 없으면 `None`이다.
fn reason(cert_pem: &str, names: &[String]) -> Result<Option<String>, PkiError> {
    let have = cert_names(cert_pem)?;
    let missing: Vec<&str> = names
        .iter()
        .filter(|want| !have.iter().any(|h| same_host(h, want)))
        .map(String::as_str)
        .collect();
    Ok(if !missing.is_empty() {
        Some(format!("new names: {}", missing.join(", ")))
    } else if needs_renewal(cert_pem)? {
        Some("the certificate expires soon".into())
    } else {
        None
    })
}

impl CertKeeper {
    /// 잠긴 클러스터인지(스스로 서명할 CA 키가 없는지)
    fn locked(&self) -> bool {
        self.cluster
            .list::<ClusterSpec>()
            .ok()
            .and_then(|(_, l)| l.into_iter().next())
            .is_some_and(|c| c.spec.ca_key_pem.is_empty() && c.spec.ca_key_locked.is_some())
    }

    fn request(
        &self,
        purpose: CertPurpose,
        names: Vec<String>,
        reason: String,
    ) -> Result<SignRequest, String> {
        let key = pending_key(&self.pki, purpose).map_err(|e| e.to_string())?;
        sign_request(&self.tls, self.cluster.id().0, purpose, &key, names, reason)
            .map_err(|e| e.to_string())
    }

    /// 지금 바라는 인증서 전부
    fn wants(&self) -> Result<Vec<SignRequest>, String> {
        let text = |e: PkiError| e.to_string();
        let mut wants = Vec::new();
        if let Some(why) = reason(&self.tls.cert_pem, &self.names).map_err(text)? {
            wants.push(self.request(CertPurpose::Node, self.names.clone(), why)?);
        }
        if self.api.is_some() {
            let extra = crate::settings::current(&self.cluster)
                .map_err(|e| e.to_string())?
                .spec
                .api_names;
            let kept = ApiTls::load(&self.pki).map_err(text)?;
            // API 이름이 없으면 노드 인증서를 그대로 쓴다.
            if !extra.is_empty() {
                let mut names = self.names.clone();
                for name in extra {
                    if !names.iter().any(|n| same_host(n, &name)) {
                        names.push(name);
                    }
                }
                let why = match &kept {
                    Some(k) => reason(&k.cert_pem, &names).map_err(text)?,
                    None => Some("API names were set".into()),
                };
                if let Some(why) = why {
                    wants.push(self.request(CertPurpose::Api, names, why)?);
                }
            }
        }
        Ok(wants)
    }

    /// 리더부터 차례로 물어 답하는 노드에서 서명된 인증서를 받는다. 이 노드의 저장소는 뒤처졌을 수 있어(주소가 바뀌어 복제를
    /// 받지 못함) 마지막에 쓴다.
    async fn sync(&self, wants: &[SignRequest]) -> Result<Vec<IssuedCert>, String> {
        let me = self.cluster.id();
        let members = self.cluster.members();
        let mut targets: Vec<NodeId> = members.links.keys().copied().collect();
        targets.sort_by_key(|id| (Some(*id) != members.leader, *id));
        let mut last = "no other node".to_string();
        for id in targets.into_iter().filter(|id| *id != me) {
            // 이 노드가 리더면 저장소가 가장 새롭다.
            if members.leader == Some(me) && self.desk.is_some() {
                break;
            }
            let Some(addr) = members.addr(id) else {
                continue;
            };
            match self
                .peers
                .sync_certs(id, addr, wants.to_vec(), CALL_TIMEOUT)
                .await
            {
                Ok(certs) => return Ok(certs),
                Err(e) => last = e.message().to_string(),
            }
        }
        match &self.desk {
            Some(desk) => desk.sync(me.0, wants.to_vec()).await,
            None => Err(last),
        }
    }

    /// 새 노드 인증서로 다시 시작할 차례인지. 여러 노드가 함께 서명받아도 과반수가 함께 끊기지 않게, 서명을 받고 아직 다시
    /// 시작하지 않은(요청이 남은) 온라인 노드 가운데 id가 가장 작은 것부터 한다.
    fn my_turn(&self) -> bool {
        let me = self.cluster.id().0;
        let Ok((_, requests)) = self.cluster.list::<CaRequestSpec>() else {
            return true;
        };
        !requests.iter().any(|r| {
            let other = r.spec.request.node;
            r.spec.request.purpose == CertPurpose::Node
                && r.status.cert_pem.is_some()
                && other < me
                && matches!(self.cluster.get::<NodeSpec>(other), Ok(Some(n)) if n.status.online)
        })
    }

    /// 서명된 인증서를 끼운다. 노드 인증서를 끼웠으면 true(데몬을 다시 시작한다).
    fn install(&self, certs: Vec<IssuedCert>) -> Result<bool, PkiError> {
        let mut restart = false;
        for cert in certs {
            match cert.purpose {
                CertPurpose::Api => {
                    let key = pending_key(&self.pki, CertPurpose::Api)?;
                    save_api(&self.pki, &cert.cert_pem, &key)?;
                    tracing::info!("installed the API certificate an administrator signed");
                    if let Some(api) = &self.api {
                        api.notify_one();
                    }
                }
                CertPurpose::Node if self.my_turn() => {
                    NodeTls::install(&self.pki, &cert.cert_pem)?;
                    restart = true;
                }
                CertPurpose::Node => {}
            }
        }
        Ok(restart)
    }

    /// 한 번 맞춘다. `asked`는 서버에 남아 있을 수 있는 요청이 있는지다(처음에는 지난 데몬이 남긴 것이 있을 수 있어 true).
    async fn step(&self, asked: &mut bool) -> Result<bool, String> {
        if !self.locked() {
            return Ok(false);
        }
        let wants = self.wants()?;
        if wants.is_empty() && !*asked {
            return Ok(false);
        }
        let certs = self.sync(&wants).await?;
        *asked = !wants.is_empty();
        self.install(certs).map_err(|e| e.to_string())
    }

    /// 데몬이 도는 동안 맞춘다. 새 노드 인증서를 끼우면 다시 시작을 부탁하고 끝난다.
    pub async fn run(self) {
        let mut asked = true;
        loop {
            match self.step(&mut asked).await {
                Ok(true) => {
                    return (self.restart)(
                        "a new node certificate was installed; restarting to use it".into(),
                    );
                }
                Ok(false) => {}
                Err(e) => tracing::warn!(error = %e, "cannot ask for this node's certificates"),
            }
            tokio::time::sleep(INTERVAL).await;
        }
    }
}

fn save_api(dir: &Path, cert_pem: &str, key: &str) -> Result<(), PkiError> {
    let api = ApiTls {
        cert_pem: cert_pem.to_string(),
        key_pem: key.to_string(),
    };
    orbivisor_peer::tls::check_pair(&api.cert_pem, &api.key_pem)?;
    api.save(dir)?;
    drop_pending_key(dir, CertPurpose::Api)
}

#[cfg(test)]
mod tests {
    use orbivisor_peer::pki::{ClusterCa, node_key_and_csr};

    use super::*;

    #[test]
    fn a_certificate_is_wanted_only_for_missing_names() {
        let ca = ClusterCa::generate("c").unwrap();
        let (_, csr) = node_key_and_csr().unwrap();
        let sans = ["10.0.0.1".to_string(), "fd00::1".into(), "old.lan".into()];
        let cert = ca.sign_node(&csr, uuid::Uuid::now_v7(), &sans).unwrap();
        let ask = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
            reason(&cert, &names).unwrap()
        };
        // 남은 옛 이름은 까닭이 아니다. 같은 주소의 다른 표기도 있는 것이다.
        assert_eq!(ask(&["10.0.0.1", "fd00:0::1"]), None);
        assert_eq!(
            ask(&["10.0.0.1", "10.0.0.9"]).unwrap(),
            "new names: 10.0.0.9"
        );
    }
}
