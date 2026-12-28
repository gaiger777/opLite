//! 이 노드에서 도는 부하 분산 프록시 VM(계획 178-2)에 HAProxy 설정을 넣는다. 노드마다 자기 상태 사본에서 설정을 만드므로 리더가
//! 없어도 돈다. 프록시가 말하는 `revision`이 지금 설정의 해시와 다르면(새로 켜졌거나 설정이 바뀌었으면) 보낸다.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use orbivisor_api::acme::jws::AccountKey;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::QemuHypervisor;
use orbivisor_driver::lb_proxy::{ProxyError, ask};
use orbivisor_reconciler::resolve::managed_subnets;
use orbivisor_restore::proxy::{MAX_CONFIG, ProxyNic, ProxyRequest, ProxyStatus};
use orbivisor_types::acme::{
    AcmeAccount, AcmeAccountSpec, Certificate, CertificateInstall, ChallengeKind,
};
use orbivisor_types::cloud_init::ManagedNic;
use orbivisor_types::lb_proxy::{LbCertRef, LbProxyReport, ProxyTls, haproxy_config};
use orbivisor_types::load_balancer::{LoadBalancer, LoadBalancerSpec, member_networks, member_nic};
use orbivisor_types::router::{Router, RouterSpec};
use orbivisor_types::tls_certificate::TlsCertificate;
use orbivisor_types::vm::{Vm, VmPhase, VmSpec, VmStatus};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::metrics::history::History;
use crate::metrics::lb_proxy::ProxyTraffic;

/// 에이전트는 끊긴 것을 1초 안에 알아챈다. 다시 붙기까지 그보다 길게 둔다.
const INTERVAL: Duration = Duration::from_secs(2);
/// 설정을 확인하고 다시 읽는 데 드는 시간까지
const TIMEOUT: Duration = Duration::from_secs(20);
/// 거절한 설정을 다시 보내기까지
const RETRY: Duration = Duration::from_secs(60);
/// 한 프록시의 모습을 알리는 사이. 프록시가 답을 자꾸 바꿔도 클러스터 쓰기가 잦아지지 않는다.
const TELL: Duration = Duration::from_secs(10);
/// 네트워크에 MTU가 없을 때(브리지)
const DEFAULT_MTU: u16 = 1500;

/// 프록시에 보낼 것
#[derive(Clone, PartialEq, Eq)]
struct Wanted {
    nic: ProxyNic,
    revision: String,
    config: String,
    /// 설정이 가리키는 인증서: 이름과 PEM(사슬과 개인 키)
    certificates: Vec<(String, String)>,
}

/// 개인 키는 찍지 않는다.
impl std::fmt::Debug for Wanted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Wanted({:?}, {}, {})",
            self.nic, self.revision, self.config
        )
    }
}

/// 이 노드의 상태 사본에 있는 인증서들
#[derive(Default)]
struct Certs {
    acme: Vec<Certificate>,
    accounts: Vec<AcmeAccount>,
    uploaded: Vec<TlsCertificate>,
}

impl Certs {
    /// `lbs`에 붙은 것만 읽는다.
    fn load(cluster: &Cluster, lbs: &[LoadBalancer]) -> Result<Self, ClusterError> {
        let mut out = Self::default();
        let tls = lbs
            .iter()
            .flat_map(|l| &l.spec.listeners)
            .filter_map(|l| l.tls.as_ref());
        let used: HashSet<LbCertRef> = tls.flat_map(|t| t.certificates.clone()).collect();
        for cert in used {
            match cert {
                LbCertRef::Uploaded(id) => out.uploaded.extend(cluster.get(id)?),
                LbCertRef::Acme(id) => out.acme.extend(cluster.get(id)?),
            }
        }
        if !out.acme.is_empty() {
            out.accounts = cluster.list::<AcmeAccountSpec>()?.1;
        }
        Ok(out)
    }

