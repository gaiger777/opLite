//! S3 게이트웨이(RGW, 계획 195)의 노드 쪽: 인증서와 건강. Task와 [`S3Agent`]가 [`S3Gateway`]를 함께 쓴다.
//!
//! 인증서는 설정 `certificate`(올린 것·ACME)이거나 클러스터 CA가 낸다. 게이트웨이는 파일이 바뀌면 다시 켜지 않고 읽는다. 새 인증서를
//! 얻지 못하면(CA 키가 잠김, 아직 받지 못함) 쓰던 파일을 그대로 둔다. CA 키가 잠겼으면 `CertKeeper`가 요청해 받아 둔다.
//!
//! 건강은 게이트웨이가 이 노드에서 답하는지다. S3 주소를 붙이는 VIP 에이전트가 [`S3Health`]로 본다.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::VipAddress;
use orbivisor_driver::ceph::CephHost;
use orbivisor_peer::pki::{ApiTls, ClusterCa, cert_names, needs_renewal, s3_cert, signed_api_cert};
use orbivisor_store::backend::s3_admin::S3Admin;
use orbivisor_types::acme::CertificateSpec;
use orbivisor_types::ca::{CaRequestSpec, CertPurpose};
use orbivisor_types::ceph::{CEPH_NAME, CephSpec, S3Keys};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::host::same_host;
use orbivisor_types::lb_proxy::LbCertRef;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::s3::{CephS3, parse_address, rgw_name};
use orbivisor_types::tls_certificate::TlsCertificateSpec;
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

/// 게이트웨이를 보는 간격이자 답을 기다리는 시간
const PROBE_EVERY: Duration = Duration::from_secs(1);
/// 잇달아 이만큼 답하지 않으면 건강하지 않다.
const PROBE_FAILURES: u32 = 2;
/// 인증서를 맞추는 간격
const CERT_EVERY: Duration = Duration::from_secs(10);

/// 이 노드의 게이트웨이가 답하는지 보는 것
#[async_trait]
pub trait S3Probe: Send + Sync {
    async fn answers(&self, port: u16) -> bool;
}

/// 이 노드의 게이트웨이에 HTTPS로 묻는다. 이름 없이 물으므로 인증서는 보지 않는다.
pub struct LocalProbe(reqwest::Client);

impl LocalProbe {
    pub fn new() -> Result<Self, reqwest::Error> {
        reqwest::Client::builder()
            .timeout(PROBE_EVERY)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .tls_danger_accept_invalid_certs(true)
            .build()
            .map(Self)
    }
}

#[async_trait]
impl S3Probe for LocalProbe {
    async fn answers(&self, port: u16) -> bool {
        let reply = self.0.get(format!("https://127.0.0.1:{port}/")).send();
        // 게이트웨이의 답에는 늘 이 머리글이 있다. 같은 포트의 다른 서버와 구별한다.
        reply.await.is_ok_and(|r| {
            !r.status().is_server_error() && r.headers().contains_key("x-amz-request-id")
        })
    }
}

/// VIP 에이전트의 한 바퀴
#[derive(Debug, Clone, Copy)]
struct Round {
    /// 그 바퀴가 [`S3Health::draining`]을 보고 돌았는지
    draining: bool,
    /// 바퀴가 끝났을 때 이 노드에 붙어 있는 S3 주소의 수
    held: usize,
}

/// 이 노드의 게이트웨이가 S3 주소를 쥐어도 되는지
#[derive(Debug)]
pub struct S3Health {
    answers: AtomicBool,
    draining: AtomicUsize,
    /// S3 주소를 붙이는 에이전트가 없으면 `None`이다.
    round: watch::Sender<Option<Round>>,
}

impl Default for S3Health {
    fn default() -> Self {
        Self {
            answers: AtomicBool::new(false),
            draining: AtomicUsize::new(0),
            round: watch::Sender::new(None),
        }
    }
}

/// 살아 있는 동안 이 노드는 S3 주소를 쥐지 않는다.
pub(crate) struct Drain<'a>(&'a S3Health);

impl Drop for Drain<'_> {
    fn drop(&mut self) {
        self.0.draining.fetch_sub(1, Ordering::SeqCst);
    }
}

