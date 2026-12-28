//! 라우터 BGP 에이전트(계획 184 §4). ovn-controller가 이 노드에 만든 라우터 VRF를 보고(= 지금 게이트웨이) 그 라우터의 장치와 FRR을
//! 맞추고, 세션을 `NodeStatus.bgp`에 쓴다. 게이트웨이를 정하는 것은 OVN 하나다.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_driver::bgp::{Bgp, Speaker};
use orbivisor_types::floating_ip::{FloatingIp, FloatingIpSpec};
use orbivisor_types::ipam;
use orbivisor_types::load_balancer::{LoadBalancer, LoadBalancerSpec};
use orbivisor_types::network::{Network, NetworkSpec};
use orbivisor_types::resource::Kind;
use orbivisor_types::router::bgp::{BgpSession, NodeBgp, advertised, vrf_name};
use orbivisor_types::router::{Router, RouterSpec};
use orbivisor_types::sdn::router_mac;
use orbivisor_types::vm::{MacAddr, Vm, VmSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::bootstrap;
use crate::config::Config;

/// BGP 라우터가 있을 때 VRF가 생기고 없어지는 것을 보는 간격. 게이트웨이가 넘어올 때의 끊김에 더해진다.
const POLL: Duration = Duration::from_millis(500);
/// 저장소가 바뀐 뒤 모아서 셈하는 시간(VM 상태는 자주 바뀐다)
const SETTLE: Duration = Duration::from_millis(300);
/// 바뀐 것이 없어도 다시 맞추는 간격(누가 장치나 단위를 건드렸을 때). BGP 라우터가 없을 때 쉬는 시간이기도 하다.
const REFRESH: Duration = Duration::from_secs(60);
/// 세션을 묻고, 맞추지 못한 것을 다시 해 보는 간격
const CHECK: Duration = Duration::from_secs(5);
/// 경로 수만 바뀌었을 때 알리는 간격(물리망의 경로가 자주 바뀌어도 저장소에 자주 쓰지 않게)
const COUNTS: Duration = Duration::from_secs(60);

/// 라우터 BGP 에이전트 작업
pub struct BgpAgent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    bgp: Bgp,
}

impl BgpAgent {
    /// 위트니스가 아닌 Linux 노드에서만 띄운다.
    pub fn spawn(cluster: Arc<Cluster>, config: &Config, tag: String) -> Option<Self> {
        if config.witness || !cfg!(target_os = "linux") {
            return None;
        }
        let bgp = Bgp::new(tag);
        let NodeId(me) = cluster.id();
        let agent = Agent {
            cluster,
            bgp: bgp.clone(),
            me,
            speakers: None,
            applied: None,
            vrfs: BTreeMap::new(),
            uncleaned: None,
            checked: None,
            wrote: None,
        };
        let (shutdown, rx) = oneshot::channel();
        Some(Self {
            shutdown,
            task: tokio::spawn(agent.run(rx)),
            bgp,
        })
    }

    /// 멈춘다. FRR은 그대로 돌아 세션이 이어진다. 클러스터에서 빠졌으면(`left`) 치운다.
    pub async fn shutdown(self, left: bool) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
        if left && let Err(e) = self.bgp.sync(&[]).await {
            tracing::warn!(error = %e, "cannot remove router BGP after leaving the cluster");
        }
    }
}

type Speakers = Vec<(Speaker, MacAddr)>;
/// BGP를 돌리지 못한 라우터와 까닭
type Failures = BTreeMap<Uuid, String>;

struct Agent {
    cluster: Arc<Cluster>,
    bgp: Bgp,
    me: Uuid,
    /// 클러스터의 BGP 라우터 모두. 저장소가 바뀌면 다시 셈한다.
    speakers: Option<Speakers>,
    /// 마지막으로 맞춘 것과 그 결과
    applied: Option<(Speakers, Failures, Instant)>,
    /// 맞출 때 있던 VRF
    vrfs: BTreeMap<String, u32>,
    /// 치우지 못한 때(OVS가 멈춘 노드 따위)
    uncleaned: Option<Instant>,
    checked: Option<Instant>,
    /// 마지막으로 노드 상태에 쓴 때
    wrote: Option<Instant>,
}