    /// 부하 분산기의 TLS 자료. 아직 받지 못한 인증서는 뺀다. 받았는데 개인 키가 비어 있으면(이 노드가 저장된 비밀을 풀지 못한다)
    /// `None`이다: 그것을 빼고 보내면 돌고 있는 리스너가 닫힌다.
    fn of(&self, spec: &LoadBalancerSpec) -> Option<(ProxyTls, Vec<(String, String)>)> {
        let mut tls = ProxyTls::default();
        let mut files = Vec::new();
        let refs = (spec.listeners.iter()).flat_map(|l| l.tls.iter().flat_map(|t| &t.certificates));
        for r in refs {
            let (chain, key) = match r {
                LbCertRef::Uploaded(id) => {
                    let Some(cert) = self.uploaded.iter().find(|c| c.id == *id) else {
                        continue;
                    };
                    (&cert.spec.chain_pem, &cert.spec.key_pem)
                }
                LbCertRef::Acme(id) => {
                    let found = (self.acme.iter()).find(|c| {
                        c.id == *id && c.spec.install == CertificateInstall::LoadBalancer
                    });
                    let Some(cert) = found else { continue };
                    if cert.spec.challenge == ChallengeKind::Http01
                        && let Some(a) = self.accounts.iter().find(|a| a.name == cert.spec.account)
                    {
                        tls.acme_thumbprint =
                            Some(AccountKey::from_pem(a.spec.key.expose()).ok()?.thumbprint());
                    }
                    let Some(issued) = &cert.status.shared else {
                        continue;
                    };
                    (&issued.chain_pem, &cert.status.shared_key)
                }
            };
            if key.is_empty() {
                return None;
            }
            let pem = format!("{}\n{}", chain.trim_end(), key.expose());
            let name = hex::encode(Sha256::digest(&pem));
            if tls.files.insert(*r, name.clone()).is_none() {
                files.push((name, pem));
            }
        }
        Some((tls, files))
    }
}

/// 프록시 `vm`의 설정. 부하 분산기나 주소가 아직 없거나 인증서의 키를 풀지 못하면 `None`이다(쓰던 것을 그대로 둔다).
fn wanted(
    vm: &Vm,
    lbs: &[LoadBalancer],
    vms: &[Vm],
    routers: &[Router],
    certs: &Certs,
    network: &ManagedNic,
) -> Option<Wanted> {
    let id = vm.spec.appliance?.load_balancer;
    let lb = lbs.iter().find(|lb| lb.id == id)?;
    let nic = vm.spec.nics.first()?;
    let (address, subnet) = nic.ips.iter().find_map(|ip| {
        let IpAddr::V4(v4) = ip else { return None };
        let subnet = network.spec.subnets.iter().find(|s| s.cidr.contains(*ip))?;
        Some((*v4, subnet))
    })?;
    let gateway = match network.spec.advertised_gateway(subnet, network.routed) {
        Some(IpAddr::V4(v4)) => Some(v4),
        _ => None,
    };
    let nic = ProxyNic {
        address,
        prefix: subnet.cidr.prefix,
        gateway,
        mtu: network.spec.mtu().unwrap_or(DEFAULT_MTU).into(),
    };
    let near = member_networks(routers, &lb.spec.network);
    let (tls, certificates) = certs.of(&lb.spec)?;
    let config = haproxy_config(&lb.effective_spec(), &tls, |vm, mac| {
        member_nic(vms, vm, mac).filter(|n| near.contains(n.network.as_str()))
    });
    let revision = hex::encode(Sha256::digest(format!("{nic:?}\n{config}")));
    Some(Wanted {
        nic,
        revision,
        config,
        certificates,
    })
}

/// 프록시 하나에 마지막으로 한 일
#[derive(Debug, Default)]
struct Last {
    /// 거절된 설정과 그때
    refused: Option<(String, Instant, String)>,
    /// 답이 없다고 이미 적었다.
    silent: bool,
    /// 리더에 알릴 모습. 한 번도 답하지 않았으면 없다.
    report: Option<LbProxyReport>,
    /// 마지막으로 알린 때
    told: Option<Instant>,
}