impl S3Health {
    /// 게이트웨이가 답하고, 곧 멈추지 않는다.
    pub fn answers(&self) -> bool {
        self.answers.load(Ordering::SeqCst) && !self.draining()
    }

    /// 게이트웨이를 곧 멈춘다. S3 주소를 떼야 한다.
    pub fn draining(&self) -> bool {
        self.draining.load(Ordering::SeqCst) > 0
    }

    /// VIP 에이전트가 바퀴마다 끝에 부른다. `draining`은 바퀴를 시작할 때 읽은 값이다.
    pub fn round(&self, draining: bool, held: usize) {
        self.round.send_replace(Some(Round { draining, held }));
    }

    /// S3 주소를 이 노드에서 떼게 하고 떨어질 때까지 기다린다. 주소는 답하는 다른 게이트웨이로 간다.
    pub(crate) async fn drain(&self, limit: Duration) -> Result<Drain<'_>, String> {
        self.draining.fetch_add(1, Ordering::SeqCst);
        let drain = Drain(self);
        let mut round = self.round.subscribe();
        let off = round.wait_for(|r| r.is_none_or(|r| r.draining && r.held == 0));
        match tokio::time::timeout(limit, off).await {
            Ok(_) => Ok(drain),
            Err(_) => Err("this node did not give up its S3 addresses in time".into()),
        }
    }
}

/// 클러스터 CA가 낼 S3 인증서의 이름. S3가 없거나 다른 인증서를 쓰면 비어 있다.
pub(crate) fn ca_names(cluster: &Cluster) -> Result<Vec<String>, ClusterError> {
    let s3 = cluster
        .get_by_name::<CephSpec>(CEPH_NAME)?
        .and_then(|c| c.spec.s3)
        .filter(|s3| s3.certificate.is_none());
    Ok(s3.map(|s3| s3.cert_names()).unwrap_or_default())
}

/// 게이트웨이 노드 `node`가 쓰는 올린 인증서나 ACME 인증서가 끝나는 때(유닉스 초). 클러스터 CA가 낸 것은 저절로 바뀌므로 없다.
pub(crate) fn certificate_expiry(cluster: &Cluster, node: Uuid) -> Option<i64> {
    let ceph = cluster.get_by_name::<CephSpec>(CEPH_NAME).ok()??;
    let s3 = ceph.spec.s3.filter(|_| ceph.status.rgw.contains(&node))?;
    match s3.certificate? {
        LbCertRef::Uploaded(id) => {
            let cert = cluster.get::<TlsCertificateSpec>(id).ok()??;
            Some(crate::acme::ari::leaf(&cert.spec.chain_pem).ok()?.not_after)
        }
        LbCertRef::Acme(id) => {
            let cert = cluster.get::<CertificateSpec>(id).ok()??;
            Some(cert.status.shared?.not_after)
        }
    }
}

/// `ip`가 S3 주소인지
pub(crate) fn is_address(cluster: &Cluster, ip: &str) -> bool {
    let ceph = cluster.get_by_name::<CephSpec>(CEPH_NAME).ok().flatten();
    let s3 = ceph.and_then(|c| c.spec.s3);
    let is = |a: &String| parse_address(a).is_ok_and(|(a, _)| a.to_string() == ip);
    s3.is_some_and(|s3| s3.addresses.iter().any(is))
}

/// 게이트웨이 노드 `node`가 맡을 수 있는 S3 주소. 게이트웨이 노드가 아니면 비어 있다. 늘 `/32`로 붙인다: 노드의 것보다 넓은 접두사로
/// 붙이면 그 대역의 경로가 이 인터페이스로 생겨 라우터 너머와 끊긴다.
pub(crate) fn addresses(cluster: &Cluster, node: Uuid) -> Vec<VipAddress> {
    let Ok(Some(ceph)) = cluster.get_by_name::<CephSpec>(CEPH_NAME) else {
        return Vec::new();
    };
    let s3 = ceph.spec.s3.filter(|_| ceph.status.rgw.contains(&node));
    let texts = s3.map(|s3| s3.addresses).unwrap_or_default();
    let alone = |(ip, _)| VipAddress { ip, prefix: 32 };
    let parsed = texts.iter().filter_map(|a| parse_address(a).ok());
    parsed.map(alone).collect()
}