impl Agent {
    async fn run(mut self, mut shutdown: oneshot::Receiver<()>) {
        let mut watch = None;
        loop {
            // 이번에 읽을 것 뒤의 변경을 놓치지 않게 먼저 구독한다.
            if watch.is_none() {
                self.speakers = None;
                let revision = self.cluster.list::<RouterSpec>().ok().map(|(r, _)| r);
                watch = revision.and_then(|r| self.cluster.watch(r).ok());
            }
            if let Err(e) = self.tick().await {
                tracing::warn!(error = format!("{e:#}"), "cannot sync router BGP");
            }
            let busy = self.speakers.as_ref().is_some_and(|s| !s.is_empty());
            tokio::select! {
                _ = &mut shutdown => return,
                () = tokio::time::sleep(if busy { POLL } else { REFRESH }) => {}
                () = changed(&mut watch) => {
                    watch = None;
                    tokio::time::sleep(SETTLE).await;
                }
            }
        }
    }

    async fn tick(&mut self) -> anyhow::Result<()> {
        if self.speakers.is_none() {
            let (_, routers) = self.cluster.list::<RouterSpec>()?;
            self.speakers = Some(if routers.iter().any(|r| r.spec.bgp.is_some()) {
                let (_, networks) = self.cluster.list::<NetworkSpec>()?;
                let (_, vms) = self.cluster.list::<VmSpec>()?;
                let (_, fips) = self.cluster.list::<FloatingIpSpec>()?;
                let (_, lbs) = self.cluster.list::<LoadBalancerSpec>()?;
                speakers(&routers, &networks, &vms, &fips, &lbs)
            } else {
                Vec::new()
            });
        }
        let all = self.speakers.as_deref().unwrap_or_default();
        let idle = |a: &(Speakers, Failures, Instant)| a.0.is_empty() && a.1.is_empty();
        // BGP 라우터가 없으면 데몬이 시작한 뒤 한 번 치우고는 아무것도 하지 않는다.
        if all.is_empty() && self.applied.as_ref().is_some_and(idle) {
            return Ok(());
        }
        let vrfs = if all.is_empty() {
            BTreeMap::new()
        } else {
            self.bgp.vrfs().await?
        };
        let here: Speakers = all
            .iter()
            .filter(|(s, _)| vrfs.contains_key(&vrf_name(s.router)))
            .cloned()
            .collect();
        let fresh = self.applied.as_ref().is_some_and(|(was, done, at)| {
            *was == here
                && self.vrfs == vrfs
                && at.elapsed() < if done.is_empty() { REFRESH } else { CHECK }
        });
        let wait = if all.is_empty() { REFRESH } else { CHECK };
        if here.is_empty() && self.uncleaned.is_some_and(|t| t.elapsed() < wait) {
            return Ok(());
        }
        if !fresh {
            let unsupported = match here.is_empty() {
                true => None,
                false => self.bgp.unsupported().await,
            };
            // 관리자의 FRR과 함께 돌면 서로의 경로를 지우므로 우리 것을 내린다.
            let wanted = if unsupported.is_some() {
                &[][..]
            } else {
                &here
            };
            let all = |why: String| -> Failures {
                here.iter().map(|(s, _)| (s.router, why.clone())).collect()
            };
            let done = match (self.bgp.sync(wanted).await, unsupported) {
                (_, Some(why)) => all(why),
                (Ok(failed), None) => failed,
                // 라우터가 없을 때의 실패는 치우지 못한 것이다. 다시 해 본다.
                (Err(e), None) if here.is_empty() => {
                    self.uncleaned = Some(Instant::now());
                    return Err(e.into());
                }
                (Err(e), None) => all(e.to_string()),
            };
            if !done.is_empty() {
                tracing::warn!(errors = ?done, "cannot run router BGP");
            }
            self.applied = Some((here, done, Instant::now()));
            self.vrfs = vrfs;
            self.uncleaned = None;
            self.checked = None;
        }
        if self.checked.is_none_or(|t| t.elapsed() >= CHECK) {
            self.checked = Some(Instant::now());
            self.report().await?;
        }
        Ok(())
    }

