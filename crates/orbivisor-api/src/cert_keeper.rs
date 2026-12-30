//! CA 키가 잠긴 클러스터에서 이 노드의 인증서를 지키는 [`CertKeeper`](계획 171 §5). 노드가 스스로 서명하지 못하므로, 빠진 이름이
//! 있거나 곧 만료되면 새 키를 만들어 서명을 요청하고(노드 간 RPC `SyncCerts`) 관리자가 서명한 것을 받아 끼운다. 그동안은 옛
//! 인증서로 돈다.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::types::NodeId;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_peer::pki::request::sign_request;
use orbivisor_peer::pki::{
    ApiTls, NodeTls, PkiError, cert_names, drop_pending_key, fingerprint, needs_renewal,
    pending_key, rotation, signed_api_cert, signed_node_cert,
};
use orbivisor_peer::{CertDesk, IssuedCert, Peers};
use orbivisor_types::audit_sign::KeyCert;
use orbivisor_types::ca::{CaRequestSpec, CaStep, CertPurpose, NodeCa, SignRequest};
use orbivisor_types::ceph::{CEPH_NAME, CephSpec};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::host::same_host;
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::task::{TaskSpec, TaskState};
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
    fn spec(&self) -> Option<ClusterSpec> {
        let (_, list) = self.cluster.list::<ClusterSpec>().ok()?;
        list.into_iter().next().map(|c| c.spec)
    }

    /// 이 노드가 스스로 서명하지 못하는지: CA 키가 잠겼거나, 새 CA로 인증서를 바꾸는 중이다.
    fn asks(spec: &ClusterSpec) -> bool {
        reissuing(spec) || (spec.ca_key_pem.is_empty() && spec.ca_key_locked.is_some())
    }

    fn api_names(&self) -> Result<Vec<String>, String> {
        let settings = crate::settings::current(&self.cluster).map_err(|e| e.to_string())?;
        Ok(settings.spec.api_names)
    }

    /// 이 노드의 S3 게이트웨이(계획 195)가 클러스터 CA에게 받을 인증서의 이름. 게이트웨이가 없으면 비어 있다.
    fn s3_names(&self) -> Result<Vec<String>, String> {
        let ceph = self.cluster.get_by_name::<CephSpec>(CEPH_NAME);
        let me = self.cluster.id().0;
        match ceph.map_err(|e| e.to_string())? {
            Some(c) if c.status.rgw.contains(&me) => {
                crate::s3_agent::ca_names(&self.cluster).map_err(|e| e.to_string())
            }
            _ => Ok(Vec::new()),
        }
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
    fn wants(&self, spec: &ClusterSpec) -> Result<Vec<SignRequest>, String> {
        let text = |e: PkiError| e.to_string();
        let new_ca = || Some("the cluster CA was replaced".to_string());
        let (issuer, _) = spec.issuing_ca();
        let mut wants = Vec::new();
        let why = if signed_node_cert(issuer, &self.tls.cert_pem, self.cluster.id().0) {
            reason(&self.tls.cert_pem, &self.names).map_err(text)?
        } else {
            new_ca()
        };
        if let Some(why) = why {
            wants.push(self.request(CertPurpose::Node, self.names.clone(), why)?);
        }
        if self.api.is_some() {
            let extra = self.api_names()?;
            let kept = if reissuing(spec) {
                rotation::next_api(&self.pki)
            } else {
                ApiTls::load(&self.pki)
            }
            .map_err(text)?;
            // API 이름이 없으면 노드 인증서를 그대로 쓴다.
            if !extra.is_empty() {
                let mut names = self.names.clone();
                for name in extra {
                    if !names.iter().any(|n| same_host(n, &name)) {
                        names.push(name);
                    }
                }
                let why = match &kept {
                    Some(k) if !signed_api_cert(issuer, &k.cert_pem) => new_ca(),
                    Some(k) => reason(&k.cert_pem, &names).map_err(text)?,
                    None => Some("API names were set".into()),
                };
                if let Some(why) = why {
                    wants.push(self.request(CertPurpose::Api, names, why)?);
                }
            }
        }
        let names = self.s3_names()?;
        if !names.is_empty() {
            let kept = if reissuing(spec) {
                rotation::next_s3(&self.pki)
            } else {
                ApiTls::load_s3(&self.pki)
            }
            .map_err(text)?;
            let why = match &kept {
                Some(k) if !signed_api_cert(issuer, &k.cert_pem) => new_ca(),
                Some(k) if !crate::s3_agent::names_match(&k.cert_pem, &names) => {
                    Some("the S3 name or addresses changed".into())
                }
                Some(k) => reason(&k.cert_pem, &names).map_err(text)?,
                None => Some("the S3 gateway needs a certificate".into()),
            };
            if let Some(why) = why {
                wants.push(self.request(CertPurpose::S3, names, why)?);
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
    fn my_turn(&self, spec: &ClusterSpec) -> bool {
        let me = self.cluster.id().0;
        if let Some(r) = &spec.ca_rotation
            && let Ok(next) = fingerprint(&r.new_ca_pem)
        {
            return self.after_lower(|n| crate::ca_rotation::done(n, r.step, &next));
        }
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
    fn install(&self, spec: &ClusterSpec, certs: Vec<IssuedCert>) -> Result<bool, String> {
        let text = |e: PkiError| e.to_string();
        let (issuer, _) = spec.issuing_ca();
        let mut restart = false;
        for cert in certs {
            let ours = match cert.purpose {
                CertPurpose::Node => signed_node_cert(issuer, &cert.cert_pem, self.cluster.id().0),
                CertPurpose::Api | CertPurpose::S3 => signed_api_cert(issuer, &cert.cert_pem),
            };
            if !ours {
                return Err("a received certificate is not from the cluster CA".into());
            }
            match cert.purpose {
                CertPurpose::Api => {
                    let key = pending_key(&self.pki, CertPurpose::Api).map_err(text)?;
                    save(
                        &self.pki,
                        cert.purpose,
                        &cert.cert_pem,
                        &key,
                        reissuing(spec),
                    )
                    .map_err(text)?;
                    tracing::info!("installed the API certificate an administrator signed");
                    if let Some(api) = &self.api {
                        api.notify_one();
                    }
                }
                CertPurpose::Node if self.my_turn(spec) && !self.busy() => {
                    if reissuing(spec) {
                        let serve_old = self.api_names()?.is_empty();
                        rotation::keep_old(&self.pki, &self.tls, serve_old).map_err(text)?;
                    }
                    NodeTls::install(&self.pki, &cert.cert_pem).map_err(text)?;
                    restart = true;
                }
                CertPurpose::S3 => {
                    // 게이트웨이의 파일은 `S3Agent`가 맞춘다.
                    let key = pending_key(&self.pki, CertPurpose::S3).map_err(text)?;
                    save(
                        &self.pki,
                        cert.purpose,
                        &cert.cert_pem,
                        &key,
                        reissuing(spec),
                    )
                    .map_err(text)?;
                    tracing::info!("received the S3 certificate an administrator signed");
                }
                CertPurpose::Node => {}
            }
        }
        Ok(restart)
    }

    /// 한 번 맞춘다. `asked`는 서버에 남아 있을 수 있는 요청이 있는지다(처음에는 지난 데몬이 남긴 것이 있을 수 있어 true).
    async fn step(&self, asked: &mut bool) -> Result<bool, String> {
        let Some(spec) = self.spec() else {
            return Ok(false);
        };
        if self.follow_rotation(&spec).await? {
            return Ok(true);
        }
        if !Self::asks(&spec) {
            return Ok(false);
        }
        let wants = self.wants(&spec)?;
        if wants.is_empty() && !*asked {
            return Ok(false);
        }
        let certs = self.sync(&wants).await?;
        *asked = !wants.is_empty();
        self.install(&spec, certs)
    }

    /// id가 더 작은 노드가 모두 `ready`인지. CA를 교체할 때 노드는 이 차례로 하나씩 다시 시작한다. 꺼진 노드도 기다린다: 다시
    /// 뜨는 중인 노드일 수 있고, 어차피 교체는 모든 노드가 있어야 끝난다.
    fn after_lower(&self, ready: impl Fn(&Node) -> bool) -> bool {
        let me = self.cluster.id().0;
        self.cluster
            .list::<NodeSpec>()
            .is_ok_and(|(_, nodes)| nodes.iter().filter(|n| n.id < me).all(ready))
    }

    /// 이 노드에서 돌거나 이 노드로 VM을 옮기는 작업이 있는지. 교체하느라 다시 시작해 끊지 않는다.
    fn busy(&self) -> bool {
        let me = self.cluster.id().0;
        self.cluster.list::<TaskSpec>().is_ok_and(|(_, tasks)| {
            tasks.iter().any(|t| {
                (t.spec.node == me || t.spec.op.target_node() == Some(me))
                    && t.status.state == TaskState::Running
            })
        })
    }

    /// CA 교체의 지금 단계를 이 노드에서 한다. 디스크의 TLS 자료를 바꾸어 다시 시작해야 하면 true. 마친 단계와 막힌 까닭은 노드
    /// 상태에 알린다.
    async fn follow_rotation(&self, spec: &ClusterSpec) -> Result<bool, String> {
        let text = |e: PkiError| e.to_string();
        let mut now = NodeCa {
            trusted: rotation::fingerprints(&self.tls.ca_pem).map_err(text)?,
            key: KeyCert::parse(&self.tls.cert_pem)
                .map_err(|e| e.to_string())?
                .fingerprint()
                .to_string(),
            done: None,
            next: None,
            error: None,
        };
        let restart = self.rotation_step(spec, &mut now).unwrap_or_else(|e| {
            now.error = Some(e);
            false
        });
        self.report(now).await?;
        Ok(restart)
    }

    fn rotation_step(&self, spec: &ClusterSpec, now: &mut NodeCa) -> Result<bool, String> {
        let text = |e: PkiError| e.to_string();
        let Some(r) = &spec.ca_rotation else {
            // 끝났거나 되돌렸다: 지금 CA 하나만 믿는다.
            let current = [fingerprint(&spec.ca_cert_pem).map_err(text)?];
            if now.trusted == current {
                return Ok(false);
            }
            let settled = |n: &Node| n.status.ca.as_ref().is_some_and(|ca| ca.trusted == current);
            if !self.after_lower(settled) || self.busy() {
                return Ok(false);
            }
            if !now.trusted.contains(&current[0]) {
                return Err("this node does not trust the cluster CA".into());
            }
            rotation::settle(&self.pki).map_err(text)?;
            rotation::keep_only(&self.pki, &spec.ca_cert_pem).map_err(text)?;
            return Ok(true);
        };
        let next = fingerprint(&r.new_ca_pem).map_err(text)?;
        now.next = Some(next.clone());
        let me = self.cluster.id().0;
        let turn = || self.my_turn(spec) && !self.busy();
        let new_cert = signed_node_cert(&r.new_ca_pem, &self.tls.cert_pem, me);
        match r.step {
            CaStep::Trust if now.trusted.contains(&next) => now.done = Some(CaStep::Trust),
            CaStep::Trust => {
                let signature = r.signature.as_deref();
                let may =
                    rotation::may_trust(&self.pki, &self.tls.ca_pem, &r.new_ca_pem, signature);
                if !may.map_err(text)? {
                    return Err(match signature {
                        Some(_) => "the new CA is not signed by the CA this node trusts".into(),
                        None => format!("run `orbivisord trust-ca {next}` as root on this node"),
                    });
                }
                if turn() {
                    rotation::add_trust(&self.pki, &r.new_ca_pem).map_err(text)?;
                    return Ok(true);
                }
            }
            CaStep::Reissue => {
                // 노드 인증서와 (이름이 있으면) 바깥 API의 새 인증서까지 받아 두었다.
                if new_cert && self.wants(spec)?.is_empty() {
                    now.done = Some(CaStep::Reissue);
                }
            }
            CaStep::Abort if new_cert => {
                if turn() {
                    rotation::restore_old(&self.pki).map_err(text)?;
                    return Ok(true);
                }
            }
            CaStep::Abort => {
                rotation::restore_old(&self.pki).map_err(text)?;
                now.done = Some(CaStep::Abort);
            }
        }
        Ok(false)
    }

    /// 노드 상태 `ca`를 바뀔 때만 쓴다.
    async fn report(&self, ca: NodeCa) -> Result<(), String> {
        let me = self.cluster.id().0;
        let Some(node) = self
            .cluster
            .get::<NodeSpec>(me)
            .map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        if node.status.ca.as_ref() == Some(&ca) {
            return Ok(());
        }
        let mut status = node.status;
        status.ca = Some(ca);
        // 그새 다른 곳이 상태를 썼으면 다음 번에 다시 쓴다.
        match self
            .cluster
            .update_status_checked::<NodeSpec>(me, node.revision, &status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(_)) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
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
            if let Err(e) =
                crate::ovn_pins::publish(&self.cluster, self.cluster.id().0, &self.pki).await
            {
                tracing::warn!(error = %e, "cannot publish this node's OVN certificate");
            }
            tokio::time::sleep(INTERVAL).await;
        }
    }
}

/// 새 CA로 노드 인증서를 바꾸는 단계인지
fn reissuing(spec: &ClusterSpec) -> bool {
    matches!(&spec.ca_rotation, Some(r) if r.step == CaStep::Reissue)
}

/// 받은 API나 S3의 인증서를 둔다. 교체하는 동안(`next`)의 것은 끝날 때까지 쓰지 않는다.
fn save(
    dir: &Path,
    purpose: CertPurpose,
    cert_pem: &str,
    key: &str,
    next: bool,
) -> Result<(), PkiError> {
    let api = ApiTls {
        cert_pem: cert_pem.to_string(),
        key_pem: key.to_string(),
    };
    orbivisor_peer::tls::check_pair(&api.cert_pem, &api.key_pem)?;
    match (purpose, next) {
        (CertPurpose::S3, true) => rotation::save_next_s3(dir, &api)?,
        (CertPurpose::S3, false) => api.save_s3(dir)?,
        (_, true) => rotation::save_next_api(dir, &api)?,
        (_, false) => api.save(dir)?,
    }
    drop_pending_key(dir, purpose)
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