/// 인증서의 이름이 `names`와 꼭 같은지. 남는 이름이 있어도 다르다: 뺀 주소의 인증서를 계속 쥐지 않는다.
pub(crate) fn names_match(cert_pem: &str, names: &[String]) -> bool {
    let within = |a: &[String], b: &[String]| a.iter().all(|x| b.iter().any(|y| same_host(x, y)));
    cert_names(cert_pem).is_ok_and(|have| within(&have, names) && within(names, &have))
}

/// [`CertKeeper`](crate::cert_keeper::CertKeeper)가 요청을 올리거나 서명된 것을 받아 오기를 기다리는 한도(5초마다 돈다)
const KEEPER_LIMIT: Duration = Duration::from_secs(30);

/// firewalld에 S3가 연 포트(`443/tcp`)와 그 영역
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OpenPort {
    pub zone: String,
    pub port: String,
}

/// 이 노드에 실제로 해 둔 것의 기록의 파일(노드 TLS 자료의 디렉터리에 둔다)
const APPLIED_FILE: &str = "s3-gateway.json";

/// 이 노드에 실제로 해 둔 것. Raft의 설정은 노드를 하나씩 맞추기 전에 바뀌므로, 아직 옛 포트로 답하는 게이트웨이를 새 포트로 보면 모든
/// 노드가 한꺼번에 S3 주소를 뗀다.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Applied {
    port: Option<u16>,
    open: Vec<OpenPort>,
}

impl Applied {
    fn load(dir: &Path) -> Self {
        let text = match std::fs::read(dir.join(APPLIED_FILE)) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                tracing::warn!(error = %e, "cannot read the record of the S3 gateway");
                return Self::default();
            }
        };
        serde_json::from_slice(&text).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "ignoring a broken record of the S3 gateway");
            Self::default()
        })
    }

    fn save(&self, dir: &Path) -> std::io::Result<()> {
        let next = dir.join("s3-gateway.json.next");
        std::fs::create_dir_all(dir)?;
        std::fs::write(&next, serde_json::to_vec(self)?)?;
        std::fs::File::open(&next)?.sync_all()?;
        std::fs::rename(&next, dir.join(APPLIED_FILE))
    }
}

/// 이 노드의 게이트웨이
pub struct S3Gateway {
    cluster: Arc<Cluster>,
    node: Uuid,
    host: Arc<CephHost>,
    /// 노드 TLS 자료의 디렉터리. 클러스터 CA가 낸 인증서를 여기 둔다.
    pki: PathBuf,
    probe: Arc<dyn S3Probe>,
    health: Arc<S3Health>,
    /// Task와 에이전트가 인증서를 함께 바꾸지 않게 한다.
    files: tokio::sync::Mutex<()>,
    applied: Mutex<Applied>,
}

impl S3Gateway {
    pub fn new(
        cluster: Arc<Cluster>,
        node: Uuid,
        host: Arc<CephHost>,
        pki: PathBuf,
        probe: Arc<dyn S3Probe>,
    ) -> Self {
        Self {
            applied: Mutex::new(Applied::load(&pki)),
            cluster,
            node,
            host,
            pki,
            probe,
            health: Arc::default(),
            files: tokio::sync::Mutex::new(()),
        }
    }

    /// 이 노드의 게이트웨이를 마지막으로 맞춘 포트. 맞춘 적이 없으면 None
    pub(crate) fn applied_port(&self) -> Option<u16> {
        self.applied.lock().unwrap().port
    }

    /// 이 노드의 게이트웨이가 듣는 포트. 설정 `s3`의 것과 다르면 아직 맞추지 않은 것이다.
    pub(crate) fn port(&self, s3: &CephS3) -> u16 {
        self.applied_port().unwrap_or(s3.port)
    }

