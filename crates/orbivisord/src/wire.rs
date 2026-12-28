//! 노드 간 암호화 에이전트(계획 182 §5). 클러스터 설정의 단계에 이 노드를 맞추고([`Wire`]), 상대 노드와 공개 키를 알리고, 마친
//! 단계와 연결되지 않는 상대를 `NodeStatus.wire`에 쓴다. 단계를 옮기는 것은 리더다.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_driver::wire::{Wire, WirePeerKey, WireSet, is_public_key};
use orbivisor_peer::{Peers, WireKey, WireKeys};
use orbivisor_types::node::{Node, NodeSpec, WIRE_ENCRYPTION, all_have};
use orbivisor_types::resource::Kind;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::wire::{NodeWire, WirePeer, WireStage, wire_nodes};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::bootstrap;
use crate::config::Config;

/// 바뀐 것이 없어도 장치·경로·규칙을 다시 맞추는 간격(누가 지웠거나 바꿨을 때)
const REFRESH: Duration = Duration::from_secs(60);
/// 켜져 있을 때 연결을 보고 키를 다시 알리는 간격
const CHECK: Duration = Duration::from_secs(5);
/// 바뀐 것을 모으는 시간
const DEBOUNCE: Duration = Duration::from_secs(1);
/// 키 알리기 한 번의 시간 제한
const ANNOUNCE_TIMEOUT: Duration = Duration::from_secs(3);
/// 연결이 이만큼 새로워지지 않으면 끊긴 것이다. WireGuard는 통신이 있으면(keepalive가 늘 있다) 2분마다 연결을 새로 한다.
const LOST_AFTER_SECS: u64 = 190;

/// 상대 노드들이 알려 온 키와, 이 노드의 키를 알린 곳
#[derive(Debug, Default)]
struct Book {
    theirs: BTreeMap<Uuid, WireKey>,
    /// 상대 노드 → 그 노드가 받은 이 노드의 공개 키와 터널 주소
    told: BTreeMap<Uuid, String>,
}

/// 키를 받는 쪽(노드 사이 RPC)과 에이전트가 함께 쓴다.
#[derive(Debug, Default)]
pub struct KeyBook {
    book: Mutex<Book>,
    wake: Notify,
}

impl WireKeys for KeyBook {
    fn announced(&self, node: Uuid, key: WireKey) -> Result<(), String> {
        if !is_public_key(&key.public_key) {
            return Err("not a WireGuard public key".into());
        }
        let mut book = self.book.lock().unwrap();
        let known = book.theirs.get(&node);
        let new =
            known.is_none_or(|k| k.public_key != key.public_key || k.underlay != key.underlay);
        if key.need {
            // 다음 차례에 이 노드의 키를 다시 알린다. 끊긴 두 노드가 서로 달라고 하며 쉬지 않고 돌지 않게 깨우지는 않는다.
            book.told.remove(&node);
        }
        book.theirs.insert(node, key);
        drop(book);
        if new {
            self.wake.notify_one();
        }
        Ok(())
    }
}

/// 상대 노드 하나(노드 기록의 터널 주소)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Target {
    node: Uuid,
    addr: IpAddr,
    online: bool,
}