/// 프록시의 답에서 리더에 알릴 모습을 만든다. 새 설정을 거절해도 옛 설정으로 돌고 있으면 준비된 것이다.
fn report(status: &ProxyStatus, refused: Option<&str>) -> LbProxyReport {
    let ready = status.running && status.revision.is_some();
    let died = status.last_error.as_deref().filter(|_| !ready);
    LbProxyReport {
        ready,
        image: status.image_version.clone(),
        error: refused.or(died).map(Into::into),
    }
}

async fn sync(
    (vm, lb): (Uuid, Uuid),
    socket: PathBuf,
    want: Wanted,
    mut last: Last,
    traffic: &ProxyTraffic,
) -> (Uuid, Last) {
    let result = async {
        let (status, rows) = ask(&socket, &ProxyRequest::Status, TIMEOUT).await?;
        if status.running {
            traffic.observe(vm, lb, &status, rows);
        }
        let refused = (last.refused.as_ref()).filter(|(r, ..)| *r == want.revision);
        last.report = Some(report(&status, refused.map(|(.., why)| why.as_str())));
        let refused = refused.is_some_and(|(_, at, _)| at.elapsed() < RETRY);
        if status.revision.as_ref() == Some(&want.revision) || refused {
            return Ok(());
        }
        // 저장할 때 막지만, 최대 수를 낮춘 뒤에도 복제가 남아 있는 동안에는 넘을 수 있다.
        if want.config.len() > MAX_CONFIG {
            return Err(ProxyError::Refused("the configuration is too long".into()));
        }
        for (name, pem) in want.certificates {
            ask(&socket, &ProxyRequest::Certificate { name, pem }, TIMEOUT).await?;
        }
        let apply = ProxyRequest::Apply {
            nic: want.nic,
            revision: want.revision.clone(),
            config: want.config,
        };
        ask(&socket, &apply, TIMEOUT).await?;
        tracing::info!(%vm, revision = &want.revision[..12], "configured the load balancer proxy");
        Ok(())
    };
    match result.await {
        Ok(()) => last.silent = false,
        Err(ProxyError::Refused(why)) => {
            tracing::warn!(%vm, %why, "the load balancer proxy refused its configuration and keeps the old one");
            last.refused = Some((want.revision, Instant::now(), why));
            last.silent = false;
        }
        // 켜지는 동안에는 답이 없다. 한 번만 적는다.
        Err(e @ ProxyError::NoAnswer(_)) => {
            if let Some(r) = &mut last.report {
                r.ready = false;
            }
            if !std::mem::replace(&mut last.silent, true) {
                tracing::info!(%vm, error = %e, "waiting for the load balancer proxy");
            }
        }
    }
    (vm, last)
}

/// 프록시의 모습이 바뀌었으면 VM 상태에 적는다. 그새 VM이 바뀌었거나 정족수가 없으면 다음에 다시 한다.
async fn tell(cluster: &Cluster, vm: &Vm, last: &mut Last) {
    let Some(report) = &last.report else { return };
    if last.told.is_some_and(|at| at.elapsed() < TELL) {
        return;
    }
    if vm.status.phase != VmPhase::Running || vm.status.proxy.as_ref() == Some(report) {
        return;
    }
    let status = VmStatus {
        proxy: Some(report.clone()),
        ..vm.status.clone()
    };
    let write = cluster.update_status_checked::<VmSpec>(vm.id, vm.revision, &status);
    match tokio::time::timeout(INTERVAL, write).await {
        Ok(Ok(_)) => last.told = Some(Instant::now()),
        Ok(Err(e)) => {
            tracing::debug!(vm = %vm.id, error = %e, "cannot store the proxy's state; will retry");
        }
        Err(_) => tracing::debug!(vm = %vm.id, "storing the proxy's state timed out; will retry"),
    }
}