    fn apply(&self, change: impl FnOnce(&mut Applied)) -> Result<(), String> {
        let mut applied = self.applied.lock().unwrap();
        let mut new = applied.clone();
        change(&mut new);
        new.save(&self.pki)
            .map_err(|e| format!("cannot write the record of the S3 gateway: {e}"))?;
        *applied = new;
        Ok(())
    }

    pub(crate) fn apply_port(&self, port: u16) -> Result<(), String> {
        self.apply(|a| a.port = Some(port))
    }

    /// 이 노드에 S3가 연 포트
    pub(crate) fn open_ports(&self) -> Vec<OpenPort> {
        self.applied.lock().unwrap().open.clone()
    }

    pub(crate) fn opened(&self, port: &OpenPort) -> Result<(), String> {
        self.apply(|a| {
            if !a.open.contains(port) {
                a.open.push(port.clone());
            }
        })
    }

    pub(crate) fn closed(&self, port: &OpenPort) -> Result<(), String> {
        self.apply(|a| a.open.retain(|p| p != port))
    }

    pub fn health(&self) -> &Arc<S3Health> {
        &self.health
    }

    /// 버킷 주인의 키 `keys`로 이 노드의 게이트웨이에 있는 버킷 `bucket`에 잇는다.
    pub(crate) fn bucket(&self, keys: &S3Keys, bucket: &str) -> Result<S3Admin, String> {
        let ceph = self.cluster.get_by_name::<CephSpec>(CEPH_NAME);
        let s3 = ceph.map_err(|e| e.to_string())?.and_then(|c| c.spec.s3);
        let s3 = s3.ok_or("S3 is not enabled")?;
        let cert = self
            .host
            .rgw_cert(&self.name()?)
            .map_err(|e| e.to_string())?;
        S3Admin::local(self.port(&s3), &s3.host, &cert, keys, bucket).map_err(|e| e.to_string())
    }

    fn name(&self) -> Result<String, String> {
        let me = self.cluster.get::<NodeSpec>(self.node);
        let me = me
            .map_err(|e| e.to_string())?
            .ok_or("this node is not registered")?;
        Ok(rgw_name(&me.name))
    }

    /// 게이트웨이가 쓸 인증서를 파일에 맞춘다(바뀌었으면 참).
    pub(crate) async fn write_cert(&self, s3: &CephS3) -> Result<bool, String> {
        let _files = self.files.lock().await;
        self.write_locked(s3, &self.name()?).await
    }

    async fn write_locked(&self, s3: &CephS3, name: &str) -> Result<bool, String> {
        let tls = self.certificate(s3)?;
        orbivisor_peer::tls::check_pair(&tls.cert_pem, &tls.key_pem)
            .map_err(|e| format!("the S3 certificate cannot be used: {e}"))?;
        self.host
            .write_rgw_cert(name, &tls.cert_pem, &tls.key_pem)
            .await
            .map_err(|e| e.to_string())
    }

    /// 지금 쓸 인증서
    fn certificate(&self, s3: &CephS3) -> Result<ApiTls, String> {
        let (cert_pem, key) = match s3.certificate {
            None => return self.ca_certificate(&s3.cert_names()),
            Some(LbCertRef::Uploaded(id)) => {
                let cert = self.cluster.get::<TlsCertificateSpec>(id);
                let cert = cert
                    .map_err(|e| e.to_string())?
                    .ok_or("the certificate of S3 does not exist")?;
                (cert.spec.chain_pem, cert.spec.key_pem)
            }
            Some(LbCertRef::Acme(id)) => {
                let cert = self.cluster.get::<CertificateSpec>(id);
                let cert = cert
                    .map_err(|e| e.to_string())?
                    .ok_or("the certificate of S3 does not exist")?;
                let issued = cert.status.shared.ok_or_else(|| {
                    format!("the certificate {:?} has not been issued yet", cert.name)
                })?;
                (issued.chain_pem, cert.status.shared_key)
            }
        };
        if key.is_empty() {
            return Err("this node cannot read the private key of the S3 certificate".into());
        }
        Ok(ApiTls {
            cert_pem,
            key_pem: key.expose().to_string(),
        })
    }