/// 장치에 등록할 상대와, 등록하지 않은 까닭. 구성원은 노드 기록을 고칠 수 있으므로, 상대가 알린 터널 주소가 노드 기록과 다르거나
/// 같은 주소·키를 대는 노드가 또 있으면(기록에서 빠진 노드와 이 노드 포함) 등록하지 않는다. 아직 키를 알리지 않은 상대는 장치에 이미
/// 있는 것(`device`)을 그대로 쓴다 — 데몬이 다시 시작해도 통신이 끊기지 않는다.
fn usable(
    targets: &[Target],
    theirs: &BTreeMap<Uuid, WireKey>,
    device: &[WirePeerKey],
    local: IpAddr,
) -> (Vec<(Uuid, WirePeerKey)>, Option<String>) {
    let mut peers = Vec::new();
    let mut problem = None;
    for t in targets {
        let told = theirs.get(&t.node);
        let on_device = || device.iter().find(|p| p.addr == t.addr);
        let Some(public_key) = told
            .map(|k| &k.public_key)
            .or_else(|| on_device().map(|p| &p.public_key))
        else {
            continue;
        };
        let record = |node: &Uuid| targets.iter().find(|o| o.node == *node).map(|o| o.addr);
        let mut others = theirs.iter().filter(|(node, _)| **node != t.node);
        // 기록과 다른 주소를 대는 노드의 말은 그 노드에서 거절하고, 여기서는 세지 않는다.
        let claimed = others.clone().any(|(node, k)| {
            k.underlay == t.addr && record(node).is_none_or(|addr| addr == t.addr)
        });
        let recorded = targets.iter().any(|o| o.node != t.node && o.addr == t.addr);
        let odd = t.addr.is_ipv6() != local.is_ipv6()
            || t.addr.is_loopback()
            || t.addr.is_multicast()
            || t.addr.is_unspecified();
        if odd {
            problem = Some(format!(
                "node {} has tunnel address {}, which this node cannot use",
                t.node, t.addr
            ));
        } else if let Some(k) = told.filter(|k| k.underlay != t.addr) {
            problem = Some(format!(
                "node {} announced tunnel address {} but its record says {}",
                t.node, k.underlay, t.addr
            ));
        } else if t.addr == local || claimed || recorded {
            problem = Some(format!("two nodes use tunnel address {}", t.addr));
        } else if others.any(|(_, k)| k.public_key == *public_key) {
            problem = Some(format!("node {} uses another node's key", t.node));
        } else {
            let peer = WirePeerKey {
                public_key: public_key.clone(),
                addr: t.addr,
            };
            peers.push((t.node, peer));
        }
    }
    (peers, problem)
}

/// 상대마다 연결되지 않기 시작한 때. 앞서 끊겨 있던 상대는 그때를 지킨다.
fn lost_since(
    peers: &[(Uuid, WirePeerKey)],
    handshakes: &BTreeMap<String, u64>,
    before: &[WirePeer],
    now: u64,
) -> Vec<WirePeer> {
    let lost = |node: &Uuid, key: &str| {
        let at = handshakes.get(key).copied().unwrap_or(0);
        if now.saturating_sub(at) <= LOST_AFTER_SECS {
            return None;
        }
        let was = before.iter().find(|p| p.node == *node);
        Some(was.and_then(|p| p.lost_since).unwrap_or(now))
    };
    peers
        .iter()
        .map(|(node, key)| WirePeer {
            node: *node,
            lost_since: lost(node, &key.public_key),
        })
        .collect()
}

/// 노드 간 암호화 에이전트 작업
pub struct WireAgent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    wire: Wire,
}

impl WireAgent {
    /// 위트니스가 아닌 Linux 노드에서만 띄운다.
    pub fn spawn(
        cluster: Arc<Cluster>,
        peers: Arc<Peers>,
        keys: Arc<KeyBook>,
        config: &Config,
        tag: String,
    ) -> Option<Self> {
        if config.witness || !cfg!(target_os = "linux") {
            return None;
        }
        let wire = Wire::new(tag);
        let NodeId(me) = cluster.id();
        let agent = Agent {
            cluster,
            peers,
            keys,
            wire: wire.clone(),
            me,
            report: None,
            applied: None,
        };
        let (shutdown, rx) = oneshot::channel();
        Some(Self {
            shutdown,
            task: tokio::spawn(agent.run(rx)),
            wire,
        })
    }

    /// 멈춘다. 장치와 규칙은 그대로 둔다(VM이 계속 쓴다). 클러스터에서 빠졌으면(`left`) 치운다.
    pub async fn shutdown(self, left: bool) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
        if left && let Err(e) = self.wire.remove().await {
            tracing::warn!(error = %e, "cannot remove the tunnel encryption after leaving the cluster");
        }
    }
}

struct Agent {
    cluster: Arc<Cluster>,
    peers: Arc<Peers>,
    keys: Arc<KeyBook>,
    wire: Wire,
    me: Uuid,
    /// 마지막 보고. 데몬이 시작한 뒤 한 번도 맞추지 못했으면 None이다(노드의 실제 단계를 모른다).
    report: Option<NodeWire>,
    applied: Option<Applied>,
}

/// 마지막으로 맞춘 것
struct Applied {
    /// 꺼져 있으면 None
    set: Option<WireSet>,
    /// 이 노드의 공개 키(꺼져 있으면 빈 글자)
    key: String,
    /// 풀린 패킷을 방화벽이 버릴 까닭. 있으면 차례마다 다시 맞추고 본다.
    firewall: Option<String>,
    at: Instant,
}