    /// 세션을 읽어, 바뀌었으면 노드 상태에 쓴다.
    async fn report(&mut self) -> anyhow::Result<()> {
        let Some((here, done, _)) = &self.applied else {
            return Ok(());
        };
        let now = orbivisor_types::task::now_ms() / 1000;
        let mut rows = Vec::new();
        for (s, _) in here {
            let read = match done.get(&s.router) {
                None => (self.bgp.sessions(s.router).await).map_err(|e| e.to_string()),
                Some(e) => Err(e.clone()),
            };
            let (sessions, error) = match read {
                Ok(l) => (l, None),
                Err(e) => (Vec::new(), Some(e)),
            };
            let sessions = sessions.into_iter().map(|l| BgpSession {
                neighbor: l.neighbor,
                established: l.established,
                since: now,
                received: l.received,
                sent: l.sent,
            });
            rows.push(NodeBgp {
                router: s.router,
                sessions: sessions.collect(),
                error,
            });
        }
        let counts = self.wrote.is_none_or(|t| t.elapsed() >= COUNTS);
        let mut wrote = false;
        bootstrap::update_node_status(&self.cluster, |status| {
            let next = keep_since(&status.bgp, rows.clone());
            wrote = differs(&status.bgp, &next, counts);
            if wrote {
                status.bgp = next;
            }
            wrote
        })
        .await
        .with_context(|| format!("cannot record the BGP sessions of node {}", self.me))?;
        if wrote {
            self.wrote = Some(Instant::now());
        }
        Ok(())
    }
}

/// 상태가 그대로인 세션은 앞서 적은 시각을 지킨다.
fn keep_since(old: &[NodeBgp], mut new: Vec<NodeBgp>) -> Vec<NodeBgp> {
    for row in &mut new {
        let was = old.iter().find(|o| o.router == row.router);
        for s in &mut row.sessions {
            let same = was
                .into_iter()
                .flat_map(|w| &w.sessions)
                .find(|w| (w.neighbor, w.established) == (s.neighbor, s.established));
            if let Some(w) = same {
                s.since = w.since;
            }
        }
    }
    new
}

/// 쓸 만큼 다른지. 경로 수만 다르면 `counts`일 때만 참이다.
fn differs(old: &[NodeBgp], new: &[NodeBgp], counts: bool) -> bool {
    let plain = |rows: &[NodeBgp]| {
        let mut rows = rows.to_vec();
        for s in rows.iter_mut().flat_map(|r| &mut r.sessions) {
            (s.received, s.sent) = (0, 0);
        }
        rows
    };
    if counts {
        old != new
    } else {
        plain(old) != plain(new)
    }
}

/// BGP를 켠 라우터마다 FRR에 줄 것. 외부 주소가 외부 서브넷 안에 없으면(네트워크가 바뀌는 중) 뺀다.
fn speakers(
    routers: &[Router],
    networks: &[Network],
    vms: &[Vm],
    fips: &[FloatingIp],
    lbs: &[LoadBalancer],
) -> Speakers {
    let network = |name: &str| networks.iter().find(|n| n.name == name);
    let mut out = Vec::new();
    for r in routers {
        let (Some(bgp), Some(external)) = (&r.spec.bgp, &r.spec.external) else {
            continue;
        };
        let Some(ext) = network(&external.network) else {
            continue;
        };
        let addresses: Vec<_> = (external.ips.iter())
            .filter_map(|ip| {
                let subnet = ipam::nic_subnet(&ext.spec, *ip)?;
                Some((ip.to_canonical(), subnet.cidr.prefix))
            })
            .collect();
        if addresses.is_empty() {
            continue;
        }
        let advertise = advertised(&r.spec, networks, vms, fips, lbs);
        let inside = r.spec.interfaces.iter().filter_map(|i| network(&i.network));
        let own: BTreeSet<_> = inside
            .chain([ext])
            .flat_map(|n| n.spec.subnets.iter().map(|s| s.cidr))
            .chain(advertise.iter().copied())
            .collect();
        let speaker = Speaker {
            router: r.id,
            addresses,
            bgp: bgp.clone(),
            advertise,
            own: own.into_iter().collect(),
        };
        out.push((speaker, router_mac(r.id, ext.id)));
    }
    out.sort_by_key(|(s, _)| s.router);
    out
}