    /// 클러스터 CA가 낸 인증서. 두었던 것을 쓰고, 맞지 않으면 새로 낸다.
    fn ca_certificate(&self, names: &[String]) -> Result<ApiTls, String> {
        let kept = ApiTls::load_s3(&self.pki).map_err(|e| e.to_string())?;
        let info = self.cluster.list::<ClusterSpec>();
        let info = info
            .map_err(|e| e.to_string())?
            .1
            .into_iter()
            .next()
            .ok_or("the cluster has not been initialized")?;
        let ca = ClusterCa {
            cert_pem: info.spec.ca_cert_pem,
            key_pem: info.spec.ca_key_pem,
        };
        let named = kept.filter(|k| names_match(&k.cert_pem, names));
        if let Some(k) = &named
            && signed_api_cert(&ca.cert_pem, &k.cert_pem)
            && !needs_renewal(&k.cert_pem).unwrap_or(true)
        {
            return Ok(k.clone());
        }
        if !ca.key_pem.is_empty() {
            let made = s3_cert(&ca, names).map_err(|e| e.to_string())?;
            made.save_s3(&self.pki).map_err(|e| e.to_string())?;
            return Ok(made);
        }
        // 이 노드가 서명하지 못한다. 관리자가 서명할 때까지 있는 것으로 돈다.
        named.ok_or_else(|| {
            "the cluster CA key is locked; sign this node's S3 certificate with \
             `orbivisorctl cluster ca sign`, then try again"
                .into()
        })
    }

    /// CA 키가 잠긴 클러스터에서, 이 노드의 S3 인증서를 [`CertKeeper`](crate::cert_keeper::CertKeeper)가 곧 요청하거나 받아
    /// 올 참인지. 관리자의 서명을 기다리는 요청이 이미 있으면 거짓이다.
    fn keeper_owes(&self, s3: &CephS3) -> bool {
        let locked = self
            .cluster
            .list::<ClusterSpec>()
            .is_ok_and(|(_, c)| (c.first()).is_some_and(|c| c.spec.ca_key_pem.is_empty()));
        if s3.certificate.is_some() || !locked {
            return false;
        }
        let names = s3.cert_names();
        self.cluster.list::<CaRequestSpec>().is_ok_and(|(_, all)| {
            !all.iter().any(|r| {
                let request = &r.spec.request;
                request.node == self.node
                    && request.purpose == CertPurpose::S3
                    && request.names == names
                    && r.status.cert_pem.is_none()
            })
        })
    }

    /// [`write_cert`](Self::write_cert)와 같되, 얻지 못하면 서명할 요청이 올라가거나 서명된 것을 받아 올 때까지 기다린다. 그래야
    /// "서명한 뒤 다시 하라"는 말대로 곧바로 서명할 수 있고, 서명하자마자 다시 해도 된다.
    pub(crate) async fn obtain_cert(&self, s3: &CephS3) -> Result<(), String> {
        let options = self.host.options();
        let deadline = tokio::time::Instant::now() + options.wait_limit.min(KEEPER_LIMIT);
        while let Err(e) = self.write_cert(s3).await {
            if !self.keeper_owes(s3) || tokio::time::Instant::now() >= deadline {
                return Err(e);
            }
            tokio::time::sleep(options.wait_step).await;
        }
        Ok(())
    }