impl Agent {
    async fn run(mut self, mut shutdown: oneshot::Receiver<()>) {
        let mut watch = None;
        let mut on = false;
        loop {
            // 이번에 읽을 것 뒤의 변경을 놓치지 않게 먼저 구독한다.
            if watch.is_none() {
                let revision = self.cluster.list::<SettingsSpec>().ok().map(|(r, _)| r);
                watch = revision.and_then(|r| self.cluster.watch(r).ok());
            }
            match self.tick().await {
                Ok(stage) => on = stage != WireStage::Off,
                Err(e) => tracing::warn!(
                    error = format!("{e:#}"),
                    "cannot sync the tunnel encryption"
                ),
            }
            tokio::select! {
                _ = &mut shutdown => return,
                () = tokio::time::sleep(if on { CHECK } else { REFRESH }) => {}
                () = self.keys.wake.notified() => {
                    tokio::select! {
                        _ = &mut shutdown => return,
                        () = tokio::time::sleep(DEBOUNCE) => {}
                    }
                }
                () = changed(&mut watch) => {
                    tokio::select! {
                        _ = &mut shutdown => return,
                        () = tokio::time::sleep(DEBOUNCE) => {}
                    }
                    watch = None;
                }
            }
        }
    }

    /// 한 번 맞추고 보고한다. 설정의 단계를 돌려준다.
    async fn tick(&mut self) -> anyhow::Result<WireStage> {
        let settings = self.cluster.get_by_name::<SettingsSpec>(SETTINGS_NAME)?;
        let stage = settings
            .and_then(|s| s.spec.wire_encryption)
            .map_or(WireStage::Off, |w| w.stage);
        let (_, nodes) = self.cluster.list::<NodeSpec>()?;
        // 터널 주소를 잠깐 잃었다고 VM이 쓰는 길을 치우지 않는다.
        let Some(local) = wire_nodes(&nodes)
            .find(|n| n.id == self.me)
            .and_then(|n| n.status.underlay)
        else {
            return Ok(stage);
        };
        let result = if stage == WireStage::Off {
            self.turn_off(local).await
        } else {
            self.turn_on(stage, local, &nodes).await
        };
        if let Err(e) = result {
            // 마친 단계는 그대로이고 까닭만 바뀐다. 시작한 뒤 한 번도 맞추지 못했으면 앞서 보고한 단계다.
            self.applied = None;
            let me = nodes.iter().find(|n| n.id == self.me);
            let before = || me.and_then(|n| n.status.wire.clone()).unwrap_or_default();
            let report = self.report.get_or_insert_with(before);
            report.error = Some(format!("{e:#}"));
            self.write(&nodes).await?;
            return Err(e);
        }
        self.write(&nodes).await?;
        Ok(stage)
    }

    /// 아직 새로워 다시 맞추지 않아도 되는지
    fn fresh(&self, set: Option<&WireSet>) -> bool {
        self.applied.as_ref().is_some_and(|a| {
            a.set.as_ref() == set && a.firewall.is_none() && a.at.elapsed() < REFRESH
        })
    }

    async fn turn_off(&mut self, local: IpAddr) -> anyhow::Result<()> {
        if self.fresh(None) {
            return Ok(());
        }
        self.wire.remove().await?;
        self.keys.book.lock().unwrap().told.clear();
        self.report = Some(NodeWire {
            underlay_mtu: self.wire.underlay(local).await?.map(|(_, mtu)| mtu),
            unsupported: self.wire.unsupported().await,
            ..NodeWire::default()
        });
        self.applied = Some(Applied {
            set: None,
            key: String::new(),
            firewall: None,
            at: Instant::now(),
        });
        Ok(())
    }