/// 셈에 쓰는 것이 바뀔 때까지 기다린다. 구독이 끊기면 돌아가 다시 구독하게 한다. 구독이 없으면 기다리기만 한다.
async fn changed(watch: &mut Option<Watch>) {
    let Some(w) = watch else {
        return std::future::pending().await;
    };
    let matters = |kind: Kind| {
        matches!(
            kind,
            Kind::Router | Kind::Network | Kind::Vm | Kind::FloatingIp | Kind::LoadBalancer
        )
    };
    loop {
        match w.next().await {
            Ok(WatchEvent::Put { kind, .. } | WatchEvent::Deleted { kind, .. })
                if !matters(kind) => {}
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::resource::Resource;
    use serde_json::json;

    use super::*;

    fn row(established: bool, since: u64, received: u32) -> Vec<NodeBgp> {
        vec![NodeBgp {
            router: Uuid::from_u128(1),
            sessions: vec![BgpSession {
                neighbor: "172.24.4.1".parse().unwrap(),
                established,
                since,
                received,
                sent: 1,
            }],
            error: None,
        }]
    }

    #[test]
    fn a_session_keeps_its_time_until_it_changes() {
        let old = row(true, 100, 5);
        assert_eq!(keep_since(&old, row(true, 200, 6)), row(true, 100, 6));
        assert_eq!(keep_since(&old, row(false, 200, 0)), row(false, 200, 0));
        assert!(!differs(&old, &row(true, 100, 6), false));
        assert!(differs(&old, &row(true, 100, 6), true));
        assert!(differs(&old, &row(false, 200, 0), false));
    }

    #[test]
    fn own_subnets_and_advertised_addresses_are_never_learned() {
        let net = |name: &str, cidr: &str| -> Network {
            let spec = json!({ "sdn": {}, "subnets": [{ "cidr": cidr }] });
            Resource::new(name, serde_json::from_value(spec).unwrap())
        };
        let networks = [net("ext", "172.24.4.0/24"), net("t1", "10.10.0.0/24")];
        let router = |ip: &str| -> Router {
            let spec = json!({
                "external": { "network": "ext", "ips": [ip], "snat": false },
                "interfaces": [{ "network": "t1" }],
                "bgp": { "asn": 65010, "neighbors": [{ "address": "172.24.4.1", "asn": 65000 }],
                         "advertise": { "subnets": ["10.10.0.0/24"] } }
            });
            Resource::new("r1", serde_json::from_value(spec).unwrap())
        };
        let r = router("172.24.4.10");
        let all = speakers(std::slice::from_ref(&r), &networks, &[], &[], &[]);
        let (s, mac) = &all[0];
        assert_eq!(*mac, router_mac(r.id, networks[0].id));
        assert_eq!(s.addresses, [("172.24.4.10".parse().unwrap(), 24)]);
        let text = |l: &[orbivisor_types::security_group::Cidr]| -> Vec<String> {
            l.iter().map(ToString::to_string).collect()
        };
        assert_eq!(text(&s.advertise), ["10.10.0.0/24"]);
        assert_eq!(text(&s.own), ["10.10.0.0/24", "172.24.4.0/24"]);
        assert!(speakers(&[router("192.0.2.1")], &networks, &[], &[], &[]).is_empty());
    }
}