    /// 게이트웨이가 답할 때까지 기다린다.
    pub(crate) async fn wait_answers(&self, port: u16) -> Result<(), String> {
        let options = self.host.options();
        let deadline = tokio::time::Instant::now() + options.wait_limit;
        while !self.probe.answers(port).await {
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "the S3 gateway on this node does not answer on port {port}; see \
                     `journalctl -u ceph-radosgw@{}`",
                    self.name()?
                ));
            }
            tokio::time::sleep(options.wait_step).await;
        }
        Ok(())
    }

    /// 이 노드의 게이트웨이와 그 인증서를 지운다. 클러스터 CA가 낸 것은 [`forget`](Self::forget)이 지운다.
    pub(crate) async fn remove(&self) -> Result<(), String> {
        let _files = self.files.lock().await;
        let removed = self.host.remove_rgw(&self.name()?).await;
        removed.map_err(|e| e.to_string())
    }

    /// 클러스터 CA가 낸 인증서와 키, 이 노드에 해 둔 것의 기록을 지운다. 이 노드를 `rgw`에서 뺀 뒤에 부른다: 남아 있으면 `CertKeeper`가 다시 요청한다.
    pub(crate) fn forget(&self) -> Result<(), String> {
        ApiTls::remove_s3(&self.pki).map_err(|e| e.to_string())?;
        *self.applied.lock().unwrap() = Applied::default();
        match std::fs::remove_file(self.pki.join(APPLIED_FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("cannot delete the record of the S3 gateway: {e}"))
            }
            _ => Ok(()),
        }
    }

    /// 이 노드가 게이트웨이를 돌리면 S3의 설정
    fn serving(&self) -> Option<CephS3> {
        let ceph = self.cluster.get_by_name::<CephSpec>(CEPH_NAME).ok()??;
        let mine = ceph.status.rgw.contains(&self.node);
        ceph.spec.s3.filter(|_| mine)
    }

    /// 이 노드의 게이트웨이가 답하지 않는지를 상태 `rgw_down`에 적는다(경보가 본다).
    async fn record(&self, down: bool) -> Result<(), String> {
        let ceph = self.cluster.get_by_name::<CephSpec>(CEPH_NAME);
        let ceph = ceph.map_err(|e| e.to_string())?;
        if ceph.is_none_or(|c| c.status.rgw_down.contains(&self.node) == down) {
            return Ok(());
        }
        let node = self.node;
        let write = crate::tasks::update_ceph_status(&self.cluster, move |s| {
            let known = s.rgw_down.contains(&node);
            s.rgw_down.retain(|n| *n != node);
            if down && s.rgw.contains(&node) {
                s.rgw_down.push(node);
            }
            s.rgw_down.contains(&node) != known
        });
        write.await
    }

    /// 도는 게이트웨이의 인증서를 맞춘다. 아직 만들지 않은 게이트웨이는 Task가 한다.
    async fn renew(&self, s3: &CephS3) -> Result<(), String> {
        let _files = self.files.lock().await;
        let name = self.name()?;
        if self.host.has_rgw(&name) && self.write_locked(s3, &name).await? {
            tracing::info!("installed a new certificate for the S3 gateway");
        }
        Ok(())
    }
}

/// 게이트웨이 노드에서 인증서와 건강을 맞추는 반복 작업
pub struct S3Agent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl S3Agent {
    pub fn spawn(gateway: Arc<S3Gateway>) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(gateway, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(gateway: Arc<S3Gateway>, mut shutdown: oneshot::Receiver<()>) {
    let mut tick = tokio::time::interval(PROBE_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut failures = 0;
    let mut certs = tokio::time::Instant::now();
    let mut record_at = certs;
    let mut last_error = None;
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = tick.tick() => {}
        }
        let answers = &gateway.health.answers;
        let Some(s3) = gateway.serving() else {
            answers.store(false, Ordering::SeqCst);
            continue;
        };
        if gateway.probe.answers(gateway.port(&s3)).await {
            failures = 0;
            if !answers.swap(true, Ordering::SeqCst) {
                tracing::info!("the S3 gateway answers");
            }
        } else {
            failures += 1;
            if failures >= PROBE_FAILURES && answers.swap(false, Ordering::SeqCst) {
                tracing::warn!("the S3 gateway does not answer");
            }
        }
        // 한 번 답하지 않은 것은 아직 모르는 것이다.
        let known = failures == 0 || failures >= PROBE_FAILURES;
        if known
            && tokio::time::Instant::now() >= record_at
            && let Err(e) = gateway.record(failures > 0).await
        {
            tracing::warn!(error = %e, "cannot record the state of the S3 gateway");
            record_at = tokio::time::Instant::now() + CERT_EVERY;
        }
        if tokio::time::Instant::now() < certs {
            continue;
        }
        certs = tokio::time::Instant::now() + CERT_EVERY;
        let error = gateway.renew(&s3).await.err();
        if let Some(e) = error.as_ref().filter(|_| error != last_error) {
            tracing::warn!(error = %e, "keeping the old certificate of the S3 gateway");
        }
        last_error = error;
    }
}