    async fn turn_on(
        &mut self,
        stage: WireStage,
        local: IpAddr,
        nodes: &[Node],
    ) -> anyhow::Result<()> {
        let targets: Vec<Target> = wire_nodes(nodes)
            .filter(|n| n.id != self.me)
            .filter_map(|n| {
                Some(Target {
                    node: n.id,
                    addr: n.status.underlay?,
                    online: n.status.online,
                })
            })
            .collect();
        // 장치를 만들지 못해도 VM 통신이 평문으로 나가지 않게 먼저 막는다. 누가 방화벽 규칙을 비웠으면 다시 넣는다.
        if stage == WireStage::Enforced
            && (self.applied.is_none() || !self.wire.blocks_plaintext().await)
        {
            self.wire.block_plaintext().await?;
        }
        let known = self.applied.as_ref().filter(|a| a.set.is_some());
        let (mtu, key) = match known.filter(|a| a.at.elapsed() < REFRESH) {
            Some(a) => (a.set.as_ref().map_or(0, |s| s.mtu), a.key.clone()),
            None => {
                let (_, mtu) = self
                    .wire
                    .underlay(local)
                    .await?
                    .with_context(|| format!("no interface has the tunnel address {local}"))?;
                (mtu, self.wire.ensure_device(mtu).await?)
            }
        };
        self.announce(&targets, &key, local).await;
        let theirs = {
            let members = self.cluster.members();
            let mut book = self.keys.book.lock().unwrap();
            book.theirs
                .retain(|node, _| members.contains(NodeId(*node)));
            book.theirs.clone()
        };
        let device = self.wire.peers().await?;
        let (peers, problem) = usable(&targets, &theirs, &device, local);
        let set = WireSet {
            stage,
            local,
            mtu,
            peers: peers.iter().map(|(_, p)| p.clone()).collect(),
        };
        let mut reached = self.report.as_ref().map(|r| r.stage);
        if !self.fresh(Some(&set)) {
            self.wire.apply(&set).await?;
            let addrs: Vec<_> = set.peers.iter().map(|p| p.addr).collect();
            let firewall = match self.wire.underlay(local).await? {
                Some((dev, _)) => self.wire.firewall_problem(&dev, &addrs).await,
                None => None,
            };
            // 풀린 패킷을 방화벽이 버릴 것이면 통신을 옮기지 않게 첫 단계를 마치지 않은 것으로 한다.
            let blocked = stage == WireStage::Keys && firewall.is_some();
            reached = Some(if blocked { WireStage::Off } else { stage });
            self.applied = Some(Applied {
                set: Some(set),
                key,
                firewall,
                at: Instant::now(),
            });
        }
        let firewall = self.applied.as_ref().and_then(|a| a.firewall.clone());
        let before = self.report.take().map(|r| r.peers).unwrap_or_default();
        let handshakes = self.wire.handshakes().await?;
        self.report = Some(NodeWire {
            stage: reached.unwrap_or(stage),
            underlay_mtu: Some(mtu),
            unsupported: None,
            peers: lost_since(&peers, &handshakes, &before, unix_now()),
            error: problem.or(firewall),
        });
        Ok(())
    }

    /// 이 노드의 키를 아직 모르는 상대와, 키를 모르거나 끊긴 상대에게 알린다.
    async fn announce(&self, targets: &[Target], key: &str, local: IpAddr) {
        let members = self.cluster.members();
        let told_now = format!("{key} {local}");
        let calls: Vec<_> = {
            let book = self.keys.book.lock().unwrap();
            let lost = |node: Uuid| {
                let mut peers = self.report.iter().flat_map(|r| &r.peers);
                peers.any(|p| p.node == node && p.lost_since.is_some())
            };
            targets
                .iter()
                .filter(|t| t.online)
                .filter_map(|t| {
                    let need = !book.theirs.contains_key(&t.node) || lost(t.node);
                    let told = book.told.get(&t.node).is_some_and(|k| *k == told_now);
                    if told && !need {
                        return None;
                    }
                    let to = NodeId(t.node);
                    let addr = members.addr(to)?.to_string();
                    Some((to, addr, need))
                })
                .collect()
        };
        let calls = calls.into_iter().map(|(to, addr, need)| {
            let mine = WireKey {
                public_key: key.to_string(),
                underlay: local,
                need,
            };
            let peers = self.peers.clone();
            async move {
                let r = peers.announce_wire_key(to, &addr, &mine, ANNOUNCE_TIMEOUT);
                (to, r.await)
            }
        });
        for (to, result) in futures_util::future::join_all(calls).await {
            match result {
                Ok(()) => {
                    let mut book = self.keys.book.lock().unwrap();
                    book.told.insert(to.0, told_now.clone());
                }
                Err(e) => {
                    tracing::debug!(node = %to, error = e.message(), "cannot announce the tunnel key")
                }
            }
        }
    }