/// 끝나지 않으므로 부른 쪽이 멈춘다.
pub async fn run(cluster: Arc<Cluster>, driver: Arc<QemuHypervisor>, history: Arc<History>) {
    let mut interval = tokio::time::interval(INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut state: HashMap<Uuid, Last> = HashMap::new();
    // 답이 늦는 프록시 하나가 다른 것을 막지 않는다. 한 프록시에는 한 번에 하나만 묻는다.
    let mut asking = tokio::task::JoinSet::new();
    let mut busy: HashMap<tokio::task::Id, Uuid> = HashMap::new();
    loop {
        interval.tick().await;
        while let Some(done) = asking.try_join_next_with_id() {
            match done {
                Ok((task, (vm, last))) => {
                    busy.remove(&task);
                    state.insert(vm, last);
                }
                Err(e) => {
                    let vm = busy.remove(&e.id());
                    tracing::warn!(?vm, error = %e, "a load balancer proxy task failed");
                }
            }
        }
        let Ok((_, vms)) = cluster.list::<VmSpec>() else {
            continue;
        };
        let mine: Vec<_> = vms
            .iter()
            .filter(|vm| vm.spec.appliance.is_some())
            .filter_map(|vm| Some((vm, driver.proxy_socket(vm.id).ok()?)))
            .collect();
        let here = |id: Uuid| mine.iter().any(|(vm, _)| vm.id == id);
        state.retain(|id, _| here(*id));
        history.proxies.retain(here);
        if mine.is_empty() {
            continue;
        }
        let Ok((_, lbs)) = cluster.list::<LoadBalancerSpec>() else {
            continue;
        };
        let Ok((_, routers)) = cluster.list::<RouterSpec>() else {
            continue;
        };
        // 이 노드의 프록시가 맡은 부하 분산기의 개인 키만 푼다.
        let served = |lb: &LoadBalancer| {
            let of = |vm: &Vm| vm.spec.appliance.as_ref().map(|a| a.load_balancer);
            mine.iter().any(|(vm, _)| of(vm) == Some(lb.id))
        };
        let served: Vec<_> = lbs.iter().filter(|lb| served(lb)).cloned().collect();
        let Ok(certs) = Certs::load(&cluster, &served) else {
            continue;
        };
        for (vm, socket) in mine {
            if busy.values().any(|id| *id == vm.id) {
                continue;
            }
            let network = match managed_subnets(&cluster, &vm.spec.nics) {
                Ok(n) => n.into_values().next(),
                Err(_) => continue,
            };
            let want = network.and_then(|n| wanted(vm, &lbs, &vms, &routers, &certs, &n));
            let Some(want) = want else { continue };
            let last = state.remove(&vm.id).unwrap_or_default();
            let (cluster, vm) = (cluster.clone(), vm.clone());
            let Some(lb) = vm.spec.appliance.map(|a| a.load_balancer) else {
                continue;
            };
            let (id, history) = (vm.id, history.clone());
            let task = asking.spawn(async move {
                let (id, mut last) = sync((id, lb), socket, want, last, &history.proxies).await;
                tell(&cluster, &vm, &mut last).await;
                (id, last)
            });
            busy.insert(task.id(), id);
        }
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::acme::Secret;
    use orbivisor_types::resource::Resource;
    use serde_json::json;

    use super::*;

    fn vm(id: u128, spec: serde_json::Value) -> Vm {
        let mut base = json!({
            "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 256,
            "machine": "virt", "firmware": "uefi",
        });
        (base.as_object_mut().unwrap()).extend(spec.as_object().unwrap().clone());
        let mut vm = Vm::new(format!("vm-{id}"), serde_json::from_value(base).unwrap());
        vm.id = Uuid::from_u128(id);
        vm
    }

    #[test]
    fn a_proxy_that_refused_a_change_is_still_ready() {
        let mut status = ProxyStatus {
            image_version: "v1".into(),
            last_error: Some("worker died".into()),
            ..Default::default()
        };
        let booted = report(&status, None);
        assert!(!booted.ready);
        assert_eq!(booted.error.as_deref(), Some("worker died"));
        status.running = true;
        assert!(!report(&status, None).ready, "no configuration yet");
        status.revision = Some("r".into());
        let ready = report(&status, None);
        assert_eq!((ready.ready, ready.error), (true, None));
        let refused = report(&status, Some("bad line"));
        assert_eq!(
            (refused.ready, refused.error.as_deref()),
            (true, Some("bad line"))
        );
    }

    #[test]
    fn the_config_follows_the_balancer_and_the_network() {
        let nic = |ip: &str, mac: &str| json!([{ "network": "n", "model": "virtio", "mac": mac, "ips": ["fd00::5", ip] }]);
        let mut lb: LoadBalancer = Resource::new(
            "web",
            serde_json::from_value(json!({
                "network": "n", "proxy": {}, "listeners": [{
                    "protocol": "tcp", "port": 80,
                    "members": [{ "vm": Uuid::from_u128(1), "mac": "52:54:00:00:00:01", "port": 8080 }],
                }]
            }))
            .unwrap(),
        );
        let member = vm(1, json!({ "nics": nic("10.0.0.1", "52:54:00:00:00:01") }));
        let proxy = vm(
            2,
            json!({ "nics": nic("10.0.0.2", "52:54:00:00:00:02"), "appliance": { "load_balancer": lb.id } }),
        );
        let net = |routed| ManagedNic {
            spec: serde_json::from_value(
                json!({ "sdn": {}, "mtu": 1400, "subnets": [{ "cidr": "10.0.0.0/24" }] }),
            )
            .unwrap(),
            routed,
        };
        let vms = [member, proxy.clone()];
        let first = wanted(
            &proxy,
            &[lb.clone()],
            &vms,
            &[],
            &Certs::default(),
            &net(true),
        )
        .unwrap();
        assert_eq!(
            first.nic,
            ProxyNic {
                address: "10.0.0.2".parse().unwrap(),
                prefix: 24,
                gateway: Some("10.0.0.1".parse().unwrap()),
                mtu: 1400,
            }
        );
        assert!(first.config.contains("server 10.0.0.1:8080 10.0.0.1:8080"));

        // 멤버나 게이트웨이가 바뀌면 다른 설정이다. 그대로면 같은 해시다.
        let same = wanted(
            &proxy,
            &[lb.clone()],
            &vms,
            &[],
            &Certs::default(),
            &net(true),
        )
        .unwrap();
        assert_eq!(same, first);
        let unrouted = wanted(
            &proxy,
            &[lb.clone()],
            &vms,
            &[],
            &Certs::default(),
            &net(false),
        )
        .unwrap();
        assert_eq!(unrouted.nic.gateway, None);
        assert_ne!(unrouted.revision, first.revision);
        lb.spec.listeners[0].port = 81;
        let moved = wanted(
            &proxy,
            &[lb.clone()],
            &vms,
            &[],
            &Certs::default(),
            &net(true),
        )
        .unwrap();
        assert_ne!(moved.revision, first.revision);

        // 부하 분산기가 없어졌거나 보통 VM이면 보낼 것이 없다.
        assert_eq!(
            wanted(&proxy, &[], &vms, &[], &Certs::default(), &net(true)),
            None
        );
        assert_eq!(
            wanted(&vms[0], &[lb], &vms, &[], &Certs::default(), &net(true)),
            None
        );
    }

    #[test]
    fn a_missing_certificate_is_skipped_but_a_locked_key_keeps_the_old_config() {
        let account: AcmeAccount = {
            let mut a: AcmeAccount = Resource::new(
                "le",
                serde_json::from_value(json!({ "directory": "letsencrypt", "agree_tos": true }))
                    .unwrap(),
            );
            a.spec.key = Secret::new(AccountKey::generate().unwrap().to_pem());
            a
        };
        let thumbprint = AccountKey::from_pem(account.spec.key.expose())
            .unwrap()
            .thumbprint();
        let mut cert: Certificate = Resource::new(
            "web",
            serde_json::from_value(json!({
                "account": "le", "names": ["a.example.com"], "scope": { "kind": "shared" },
                "challenge": { "kind": "http01" }, "install": "load_balancer",
            }))
            .unwrap(),
        );
        assert_eq!(cert.spec.validate(), Ok(()));
        let spec: LoadBalancerSpec = serde_json::from_value(json!({
            "network": "n", "proxy": {}, "listeners": [
                { "protocol": "tcp", "port": 443, "tls": { "certificates": [{ "acme": cert.id }] } },
                { "protocol": "tcp", "port": 8443, "tls": { "certificates": [{ "acme": cert.id }] } },
            ]
        }))
        .unwrap();
        let of = |cert: &Certificate| {
            let certs = Certs {
                acme: vec![cert.clone()],
                accounts: vec![account.clone()],
                uploaded: Vec::new(),
            };
            certs.of(&spec)
        };
        // 받기 전: 도전에는 답한다.
        let (tls, files) = of(&cert).unwrap();
        assert_eq!(tls.acme_thumbprint.as_ref(), Some(&thumbprint));
        assert!(tls.files.is_empty() && files.is_empty());
        // 받았는데 키를 풀지 못함
        cert.status.shared = Some(
            serde_json::from_value(json!({
                "serial": "1", "not_before": 0, "not_after": 1, "names": ["a.example.com"],
                "chain_pem": "CHAIN\n", "renew_at": 0, "key": "ecdsa-p256",
            }))
            .unwrap(),
        );
        assert!(of(&cert).is_none());
        // 리스너 둘이 같은 인증서를 쓰면 한 번만 보낸다. 끝난 인증서도 그대로 쓴다.
        cert.status.shared_key = Secret::new("KEY\n");
        let (tls, files) = of(&cert).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].1, "CHAIN\nKEY\n");
        assert!(orbivisor_restore::proxy::is_certificate_name(&files[0].0));
        assert_eq!(tls.files[&LbCertRef::Acme(cert.id)], files[0].0);
        // 관리 화면의 인증서는 이름이 적혀 있어도 건네지 않는다.
        cert.spec.install = CertificateInstall::Api;
        let (tls, files) = of(&cert).unwrap();
        assert!(tls == ProxyTls::default() && files.is_empty());
    }

    #[test]
    fn an_uploaded_certificate_is_sent_with_its_key() {
        let spec = json!({ "chain_pem": "CHAIN\n", "key_pem": "KEY\n" });
        let mut cert: TlsCertificate = Resource::new("own", serde_json::from_value(spec).unwrap());
        let gone = uuid::Uuid::now_v7();
        let spec: LoadBalancerSpec = serde_json::from_value(json!({
            "network": "n", "proxy": {}, "listeners": [{ "protocol": "tcp", "port": 443,
                "tls": { "certificates": [{ "uploaded": gone }, { "uploaded": cert.id }] } }]
        }))
        .unwrap();
        let of = |cert: &TlsCertificate| {
            let certs = Certs {
                uploaded: vec![cert.clone()],
                ..Default::default()
            };
            certs.of(&spec)
        };
        let (tls, files) = of(&cert).unwrap();
        assert_eq!(files[0].1, "CHAIN\nKEY\n");
        assert_eq!(tls.files.len(), 1);
        // 이 노드가 저장된 비밀을 풀지 못하면 쓰던 설정을 둔다.
        cert.spec.key_pem = Secret::default();
        assert!(of(&cert).is_none());
    }
}