    /// 바뀌었으면 노드 상태에 쓴다. 옛 버전 노드가 있으면 쓰지 않는다.
    async fn write(&self, nodes: &[Node]) -> anyhow::Result<()> {
        if self.report.is_none() || !all_have(nodes, WIRE_ENCRYPTION) {
            return Ok(());
        }
        bootstrap::update_node_status(&self.cluster, |status| {
            let changed = status.wire != self.report;
            status.wire = self.report.clone();
            changed
        })
        .await
        .context("cannot record the tunnel encryption state")
    }
}

fn unix_now() -> u64 {
    orbivisor_types::task::now_ms() / 1000
}

/// 설정이나 Node가 바뀔 때까지 기다린다. 구독이 끊기면 버리고 돌아가 다시 구독하게 한다. 구독이 없으면 기다리기만 한다.
async fn changed(watch: &mut Option<Watch>) {
    let Some(w) = watch else {
        return std::future::pending().await;
    };
    loop {
        match w.next().await {
            Ok(
                WatchEvent::Put {
                    kind: Kind::Settings | Kind::Node,
                    ..
                }
                | WatchEvent::Deleted {
                    kind: Kind::Settings | Kind::Node,
                    ..
                }
                | WatchEvent::Reset { .. },
            )
            | Err(_) => return,
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char, underlay: &str) -> WireKey {
        WireKey {
            public_key: format!("{}=", c.to_string().repeat(43)),
            underlay: underlay.parse().unwrap(),
            need: false,
        }
    }

    fn target(node: Uuid, addr: &str) -> Target {
        Target {
            node,
            addr: addr.parse().unwrap(),
            online: true,
        }
    }

    const ME: &str = "192.0.2.1";

    #[test]
    fn only_keys_that_match_the_node_record_are_used() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let targets = [target(a, "192.0.2.2"), target(b, "192.0.2.3")];
        let me = ME.parse().unwrap();
        let used = |keys: &[(Uuid, WireKey)]| {
            let theirs = keys.iter().cloned().collect();
            let (peers, problem) = usable(&targets, &theirs, &[], me);
            let nodes: Vec<Uuid> = peers.into_iter().map(|(n, _)| n).collect();
            (nodes, problem.is_some())
        };
        let (ka, kb) = (key('A', "192.0.2.2"), key('B', "192.0.2.3"));
        assert_eq!(
            used(&[(a, ka.clone()), (b, kb.clone())]),
            (vec![a, b], false)
        );
        assert_eq!(used(&[(a, ka.clone())]), (vec![a], false));
        // 다른 노드의 주소를 댄다.
        assert!(used(&[(a, key('A', "192.0.2.3")), (b, kb)]).1);
        assert_eq!(used(&[(a, key('A', "192.0.2.3"))]), (vec![], true));
        // 다른 노드의 키를 댄다.
        let same = [(a, ka), (b, key('A', "192.0.2.3"))];
        assert_eq!(used(&same), (vec![], true));
    }

    /// 노드 기록까지 고쳐 같은 주소를 대도(구성원은 기록을 고칠 수 있다) 둘 다 쓰지 않는다. 이 노드의 주소도 마찬가지다.
    #[test]
    fn a_tunnel_address_claimed_twice_belongs_to_nobody() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let targets = [target(a, "192.0.2.2"), target(b, "192.0.2.2")];
        let theirs = [(a, key('A', "192.0.2.2")), (b, key('B', "192.0.2.2"))].into();
        let (peers, problem) = usable(&targets, &theirs, &[], ME.parse().unwrap());
        assert!(peers.is_empty() && problem.is_some());
        let theirs = [(a, key('A', ME))].into();
        let (peers, problem) = usable(&[target(a, ME)], &theirs, &[], ME.parse().unwrap());
        assert!(peers.is_empty() && problem.is_some());
    }

    /// 기록에서 빠진(터널 주소를 지웠거나 위트니스로 바꾼) 노드의 주소를 다른 노드가 이어받지 못한다.
    #[test]
    fn the_address_of_a_node_missing_from_the_records_is_not_handed_over() {
        let (a, m) = (Uuid::now_v7(), Uuid::now_v7());
        let me = ME.parse().unwrap();
        let theirs = [(a, key('A', "192.0.2.2")), (m, key('M', "192.0.2.2"))].into();
        let (peers, problem) = usable(&[target(m, "192.0.2.2")], &theirs, &[], me);
        assert!(peers.is_empty() && problem.is_some());
        // 기록이 겹치면 한쪽이 아직 키를 알리지 않았어도 쓰지 않는다.
        let theirs = [(m, key('M', "192.0.2.2"))].into();
        let both = [target(a, "192.0.2.2"), target(m, "192.0.2.2")];
        assert!(usable(&both, &theirs, &[], me).0.is_empty());
        // 기록과 다른 주소를 대는 것만으로는 그 주소의 노드를 떼어 내지 못한다.
        let theirs = [(a, key('A', "192.0.2.2")), (m, key('M', "192.0.2.2"))].into();
        let targets = [target(a, "192.0.2.2"), target(m, "192.0.2.4")];
        let (peers, problem) = usable(&targets, &theirs, &[], me);
        assert!(peers.len() == 1 && peers[0].0 == a && problem.is_some());
    }

    /// 데몬이 다시 시작해 아직 키를 받지 못한 상대는 장치에 있는 것을 쓰고, 키를 받으면 그것을 쓴다.
    #[test]
    fn peers_on_the_device_are_kept_until_their_node_announces_a_key() {
        let a = Uuid::now_v7();
        let (me, targets) = (ME.parse().unwrap(), [target(a, "192.0.2.2")]);
        let k = |c: char| key(c, "192.0.2.2");
        let device = [WirePeerKey {
            public_key: k('O').public_key,
            addr: k('O').underlay,
        }];
        let (peers, problem) = usable(&targets, &BTreeMap::new(), &device, me);
        assert_eq!((peers[0].1.clone(), problem), (device[0].clone(), None));
        let (peers, _) = usable(&targets, &[(a, k('N'))].into(), &device, me);
        assert_eq!(peers[0].1.public_key, k('N').public_key);
        assert!(
            usable(&[target(a, "192.0.2.9")], &BTreeMap::new(), &device, me)
                .0
                .is_empty()
        );
    }

    /// 주소 체계가 다른 상대 하나 때문에 나머지까지 맞추지 못하면 안 된다.
    #[test]
    fn an_address_this_node_cannot_use_only_drops_that_peer() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let theirs = [(a, key('A', "fd00::2")), (b, key('B', "192.0.2.3"))].into();
        let targets = [target(a, "fd00::2"), target(b, "192.0.2.3")];
        let (peers, problem) = usable(&targets, &theirs, &[], ME.parse().unwrap());
        assert!(peers.len() == 1 && peers[0].0 == b && problem.is_some());
    }

    #[test]
    fn a_lost_peer_keeps_the_time_it_was_lost() {
        let a = Uuid::now_v7();
        let k = key('A', "192.0.2.2");
        let peers = [(
            a,
            WirePeerKey {
                public_key: k.public_key.clone(),
                addr: k.underlay,
            },
        )];
        let at = |t: u64| BTreeMap::from([(k.public_key.clone(), t)]);
        // 아직 한 번도 연결되지 않았다.
        let first = lost_since(&peers, &at(0), &[], 1000);
        assert_eq!(first[0].lost_since, Some(1000));
        assert_eq!(
            lost_since(&peers, &at(0), &first, 1005)[0].lost_since,
            Some(1000)
        );
        let up = lost_since(&peers, &at(1010), &first, 1015);
        assert_eq!(up[0].lost_since, None);
        assert_eq!(lost_since(&peers, &at(1010), &up, 1200)[0].lost_since, None);
        assert_eq!(
            lost_since(&peers, &at(1010), &up, 1201)[0].lost_since,
            Some(1201)
        );
    }

    /// 상대가 이 노드의 키를 달라고 하면 이미 알린 곳에도 다시 알린다.
    #[test]
    fn an_announcement_that_needs_our_key_makes_us_tell_it_again() {
        let (book, a) = (KeyBook::default(), Uuid::now_v7());
        book.book.lock().unwrap().told.insert(a, "mine".into());
        book.announced(a, key('A', "192.0.2.2")).unwrap();
        assert!(book.book.lock().unwrap().told.contains_key(&a));
        let again = WireKey {
            need: true,
            ..key('B', "192.0.2.2")
        };
        book.announced(a, again.clone()).unwrap();
        let state = book.book.lock().unwrap();
        assert!(!state.told.contains_key(&a));
        assert_eq!(state.theirs[&a], again);
        drop(state);
        let bad = WireKey {
            public_key: "--help".into(),
            ..again
        };
        assert!(book.announced(a, bad).is_err());
    }
}
