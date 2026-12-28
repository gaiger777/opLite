//! 노드 SDN 에이전트(계획 65 §7.2). 위트니스가 아닌 Linux 노드에서 돌며 `Sdn` 리소스가 있을 때만 일한다(없으면 꾸러미를
//! 찾지도 않는다 — 배포만 한 노드는 지금과 같다).
//!
//! - 이 노드가 이 클러스터의 chassis면(OVS DB `external_ids:orbivisor-cluster`가 내 태그) 노드 TLS 사본을 다시 쓰고(인증서를
//!   다시 서명했으면), `ovn-remote`를 중앙 목록에, `ovn-encap-ip`를 underlay에 맞추고, 장치가 없는 이 클러스터의 OVS
//!   포트(재부팅 뒤 남은 것)를 지운다.
//! - 이 노드가 이 클러스터의 chassis면 physnet 연결(veth·OVS 브리지·`ovn-bridge-mappings`)과 게이트웨이 표시
//!   (`ovn-cms-options`)를 `NodeSpec.sdn`에 맞춘다(계획 66 §7 — 관리자 Linux 브리지에 veth만 매단다).
//! - 이 노드가 중앙이면 Orbivisor 단위를 맞추고(northd의 중앙 목록) 멈췄으면 켜며, 꾸러미를 올려 스키마가 새로워졌으면
//!   리더에서 변환한다. 이 노드에서 중앙 Task가 도는 동안(`SdnStatus.pending`)은 단위를 건드리지 않는다.
//! - OVN 접근 잠금(계획 67 §10): 중앙은 자기 차례(`SdnSpec.lockdown`과 다른 첫 중앙이고 다른 중앙의 NB·SB가 살아 있음)에
//!   SB 설정 파일·단위를 바꾸고 SB를 다시 띄워 따라잡은 뒤 `SdnStatus.lockdown.applied`에 적는다(한 번에 중앙 하나 —
//!   정족수 유지). 모든 중앙이 잠기면 chassis·중앙이 nftables 주소 허용 목록(`inet opl_ovn_<태그>`)을 맞춘다. 노드가
//!   빠지거나 들면 1초 모으기를 기다리지 않고 곧바로 집합을 바꾼다.
//! - 이 노드가 중앙이고 자기 SB가 Raft 리더면 클러스터에 없는 노드의 SB `Chassis`·`Chassis_Private`를 로컬 소켓으로
//!   지운다(계획 67 §10.2 — 리더 OvnSync에서 옮겨 옴, 모든 노드가 `sdn-services`를 알 때만). NB·SB에 붙은 상대 주소를
//!   읽어 알린다(잠금 미리 확인).
//! - 이 노드가 단순 → SDN 옮기기의 다리 노드면(끝나지 않은 `NetworkMigration`의 `status.bridge.node`, 계획 67 §9.5) 그 임시
//!   physnet `mig<h8>`을 원본 네트워크의 Linux 브리지에 같은 physnet 길로 잇고 알린다(관리자 설정 `NodeSpec.sdn`은 그대로).
//! - 읽은 상태(`NodeSdn`)는 [`SdnReport`]에 두고 검사 루프(`checks.rs`)가 저장된 값과 다를 때만, 모든 노드가 `sdn`을 알릴
//!   때만 노드 상태에 쓴다(계획 63·64와 같은 까닭).
//!
//! 언제: 시작, `Sdn` 리소스나 노드(이 노드의 underlay·`NodeSpec.sdn`, 허용 집합, 중앙의 상태)가 바뀔 때(1초 모아 한 번),
//! 그리고 `refresh`마다(기본 60초).

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_driver::ovn::lockdown::{LockdownRole, ruleset};
use orbivisor_driver::ovn::{Chassis, ChassisProbe, Db, KnownCids, OvnHost, Tunnels};
use orbivisor_types::network::{NetworkSpec, tap_name};
use orbivisor_types::network_migration::NetworkMigrationSpec;
use orbivisor_types::node::{Node, NodeSpec, SDN, SDN_FAILOVER, SDN_ROUTING, SDN_SERVICES};
use orbivisor_types::resource::Kind;
use orbivisor_types::sdn::pin::OvnPin;
use orbivisor_types::sdn::{
    AllowSets, CentralHealth, ChassisState, LOCKDOWN_RAFT_CUT, LockdownNodeState, NodeSdn,
    NodeSdnConfig, OvnTlsState, PhysnetState, RaftRole, SDN_NAME, Sdn, SdnCentral, SdnPending,
    SdnPhase, SdnSpec, allow_sets,
};
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::VmSpec;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

/// `Sdn`·`Node`가 바뀌면 이만큼 모아 한 번에 맞춘다.
const DEBOUNCE: Duration = Duration::from_secs(1);
/// 터널 BFD를 보는 주기(계획 186). 게이트웨이 노드가 죽은 것을 리스가 끝나는 때쯤에는 알고 있어야 한다.
const TUNNELS_EVERY: Duration = Duration::from_secs(5);
/// 하나뿐인 중앙이 다시 세워졌는지 과반에게 묻는 시간(계획 186)
const CONFIRM_WAIT: Duration = Duration::from_secs(5);

/// 에이전트가 마지막으로 읽은 이 노드의 SDN 상태. 검사 루프가 노드 상태에 쓴다.
#[derive(Debug, Clone, Default)]
pub struct SdnReport(Arc<Mutex<Option<NodeSdn>>>);

impl SdnReport {
    pub fn get(&self) -> Option<NodeSdn> {
        self.0.lock().unwrap().clone()
    }

    pub(crate) fn set(&self, value: Option<NodeSdn>) {
        *self.0.lock().unwrap() = value;
    }

    fn set_tunnels(&self, tunnels: Tunnels) {
        if let Some(sdn) = self.0.lock().unwrap().as_mut() {
            (sdn.tunnels_up, sdn.tunnels_down) = (tunnels.up, tunnels.down);
        }
    }
}

/// 모든 노드가 `sdn`을 알 때만 `NodeStatus.sdn`을 쓴다(옛 리더가 모르는 칸을 지우고 다시 쓰기를 되풀이하지 않게).
pub fn sdn_ready(cluster: &Cluster, me: &str) -> bool {
    match orbivisor_api::cluster::missing_feature(cluster, SDN) {
        Ok(old) => old.iter().all(|n| n == me),
        Err(e) => {
            tracing::warn!(error = %e, "cannot read the node features");
            false
        }
    }
}

/// 모든 노드가 `sdn-routing`을 알 때만 `NodeSdn.physnets`·`gateway`를 쓴다(계획 66 §7 — 옛 리더가 모르는 칸을 지우고
/// 다시 쓰기를 되풀이하지 않게).
pub fn routing_ready(cluster: &Cluster, me: &str) -> bool {
    match orbivisor_api::cluster::missing_feature(cluster, SDN_ROUTING) {
        Ok(old) => old.iter().all(|n| n == me),
        Err(e) => {
            tracing::warn!(error = %e, "cannot read the node features");
            false
        }
    }
}

/// 모든 노드가 `sdn-services`를 알 때만 계획 67의 노드 상태 칸(`NodeStatus.qos` 따위)을 쓴다(옛 리더가 모르는 칸을
/// 지우고 다시 쓰기를 되풀이하지 않게 — 계획 66 `routing_ready`와 같다).
pub fn services_ready(cluster: &Cluster, me: &str) -> bool {
    match orbivisor_api::cluster::missing_feature(cluster, SDN_SERVICES) {
        Ok(old) => old.iter().all(|n| n == me),
        Err(e) => {
            tracing::warn!(error = %e, "cannot read the node features");
            false
        }
    }
}

/// 모든 노드가 `sdn-failover`를 알 때만 `NodeSdn.tunnels_up`·`tunnels_down`을 쓴다(계획 186).
pub fn failover_ready(cluster: &Cluster, me: &str) -> bool {
    match orbivisor_api::cluster::missing_feature(cluster, SDN_FAILOVER) {
        Ok(old) => old.iter().all(|n| n == me),
        Err(e) => {
            tracing::warn!(error = %e, "cannot read the node features");
            false
        }
    }
}

/// 노드 SDN 에이전트 작업
pub struct SdnAgent {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    host: Arc<OvnHost>,
}

impl SdnAgent {
    /// OVN을 세울 수 있는 노드(Linux)에서만 띄운다.
    pub fn spawn(
        cluster: Arc<Cluster>,
        host: Arc<OvnHost>,
        report: SdnReport,
        refresh: Duration,
    ) -> Option<Self> {
        host.check_platform().ok()?;
        let NodeId(node) = cluster.id();
        let agent = Agent {
            cluster,
            host: host.clone(),
            node,
            report,
            firewall: Mutex::new(None),
            refused: Mutex::new(None),
        };
        let (shutdown, rx) = oneshot::channel();
        Some(Self {
            shutdown,
            task: tokio::spawn(run(agent, refresh, rx)),
            host,
        })
    }

    /// 멈춘다. 클러스터에서 빠졌으면(`left`) chassis 구성의 내 칸(`orbivisor-cluster`·`ovn-remote`)만 지우고
    /// ovn-controller를 멈춘다(꾸러미·DB는 남김). 지우지 못하면 경고만 남긴다.
    pub async fn shutdown(self, left: bool) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
        if !left {
            return;
        }
        match self.host.unconfigure_chassis().await {
            Ok(true) => tracing::info!("removed this node's OVN chassis settings"),
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "cannot remove the OVN chassis settings"),
        }
    }
}

/// 맞추기를 다시 할지 정하는 입력: 중앙 목록, 자리, 이 노드의 underlay와 SDN 설정(physnet·게이트웨이), 잠금(원하는 것,
/// 잠긴 중앙, 허용 집합, 노드 목록, 중앙들의 온라인·Raft 역할 — 계획 67). 이것이 바뀌지 않은 `Node` 변경(검사 결과
/// 등)으로는 다시 맞추지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Inputs {
    centrals: Vec<SdnCentral>,
    /// 다시 세운 중앙을 채우는 중(계획 186)
    filling: bool,
    pending: Option<SdnPending>,
    underlay: Option<IpAddr>,
    config: Option<NodeSdnConfig>,
    lockdown: bool,
    applied: Vec<Uuid>,
    sets: AllowSets,
    nodes: Vec<Uuid>,
    health: Vec<(Uuid, bool, Option<CentralHealth>)>,
    /// 이 노드가 놓을 옮기기 다리(physnet → 원본 Linux 브리지)
    bridges: BTreeMap<String, String>,
    /// 노드마다 올린 OVN 인증서와 알린 OVN TLS(계획 173 — 옮기기가 다른 노드의 다음 단계를 곧바로 따라간다)
    ovn_tls: Vec<(Uuid, Vec<OvnPin>, Option<OvnTlsState>)>,
}

/// 이 노드 `node`가 다리 노드인 끝나지 않은 옮기기의 physnet → 원본 네트워크의 Linux 브리지(계획 67 §9.5)
fn migration_physnets(cluster: &Cluster, node: Uuid) -> BTreeMap<String, String> {
    let (Ok((_, migrations)), Ok((_, networks))) = (
        cluster.list::<NetworkMigrationSpec>(),
        cluster.list::<NetworkSpec>(),
    ) else {
        return BTreeMap::new();
    };
    migrations
        .iter()
        .filter(|m| !m.status.is_done())
        .filter_map(|m| {
            let b = m.status.bridge.as_ref().filter(|b| b.node == node)?;
            let source = networks
                .iter()
                .find(|n| n.name == m.spec.source && !n.spec.is_sdn())?;
            Some((b.physnet.clone(), source.spec.bridge_name()))
        })
        .collect()
}

/// 관리자 physnet 설정 `config`에 옮기기 다리 `bridges`를 더한 것(다리가 없으면 `config` 그대로)
fn with_bridges(
    config: Option<&NodeSdnConfig>,
    bridges: &BTreeMap<String, String>,
) -> Option<NodeSdnConfig> {
    if bridges.is_empty() {
        return config.cloned();
    }
    let mut c = config.cloned().unwrap_or_default();
    for (physnet, bridge) in bridges {
        c.physnets
            .entry(physnet.clone())
            .or_insert_with(|| bridge.clone());
    }
    Some(c)
}

/// 마지막으로 넣은 허용 목록(빠른 길이 쓴다): 글과 이 노드의 몫
#[derive(Debug, Clone, PartialEq, Eq)]
struct Firewall {
    text: String,
    role: LockdownRole,
}

struct Agent {
    cluster: Arc<Cluster>,
    host: Arc<OvnHost>,
    node: Uuid,
    report: SdnReport,
    /// 마지막으로 넣은 허용 목록(없으면 넣지 않았거나 지웠다)
    firewall: Mutex<Option<Firewall>>,
    /// Raft를 끊어 걷은 허용 목록(리뷰 1 I5): 그 글, 그때의 잠금 Task, 까닭. 같은 글은 새 잠금 Task가 오기 전에 다시 넣지
    /// 않는다(넣고 걷기를 되풀이하지 않게 — Task가 끝나 자리가 비어도, 리뷰 2 I2). 실패한 Task가 `SdnSpec.lockdown`을 끄므로
    /// opld를 다시 띄운 뒤에도(이 기록이 없어도) 다시 걸지 않는다.
    refused: Mutex<Option<(String, Option<Uuid>, String)>>,
}

/// 잠금을 바꾸지 않는 Task가 자리를 잡았는지(중앙 더하기·빼기 따위 — 그동안 중앙의 잠금은 그대로 둔다)
fn other_task(pending: Option<&SdnPending>) -> bool {
    pending.is_some_and(|p| !matches!(p.op, TaskOp::SdnLockdown { .. }))
}

/// 모든 중앙의 SB가 잠겼다(허용 목록을 걸 때 — 바뀌지 않은 northd가 6645에 막히는 순간이 없게, 계획 67 §10.4).
fn all_locked(sdn: &Sdn) -> bool {
    let applied = sdn
        .status
        .lockdown
        .as_ref()
        .map(|l| l.applied.as_slice())
        .unwrap_or_default();
    !sdn.status.centrals.is_empty()
        && sdn
            .status
            .centrals
            .iter()
            .all(|c| applied.contains(&c.node))
}

/// 목록에서 나(`me`)보다 앞선 중앙 가운데 아직 허용 목록을 걸었다고 알리지 않은 것의 이름(중앙은 하나씩 건다 — 리뷰 1 I5)
fn earlier_central_without_firewall(sdn: &Sdn, nodes: &[Node], me: Uuid) -> Option<String> {
    for c in sdn.status.centrals.iter().take_while(|c| c.node != me) {
        let node = nodes.iter().find(|n| n.id == c.node);
        let on = node
            .and_then(|n| n.status.sdn.as_ref())
            .and_then(|s| s.lockdown.as_ref())
            .is_some_and(|l| l.firewall);
        if !on {
            return Some(node.map_or_else(|| c.node.to_string(), |n| n.name.clone()));
        }
    }
    None
}

/// 잠긴 중앙(`SdnStatus.lockdown.applied`)의 주소
fn locked_addresses(sdn: &Sdn) -> Vec<IpAddr> {
    let applied = sdn
        .status
        .lockdown
        .as_ref()
        .map(|l| l.applied.clone())
        .unwrap_or_default();
    sdn.status
        .centrals
        .iter()
        .filter(|c| applied.contains(&c.node))
        .map(|c| c.address)
        .collect()
}

/// 이 노드 `me`(중앙)의 잠금을 바꿀 차례인지(계획 67 §10.4): 다른 중앙 Task가 없고, SDN이 준비됐고, 원하는 잠금과 다른
/// 첫 중앙(목록 차례)이 나이고, 다른 중앙이 모두 온라인이며 NB·SB가 리더나 팔로어라고 알렸다(내 SB를 다시 띄워도
/// 정족수가 남는다). 아니면 기다리는 까닭
fn lockdown_turn(sdn: &Sdn, nodes: &[Node], me: Uuid) -> Result<(), String> {
    if other_task(sdn.status.pending.as_ref()) {
        return Err("another SDN central task is running".into());
    }
    if sdn.status.phase != SdnPhase::Ready {
        return Err("SDN (OVN) is not ready".into());
    }
    let want = sdn.spec.lockdown;
    let applied = sdn
        .status
        .lockdown
        .as_ref()
        .map(|l| l.applied.as_slice())
        .unwrap_or_default();
    let first = sdn
        .status
        .centrals
        .iter()
        .find(|c| applied.contains(&c.node) != want);
    match first {
        Some(c) if c.node == me => {}
        Some(c) => return Err(format!("waiting for central {}", c.node)),
        None => return Err("nothing to change".into()),
    }
    let live = |role: RaftRole| matches!(role, RaftRole::Leader | RaftRole::Follower);
    for c in sdn.status.centrals.iter().filter(|c| c.node != me) {
        let node = nodes.iter().find(|n| n.id == c.node);
        let healthy = node.is_some_and(|n| {
            n.status.online
                && n.status
                    .sdn
                    .as_ref()
                    .and_then(|s| s.central)
                    .is_some_and(|h| live(h.nb) && live(h.sb))
        });
        if !healthy {
            let name = node.map_or_else(|| c.node.to_string(), |n| n.name.clone());
            return Err(format!(
                "central {name:?} is offline or its OVN databases are not in the cluster"
            ));
        }
    }
    Ok(())
}

impl Agent {
    fn inputs(&self) -> Option<Inputs> {
        let sdn = self.cluster.get_by_name::<SdnSpec>(SDN_NAME).ok()??;
        let me = self.cluster.get::<NodeSpec>(self.node).ok()??;
        let (_, nodes) = self.cluster.list::<NodeSpec>().ok()?;
        let health = sdn
            .status
            .centrals
            .iter()
            .map(|c| {
                let n = nodes.iter().find(|n| n.id == c.node);
                (
                    c.node,
                    n.is_some_and(|n| n.status.online),
                    n.and_then(|n| n.status.sdn.as_ref()?.central),
                )
            })
            .collect();
        Some(Inputs {
            sets: allow_sets(&nodes, &sdn),
            nodes: nodes.iter().map(|n| n.id).collect(),
            health,
            lockdown: sdn.spec.lockdown,
            applied: sdn.status.lockdown.map(|l| l.applied).unwrap_or_default(),
            centrals: sdn.status.centrals,
            filling: sdn.status.filling,
            pending: sdn.status.pending,
            underlay: me.status.underlay,
            config: me.spec.sdn,
            bridges: migration_physnets(&self.cluster, self.node),
            ovn_tls: nodes
                .into_iter()
                .map(|n| {
                    let state = n.status.sdn.and_then(|s| s.ovn_tls);
                    (n.id, n.status.ovn_pins, state)
                })
                .collect(),
        })
    }

    /// 한 번 맞추고 읽는다. `Sdn` 리소스가 없거나 이 노드가 위트니스면 아무것도 하지 않는다.
    async fn tick(&self) {
        let sdn = match self.cluster.get_by_name::<SdnSpec>(SDN_NAME) {
            Ok(Some(sdn)) => sdn,
            Ok(None) => return self.report.set(None),
            Err(e) => {
                tracing::warn!(error = %e, "cannot read the SDN");
                return;
            }
        };
        let me = match self.cluster.get::<NodeSpec>(self.node) {
            Ok(Some(me)) if !me.spec.witness => me,
            Ok(_) => return,
            Err(e) => {
                tracing::warn!(error = %e, "cannot read this node");
                return;
            }
        };
        // 노드 목록을 읽지 못하면 허용 목록·청소를 건너뛴다(빈 목록으로 막거나 지우지 않는다 — §10.3).
        let nodes = match self.cluster.list::<NodeSpec>() {
            Ok((_, nodes)) => Some(nodes),
            Err(e) => {
                tracing::warn!(error = %e, "cannot read the nodes");
                None
            }
        };
        let host = &*self.host;
        let mut errors: Vec<String> = Vec::new();
        let versions = match host.versions().await {
            Ok(Some(v)) => v,
            // OVN이 깔리지 않은 노드(chassis가 아님)
            Ok(None) => {
                return self.report.set(Some(NodeSdn::default()));
            }
            Err(e) => {
                // 죽은 게이트웨이가 후보로 되돌아가지 않게 끊긴 터널은 잇는다(계획 186).
                let last = self.last().unwrap_or_default();
                self.report.set(Some(NodeSdn {
                    error: Some(e.to_string()),
                    encap_ip: last.encap_ip,
                    tunnels_down: last.tunnels_down,
                    ..NodeSdn::default()
                }));
                return;
            }
        };
        let centrals: Vec<IpAddr> = sdn.status.centrals.iter().map(|c| c.address).collect();
        let mine = sdn.status.centrals.iter().find(|c| c.node == self.node);
        let busy = self.busy(sdn.status.pending.as_ref());

        let ids = host.external_ids().await;
        let configured = matches!(
            &ids,
            Ok(Some(ids)) if ids.get(orbivisor_driver::ovn::TAG_KEY).map(String::as_str) == Some(host.tag())
        );
        // OVN TLS(계획 79 리뷰 1·2): chassis·중앙이면 OVN CA 옮기기 단계까지 맞춘다(Task와는 프로세스 안 잠금으로 차례).
        // 아니어도(SDN을 뗀 노드) 옛 판이 둔 노드 신원 키 사본은 지운다.
        let mut ovn_tls = None;
        // OVS를 잠깐 읽지 못한 chassis도 단계를 이어 알린다. 알리지 않으면 다른 노드가 이 노드를 세지 않고 옛 CA를 버린다.
        let was = ids.is_err()
            && nodes.iter().flatten().any(|n| {
                let sdn = n.status.sdn.as_ref().filter(|_| n.id == self.node);
                sdn.is_some_and(|s| s.ovn_tls.is_some())
            });
        if configured || was || mine.is_some() {
            match orbivisor_api::ensure_ovn_tls(&self.cluster, host, self.node) {
                Ok((changed, state)) => {
                    if changed {
                        tracing::info!(?state, "updated the OVN TLS");
                    }
                    // 확인하지 못해 뺀 노드가 있으면 알린다(그 노드는 OVN에 붙지 못한다).
                    if state.cert.is_some() || !state.trusts.is_empty() {
                        let nodes = nodes.as_deref().unwrap_or_default();
                        errors.extend(orbivisor_api::ovn_pin_problems(&self.cluster, host, nodes));
                    }
                    ovn_tls = Some(state);
                }
                Err(e) => errors.push(format!("cannot write the OVN TLS: {e}")),
            }
        } else if let Err(e) = orbivisor_api::remove_node_key_copy(host) {
            errors.push(format!("cannot remove the old OVN TLS copy: {e}"));
        }

        let central = match mine {
            Some(c) if !busy => {
                self.keep_central(&sdn, nodes.as_deref(), c.address, &centrals, &mut errors)
                    .await;
                Some(host.central_health().await)
            }
            Some(_) => Some(host.central_health().await),
            // 중앙 목록에 없지만 이 SDN의 DB가 있다: 끝나지 않은 중앙 더하기가 남긴 멤버일 수 있다. 알려서 중앙 빼기로
            // 떠나게 한다(리뷰 1 I-7 — 꺼진 채 지우면 다른 중앙이 내쫓는다, 리뷰 2 N-2). 단위는 맞추지 않는다. 세우는 중
            // (첫 세우기 노드의 DB는 아직 목록에 없다)과 이 노드에서 중앙 Task가 도는 동안(합류 중)은 알리지 않는다.
            None if sdn.status.phase == SdnPhase::Ready && !busy => {
                let known = KnownCids {
                    nb: sdn.status.nb_cid,
                    sb: sdn.status.sb_cid,
                };
                if host.has_cluster_db(known).await {
                    Some(host.central_health().await)
                } else {
                    if host.has_replaced_db(known).await
                        && let Err(e) = self.retire_replaced(known).await
                    {
                        errors.push(format!("cannot stop the replaced OVN central: {e}"));
                    }
                    None
                }
            }
            None => None,
        };

        // physnet 연결과 게이트웨이 표시(계획 66 §7): 이 클러스터의 chassis일 때만
        let wanted = with_bridges(
            me.spec.sdn.as_ref(),
            &migration_physnets(&self.cluster, self.node),
        );
        let wanted = wanted.as_ref();
        let (physnets, gateway) = if configured {
            match Box::pin(host.reconcile_physnets(wanted)).await {
                Ok(report) => {
                    errors.extend(report.errors);
                    (report.physnets, report.gateway)
                }
                Err(e) => {
                    let e = format!("cannot connect the physnets: {e}");
                    errors.push(e.clone());
                    (not_ready(wanted, &e), false)
                }
            }
        } else {
            (
                not_ready(wanted, "this node is not an SDN (OVN) chassis"),
                false,
            )
        };

        if configured {
            match me.status.underlay {
                // 다시 세운 중앙이 다 찰 때까지는 옛 흐름 그대로 둔다(계획 186).
                Some(encap_ip) if !centrals.is_empty() && !sdn.status.filling => {
                    let chassis = Chassis {
                        node: self.node,
                        centrals: &centrals,
                        encap_ip,
                    };
                    match host.reconcile_chassis(&chassis).await {
                        Ok(true) => tracing::info!("updated the OVN chassis settings"),
                        Ok(false) => {}
                        Err(e) => errors.push(format!("cannot update the OVN chassis: {e}")),
                    }
                }
                Some(_) => {}
                None => errors.push("this node has no underlay address".into()),
            }
            // 흐름 관측(계획 89-4): ACL 기록을 로그 파일에 info로(멱등 — 배포판 설정·ovn-controller 다시 시작에도). 기록
            // ACL이 없으면 쓰는 줄이 없다. 실패는 chassis 상태(`Down`)가 이미 알리므로 경고 줄만.
            if let Err(e) = host.ensure_acl_log().await {
                tracing::warn!(error = %e, "cannot set the OVN ACL log level");
            }
            match host.remove_stale_ports(&self.running_taps()).await {
                Ok(removed) if !removed.is_empty() => {
                    tracing::info!(ports = ?removed, "removed stale OVS ports")
                }
                Ok(_) => {}
                Err(e) => errors.push(format!("cannot clean up OVS ports: {e}")),
            }
        }

        // 주소 허용 목록(계획 67 §10.3)
        let role = LockdownRole {
            central: mine.is_some(),
            chassis: configured,
        };
        let lockdown = match &nodes {
            Some(nodes) => self.firewall(&sdn, nodes, role).await,
            None => None,
        };
        // 지운 노드의 SB chassis 청소(계획 67 §10.2): 이 중앙의 SB가 리더일 때만
        if mine.is_some()
            && let Some(nodes) = &nodes
            && services_ready(&self.cluster, &me.name)
            && host
                .cluster_status(Db::Sb)
                .await
                .is_ok_and(|s| s.is_leader())
        {
            let keep = nodes.iter().map(|n| n.id).collect();
            match host.clean_chassis(&keep).await {
                Ok(removed) if !removed.is_empty() => {
                    tracing::info!(chassis = ?removed, "removed the OVN chassis of removed nodes")
                }
                Ok(_) => {}
                Err(e) => errors.push(format!(
                    "cannot remove the OVN chassis of removed nodes: {e}"
                )),
            }
        }
        let (peers, raft_peers) = if mine.is_some() {
            let peers = host.central_peers().await.unwrap_or_else(|e| {
                tracing::debug!(error = %e, "cannot read the OVN clients");
                Vec::new()
            });
            // Raft 상대(리뷰 1 I5 — 잠금 미리 확인이 중앙 집합과 견준다)
            let raft = host.central_raft_peers().await.unwrap_or_else(|e| {
                tracing::debug!(error = %e, "cannot read the OVN Raft peers");
                Vec::new()
            });
            (peers, raft)
        } else {
            (Vec::new(), Vec::new())
        };

        let (chassis, encap_ip) = match host.chassis_probe(self.node, &centrals).await {
            ChassisProbe::NotConfigured => (ChassisState::Missing, None),
            ChassisProbe::Configured {
                connected,
                registered,
                encap_ip,
            } => {
                let state = match (connected, registered) {
                    (false, _) => ChassisState::Down,
                    (true, Some(false)) => ChassisState::Configuring,
                    (true, _) => ChassisState::Ready,
                };
                (state, encap_ip)
            }
        };
        if !errors.is_empty() {
            tracing::warn!(errors = ?errors, "SDN agent");
        }
        let tunnels = self.tunnels().await;
        self.report.set(Some(NodeSdn {
            tunnels_up: tunnels.up,
            tunnels_down: tunnels.down,
            physnets,
            gateway,
            lockdown,
            peers,
            raft_peers,
            chassis,
            ovn_version: Some(versions.ovn),
            ovs_version: Some(versions.ovs),
            encap_ip,
            central,
            ovn_tls,
            error: (!errors.is_empty()).then(|| errors.join("; ")),
        }));
    }

    /// 지난번에 알린 것(데몬을 다시 띄운 뒤에는 저장된 상태)
    fn last(&self) -> Option<NodeSdn> {
        self.report.get().or_else(|| {
            let me = self.cluster.get::<NodeSpec>(self.node).ok()??;
            me.status.sdn
        })
    }

    /// 지난번에 끊겼던 터널의 상대와 그 노드가 지금 온라인인지. 어느 노드의 것도 아닌 주소는 뺀다.
    fn known_down(&self) -> Vec<(IpAddr, bool)> {
        let down = self.last().map(|s| s.tunnels_down).unwrap_or_default();
        let Ok((_, nodes)) = self.cluster.list::<NodeSpec>() else {
            return down.into_iter().map(|ip| (ip, false)).collect();
        };
        let encap = |n: &Node| n.status.sdn.as_ref().and_then(|s| s.encap_ip);
        down.into_iter()
            .filter_map(|ip| {
                let node = nodes.iter().find(|n| encap(n) == Some(ip))?;
                Some((ip, node.status.online))
            })
            .collect()
    }

    /// 이 노드에서 중앙 Task가 돈다(그 Task가 단위·DB를 다룬다). 끝난 Task가 자리를 비우지 못했으면 도는 것이 아니다.
    fn busy(&self, pending: Option<&SdnPending>) -> bool {
        pending.is_some_and(|p| {
            let done = self
                .cluster
                .get::<TaskSpec>(p.task)
                .ok()
                .flatten()
                .is_some_and(|t| t.status.state.is_finished());
            p.node == self.node && other_task(Some(p)) && !done
        })
    }

    /// 터널 BFD를 읽는다. 읽지 못하면 지난번 끊김을 잇는다.
    async fn tunnels(&self) -> Tunnels {
        let read = self.host.tunnels(|| self.known_down()).await;
        read.unwrap_or_else(|e| {
            tracing::debug!(error = %e, "cannot read the tunnel states");
            Tunnels {
                up: Vec::new(),
                down: self.known_down().into_iter().map(|(ip, _)| ip).collect(),
            }
        })
    }

    /// 과반이 아는 지금의 `Sdn`(막 켜진 노드의 로컬 상태는 낡았을 수 있다)
    async fn confirmed_sdn(&self) -> Result<Sdn, String> {
        self.cluster
            .read_index(CONFIRM_WAIT)
            .await
            .map_err(|e| e.to_string())?;
        self.cluster
            .get_by_name::<SdnSpec>(SDN_NAME)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "SDN (OVN) was removed".into())
    }

    /// 꺼진 사이 다른 노드에 다시 세워진(계획 186) 옛 중앙을 멈추고 DB는 이름만 바꾼다. 과반에게 확인한 뒤에만 한다.
    async fn retire_replaced(&self, known: KnownCids) -> Result<(), String> {
        let s = self.confirmed_sdn().await?.status;
        let same = (s.nb_cid, s.sb_cid) == (known.nb, known.sb);
        let mine = s.centrals.iter().any(|c| c.node == self.node);
        if !same || mine || self.busy(s.pending.as_ref()) {
            return Ok(());
        }
        self.host.stop_central().await.map_err(|e| e.to_string())?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |d| d.as_secs());
        let kept = self.host.retire_dbs(now).map_err(|e| e.to_string())?;
        tracing::warn!(files = ?kept, "stopped the OVN central that was rebuilt on another node");
        Ok(())
    }

    /// 중앙 노드의 단위를 맞춘다: 잠금 차례면 SB를 잠금대로 바꾸고(§10.4), 아니면 파일(northd의 중앙 목록, 잠긴 중앙),
    /// 바뀐 단위 다시 시작, 멈춘 단위 켜기, 스키마 변환
    async fn keep_central(
        &self,
        sdn: &Sdn,
        nodes: Option<&[Node]>,
        address: IpAddr,
        centrals: &[IpAddr],
        errors: &mut Vec<String>,
    ) {
        let host = &*self.host;
        // 하나뿐인 중앙은 꺼진 사이 다른 노드에 다시 세워졌을 수 있다(계획 186). 옛 SB가 켜지면 이 노드의 ovn-controller가 옛 배치를
        // 보고 게이트웨이를 다시 맡으므로, 부팅 때 저절로 켜지 않고 여전히 중앙임을 과반에게 확인한 뒤 켠다.
        let sole = centrals.len() == 1 && nodes.is_none_or(|nodes| nodes.len() > 1);
        if sole && !host.central_active().await.unwrap_or(false) {
            match self.confirmed_sdn().await {
                Ok(s) if s.status.centrals.iter().any(|c| c.node == self.node) => {}
                Ok(_) => return,
                Err(e) => {
                    return errors.push(format!(
                        "the OVN central waits to confirm that it was not replaced: {e}"
                    ));
                }
            }
        }
        let mut locked = locked_addresses(sdn);
        let applied_me = locked.contains(&address);
        let turn = match nodes {
            Some(nodes) if sdn.spec.lockdown != applied_me => {
                match lockdown_turn(sdn, nodes, self.node) {
                    Ok(()) => true,
                    Err(why) => {
                        tracing::info!(reason = %why, "the OVN lockdown of this central waits");
                        false
                    }
                }
            }
            _ => false,
        };
        if turn {
            return self
                .switch_lockdown(sdn, address, centrals, locked, errors)
                .await;
        }
        // 잠금은 내 SB가 실제로 바뀐 뒤 적힌 `applied`를 따른다(차례가 아니면 바꾸지 않는다).
        locked.dedup();
        match host.write_units(address, centrals, &locked).await {
            Ok(changed) if !changed.is_empty() => {
                tracing::info!(units = ?changed, "updated the OVN central units");
                if let Err(e) = host.start_central(&changed).await {
                    errors.push(format!("cannot restart the OVN central units: {e}"));
                }
            }
            Ok(_) => {}
            Err(e) => errors.push(format!("cannot write the OVN central units: {e}")),
        }
        match host.ensure_central_running().await {
            Ok(started) if !started.is_empty() => {
                tracing::warn!(units = ?started, "started stopped OVN central units")
            }
            Ok(_) => {}
            Err(e) => errors.push(format!("cannot start the OVN central units: {e}")),
        }
        if let Err(e) = host.set_central_autostart(!sole).await {
            errors.push(format!(
                "cannot set the OVN central units to start at boot: {e}"
            ));
        }
        for db in Db::ALL {
            match host.convert_if_needed(db).await {
                Ok(true) => tracing::info!(db = db.name(), "converted the OVN database schema"),
                Ok(false) => {}
                // 서버가 막 켜지는 중일 수 있다. 다음 차례에 다시 본다.
                Err(e) => {
                    tracing::debug!(db = db.name(), error = %e, "cannot check the OVN schema")
                }
            }
        }
    }

    /// 이 중앙의 SB를 `SdnSpec.lockdown`대로 바꾼다(§10.4 (2)·(3)·(4)): 설정 파일·단위를 쓰고, 돌고 있는 SB가 아직 옛
    /// 모양이면(파일을 쓴 뒤 멈췄다 다시 와도) 다시 띄우고, 클러스터에 다시 붙을 때까지 기다린 뒤 `applied`에 적는다.
    async fn switch_lockdown(
        &self,
        sdn: &Sdn,
        address: IpAddr,
        centrals: &[IpAddr],
        mut locked: Vec<IpAddr>,
        errors: &mut Vec<String>,
    ) {
        let host = &*self.host;
        let want = sdn.spec.lockdown;
        locked.retain(|a| *a != address);
        if want {
            locked.push(address);
        }
        tracing::info!(
            lockdown = want,
            "switching the OVN lockdown of this central"
        );
        let mut restart = match host.write_units(address, centrals, &locked).await {
            Ok(changed) => changed,
            Err(e) => {
                return errors.push(format!("cannot write the OVN central units: {e}"));
            }
        };
        let sb = Db::Sb.unit();
        if host.sb_running_locked().await != Some(want) && !restart.contains(&sb) {
            restart.push(sb);
        }
        if let Err(e) = host.start_central(&restart).await {
            return errors.push(format!("cannot restart the OVN central units: {e}"));
        }
        if let Err(e) = host.wait_member(Db::Sb, sdn.status.sb_cid).await {
            return errors.push(format!(
                "the OVN southbound database did not rejoin its cluster after the lockdown change: {e}"
            ));
        }
        if host.sb_running_locked().await != Some(want) {
            return errors.push(
                "the OVN southbound database does not listen as the lockdown wants after a restart"
                    .into(),
            );
        }
        let me = self.node;
        let result = orbivisor_api::update_sdn_status(&self.cluster, |s| {
            let state = s.lockdown.get_or_insert_with(Default::default);
            let has = state.applied.contains(&me);
            if has == want {
                return false;
            }
            if want {
                state.applied.push(me);
            } else {
                state.applied.retain(|n| *n != me);
            }
            true
        })
        .await;
        match result {
            Ok(()) => tracing::info!(lockdown = want, "switched the OVN lockdown of this central"),
            Err(e) => errors.push(format!("cannot record the OVN lockdown: {e}")),
        }
    }

    /// 주소 허용 목록을 맞추고 알릴 상태를 돌려준다(잠금이 꺼져 있으면 None). 잠금을 원하고 모든 중앙이 잠겼으면 이
    /// 노드의 몫(중앙·chassis)대로 표를 넣고, 아니면 있던 표를 지운다(잠금을 켠 적이 없으면 nft를 부르지 않는다).
    async fn firewall(
        &self,
        sdn: &Sdn,
        nodes: &[Node],
        role: LockdownRole,
    ) -> Option<LockdownNodeState> {
        let host = &*self.host;
        let sets = allow_sets(nodes, sdn);
        let wanted = sdn.spec.lockdown && all_locked(sdn) && (role.central || role.chassis);
        if !wanted {
            let had = self.firewall.lock().unwrap().take().is_some();
            // chassis도 중앙도 아닌 노드는 표를 걸지 않으므로 알리지도 않는다(nft가 없을 수 있다).
            if !had && !role.central && !role.chassis {
                return None;
            }
            if had || sdn.status.lockdown.is_some() {
                match host.remove_lockdown().await {
                    Ok(true) => tracing::info!("removed the OVN address allow-list"),
                    Ok(false) => {}
                    Err(e) => {
                        tracing::warn!(error = %e, "cannot remove the OVN address allow-list");
                        return sdn.spec.lockdown.then_some(LockdownNodeState {
                            firewall: false,
                            allowed: sets.members.len(),
                            error: Some(e.to_string()),
                        });
                    }
                }
            }
            return sdn.spec.lockdown.then_some(LockdownNodeState {
                firewall: false,
                allowed: sets.members.len(),
                error: None,
            });
        }
        let text = ruleset(host.tag(), &sets, role);
        let same = self
            .firewall
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|f| f.text == text);
        // 같은 글을 넣었어도 표가 사라졌으면(누가 `nft flush ruleset`) 다시 넣는다.
        let present = same && host.lockdown_present().await.unwrap_or(false);
        if !present && role.central {
            let waiting = |error: Option<String>| LockdownNodeState {
                firewall: false,
                allowed: sets.members.len(),
                error,
            };
            // 중앙은 하나씩(리뷰 1 I5): 목록에서 앞선 중앙이 모두 표를 걸었다고 알린 뒤에 건다.
            if let Some(name) = earlier_central_without_firewall(sdn, nodes, self.node) {
                tracing::debug!(central = %name, "waiting for an earlier central to apply the OVN allow-list");
                return Some(waiting(None));
            }
            // Raft를 끊어 걷은 글은 새 잠금 Task가 올 때까지 다시 넣지 않는다(Task가 끝나 자리가 비어도 — 리뷰 2 I2,
            // 실패한 Task는 잠금을 다시 끈다). 걷기가 실패했으면 표가 걷힐 때까지 차례마다 다시 걷는다.
            let task = sdn.status.pending.as_ref().map(|p| p.task);
            let refused = self.refused.lock().unwrap().clone();
            if let Some((t, at, why)) = refused {
                if t == text && (at == task || task.is_none()) {
                    let why = match host.lockdown_present().await {
                        Ok(true) => match host.remove_lockdown().await {
                            Ok(_) => why,
                            Err(e) => format!("{why}; the removal failed again: {e}"),
                        },
                        _ => why,
                    };
                    return Some(waiting(Some(why)));
                }
                *self.refused.lock().unwrap() = None;
            }
        }
        // Raft 확인은 잠금 켜기 Task가 도는 동안 이 중앙이 처음 걸 때만 한다(리뷰 2 I1): opld를 다시 띄운 뒤나 받아들인 표를
        // 다시 걸 때는 보지 않고, 그래서 걷지도 않는다(꺼진 중앙 하나 때문에 맞게 걸린 표를 걷지 않게).
        let first = role.central
            && matches!(
                sdn.status.pending.as_ref().map(|p| &p.op),
                Some(TaskOp::SdnLockdown { enabled: true })
            )
            && !nodes
                .iter()
                .find(|n| n.id == self.node)
                .and_then(|n| n.status.sdn.as_ref()?.lockdown.as_ref())
                .is_some_and(|l| l.firewall);
        let error = if present {
            None
        } else {
            let before = if first {
                Some(host.raft_before().await)
            } else {
                None
            };
            let applied_at = tokio::time::Instant::now();
            match host.apply_lockdown(&text).await {
                Ok(()) => {
                    tracing::info!(
                        members = sets.members.len(),
                        centrals = sets.centrals.len(),
                        "applied the OVN address allow-list"
                    );
                    // 처음 거는 중앙은 건 뒤 자기 NB·SB Raft가 걸기 전과 같이 이어졌는지 본다. 끊겼으면 표를 걷는다
                    // (정족수를 잃은 채 성공으로 알리지 않게 — 리뷰 1 I5).
                    let cut = match &before {
                        Some(before) => {
                            let centrals: Vec<IpAddr> =
                                sdn.status.centrals.iter().map(|c| c.address).collect();
                            host.raft_still_intact(before, &centrals, applied_at)
                                .await
                                .err()
                        }
                        None => None,
                    };
                    match cut {
                        None => {
                            *self.firewall.lock().unwrap() = Some(Firewall { text, role });
                            None
                        }
                        Some(why) => {
                            let removed = host.remove_lockdown().await;
                            *self.firewall.lock().unwrap() = None;
                            let msg = format!(
                                "{LOCKDOWN_RAFT_CUT} ({why}); removed it again{} — check `sdn lockdown on --dry-run` for Raft peers outside the central set",
                                match &removed {
                                    Err(e) => format!(" but the removal failed: {e}"),
                                    Ok(_) => String::new(),
                                }
                            );
                            tracing::warn!(error = %msg, "OVN lockdown");
                            let task = sdn.status.pending.as_ref().map(|p| p.task);
                            *self.refused.lock().unwrap() = Some((text, task, msg.clone()));
                            Some(msg)
                        }
                    }
                }
                Err(e) => {
                    *self.firewall.lock().unwrap() = None;
                    Some(e.to_string())
                }
            }
        };
        Some(LockdownNodeState {
            firewall: error.is_none(),
            allowed: sets.members.len(),
            error,
        })
    }

    /// 빠른 길(§10.3 "1초 안"): 노드가 빠지거나 들어 허용 집합이 바뀌었으면 1초 모으기와 다른 맞추기를 기다리지 않고
    /// 지금 넣은 표의 집합만 새로 넣는다. 표를 넣은 적이 없으면 아무것도 하지 않는다(다음 차례가 한다).
    async fn quick_firewall(&self) {
        let Some(last) = self.firewall.lock().unwrap().clone() else {
            return;
        };
        let (Ok(Some(sdn)), Ok((_, nodes))) = (
            self.cluster.get_by_name::<SdnSpec>(SDN_NAME),
            self.cluster.list::<NodeSpec>(),
        ) else {
            return;
        };
        if !(sdn.spec.lockdown && all_locked(&sdn)) {
            return;
        }
        let text = ruleset(self.host.tag(), &allow_sets(&nodes, &sdn), last.role);
        if text == last.text {
            return;
        }
        match self.host.apply_lockdown(&text).await {
            Ok(()) => {
                tracing::info!("updated the OVN address allow-list");
                *self.firewall.lock().unwrap() = Some(Firewall {
                    text,
                    role: last.role,
                });
            }
            Err(e) => tracing::warn!(error = %e, "cannot update the OVN address allow-list"),
        }
    }

    /// 이 노드에 배정된 VM의 tap 이름(청소에서 지우지 않는다)
    fn running_taps(&self) -> BTreeSet<String> {
        let Ok((_, vms)) = self.cluster.list::<VmSpec>() else {
            return BTreeSet::new();
        };
        vms.iter()
            .filter(|vm| vm.status.node == Some(self.node))
            .flat_map(|vm| (0..vm.spec.nics.len()).map(|i| tap_name(vm.id, i)))
            .collect()
    }
}

/// 원하는 physnet마다(이름 순) 준비되지 않음과 그 까닭
fn not_ready(wanted: Option<&NodeSdnConfig>, error: &str) -> Vec<PhysnetState> {
    wanted
        .into_iter()
        .flat_map(|c| &c.physnets)
        .map(|(name, bridge)| PhysnetState {
            name: name.clone(),
            bridge: bridge.clone(),
            ready: false,
            error: Some(error.to_string()),
        })
        .collect()
}

async fn run(agent: Agent, refresh: Duration, mut shutdown: oneshot::Receiver<()>) {
    let mut interval = tokio::time::interval(refresh);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut tunnels = tokio::time::interval(TUNNELS_EVERY);
    tunnels.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut watch: Option<Watch> = None;
    let mut last: Option<Inputs> = None;
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
            _ = tunnels.tick(), if chassis(&agent.report) => {
                agent.report.set_tunnels(agent.tunnels().await);
                continue;
            }
            () = changed(&mut watch) => {
                // 지운 노드를 곧바로 끊는다(§10.3).
                agent.quick_firewall().await;
                tokio::select! {
                    _ = &mut shutdown => return,
                    () = tokio::time::sleep(DEBOUNCE) => {}
                }
                watch = None;
                // 검사 결과처럼 상관없는 노드 상태 변경은 건너뛴다(주기 차례가 따로 있다).
                if agent.inputs() == last {
                    resubscribe(&agent, &mut watch);
                    continue;
                }
            }
        }
        resubscribe(&agent, &mut watch);
        last = agent.inputs();
        // 하던 맞추기는 끊지 않는다. 종료는 차례 사이에서만 본다.
        agent.tick().await;
    }
}

/// 지난 차례에 이 노드가 chassis였는지
fn chassis(report: &SdnReport) -> bool {
    report
        .get()
        .is_some_and(|s| s.chassis != ChassisState::Missing)
}

/// 이번에 읽을 상태 뒤의 변경을 놓치지 않게 먼저 구독한다.
fn resubscribe(agent: &Agent, watch: &mut Option<Watch>) {
    if watch.is_none() {
        *watch = agent
            .cluster
            .list::<SdnSpec>()
            .ok()
            .and_then(|(revision, _)| agent.cluster.watch(revision).ok());
    }
}

/// `Sdn`이나 `Node`가 바뀔 때까지 기다린다. 구독이 끊기면 버리고 돌아간다. 구독이 없으면 기다리기만 한다.
async fn changed(watch: &mut Option<Watch>) {
    let Some(w) = watch else {
        return std::future::pending().await;
    };
    loop {
        match w.next().await {
            Ok(
                WatchEvent::Put {
                    kind: Kind::Sdn | Kind::Node | Kind::NetworkMigration,
                    ..
                }
                | WatchEvent::Deleted {
                    kind: Kind::Sdn | Kind::Node | Kind::NetworkMigration,
                    ..
                },
            ) => return,
            Ok(WatchEvent::Reset { .. }) | Err(_) => {
                *watch = None;
                return;
            }
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use orbivisor_driver::DriverError;
    use orbivisor_driver::ovn::{Cmd, CmdOutput, CommandRunner, FakeRunner, OvnOptions, OvnPaths};
    use orbivisor_types::resource::Resource;
    use orbivisor_types::sdn::{SdnPhase, SdnStatus};

    use super::*;
    use crate::bootstrap::tests::single_node;

    const TAG: &str = "abcdef012345";
    const OVN_VERSION: &str =
        include_str!("../../orbivisor-driver/src/ovn/fixtures/ovn-controller-version.txt");
    const OVS_VERSION: &str =
        include_str!("../../orbivisor-driver/src/ovn/fixtures/ovs-vsctl-version.txt");
    const NB_LEADER: &str =
        include_str!("../../orbivisor-driver/src/ovn/fixtures/cluster-status-nb-leader.txt");

    /// `missing`이 참이면 OVN 프로그램이 없는 노드다.
    struct Runner {
        fake: FakeRunner,
        missing: bool,
    }

    #[async_trait]
    impl CommandRunner for Runner {
        async fn run(&self, cmd: &Cmd) -> Result<CmdOutput, DriverError> {
            if self.missing {
                return Err(DriverError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "missing",
                )));
            }
            self.fake.run(cmd).await
        }
    }

    struct Setup {
        _dir: tempfile::TempDir,
        root: std::path::PathBuf,
        cluster: Arc<Cluster>,
        runner: Arc<Runner>,
        agent: Agent,
    }

    /// 이 노드(Node 리소스, 기능 `sdn`)가 하나인 클러스터
    async fn node_cluster() -> (tempfile::TempDir, Arc<Cluster>) {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, NodeId(node)) = single_node(&dir.path().join("cluster")).await;
        let mut me: orbivisor_types::node::Node = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                address: "10.0.0.1:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                host_resources: None,
                gpu: None,
            },
        );
        me.id = node;
        me.status.features = vec![SDN.into()];
        cluster.create(&me).await.unwrap();
        let ca = orbivisor_peer::pki::ClusterCa::generate("test").unwrap();
        let info = Resource::new(
            "test",
            orbivisor_types::cluster::ClusterSpec {
                ca_cert_pem: ca.cert_pem,
                ca_key_pem: ca.key_pem,
                ..Default::default()
            },
        );
        cluster.create(&info).await.unwrap();
        (dir, Arc::new(cluster))
    }

    /// 클러스터 CA가 서명한 이 노드의 TLS(`{pki}`)
    fn node_tls(cluster: &Cluster) -> orbivisor_peer::pki::NodeTls {
        let info = cluster
            .list::<orbivisor_types::cluster::ClusterSpec>()
            .unwrap()
            .1
            .remove(0);
        let ca = orbivisor_peer::pki::ClusterCa {
            cert_pem: info.spec.ca_cert_pem,
            key_pem: info.spec.ca_key_pem,
        };
        let (key_pem, csr) = orbivisor_peer::pki::node_key_and_csr().unwrap();
        orbivisor_peer::pki::NodeTls {
            cert_pem: ca
                .sign_node(&csr, cluster.id().0, &["10.0.0.1".into()])
                .unwrap(),
            ca_pem: ca.cert_pem,
            key_pem,
        }
    }

    async fn setup(missing: bool) -> Setup {
        let (dir, cluster) = node_cluster().await;
        let root = dir.path().join("ovn");
        let paths = OvnPaths {
            etc: root.join("etc"),
            var_lib: root.join("var"),
            run: root.join("run"),
            log: root.join("log"),
            systemd: root.join("systemd"),
            pki: root.join("pki"),
            schemas: root.join("share"),
            distro_nb_db: root.join("distro/ovnnb_db.db"),
            ovs_system_id: root.join("system-id.conf"),
            ovs_sysconfig: root.join("sysconfig-openvswitch"),
        };
        std::fs::create_dir_all(&root).unwrap();
        node_tls(&cluster).save(&paths.pki).unwrap();
        let runner = Arc::new(Runner {
            fake: FakeRunner::new(),
            missing,
        });
        let options = OvnOptions {
            any_os: true,
            wait_step: Duration::from_millis(20),
            ..OvnOptions::default()
        };
        let host = Arc::new(OvnHost::new(runner.clone(), paths, options, TAG.into()));
        let NodeId(node) = cluster.id();
        let agent = Agent {
            cluster: cluster.clone(),
            host,
            node,
            report: SdnReport::default(),
            firewall: Mutex::new(None),
            refused: Mutex::new(None),
        };
        Setup {
            _dir: dir,
            root,
            cluster,
            runner,
            agent,
        }
    }

    async fn create_sdn(cluster: &Cluster, status: SdnStatus) {
        let mut sdn: orbivisor_types::sdn::Sdn = Resource::new(SDN_NAME, SdnSpec::default());
        sdn.status = status;
        cluster.create(&sdn).await.unwrap();
    }

    async fn set_underlay(cluster: &Cluster, node: Uuid, ip: &str) {
        let me = cluster.get::<NodeSpec>(node).unwrap().unwrap();
        let mut status = me.status;
        status.underlay = Some(ip.parse().unwrap());
        cluster
            .update_status::<NodeSpec>(node, &status)
            .await
            .unwrap();
    }

    fn ids(pairs: &[(&str, &str)]) -> CmdOutput {
        let map: Vec<serde_json::Value> = pairs
            .iter()
            .map(|(k, v)| serde_json::json!([k, v]))
            .collect();
        CmdOutput::ok(
            serde_json::json!({ "data": [[["map", map]]], "headings": ["external_ids"] })
                .to_string(),
        )
    }

    /// `Sdn` 리소스가 없으면 명령을 하나도 부르지 않는다(배포만 한 노드). OVN이 없는 노드는 `missing`이다.
    #[tokio::test]
    async fn does_nothing_before_sdn_init() {
        let s = setup(false).await;
        s.agent.tick().await;
        assert!(s.runner.fake.calls().is_empty());
        assert_eq!(s.agent.report.get(), None);

        let s = setup(true).await;
        create_sdn(&s.cluster, SdnStatus::default()).await;
        s.agent.tick().await;
        assert_eq!(s.agent.report.get(), Some(NodeSdn::default()));
    }

    /// 중앙이자 chassis: TLS 사본, 단위 파일, 멈춘 단위 켜기, chassis 맞추기, 청소, 상태 읽기
    #[tokio::test]
    async fn keeps_a_central_chassis() {
        let s = setup(false).await;
        let node = s.agent.node;
        set_underlay(&s.cluster, node, "10.1.0.5").await;
        create_sdn(
            &s.cluster,
            SdnStatus {
                phase: SdnPhase::Ready,
                centrals: vec![
                    SdnCentral {
                        node,
                        address: "10.0.0.1".parse().unwrap(),
                    },
                    SdnCentral {
                        node: Uuid::nil(),
                        address: "10.0.0.2".parse().unwrap(),
                    },
                ],
                ..SdnStatus::default()
            },
        )
        .await;
        let f = &s.runner.fake;
        f.reply("ovn-controller --version", CmdOutput::ok(OVN_VERSION));
        f.reply("ovs-vsctl --version", CmdOutput::ok(OVS_VERSION));
        f.reply(
            "ovs-vsctl --format=json --columns=external_ids",
            ids(&[
                (orbivisor_driver::ovn::TAG_KEY, TAG),
                ("ovn-remote", "ssl:10.0.0.1:6642"),
                ("ovn-encap-ip", "10.1.0.5"),
            ]),
        );
        f.reply(
            "systemctl is-active orbivisor-ovn-sb.service",
            CmdOutput::fail(3, ""),
        );
        f.reply("ovs-appctl", CmdOutput::ok(NB_LEADER));
        f.reply("ovsdb-client needs-conversion", CmdOutput::ok("no\n"));
        f.reply(
            "ovn-appctl --timeout 5 -t ovn-controller",
            CmdOutput::ok("connected\n"),
        );
        f.reply(
            "ovs-vsctl --format=json --columns=name,ofport",
            CmdOutput::ok(
                r#"{"data":[["opstale",-1,["map",[["orbivisor-cluster","abcdef012345"]]]]],"headings":["name","ofport","external_ids"]}"#,
            ),
        );
        f.reply(
            "ovn-sbctl",
            CmdOutput::ok(format!(r#"{{"data":[["{node}"]],"headings":["name"]}}"#)),
        );
        f.reply(
            "ovs-vsctl --format=json --columns=name,external_ids find Bridge",
            CmdOutput::ok(r#"{"data":[],"headings":["name","external_ids"]}"#),
        );
        f.reply(
            "ovsdb-client --timeout=10 transact",
            CmdOutput::ok(r#"[{"rows":[]},{"rows":[]}]"#),
        );
        // 계획 79 앞의 판이 둔 노드 TLS 사본(노드 신원 키) — 에이전트가 OVN 전용 TLS로 바꾼다.
        let pki = orbivisor_peer::pki::NodeTls::load(&s.root.join("pki"))
            .unwrap()
            .unwrap();
        pki.save(&s.root.join("etc")).unwrap();
        s.agent.tick().await;

        let report = s.agent.report.get().unwrap();
        assert_eq!(report.chassis, ChassisState::Ready);
        // physnet이 없으면 매핑·옵션을 건드리지 않는다.
        assert!(report.physnets.is_empty() && !report.gateway);
        assert!(f.calls().iter().all(|c| !c.contains("ovn-bridge-mappings")
            && !c.contains("ovn-cms-options")
            && !c.starts_with("ip ")));
        assert_eq!(report.ovn_version.as_deref(), Some("24.03.8"));
        assert_eq!(report.ovs_version.as_deref(), Some("3.3.9"));
        assert_eq!(report.encap_ip, Some("10.1.0.5".parse().unwrap()));
        let central = report.central.unwrap();
        assert_eq!(central.nb, orbivisor_types::sdn::RaftRole::Leader);
        assert_eq!(report.error, None);

        let calls = f.calls();
        assert!(
            calls.contains(&"systemctl start orbivisor-ovn-sb.service".to_string()),
            "{calls:?}"
        );
        assert!(
            calls
                .iter()
                .any(|c| c.starts_with("ovs-vsctl set Open_vSwitch")
                    && c.contains(
                        "external_ids:ovn-remote=\"ssl:10.0.0.1:6642,ssl:10.0.0.2:6642\""
                    )),
            "{calls:?}"
        );
        assert!(calls.contains(&"ovs-vsctl --if-exists del-port br-int opstale".to_string()));
        let northd =
            std::fs::read_to_string(s.root.join("systemd/orbivisor-ovn-northd.service")).unwrap();
        assert!(northd.contains("--ovnnb-db=ssl:10.0.0.1:6641,ssl:10.0.0.2:6641 "));
        // `{etc}`에는 노드 신원 키가 아니라 OVN 전용 TLS(peer가 받지 않는다)
        let ovn = orbivisor_peer::pki::NodeTls::load(&s.root.join("etc"))
            .unwrap()
            .unwrap();
        assert_ne!(ovn.key_pem, pki.key_pem);
        // OVN CA가 아직 없으면 클러스터 CA가 낸 OVN 인증서, 클러스터 CA만 믿음
        assert!(orbivisor_peer::pki::ovn_cert_fits(
            &ovn.cert_pem,
            &ovn.key_pem,
            &pki.ca_pem,
            &pki.cert_pem,
            node
        ));
        assert_eq!(ovn.ca_pem.trim(), pki.ca_pem.trim());
        assert_eq!(
            report.ovn_tls,
            Some(OvnTlsState {
                trusts_ovn_ca: false,
                trusts_cluster_ca: true,
                cert_from_ovn_ca: false,
                ..Default::default()
            })
        );

        // 이 노드에서 중앙 Task가 돌면 단위를 건드리지 않는다.
        let sdn = s.cluster.get_by_name::<SdnSpec>(SDN_NAME).unwrap().unwrap();
        let mut status = sdn.status;
        status.pending = Some(SdnPending {
            op: orbivisor_types::task::TaskOp::SdnCentralRemove,
            node,
            task: Uuid::now_v7(),
        });
        s.cluster
            .update_status::<SdnSpec>(sdn.id, &status)
            .await
            .unwrap();
        let before = f.calls().len();
        s.agent.tick().await;
        let after: Vec<String> = f.calls()[before..].to_vec();
        assert!(
            !after.iter().any(|c| c.starts_with("systemctl")),
            "{after:?}"
        );
        // 쓸 만한 OVN TLS는 다시 받지 않는다.
        let again = orbivisor_peer::pki::NodeTls::load(&s.root.join("etc"))
            .unwrap()
            .unwrap();
        assert_eq!(again.key_pem, ovn.key_pem);
    }

    /// 이 클러스터의 chassis가 아닌 노드: 맞추지 않고 `missing`
    #[tokio::test]
    async fn a_node_that_is_not_a_chassis() {
        let s = setup(false).await;
        create_sdn(
            &s.cluster,
            SdnStatus {
                phase: SdnPhase::Ready,
                centrals: vec![SdnCentral {
                    node: Uuid::nil(),
                    address: "10.0.0.2".parse().unwrap(),
                }],
                ..SdnStatus::default()
            },
        )
        .await;
        let f = &s.runner.fake;
        f.reply("ovn-controller --version", CmdOutput::ok(OVN_VERSION));
        f.reply("ovs-vsctl --version", CmdOutput::ok(OVS_VERSION));
        f.reply(
            "ovs-vsctl --format=json --columns=external_ids",
            ids(&[("system-id", "x")]),
        );
        s.agent.tick().await;
        let report = s.agent.report.get().unwrap();
        assert_eq!(report.chassis, ChassisState::Missing);
        assert_eq!(report.central, None);
        assert!(f.calls().iter().all(|c| !c.starts_with("ovs-vsctl set")
            && !c.starts_with("systemctl")
            && !c.starts_with("ovs-vsctl --if-exists")));
        assert!(!s.root.join("etc/node.key").exists());
    }

    /// 중앙 목록에 없지만 이 SDN의 DB를 가진 노드(끝나지 않은 중앙 더하기)는 중앙 상태를 알린다(리뷰 1 I-7 — API가
    /// 노드 지우기를 막고 중앙 빼기를 받는다). 단위는 맞추지 않는다.
    #[tokio::test]
    async fn a_half_joined_member_reports_its_databases() {
        let s = setup(false).await;
        let cid = Uuid::now_v7();
        create_sdn(
            &s.cluster,
            SdnStatus {
                phase: SdnPhase::Ready,
                centrals: vec![SdnCentral {
                    node: Uuid::nil(),
                    address: "10.0.0.2".parse().unwrap(),
                }],
                nb_cid: Some(cid),
                ..SdnStatus::default()
            },
        )
        .await;
        let f = &s.runner.fake;
        f.reply("ovn-controller --version", CmdOutput::ok(OVN_VERSION));
        f.reply("ovs-vsctl --version", CmdOutput::ok(OVS_VERSION));
        f.reply(
            "ovs-vsctl --format=json --columns=external_ids",
            ids(&[("system-id", "x")]),
        );
        s.agent.tick().await;
        assert_eq!(s.agent.report.get().unwrap().central, None);

        std::fs::create_dir_all(s.root.join("var")).unwrap();
        std::fs::write(s.root.join("var/nb.db"), "nb").unwrap();
        f.reply("ovsdb-tool db-cid", CmdOutput::ok(format!("{cid}\n")));
        f.reply("ovs-appctl", CmdOutput::ok(NB_LEADER));
        s.agent.tick().await;
        assert!(s.agent.report.get().unwrap().central.is_some());
        assert!(f.calls().iter().all(|c| !c.starts_with("systemctl")));
        // 세우는 중이거나 이 노드에서 중앙 Task가 돌면(합류 중) 알리지 않는다(리뷰 2 N-2).
        let sdn = s.cluster.get_by_name::<SdnSpec>(SDN_NAME).unwrap().unwrap();
        for status in [
            SdnStatus {
                phase: SdnPhase::Bootstrapping,
                ..sdn.status.clone()
            },
            SdnStatus {
                pending: Some(SdnPending {
                    op: orbivisor_types::task::TaskOp::SdnCentralAdd,
                    node: s.agent.node,
                    task: Uuid::now_v7(),
                }),
                ..sdn.status.clone()
            },
        ] {
            s.cluster
                .update_status::<SdnSpec>(sdn.id, &status)
                .await
                .unwrap();
            s.agent.tick().await;
            assert_eq!(s.agent.report.get().unwrap().central, None);
        }
        s.cluster
            .update_status::<SdnSpec>(sdn.id, &sdn.status)
            .await
            .unwrap();
        // 다른 클러스터의 DB면 아니다.
        f.reply(
            "ovsdb-tool db-cid",
            CmdOutput::ok(format!("{}\n", Uuid::now_v7())),
        );
        s.agent.tick().await;
        assert_eq!(s.agent.report.get().unwrap().central, None);
    }

    async fn set_node_sdn(cluster: &Cluster, node: Uuid, sdn: Option<NodeSdnConfig>) {
        let me = cluster.get::<NodeSpec>(node).unwrap().unwrap();
        let mut spec = me.spec;
        spec.sdn = sdn;
        cluster
            .update_spec(node, None, me.labels, &spec)
            .await
            .unwrap();
    }

    /// 계획 67 §9.5: 다리 노드는 옮기기의 physnet을 원본 Linux 브리지에 같은 physnet 길로 잇고 알린다(관리자 설정에 더함).
    /// 다른 노드의 다리는 놓지 않는다.
    #[tokio::test]
    async fn lays_the_migration_bridge_on_its_node() {
        let s = setup(false).await;
        let node = s.agent.node;
        set_underlay(&s.cluster, node, "10.1.0.5").await;
        create_sdn(
            &s.cluster,
            SdnStatus {
                phase: SdnPhase::Ready,
                centrals: vec![SdnCentral {
                    node: Uuid::nil(),
                    address: "10.0.0.2".parse().unwrap(),
                }],
                ..SdnStatus::default()
            },
        )
        .await;
        let lan = Resource::new(
            "lan",
            serde_json::from_value::<NetworkSpec>(serde_json::json!({ "bridge": "oplmig0" }))
                .unwrap(),
        );
        s.cluster.create(&lan).await.unwrap();
        let mut m: orbivisor_types::network_migration::NetworkMigration = Resource::new(
            "m",
            serde_json::from_value(serde_json::json!({ "source": "lan", "target": "t-lan" }))
                .unwrap(),
        );
        let physnet = orbivisor_types::sdn::migration_physnet(TAG, m.id);
        // 다른 노드의 다리는 이 노드가 놓지 않는다.
        m.status.bridge = Some(orbivisor_types::network_migration::MigrationBridge {
            node: Uuid::now_v7(),
            physnet: physnet.clone(),
        });
        s.cluster.create(&m).await.unwrap();
        assert!(s.agent.inputs().unwrap().bridges.is_empty());
        let mut status = m.status.clone();
        status.bridge.as_mut().unwrap().node = node;
        s.cluster
            .update_status::<NetworkMigrationSpec>(m.id, &status)
            .await
            .unwrap();
        assert_eq!(
            s.agent.inputs().unwrap().bridges,
            [(physnet.clone(), "oplmig0".to_string())].into()
        );
        // 관리자 설정에 다리를 더한다(게이트웨이는 그대로, 다리가 없으면 설정 그대로).
        let admin = NodeSdnConfig {
            physnets: [("ext".to_string(), "vmbr1".to_string())].into(),
            gateway: Some(10),
        };
        let both = with_bridges(Some(&admin), &s.agent.inputs().unwrap().bridges).unwrap();
        assert_eq!(both.physnets.len(), 2);
        assert_eq!(both.gateway, Some(10));
        assert_eq!(with_bridges(Some(&admin), &BTreeMap::new()), Some(admin));
        assert_eq!(with_bridges(None, &BTreeMap::new()), None);

        let f = &s.runner.fake;
        f.reply("ovn-controller --version", CmdOutput::ok(OVN_VERSION));
        f.reply("ovs-vsctl --version", CmdOutput::ok(OVS_VERSION));
        f.reply(
            "ovs-vsctl --format=json --columns=external_ids",
            ids(&[(orbivisor_driver::ovn::TAG_KEY, TAG)]),
        );
        let empty = |headings: serde_json::Value| {
            CmdOutput::ok(serde_json::json!({ "data": [], "headings": headings }).to_string())
        };
        f.reply(
            "ovs-vsctl --format=json --columns=name,external_ids find Bridge",
            empty(serde_json::json!(["name", "external_ids"])),
        );
        f.reply(
            "ovs-vsctl --format=json --columns=name,ofport,external_ids",
            empty(serde_json::json!(["name", "ofport", "external_ids"])),
        );
        f.reply(
            "ip -j link show",
            CmdOutput::ok(r#"[{"ifname":"oplmig0","mtu":1500,"flags":["UP"]}]"#),
        );
        f.reply(
            "ip -j -d link show type bridge",
            CmdOutput::ok(
                r#"[{"ifname":"oplmig0","mtu":1500,"linkinfo":{"info_kind":"bridge","info_data":{"vlan_filtering":0}}}]"#,
            ),
        );
        s.agent.tick().await;
        let report = s.agent.report.get().unwrap();
        assert_eq!(report.physnets.len(), 1, "{report:?}");
        assert_eq!(report.physnets[0].name, physnet);
        assert!(report.physnets[0].ready, "{report:?}");
        let (_, veth, bridge) = orbivisor_types::sdn::physnet_ifnames(TAG, &physnet);
        let calls = f.calls();
        assert!(
            calls
                .iter()
                .any(|c| c.starts_with("ip link add") && c.contains(&veth)),
            "{calls:?}"
        );
        assert!(
            calls.iter().any(|c| c.contains(&format!(
                "external_ids:ovn-bridge-mappings=\"{physnet}:{bridge}\""
            ))),
            "{calls:?}"
        );
    }

    /// 계획 66 §7: 이 클러스터의 chassis면 `NodeSpec.sdn`의 physnet을 잇고 게이트웨이를 표시해 알린다. chassis가 아니면
    /// 아무것도 만들지 않고 준비되지 않음으로 알린다. `NodeSpec.sdn`이 바뀌면 맞추기 입력이 바뀐다.
    #[tokio::test]
    async fn connects_physnets_on_a_chassis() {
        let s = setup(false).await;
        let node = s.agent.node;
        set_underlay(&s.cluster, node, "10.1.0.5").await;
        create_sdn(
            &s.cluster,
            SdnStatus {
                phase: SdnPhase::Ready,
                centrals: vec![SdnCentral {
                    node: Uuid::nil(),
                    address: "10.0.0.2".parse().unwrap(),
                }],
                ..SdnStatus::default()
            },
        )
        .await;
        let before = s.agent.inputs();
        let config = NodeSdnConfig {
            physnets: [("ext".to_string(), "vmbr1".to_string())].into(),
            gateway: Some(100),
        };
        set_node_sdn(&s.cluster, node, Some(config)).await;
        assert_ne!(s.agent.inputs(), before);

        let f = &s.runner.fake;
        f.reply("ovn-controller --version", CmdOutput::ok(OVN_VERSION));
        f.reply("ovs-vsctl --version", CmdOutput::ok(OVS_VERSION));
        // chassis가 아님
        f.reply(
            "ovs-vsctl --format=json --columns=external_ids",
            ids(&[("system-id", "x")]),
        );
        s.agent.tick().await;
        let report = s.agent.report.get().unwrap();
        assert_eq!(
            report.physnets,
            [PhysnetState {
                name: "ext".into(),
                bridge: "vmbr1".into(),
                ready: false,
                error: Some("this node is not an SDN (OVN) chassis".into()),
            }]
        );
        assert!(!report.gateway);
        assert!(f.calls().iter().all(|c| !c.starts_with("ip link")));

        f.reply(
            "ovs-vsctl --format=json --columns=external_ids",
            ids(&[(orbivisor_driver::ovn::TAG_KEY, TAG)]),
        );
        let empty = |headings: serde_json::Value| {
            CmdOutput::ok(serde_json::json!({ "data": [], "headings": headings }).to_string())
        };
        f.reply(
            "ovs-vsctl --format=json --columns=name,external_ids find Bridge",
            empty(serde_json::json!(["name", "external_ids"])),
        );
        f.reply(
            "ovs-vsctl --format=json --columns=name,ofport,external_ids",
            empty(serde_json::json!(["name", "ofport", "external_ids"])),
        );
        f.reply(
            "ip -j link show",
            CmdOutput::ok(r#"[{"ifname":"vmbr1","mtu":1500,"flags":["UP"]}]"#),
        );
        f.reply(
            "ip -j -d link show type bridge",
            CmdOutput::ok(
                r#"[{"ifname":"vmbr1","mtu":1500,"linkinfo":{"info_kind":"bridge","info_data":{"vlan_filtering":0}}}]"#,
            ),
        );
        s.agent.tick().await;
        let report = s.agent.report.get().unwrap();
        assert_eq!(report.physnets.len(), 1);
        assert!(report.physnets[0].ready, "{report:?}");
        assert!(report.gateway);
        let calls = f.calls();
        let (_, veth, bridge) = orbivisor_types::sdn::physnet_ifnames(TAG, "ext");
        assert!(
            calls
                .iter()
                .any(|c| c.starts_with("ip link add") && c.contains(&veth)),
            "{calls:?}"
        );
        assert!(
            calls.iter().any(|c| c.contains(&format!(
                "external_ids:ovn-bridge-mappings=\"ext:{bridge}\""
            ))),
            "{calls:?}"
        );
        assert!(
            calls
                .iter()
                .any(|c| c.contains("external_ids:ovn-cms-options=\"enable-chassis-as-gw\"")),
            "{calls:?}"
        );
    }

    /// 다른 노드 하나(중앙이면 NB·SB 역할을 알린다)
    async fn add_node(
        cluster: &Cluster,
        name: &str,
        address: &str,
        online: bool,
        central: Option<RaftRole>,
    ) -> Uuid {
        let mut n: orbivisor_types::node::Node = Resource::new(
            name,
            NodeSpec {
                folder: None,
                sdn: None,
                address: format!("{address}:8006"),
                maintenance: false,
                witness: false,
                roles: None,
                host_resources: None,
                gpu: None,
            },
        );
        n.status.online = online;
        n.status.features = vec![SDN.into(), SDN_SERVICES.into()];
        n.status.sdn = central.map(|role| NodeSdn {
            central: Some(CentralHealth {
                nb: role,
                sb: role,
                northd_active: false,
            }),
            ..NodeSdn::default()
        });
        cluster.create(&n).await.unwrap();
        n.id
    }

    async fn set_features(cluster: &Cluster, node: Uuid, features: &[&str]) {
        let me = cluster.get::<NodeSpec>(node).unwrap().unwrap();
        let mut status = me.status;
        status.features = features.iter().map(|f| f.to_string()).collect();
        status.online = true;
        cluster
            .update_status::<NodeSpec>(node, &status)
            .await
            .unwrap();
    }

    fn central(node: Uuid, ip: &str) -> SdnCentral {
        SdnCentral {
            node,
            address: ip.parse().unwrap(),
        }
    }

    /// 중앙이자 chassis인 노드의 가짜 답(`list-remotes`는 [`central_setup`]이 먼저 단다)
    fn central_replies(f: &FakeRunner) {
        f.reply("ovn-controller --version", CmdOutput::ok(OVN_VERSION));
        f.reply("ovs-vsctl --version", CmdOutput::ok(OVS_VERSION));
        f.reply(
            "ovs-vsctl --format=json --columns=external_ids",
            ids(&[(orbivisor_driver::ovn::TAG_KEY, TAG)]),
        );
        f.reply(
            "ovs-vsctl --format=json --columns=name,external_ids find Bridge",
            CmdOutput::ok(r#"{"data":[],"headings":["name","external_ids"]}"#),
        );
        f.reply(
            "ovs-vsctl --format=json --columns=name,ofport",
            CmdOutput::ok(r#"{"data":[],"headings":["name","ofport","external_ids"]}"#),
        );
        f.reply("ovs-appctl", CmdOutput::ok(NB_LEADER));
        f.reply("ovsdb-client needs-conversion", CmdOutput::ok("no\n"));
        f.reply(
            "ovsdb-client --timeout=10 transact",
            CmdOutput::ok(r#"[{"rows":[]},{"rows":[]}]"#),
        );
        f.reply(
            "ss -tnH",
            CmdOutput::ok("0 0 10.0.0.1:6642 10.0.0.2:4000\n"),
        );
    }

    fn remotes_rule(s: &Setup) -> String {
        format!(
            "ovs-appctl --timeout 5 -t {} ovsdb-server/list-remotes",
            s.root.join("run/sb.ctl").display()
        )
    }

    fn listing(locked: bool) -> CmdOutput {
        if locked {
            CmdOutput::ok("pssl:6642:10.0.0.1\npssl:6645:10.0.0.1\npunix:/x/sb.sock\n")
        } else {
            CmdOutput::ok("pssl:6642:10.0.0.1\npunix:/x/sb.sock\n")
        }
    }

    /// 중앙의 가짜 답. `list-remotes`(더 긴 앞부분)를 일반 `ovs-appctl`보다 먼저 단다(처음 맞는 규칙이 답한다).
    fn central_setup(s: &Setup, remotes: Vec<CmdOutput>) {
        let f = &s.runner.fake;
        f.reply_seq(&remotes_rule(s), remotes);
        central_replies(f);
    }

    /// 잠금 차례(계획 67 §10.4): 다른 중앙 Task가 없고, 바꿀 첫 중앙이 나이고, 다른 중앙이 온라인이며 NB·SB가 리더·팔로어
    #[tokio::test]
    async fn the_lockdown_turn_goes_one_central_at_a_time() {
        let (_dir, cluster) = node_cluster().await;
        let NodeId(me) = cluster.id();
        let mut status = cluster.get::<NodeSpec>(me).unwrap().unwrap().status;
        status.online = true;
        status.sdn = Some(NodeSdn {
            central: Some(CentralHealth {
                nb: RaftRole::Follower,
                sb: RaftRole::Follower,
                northd_active: true,
            }),
            ..NodeSdn::default()
        });
        cluster
            .update_status::<NodeSpec>(me, &status)
            .await
            .unwrap();
        let a = add_node(&cluster, "a", "10.0.0.2", true, Some(RaftRole::Follower)).await;
        let b = add_node(&cluster, "b", "10.0.0.3", true, Some(RaftRole::Leader)).await;
        let mut sdn: Sdn = Resource::new(
            SDN_NAME,
            SdnSpec {
                lockdown: true,
                auto: None,
            },
        );
        sdn.status.phase = SdnPhase::Ready;
        sdn.status.centrals = vec![
            central(a, "10.0.0.2"),
            central(me, "10.0.0.1"),
            central(b, "10.0.0.3"),
        ];
        let nodes = || cluster.list::<NodeSpec>().unwrap().1;
        // 차례는 목록의 첫 중앙(a)부터
        assert!(
            lockdown_turn(&sdn, &nodes(), me)
                .unwrap_err()
                .contains("waiting for central")
        );
        assert_eq!(lockdown_turn(&sdn, &nodes(), a), Ok(()));
        sdn.status.lockdown = Some(orbivisor_types::sdn::LockdownState {
            applied: vec![a],
            ..Default::default()
        });
        assert_eq!(lockdown_turn(&sdn, &nodes(), me), Ok(()));
        // 다른 중앙이 오프라인이거나 Raft 밖이면 기다린다.
        let mut down = cluster.get::<NodeSpec>(b).unwrap().unwrap().status;
        down.sdn.as_mut().unwrap().central.as_mut().unwrap().sb = RaftRole::Candidate;
        cluster.update_status::<NodeSpec>(b, &down).await.unwrap();
        assert!(
            lockdown_turn(&sdn, &nodes(), me)
                .unwrap_err()
                .contains("\"b\"")
        );
        let mut status = cluster.get::<NodeSpec>(b).unwrap().unwrap().status;
        status.sdn.as_mut().unwrap().central.as_mut().unwrap().sb = RaftRole::Follower;
        status.online = false;
        cluster.update_status::<NodeSpec>(b, &status).await.unwrap();
        assert!(lockdown_turn(&sdn, &nodes(), me).is_err());
        status.online = true;
        cluster.update_status::<NodeSpec>(b, &status).await.unwrap();
        assert_eq!(lockdown_turn(&sdn, &nodes(), me), Ok(()));
        // 중앙 더하기 Task가 자리를 잡았으면 기다리고, 잠금 Task면 간다.
        sdn.status.pending = Some(SdnPending {
            op: TaskOp::SdnCentralAdd,
            node: b,
            task: Uuid::now_v7(),
        });
        assert!(lockdown_turn(&sdn, &nodes(), me).is_err());
        sdn.status.pending.as_mut().unwrap().op = TaskOp::SdnLockdown { enabled: true };
        assert_eq!(lockdown_turn(&sdn, &nodes(), me), Ok(()));
        // 끄기는 거꾸로: 잠긴 첫 중앙부터
        sdn.spec.lockdown = false;
        assert!(lockdown_turn(&sdn, &nodes(), me).is_err());
        assert_eq!(lockdown_turn(&sdn, &nodes(), a), Ok(()));
    }

    /// 잠금 켜기 Task가 도는 중이라고 적는다(`task`가 None이면 자리를 비운다 — Task가 끝남).
    async fn lockdown_pending(s: &Setup, task: Option<Uuid>) {
        let sdn = s.cluster.get_by_name::<SdnSpec>(SDN_NAME).unwrap().unwrap();
        let mut status = sdn.status;
        status.pending = task.map(|task| SdnPending {
            op: TaskOp::SdnLockdown { enabled: true },
            node: s.agent.node,
            task,
        });
        s.cluster
            .update_status::<SdnSpec>(sdn.id, &status)
            .await
            .unwrap();
    }

    /// 선거 시간 50 ms의 리더 `cluster/status`(팔로어 127.0.0.2에게서 `ago` ms 전에 받음)
    fn leader_heard(ago: u64) -> CmdOutput {
        CmdOutput::ok(
            include_str!("../../orbivisor-driver/src/ovn/fixtures/cluster-status-leader-two.txt")
                .replace("Election timer: 1000", "Election timer: 50")
                .replace("last msg 331 ms ago", &format!("last msg {ago} ms ago")),
        )
    }

    fn status_rule(s: &Setup, db: orbivisor_driver::ovn::Db) -> String {
        format!(
            "ovs-appctl --timeout 5 -t {} cluster/status",
            s.agent.host.paths().db_ctl(db).display()
        )
    }

    /// `nft -f -` 가운데 표를 넣은(`chain`이 있는) 것과 걷기만 한 것의 수
    fn nft_writes(f: &FakeRunner) -> (usize, usize) {
        let writes: Vec<bool> = f
            .commands()
            .into_iter()
            .filter(|c| c.program == "nft" && c.args == ["-f", "-"])
            .map(|c| {
                String::from_utf8_lossy(c.stdin.as_deref().unwrap_or_default()).contains("chain")
            })
            .collect();
        let applies = writes.iter().filter(|a| **a).count();
        (applies, writes.len() - applies)
    }

    fn nft_applies(f: &FakeRunner) -> usize {
        nft_writes(f).0
    }

    /// 리뷰 1 I5·리뷰 2 I1·I2: 잠금 켜기 Task가 도는 동안 처음 건 중앙은 걸기 전에 듣던 상대(지금의 중앙)에게서 건 뒤
    /// 다시 듣지 못하면 표를 걷고 오류를 알린다. 같은 Task 동안에도, Task가 끝나 자리가 빈 뒤에도 같은 표를 다시 넣지
    /// 않고, 남은 표는 걷는다.
    #[tokio::test]
    async fn a_firewall_that_cuts_raft_is_removed() {
        let s = setup(false).await;
        let node = s.agent.node;
        set_underlay(&s.cluster, node, "10.0.0.1").await;
        set_features(&s.cluster, node, &[SDN, SDN_SERVICES]).await;
        let mut sdn: Sdn = Resource::new(
            SDN_NAME,
            SdnSpec {
                lockdown: true,
                auto: None,
            },
        );
        sdn.status.phase = SdnPhase::Ready;
        sdn.status.centrals = vec![
            central(node, "10.0.0.1"),
            central(Uuid::now_v7(), "127.0.0.2"),
        ];
        sdn.status.lockdown = Some(orbivisor_types::sdn::LockdownState {
            applied: vec![node, sdn.status.centrals[1].node],
            ..Default::default()
        });
        s.cluster.create(&sdn).await.unwrap();
        lockdown_pending(&s, Some(Uuid::now_v7())).await;
        let f = &s.runner.fake;
        // 걸기 전(이번 차례의 처음 읽기들)에는 5 ms 전에 들었고, 건 뒤에는 듣지 못한다. `cluster/status` 규칙은 일반
        // `ovs-appctl` 규칙보다 먼저 단다.
        let calls_before_firewall = 3;
        for db in [orbivisor_driver::ovn::Db::Nb, orbivisor_driver::ovn::Db::Sb] {
            let mut seq = vec![leader_heard(5); calls_before_firewall];
            seq.push(leader_heard(9000));
            f.reply_seq(&status_rule(&s, db), seq);
        }
        central_setup(&s, vec![listing(true)]);
        s.agent.tick().await;
        // 넣고 곧바로 걷었다.
        assert_eq!(nft_writes(f), (1, 1), "{:?}", f.calls());
        let report = s.agent.report.get().unwrap();
        let lockdown = report.lockdown.unwrap();
        assert!(!lockdown.firewall, "{lockdown:?}");
        let error = lockdown.error.unwrap();
        assert!(error.starts_with(LOCKDOWN_RAFT_CUT), "{error}");
        assert!(error.contains("ssl:127.0.0.2:6643"), "{error}");
        // 같은 차례에는 다시 넣지 않는다. 표가 아직 있으면(가짜 `nft list`는 늘 있다고 답한다) 다시 걷는다.
        s.agent.tick().await;
        assert_eq!(nft_writes(f), (1, 2), "{:?}", f.calls());
        // Task가 끝나 자리가 비어도 다시 넣지 않는다(리뷰 2 I2 — 전에는 다시 넣고 다시 걷었다).
        lockdown_pending(&s, None).await;
        s.agent.tick().await;
        assert_eq!(nft_applies(f), 1, "{:?}", f.calls());
        assert!(
            s.agent
                .report
                .get()
                .unwrap()
                .lockdown
                .unwrap()
                .error
                .is_some()
        );
    }

    /// 자동 관리에서 하나뿐인 중앙(계획 186)
    async fn sole_central(s: &Setup, change: impl FnOnce(&mut SdnStatus)) {
        let node = s.agent.node;
        set_underlay(&s.cluster, node, "10.0.0.1").await;
        let mut other = s.cluster.get::<NodeSpec>(node).unwrap().unwrap();
        (other.id, other.name) = (Uuid::now_v7(), "n2".into());
        s.cluster.create(&other).await.unwrap();
        let mut sdn: Sdn = Resource::new(
            SDN_NAME,
            SdnSpec {
                lockdown: false,
                auto: Some(Default::default()),
            },
        );
        sdn.status.phase = SdnPhase::Ready;
        sdn.status.centrals = vec![central(node, "10.0.0.1")];
        change(&mut sdn.status);
        s.cluster.create(&sdn).await.unwrap();
        central_replies(&s.runner.fake);
    }

    /// 하나뿐인 중앙은 과반에게 확인한 뒤 켜고, 부팅 때 저절로 켜지지 않게 한다. 채우는 동안에는 chassis를 옮기지 않는다.
    #[tokio::test]
    async fn a_sole_central_does_not_start_at_boot() {
        let s = setup(false).await;
        sole_central(&s, |status| status.filling = true).await;
        let f = &s.runner.fake;
        f.reply(
            "systemctl is-active orbivisor-ovn-sb.service",
            CmdOutput::fail(3, ""),
        );
        let wants = s.root.join("systemd/multi-user.target.wants");
        std::fs::create_dir_all(&wants).unwrap();
        std::fs::write(wants.join("orbivisor-ovn-sb.service"), "").unwrap();
        s.agent.tick().await;
        let calls = f.calls();
        let has = |c: &str| calls.iter().any(|x| x.starts_with(c));
        assert!(has("systemctl start orbivisor-ovn-sb.service"), "{calls:?}");
        assert!(has("systemctl disable orbivisor-ovn-"), "{calls:?}");
        assert!(!has("ovs-vsctl set Open_vSwitch"), "{calls:?}");
    }

    /// 끊긴 터널(계획 186): 터널이 지워지거나 OVN 명령이 실패해도 그 노드가 오프라인인 동안 잇고, 돌아오면 잊는다.
    #[tokio::test]
    async fn a_dead_peer_stays_down_until_it_is_back() {
        let s = setup(false).await;
        let node = s.agent.node;
        sole_central(&s, |_| {}).await;
        let (_, nodes) = s.cluster.list::<NodeSpec>().unwrap();
        let peer = nodes.iter().find(|n| n.id != node).unwrap();
        let ip: IpAddr = "10.0.0.2".parse().unwrap();
        let online = async |online: bool| {
            let mut status = peer.status.clone();
            status.online = online;
            status.sdn = Some(NodeSdn {
                encap_ip: Some(ip),
                ..Default::default()
            });
            let r = s.cluster.update_status::<NodeSpec>(peer.id, &status);
            r.await.unwrap();
        };
        let f = &s.runner.fake;
        let bfd = |state: &str| {
            let row = format!(
                r#"{{"data":[[["map",[["remote_ip","{ip}"]]],["map",[["state","{state}"]]]]],"headings":["options","bfd_status"]}}"#
            );
            f.reply(
                "ovs-vsctl --format=json --columns=options,bfd_status",
                CmdOutput::ok(row),
            );
        };
        let down = || s.agent.report.get().unwrap().tunnels_down;
        online(false).await;
        bfd("down");
        s.agent.tick().await;
        assert_eq!(down(), [ip]);
        f.reply(
            "ovs-vsctl --format=json --columns=options,bfd_status",
            CmdOutput::ok(r#"{"data":[],"headings":["options","bfd_status"]}"#),
        );
        s.agent.tick().await;
        assert_eq!(
            down(),
            [ip],
            "다시 세운 중앙은 죽은 노드를 몰라 터널을 지운다"
        );
        f.reply("ovn-controller --version", CmdOutput::fail(1, "boom"));
        s.agent.tick().await;
        assert!(s.agent.report.get().unwrap().error.is_some());
        assert_eq!(down(), [ip]);
        f.reply("ovn-controller --version", CmdOutput::ok(OVN_VERSION));
        // 돌아와도 터널이 다시 생기기 전에 또 죽으면 끊김을 볼 길이 없으므로 잇는다.
        online(true).await;
        s.agent.tick().await;
        assert_eq!(down(), [ip]);
        bfd("");
        s.agent.tick().await;
        assert!(down().is_empty());
        bfd("up");
        s.agent.tick().await;
        assert_eq!(s.agent.report.get().unwrap().tunnels_up, [ip]);
    }

    /// 꺼진 사이 다른 노드에 다시 세워진 옛 중앙은 멈추고 DB는 이름만 바꾼다.
    #[tokio::test]
    async fn a_replaced_central_is_stopped() {
        let s = setup(false).await;
        let cid = Uuid::now_v7();
        sole_central(&s, |status| {
            status.centrals = vec![central(Uuid::now_v7(), "10.0.0.2")];
            (status.nb_cid, status.sb_cid) = (Some(cid), Some(cid));
        })
        .await;
        let var = s.root.join("var");
        std::fs::create_dir_all(&var).unwrap();
        std::fs::write(var.join("nb.db"), "").unwrap();
        let f = &s.runner.fake;
        // 지금 클러스터의 DB면(끝나지 않은 더하기) 그대로 둔다.
        f.reply("ovsdb-tool db-cid", CmdOutput::ok(cid.to_string()));
        s.agent.tick().await;
        assert!(var.join("nb.db").exists());
        f.reply(
            "ovsdb-tool db-cid",
            CmdOutput::ok(Uuid::now_v7().to_string()),
        );
        s.agent.tick().await;
        assert!(!var.join("nb.db").exists());
        let calls = f.calls();
        assert!(
            calls
                .iter()
                .any(|c| c.starts_with("systemctl disable --now orbivisor-ovn-")),
            "{calls:?}"
        );
    }

    /// 리뷰 2 I1: 잠금 Task 없이(opld를 다시 띄운 뒤) 다시 거는 표는 Raft를 보지 않고, 상대가 꺼져 있어도 걷지 않는다.
    /// 잠금 Task가 돌아도 이 중앙이 이미 표를 걸었다고 알렸으면 보지 않는다. 걸기 전부터 듣지 못하던 상대는 처음 걸 때도
    /// 끊김이 아니다.
    #[tokio::test]
    async fn a_reapplied_firewall_is_never_removed_for_a_down_peer() {
        let s = setup(false).await;
        let node = s.agent.node;
        set_underlay(&s.cluster, node, "10.0.0.1").await;
        set_features(&s.cluster, node, &[SDN, SDN_SERVICES]).await;
        let mut sdn: Sdn = Resource::new(
            SDN_NAME,
            SdnSpec {
                lockdown: true,
                auto: None,
            },
        );
        sdn.status.phase = SdnPhase::Ready;
        sdn.status.centrals = vec![
            central(node, "10.0.0.1"),
            central(Uuid::now_v7(), "127.0.0.2"),
        ];
        sdn.status.lockdown = Some(orbivisor_types::sdn::LockdownState {
            applied: vec![node, sdn.status.centrals[1].node],
            ..Default::default()
        });
        s.cluster.create(&sdn).await.unwrap();
        let f = &s.runner.fake;
        for db in [orbivisor_driver::ovn::Db::Nb, orbivisor_driver::ovn::Db::Sb] {
            f.reply(&status_rule(&s, db), leader_heard(9000));
        }
        central_setup(&s, vec![listing(true)]);
        let removals = |f: &FakeRunner| nft_writes(f).1;
        // 다시 띄운 뒤(Task 없음): 걸고 그대로 둔다.
        s.agent.tick().await;
        assert_eq!(nft_applies(f), 1, "{:?}", f.calls());
        assert_eq!(removals(f), 0, "{:?}", f.calls());
        let lockdown = s.agent.report.get().unwrap().lockdown.unwrap();
        assert!(
            lockdown.firewall && lockdown.error.is_none(),
            "{lockdown:?}"
        );

        // 잠금 Task가 돌고 처음 거는 중앙이라도, 걸기 전부터 듣지 못하던 상대(꺼진 중앙)는 보지 않는다.
        let restarted = Agent {
            cluster: s.cluster.clone(),
            host: s.agent.host.clone(),
            node,
            report: SdnReport::default(),
            firewall: Mutex::new(None),
            refused: Mutex::new(None),
        };
        lockdown_pending(&s, Some(Uuid::now_v7())).await;
        let started = std::time::Instant::now();
        restarted.tick().await;
        assert_eq!(nft_applies(f), 2, "{:?}", f.calls());
        assert_eq!(removals(f), 0, "{:?}", f.calls());
        // 건 뒤 선거 시간 두 배(100 ms)와 한 걸음 넘게 기다렸다.
        assert!(started.elapsed() >= Duration::from_millis(120));
        let lockdown = restarted.report.get().unwrap().lockdown.unwrap();
        assert!(
            lockdown.firewall && lockdown.error.is_none(),
            "{lockdown:?}"
        );
    }

    /// 중앙 하나: 잠금을 원하면 설정 파일·단위를 쓰고 SB를 다시 띄워 따라잡은 뒤 `applied`에 적는다. 다음 차례에 모든
    /// 중앙이 잠겼으므로 허용 목록을 넣는다. 잠근 뒤 다시 와도 SB를 다시 띄우지 않는다. 끄면 표를 지우고 되돌린다.
    #[tokio::test]
    async fn a_single_central_locks_down_and_back() {
        let s = setup(false).await;
        let node = s.agent.node;
        set_underlay(&s.cluster, node, "10.0.0.1").await;
        set_features(&s.cluster, node, &[SDN, SDN_SERVICES]).await;
        let mut sdn: Sdn = Resource::new(
            SDN_NAME,
            SdnSpec {
                lockdown: true,
                auto: None,
            },
        );
        sdn.status.phase = SdnPhase::Ready;
        sdn.status.centrals = vec![central(node, "10.0.0.1")];
        s.cluster.create(&sdn).await.unwrap();
        central_setup(&s, vec![listing(false), listing(true)]);
        let f = &s.runner.fake;

        s.agent.tick().await;
        let calls = f.calls();
        assert!(
            calls.contains(&"systemctl restart orbivisor-ovn-sb.service".to_string()),
            "{calls:?}"
        );
        assert!(s.root.join("etc/sb.json").exists());
        let unit =
            std::fs::read_to_string(s.root.join("systemd/orbivisor-ovn-sb.service")).unwrap();
        assert!(unit.contains("--config-file="), "{unit}");
        let sdn = s.cluster.get_by_name::<SdnSpec>(SDN_NAME).unwrap().unwrap();
        assert_eq!(sdn.status.lockdown.as_ref().unwrap().applied, [node]);
        // 이 차례에는 아직 표를 넣지 않았다(모든 중앙이 잠긴 것을 본 다음 차례).
        let report = s.agent.report.get().unwrap();
        assert!(!report.lockdown.as_ref().unwrap().firewall, "{report:?}");
        assert_eq!(report.peers, ["10.0.0.2".parse::<IpAddr>().unwrap()]);
        assert_eq!(report.raft_peers, ["10.0.0.2".parse::<IpAddr>().unwrap()]);

        let before = f.calls().len();
        s.agent.tick().await;
        let after: Vec<String> = f.calls()[before..].to_vec();
        assert!(!after.iter().any(|c| c.contains("restart")), "{after:?}");
        assert!(after.contains(&"nft -f -".to_string()), "{after:?}");
        let nft = f
            .commands()
            .into_iter()
            .rev()
            .find(|c| c.program == "nft" && c.args == ["-f", "-"])
            .unwrap();
        let text = String::from_utf8(nft.stdin.unwrap()).unwrap();
        assert!(
            text.contains(&format!("table inet opl_ovn_{TAG} {{\n")),
            "{text}"
        );
        assert!(text.contains("elements = { 10.0.0.1 }"), "{text}");
        assert!(text.contains("tcp dport { 6643, 6644, 6645 }"), "{text}");
        let report = s.agent.report.get().unwrap();
        let lockdown = report.lockdown.unwrap();
        assert!(
            lockdown.firewall && lockdown.error.is_none(),
            "{lockdown:?}"
        );
        assert_eq!(lockdown.allowed, 1);

        // 끄기: 표를 지우고 SB를 계획 66 모양으로 되돌린다.
        let mut sdn = s.cluster.get_by_name::<SdnSpec>(SDN_NAME).unwrap().unwrap();
        sdn.spec.lockdown = false;
        s.cluster
            .update_spec(sdn.id, None, sdn.labels.clone(), &sdn.spec)
            .await
            .unwrap();
        f.reply(
            &format!("nft list table inet opl_ovn_{TAG}"),
            CmdOutput::ok("table"),
        );
        f.reply_seq(&remotes_rule(&s), vec![listing(true), listing(false)]);
        s.agent.tick().await;
        assert!(!s.root.join("etc/sb.json").exists());
        let sdn = s.cluster.get_by_name::<SdnSpec>(SDN_NAME).unwrap().unwrap();
        assert!(sdn.status.lockdown.unwrap().applied.is_empty());
        let deleted = f
            .commands()
            .into_iter()
            .rfind(|c| c.program == "nft" && c.args == ["-f", "-"])
            .unwrap();
        assert_eq!(
            String::from_utf8(deleted.stdin.unwrap()).unwrap(),
            format!("table inet opl_ovn_{TAG} {{}}\ndelete table inet opl_ovn_{TAG}\n")
        );
        assert_eq!(s.agent.report.get().unwrap().lockdown, None);
    }

    /// 단위 파일을 쓴 뒤 SB를 다시 띄우기 전에 멈췄다가 다시 와도(파일은 같음) 돌고 있는 SB가 옛 모양이면 다시 띄운다.
    /// 다른 중앙이 Raft 밖이면 차례가 오지 않아 아무것도 바꾸지 않는다.
    #[tokio::test]
    async fn a_lockdown_switch_resumes_after_a_crash() {
        let s = setup(false).await;
        let node = s.agent.node;
        set_underlay(&s.cluster, node, "10.0.0.1").await;
        let other = add_node(&s.cluster, "b", "10.0.0.2", true, Some(RaftRole::Candidate)).await;
        let mut sdn: Sdn = Resource::new(
            SDN_NAME,
            SdnSpec {
                lockdown: true,
                auto: None,
            },
        );
        sdn.status.phase = SdnPhase::Ready;
        sdn.status.centrals = vec![central(node, "10.0.0.1"), central(other, "10.0.0.2")];
        s.cluster.create(&sdn).await.unwrap();
        central_setup(&s, vec![listing(false)]);
        let f = &s.runner.fake;
        s.agent.tick().await;
        assert!(!s.root.join("etc/sb.json").exists());
        assert!(
            !f.calls().iter().any(|c| c.contains("list-remotes")),
            "{:?}",
            f.calls()
        );

        // 다른 중앙이 돌아왔다. 파일은 이미 잠근 모양(앞 차례가 쓰고 멈춤)이지만 SB는 옛 모양으로 돈다.
        let host = &s.agent.host;
        host.write_units(
            "10.0.0.1".parse().unwrap(),
            &["10.0.0.1".parse().unwrap(), "10.0.0.2".parse().unwrap()],
            &["10.0.0.1".parse().unwrap()],
        )
        .await
        .unwrap();
        let mut status = s.cluster.get::<NodeSpec>(other).unwrap().unwrap().status;
        status.sdn.as_mut().unwrap().central.as_mut().unwrap().sb = RaftRole::Follower;
        status.sdn.as_mut().unwrap().central.as_mut().unwrap().nb = RaftRole::Follower;
        s.cluster
            .update_status::<NodeSpec>(other, &status)
            .await
            .unwrap();
        f.reply_seq(&remotes_rule(&s), vec![listing(false), listing(true)]);
        let before = f.calls().len();
        s.agent.tick().await;
        let after: Vec<String> = f.calls()[before..].to_vec();
        assert!(
            after.contains(&"systemctl restart orbivisor-ovn-sb.service".to_string()),
            "{after:?}"
        );
        let sdn = s.cluster.get_by_name::<SdnSpec>(SDN_NAME).unwrap().unwrap();
        assert_eq!(sdn.status.lockdown.unwrap().applied, [node]);
        // 아직 다른 중앙이 잠기지 않아 표는 걸지 않는다.
        assert!(!after.contains(&"nft -f -".to_string()), "{after:?}");
    }

    /// 빠른 길: 넣은 표가 있으면 노드가 빠질 때 모으기 없이 그 주소를 뺀 집합을 곧바로 넣는다.
    #[tokio::test]
    async fn a_removed_node_leaves_the_allow_list_at_once() {
        let s = setup(false).await;
        let node = s.agent.node;
        set_underlay(&s.cluster, node, "10.0.0.1").await;
        let gone = add_node(&s.cluster, "gone", "10.0.0.7", true, None).await;
        let mut sdn: Sdn = Resource::new(
            SDN_NAME,
            SdnSpec {
                lockdown: true,
                auto: None,
            },
        );
        sdn.status.phase = SdnPhase::Ready;
        sdn.status.centrals = vec![central(node, "10.0.0.1")];
        sdn.status.lockdown = Some(orbivisor_types::sdn::LockdownState {
            applied: vec![node],
            ..Default::default()
        });
        s.cluster.create(&sdn).await.unwrap();
        central_setup(&s, vec![listing(true)]);
        s.agent.tick().await;
        let last = || {
            s.runner
                .fake
                .commands()
                .into_iter()
                .rfind(|c| c.program == "nft" && c.args == ["-f", "-"])
                .map(|c| String::from_utf8(c.stdin.unwrap()).unwrap())
                .unwrap()
        };
        assert!(last().contains("10.0.0.7"), "{}", last());
        // 같으면 넣지 않는다.
        let n = s.runner.fake.calls().len();
        s.agent.quick_firewall().await;
        assert_eq!(s.runner.fake.calls().len(), n);
        s.cluster.delete::<NodeSpec>(gone, None).await.unwrap();
        s.agent.quick_firewall().await;
        assert!(!last().contains("10.0.0.7"), "{}", last());
        assert_eq!(s.runner.fake.calls().len(), n + 1);
    }

    /// 지운 노드의 SB chassis 청소: 모든 노드가 `sdn-services`를 알고 내 SB가 리더일 때만(계획 67 §10.2)
    #[tokio::test]
    async fn the_central_agent_cleans_chassis_when_its_sb_leads() {
        let s = setup(false).await;
        let node = s.agent.node;
        set_underlay(&s.cluster, node, "10.0.0.1").await;
        let mut sdn: Sdn = Resource::new(SDN_NAME, SdnSpec::default());
        sdn.status.phase = SdnPhase::Ready;
        sdn.status.centrals = vec![central(node, "10.0.0.1")];
        s.cluster.create(&sdn).await.unwrap();
        central_setup(&s, vec![listing(false)]);
        let f = &s.runner.fake;
        let gone = Uuid::now_v7();
        f.reply(
            "ovsdb-client --timeout=10 transact",
            CmdOutput::ok(format!(
                r#"[{{"rows":[{{"name":"{gone}"}},{{"name":"{node}"}}]}},{{"rows":[]}}]"#
            )),
        );
        // 옛 노드(`sdn-services`를 모름)가 있으면 리더 OvnSync가 한다.
        let old = add_node(&s.cluster, "old", "10.0.0.9", true, None).await;
        set_features(&s.cluster, old, &[SDN]).await;
        s.agent.tick().await;
        assert!(
            f.calls()
                .iter()
                .all(|c| !c.starts_with("ovsdb-client --timeout=10"))
        );
        // 잠금을 켠 적이 없으면 nft를 부르지 않는다.
        assert!(f.calls().iter().all(|c| !c.starts_with("nft")));
        set_features(&s.cluster, old, &[SDN, SDN_SERVICES]).await;
        s.agent.tick().await;
        let deletes: Vec<String> = f
            .calls()
            .into_iter()
            .filter(|c| c.starts_with("ovsdb-client --timeout=10") && c.contains("delete"))
            .collect();
        assert_eq!(deletes.len(), 1, "{deletes:?}");
        assert!(deletes[0].contains(&gone.to_string()) && !deletes[0].contains(&node.to_string()));
    }

    /// 기능 `sdn`을 모르는 노드가 있으면 쓰지 않는다.
    #[tokio::test]
    async fn the_report_waits_for_the_feature() {
        let (_dir, cluster) = node_cluster().await;
        let NodeId(node) = cluster.id();
        let me = cluster.get::<NodeSpec>(node).unwrap().unwrap();
        let name = me.name.clone();
        let mut status = me.status;
        status.features.retain(|f| f != SDN);
        cluster
            .update_status::<NodeSpec>(node, &status)
            .await
            .unwrap();
        assert!(sdn_ready(&cluster, &name));
        let mut other: orbivisor_types::node::Node = Resource::new(
            "old",
            NodeSpec {
                folder: None,
                sdn: None,
                address: "10.0.0.9:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                host_resources: None,
                gpu: None,
            },
        );
        other.status.features.clear();
        cluster.create(&other).await.unwrap();
        assert!(!sdn_ready(&cluster, &name));
        let mut status = other.status.clone();
        status.features.push(SDN.into());
        cluster
            .update_status::<NodeSpec>(other.id, &status)
            .await
            .unwrap();
        assert!(sdn_ready(&cluster, &name));
    }

    /// 다른 OVN 노드 하나를 둔 클러스터: 이 노드의 OVN 상태를 `state`로 알린다.
    async fn other_reports(cluster: &Cluster, other: Uuid, state: Option<OvnTlsState>) {
        let mut n = cluster.get::<NodeSpec>(other).unwrap().unwrap();
        n.status.sdn = Some(NodeSdn {
            ovn_version: Some("24.03.8".into()),
            ovn_tls: state,
            ..NodeSdn::default()
        });
        cluster
            .update_status::<NodeSpec>(other, &n.status)
            .await
            .unwrap();
    }

    fn ca_of(cluster: &Cluster) -> orbivisor_types::cluster::ClusterSpec {
        cluster
            .list::<orbivisor_types::cluster::ClusterSpec>()
            .unwrap()
            .1
            .remove(0)
            .spec
    }

    /// 클러스터 CA로 돌던 OVN을 OVN CA로 끊김 없이 옮긴다: 두 CA 믿기 → 다른 노드가 믿으면 인증서 바꾸기 → 다른 노드도 바꾸면
    /// 클러스터 CA 버리기. 새 OVN 노드가 나타나면 인증서는 그대로 두고 클러스터 CA를 다시 믿는다.
    #[tokio::test]
    async fn the_ovn_tls_moves_to_the_ovn_ca() {
        let s = setup(false).await;
        let node = s.agent.node;
        let host = &*s.agent.host;
        let pki = orbivisor_peer::pki::NodeTls::load(&s.root.join("pki"))
            .unwrap()
            .unwrap();
        let other = add_node(&s.cluster, "n2", "10.0.0.2", true, None).await;
        other_reports(
            &s.cluster,
            other,
            Some(OvnTlsState {
                trusts_ovn_ca: false,
                trusts_cluster_ca: true,
                cert_from_ovn_ca: false,
                ..Default::default()
            }),
        )
        .await;
        // 옮기기 전(OVN CA 없음)
        let (_, st) = orbivisor_api::ensure_ovn_tls(&s.cluster, host, node).unwrap();
        assert!(!st.trusts_ovn_ca && st.trusts_cluster_ca && !st.cert_from_ovn_ca);
        let before = host.read_tls().unwrap().unwrap();

        // OVN CA가 생김(모든 노드가 기능을 알림): 두 CA를 믿고 인증서는 그대로
        let nodes = s.cluster.list::<NodeSpec>().unwrap().1;
        set_features(&s.cluster, other, &before_pins()).await;
        set_features(&s.cluster, node, &before_pins()).await;
        let nodes_now = s.cluster.list::<NodeSpec>().unwrap().1;
        assert!(nodes.len() == nodes_now.len());
        assert!(orbivisor_api::keep_ovn_ca(&s.cluster, &nodes_now).await);
        let spec = ca_of(&s.cluster);
        let ovn_ca = spec.ovn_ca.clone().unwrap();
        // set_features가 sdn 칸을 지웠을 수 있으니 다시 알린다.
        other_reports(
            &s.cluster,
            other,
            Some(OvnTlsState {
                trusts_ovn_ca: false,
                trusts_cluster_ca: true,
                cert_from_ovn_ca: false,
                ..Default::default()
            }),
        )
        .await;
        let (changed, st) = orbivisor_api::ensure_ovn_tls(&s.cluster, host, node).unwrap();
        assert!(changed);
        assert!(st.trusts_ovn_ca && st.trusts_cluster_ca && !st.cert_from_ovn_ca);
        let both = host.read_tls().unwrap().unwrap();
        assert!(both.ca_pem.contains(spec.ca_cert_pem.trim()));
        assert!(both.ca_pem.contains(ovn_ca.cert_pem.trim()));
        assert_eq!(
            (&both.cert_pem, &both.key_pem),
            (&before.cert_pem, &before.key_pem)
        );

        // 다른 노드가 OVN CA를 믿는다: OVN CA 인증서로
        other_reports(
            &s.cluster,
            other,
            Some(OvnTlsState {
                trusts_ovn_ca: true,
                trusts_cluster_ca: true,
                cert_from_ovn_ca: false,
                ..Default::default()
            }),
        )
        .await;
        let (_, st) = orbivisor_api::ensure_ovn_tls(&s.cluster, host, node).unwrap();
        assert!(st.trusts_ovn_ca && st.trusts_cluster_ca && st.cert_from_ovn_ca);
        let switched = host.read_tls().unwrap().unwrap();
        assert!(orbivisor_peer::pki::ovn_cert_fits(
            &switched.cert_pem,
            &switched.key_pem,
            &ovn_ca.cert_pem,
            &pki.cert_pem,
            node
        ));
        assert!(switched.ca_pem.contains(spec.ca_cert_pem.trim()));

        // 다른 노드도 바꿨다: 클러스터 CA를 믿지 않는다(인증서는 그대로)
        other_reports(
            &s.cluster,
            other,
            Some(OvnTlsState {
                trusts_ovn_ca: true,
                trusts_cluster_ca: true,
                cert_from_ovn_ca: true,
                ..Default::default()
            }),
        )
        .await;
        let (_, st) = orbivisor_api::ensure_ovn_tls(&s.cluster, host, node).unwrap();
        assert!(st.trusts_ovn_ca && !st.trusts_cluster_ca && st.cert_from_ovn_ca);
        let done = host.read_tls().unwrap().unwrap();
        assert!(!done.ca_pem.contains(spec.ca_cert_pem.trim()));
        assert_eq!(done.ca_pem.trim(), ovn_ca.cert_pem.trim());
        assert_eq!(done.key_pem, switched.key_pem);
        // 같으면 다시 쓰지 않는다.
        assert!(
            !orbivisor_api::ensure_ovn_tls(&s.cluster, host, node)
                .unwrap()
                .0
        );

        // 새 OVN 노드(아직 알리지 않음): 인증서는 되돌리지 않고 클러스터 CA를 다시 믿는다.
        let third = add_node(&s.cluster, "n3", "10.0.0.3", true, None).await;
        other_reports(&s.cluster, third, None).await;
        let (_, st) = orbivisor_api::ensure_ovn_tls(&s.cluster, host, node).unwrap();
        assert!(st.trusts_ovn_ca && st.trusts_cluster_ca && st.cert_from_ovn_ca);
        assert_eq!(host.read_tls().unwrap().unwrap().key_pem, switched.key_pem);

        // Orbivisor의 OVSDB 클라이언트도 같은 규칙을 따른다(모두가 OVN CA를 믿기 전에는 노드 인증서).
        let transport = orbivisor_api::OvnTransport::Tls {
            pki: s.root.join("pki"),
            cluster: s.cluster.clone(),
        };
        assert!(transport.open(&[], 1, None).is_ok());
    }

    /// 고정한 인증서를 모르는 판의 기능
    fn before_pins() -> Vec<&'static str> {
        let all = orbivisor_types::node::FEATURES.iter().copied();
        all.filter(|f| *f != orbivisor_types::node::OVN_PINS)
            .collect()
    }

    /// 같은 클러스터의 노드 하나와 그 노드의 디스크
    struct Peer {
        node: Uuid,
        host: Arc<OvnHost>,
        pki: std::path::PathBuf,
    }

    impl Peer {
        /// 데몬의 한 바퀴: 인증서 올리기, 파일 맞추기, 알리기
        async fn round(&self, cluster: &Cluster) -> Result<OvnTlsState, String> {
            orbivisor_api::publish_ovn_pins(cluster, self.node, &self.pki).await?;
            let (_, state) = orbivisor_api::ensure_ovn_tls(cluster, &self.host, self.node)?;
            other_reports(cluster, self.node, Some(state.clone())).await;
            Ok(state)
        }

        fn files(&self) -> orbivisor_driver::ovn::TlsFiles {
            self.host.read_tls().unwrap().unwrap()
        }
    }

    fn accepts(by: &Peer, cert_pem: &str, cas: &[&str]) -> bool {
        let bundle = by.files().ca_pem;
        bundle.contains(cert_pem.trim())
            || cas.iter().any(|ca| {
                bundle.contains(ca.trim())
                    && orbivisor_peer::pki::ovn_pin::issued_by(cert_pem, ca).unwrap()
            })
    }

    /// OVN CA로 도는 노드 둘. 모든 노드가 새 기능을 안다.
    async fn two_ovn_nodes() -> (Setup, Vec<Peer>) {
        let s = setup(false).await;
        create_sdn(&s.cluster, SdnStatus::default()).await;
        let second = add_node(&s.cluster, "n2", "10.0.0.2", true, None).await;
        let ca = {
            let spec = ca_of(&s.cluster);
            orbivisor_peer::pki::ClusterCa {
                cert_pem: spec.ca_cert_pem,
                key_pem: spec.ca_key_pem,
            }
        };
        let root = s.root.join("second");
        let pki = root.join("pki");
        issue_node_cert(&ca, second, &["10.0.0.2"])
            .save(&pki)
            .unwrap();
        let host = OvnHost::new(
            s.runner.clone(),
            OvnPaths {
                etc: root.join("etc"),
                var_lib: root.join("var"),
                run: root.join("run"),
                log: root.join("log"),
                systemd: root.join("systemd"),
                pki: pki.clone(),
                schemas: root.join("share"),
                distro_nb_db: root.join("distro/ovnnb_db.db"),
                ovs_system_id: root.join("system-id.conf"),
                ovs_sysconfig: root.join("sysconfig-openvswitch"),
            },
            OvnOptions {
                any_os: true,
                ..OvnOptions::default()
            },
            TAG.into(),
        );
        let peers = vec![
            Peer {
                node: s.agent.node,
                host: s.agent.host.clone(),
                pki: s.root.join("pki"),
            },
            Peer {
                node: second,
                host: Arc::new(host),
                pki,
            },
        ];
        // 옛 판: OVN CA로 옮겨 둔 모양
        let old = before_pins();
        for p in &peers {
            set_features(&s.cluster, p.node, &old).await;
        }
        let nodes = s.cluster.list::<NodeSpec>().unwrap().1;
        assert!(orbivisor_api::keep_ovn_ca(&s.cluster, &nodes).await);
        for _ in 0..3 {
            for p in &peers {
                p.round(&s.cluster).await.unwrap();
            }
        }
        for p in &peers {
            assert!(p.files().ca_pem.trim() == ca_of(&s.cluster).ovn_ca.unwrap().cert_pem.trim());
        }
        (s, peers)
    }

    fn issue_node_cert(
        ca: &orbivisor_peer::pki::ClusterCa,
        node: Uuid,
        names: &[&str],
    ) -> orbivisor_peer::pki::NodeTls {
        let (key_pem, csr) = orbivisor_peer::pki::node_key_and_csr().unwrap();
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        orbivisor_peer::pki::NodeTls {
            cert_pem: ca.sign_node(&csr, node, &names).unwrap(),
            ca_pem: ca.cert_pem.clone(),
            key_pem,
        }
    }

    fn replace_node_cert(peer: &Peer, tls: orbivisor_peer::pki::NodeTls) {
        std::fs::write(peer.pki.join("node.crt"), tls.cert_pem).unwrap();
        std::fs::write(peer.pki.join("node.key"), tls.key_pem).unwrap();
    }

    async fn all_know_pins(s: &Setup, peers: &[Peer]) {
        for p in peers {
            set_features(&s.cluster, p.node, orbivisor_types::node::FEATURES).await;
        }
    }

    fn node_of(cluster: &Cluster, node: Uuid) -> Node {
        cluster.get::<NodeSpec>(node).unwrap().unwrap()
    }

    /// OVN CA에서 서로 고정한 인증서로 끝까지 옮긴다. 도중의 어느 순간에도 내미는 인증서를 상대의 파일이 받는다.
    #[tokio::test]
    async fn the_ovn_tls_moves_to_pinned_certs_without_a_gap() {
        let (s, peers) = two_ovn_nodes().await;
        // 한 노드라도 옛 판이면 그대로다.
        set_features(&s.cluster, peers[0].node, orbivisor_types::node::FEATURES).await;
        let before = peers[0].files();
        let st = peers[0].round(&s.cluster).await.unwrap();
        assert!(st.cert.is_none() && peers[0].files() == before);
        assert!(
            node_of(&s.cluster, peers[0].node)
                .status
                .ovn_pins
                .is_empty()
        );

        all_know_pins(&s, &peers).await;
        let ovn_ca = ca_of(&s.cluster).ovn_ca.unwrap().cert_pem;
        let mut last = Vec::new();
        for _ in 0..5 {
            last.clear();
            for p in &peers {
                last.push(p.round(&s.cluster).await.unwrap());
                let (a, b) = (peers[0].files(), peers[1].files());
                assert!(accepts(&peers[1], &a.cert_pem, &[&ovn_ca]));
                assert!(accepts(&peers[0], &b.cert_pem, &[&ovn_ca]));
            }
        }
        for (p, st) in peers.iter().zip(&last) {
            assert!(st.cert.is_some() && st.expires_at.is_some());
            assert!(!st.trusts_ovn_ca && !st.trusts_cluster_ca && !st.cert_from_ovn_ca);
            assert_eq!(st.trusts.len(), 2);
            let own = orbivisor_peer::pki::ovn_pin::load(&p.pki).unwrap().unwrap();
            assert_eq!(p.files().cert_pem.trim(), own.cert_pem.trim());
            assert!(!p.files().ca_pem.contains(ovn_ca.trim()));
        }
        assert!(orbivisor_types::sdn::ovn_ca_unused(
            &s.cluster.list::<NodeSpec>().unwrap().1
        ));
        // 같으면 다시 쓰지 않는다.
        let host = &peers[0].host;
        assert!(
            !orbivisor_api::ensure_ovn_tls(&s.cluster, host, peers[0].node)
                .unwrap()
                .0
        );
    }

    async fn settle(s: &Setup, peers: &[Peer]) {
        for _ in 0..5 {
            for p in peers {
                p.round(&s.cluster).await.unwrap();
            }
        }
    }

    /// 노드 인증서가 갈리면 같은 OVN 인증서를 다시 보증하고, 이름이 바뀌었으면 다음 인증서로 간다. 상대는 줄곧 믿는다.
    #[tokio::test]
    async fn a_new_node_cert_reendorses_and_new_names_replace_the_pin() {
        let (s, peers) = two_ovn_nodes().await;
        all_know_pins(&s, &peers).await;
        settle(&s, &peers).await;
        let ca = {
            let spec = ca_of(&s.cluster);
            orbivisor_peer::pki::ClusterCa {
                cert_pem: spec.ca_cert_pem,
                key_pem: spec.ca_key_pem,
            }
        };
        let me = &peers[1];
        let old = me.files();
        // 이름이 같은 새 노드 인증서
        replace_node_cert(me, issue_node_cert(&ca, me.node, &["10.0.0.2"]));
        let before = node_of(&s.cluster, me.node).status.ovn_pins;
        me.round(&s.cluster).await.unwrap();
        let after = node_of(&s.cluster, me.node).status.ovn_pins;
        assert_eq!(before[0].cert_pem, after[0].cert_pem);
        assert_ne!(before[0].node_cert_pem, after[0].node_cert_pem);
        peers[0].round(&s.cluster).await.unwrap();
        assert!(accepts(&peers[0], &old.cert_pem, &[]));
        // 이름이 다른 새 노드 인증서: 상대가 다음 것을 믿기 전에는 옛것을 내민다.
        replace_node_cert(me, issue_node_cert(&ca, me.node, &["10.0.0.22"]));
        me.round(&s.cluster).await.unwrap();
        assert_eq!(node_of(&s.cluster, me.node).status.ovn_pins.len(), 2);
        assert_eq!(me.files().cert_pem, old.cert_pem);
        for _ in 0..4 {
            for p in &peers {
                p.round(&s.cluster).await.unwrap();
                assert!(accepts(&peers[0], &me.files().cert_pem, &[]));
            }
        }
        assert_ne!(me.files().cert_pem, old.cert_pem);
        assert_eq!(node_of(&s.cluster, me.node).status.ovn_pins.len(), 1);
        assert!(!accepts(&peers[0], &old.cert_pem, &[]));
        // 관리자가 파일을 지우면(키가 샌 것 같을 때) 새로 만든다.
        let leaked = me.files().cert_pem;
        std::fs::remove_file(me.pki.join("ovn.pem")).unwrap();
        settle(&s, &peers).await;
        assert_ne!(me.files().cert_pem, leaked);
        assert!(accepts(&peers[0], &me.files().cert_pem, &[]));
        assert!(!accepts(&peers[0], &leaked, &[]));
    }

    /// `central`의 지금 파일로 연 중앙에 `leader`가 붙어 쓸 수 있는지
    async fn writes(cluster: &Arc<Cluster>, leader: &Peer, central: &Peer) -> Result<(), String> {
        use orbivisor_driver::ovn::{FakeOvsdb, NB_DB, OvsdbClient};
        use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
        let files = central.files();
        let mut roots = rustls::RootCertStore::empty();
        for ca in CertificateDer::pem_slice_iter(files.ca_pem.as_bytes()) {
            roots.add(ca.unwrap()).unwrap();
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let clients = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots),
            provider.clone(),
        );
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_client_cert_verifier(clients.build().unwrap())
            .with_single_cert(
                vec![CertificateDer::from_pem_slice(files.cert_pem.as_bytes()).unwrap()],
                PrivateKeyDer::from_pem_slice(files.key_pem.as_bytes()).unwrap(),
            )
            .unwrap();
        let fake = FakeOvsdb::start_tls(NB_DB, config).await;
        let host = node_of(cluster, central.node).spec.address;
        let host = host.rsplit_once(':').map(|(h, _)| h.to_string());
        let at = orbivisor_api::CentralHost {
            node: central.node,
            address: fake.addr().ip(),
            host,
        };
        let transport = orbivisor_api::OvnTransport::Tls {
            pki: leader.pki.clone(),
            cluster: cluster.clone(),
        };
        let text = |e: orbivisor_driver::ovn::OvsdbError| e.to_string();
        let (transport, endpoints) = transport
            .open(&[at], fake.addr().port(), None)
            .map_err(text)?;
        let wait = Duration::from_secs(5);
        let c = OvsdbClient::connect(&transport, &endpoints[0], wait)
            .await
            .map_err(text)?;
        c.echo().await.map_err(text)
    }

    /// 리더에 OVN이 없어도(macOS 노드도) 옮기기 앞·중간·뒤 모두 중앙에 쓴다. OVN CA가 지워진 뒤에는 CA로 붙지 않는다.
    #[tokio::test]
    async fn a_leader_without_ovn_reaches_the_centrals_all_the_way() {
        let (s, peers) = two_ovn_nodes().await;
        let third = add_node(&s.cluster, "n3", "10.0.0.3", true, None).await;
        let spec = ca_of(&s.cluster);
        let ca = orbivisor_peer::pki::ClusterCa {
            cert_pem: spec.ca_cert_pem,
            key_pem: spec.ca_key_pem,
        };
        let leader = Peer {
            node: third,
            host: peers[0].host.clone(),
            pki: s.root.join("third/pki"),
        };
        let tls = issue_node_cert(&ca, third, &["10.0.0.3"]);
        tls.save(&leader.pki).unwrap();
        set_features(&s.cluster, third, &before_pins()).await;
        for p in &peers {
            writes(&s.cluster, &leader, p).await.unwrap();
        }
        set_features(&s.cluster, third, orbivisor_types::node::FEATURES).await;
        all_know_pins(&s, &peers).await;
        for _ in 0..5 {
            orbivisor_api::publish_ovn_pins(&s.cluster, third, &leader.pki)
                .await
                .unwrap();
            for p in &peers {
                p.round(&s.cluster).await.unwrap();
                for central in &peers {
                    writes(&s.cluster, &leader, central).await.unwrap();
                }
            }
        }
        let nodes = s.cluster.list::<NodeSpec>().unwrap().1;
        assert!(orbivisor_types::sdn::ovn_ca_unused(&nodes));
        // 중앙이 이 노드를 믿지 않으면 옛 길로도 붙지 못한다.
        let mut n = node_of(&s.cluster, third);
        n.status.ovn_pins.clear();
        s.cluster
            .update_status::<NodeSpec>(third, &n.status)
            .await
            .unwrap();
        peers[0].round(&s.cluster).await.unwrap();
        assert!(writes(&s.cluster, &leader, &peers[0]).await.is_err());
    }

    /// 지금 내미는 것이 아무도 믿지 않게 될 것이면(파일을 지웠거나, 다시 합류했거나, 깨졌거나) 꺼진 OVN 노드를 기다리지 않고 곧바로
    /// 자기 인증서를 내민다. 기다리면 그 노드가 돌아올 때까지 끊긴다.
    #[tokio::test]
    async fn a_lost_or_foreign_certificate_is_replaced_without_waiting() {
        use orbivisor_peer::pki::{ClusterCa, ovn_cert, ovn_pin};
        let (s, peers) = two_ovn_nodes().await;
        all_know_pins(&s, &peers).await;
        let me = &peers[1];
        let ovn_ca = ca_of(&s.cluster).ovn_ca.unwrap().cert_pem;
        let shows_own = async || {
            me.round(&s.cluster).await.unwrap();
            let own = ovn_pin::load(&me.pki).unwrap().unwrap();
            assert_eq!(me.files().cert_pem.trim(), own.cert_pem.trim());
        };
        // 옮기기 전, 다른 노드(꺼짐)는 아직 아무것도 알리지 않는다. 앞서 있던 클러스터의 OVN CA가 낸 인증서가 남아 있다.
        let foreign = ClusterCa::generate_ovn("other").unwrap();
        let node_cert = std::fs::read_to_string(me.pki.join("node.crt")).unwrap();
        let (cert_pem, key_pem) = ovn_cert(&foreign, &node_cert, me.node).unwrap();
        let left = orbivisor_driver::ovn::TlsFiles {
            ca_pem: foreign.cert_pem.clone(),
            cert_pem,
            key_pem,
        };
        me.host.write_tls(&left).unwrap();
        shows_own().await;
        // 다른 노드는 아직 OVN CA의 인증서를 내민다.
        assert!(me.files().ca_pem.contains(ovn_ca.trim()));

        settle(&s, &peers).await;
        // 다른 노드가 꺼진 채 키 파일을 지웠다. 옛 CA를 다시 믿지는 않는다.
        std::fs::remove_file(me.pki.join("ovn.pem")).unwrap();
        shows_own().await;
        assert!(!me.files().ca_pem.contains(ovn_ca.trim()));
        // 깨진 인증서 파일
        std::fs::write(me.host.paths().etc.join("node.crt"), "garbage").unwrap();
        shows_own().await;
    }

    /// OVS를 잠깐 읽지 못해도 OVN TLS 단계를 알린다: 알리지 않으면 다른 노드가 이 노드를 세지 않고 옛 CA를 버린다.
    #[tokio::test]
    async fn an_unreadable_ovs_keeps_the_ovn_tls_state() {
        let (s, peers) = two_ovn_nodes().await;
        let f = &s.runner.fake;
        f.reply("ovn-controller --version", CmdOutput::ok(OVN_VERSION));
        f.reply("ovs-vsctl --version", CmdOutput::ok(OVS_VERSION));
        let list = "ovs-vsctl --format=json --columns=external_ids";
        f.reply(list, CmdOutput::fail(1, "database connection failed"));
        let stage = async || {
            s.agent.tick().await;
            s.agent.report.get().and_then(|r| r.ovn_tls)
        };
        assert!(stage().await.is_some());
        // chassis였던 적이 없으면 그대로 알리지 않는다.
        other_reports(&s.cluster, peers[0].node, None).await;
        assert!(stage().await.is_none());
    }

    /// CA를 교체하는 동안(둘 다 믿기 → 노드 인증서 바꾸기 → 새것만) 묶음에서 빠지는 노드가 없다. SDN을 지우면 올린 것도 지운다.
    #[tokio::test]
    async fn a_ca_rotation_never_shrinks_the_bundle() {
        use orbivisor_peer::pki::ClusterCa;
        let (s, peers) = two_ovn_nodes().await;
        all_know_pins(&s, &peers).await;
        settle(&s, &peers).await;
        let old = ca_of(&s.cluster).ca_cert_pem;
        let new = ClusterCa::generate("t").unwrap();
        let both = format!("{old}{}", new.cert_pem);
        let round = async || {
            for p in &peers {
                p.round(&s.cluster).await.unwrap();
                for (a, b) in [(0, 1), (1, 0)] {
                    assert!(accepts(&peers[a], &peers[b].files().cert_pem, &[]));
                }
            }
        };
        for p in &peers {
            std::fs::write(p.pki.join("ca.crt"), &both).unwrap();
            round().await;
        }
        for (p, name) in peers.iter().zip(["10.0.0.1", "10.0.0.2"]) {
            let names = orbivisor_peer::pki::cert_names(
                &std::fs::read_to_string(p.pki.join("node.crt")).unwrap(),
            )
            .unwrap();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            assert!(names.contains(&name), "{names:?}");
            replace_node_cert(p, issue_node_cert(&new, p.node, &names));
            round().await;
        }
        for p in &peers {
            std::fs::write(p.pki.join("ca.crt"), &new.cert_pem).unwrap();
            round().await;
        }
        let id = s.cluster.get_by_name::<SdnSpec>(SDN_NAME).unwrap().unwrap();
        s.cluster.delete::<SdnSpec>(id.id, None).await.unwrap();
        orbivisor_api::publish_ovn_pins(&s.cluster, peers[1].node, &peers[1].pki)
            .await
            .unwrap();
        let left = node_of(&s.cluster, peers[1].node).status.ovn_pins;
        assert!(left.is_empty());
    }

    /// 확인되지 않는 노드 하나만 빠지고, 뺀 노드는 묶음에서 사라진다. 이 노드를 아직 모르면 파일을 건드리지 않는다.
    #[tokio::test]
    async fn an_unproven_or_removed_node_leaves_the_bundle() {
        let (s, peers) = two_ovn_nodes().await;
        all_know_pins(&s, &peers).await;
        settle(&s, &peers).await;
        let theirs = peers[1].files().cert_pem;
        let mut n = node_of(&s.cluster, peers[1].node);
        // 남의 인증서를 바꿔 끼웠다.
        let fake = orbivisor_peer::pki::ovn_pin::generate(n.id, &["10.0.0.2".into()]).unwrap();
        n.status.ovn_pins[0].cert_pem = fake.cert_pem.clone();
        s.cluster
            .update_status::<NodeSpec>(n.id, &n.status)
            .await
            .unwrap();
        let nodes = s.cluster.list::<NodeSpec>().unwrap().1;
        let info = s
            .cluster
            .list::<orbivisor_types::cluster::ClusterSpec>()
            .unwrap()
            .1
            .remove(0);
        let (pins, problems) =
            orbivisor_api::trusted_ovn_pins(&nodes, &info.spec.ca_cert_pem, info.id);
        assert_eq!(pins.len(), 1);
        assert!(
            problems.len() == 1 && problems[0].contains("n2"),
            "{problems:?}"
        );
        peers[0].round(&s.cluster).await.unwrap();
        assert!(!accepts(&peers[0], &fake.cert_pem, &[]));
        // 그 노드가 다시 올리면 돌아온다.
        settle(&s, &peers).await;
        assert!(accepts(&peers[0], &theirs, &[]));
        s.cluster
            .delete::<NodeSpec>(peers[1].node, None)
            .await
            .unwrap();
        peers[0].round(&s.cluster).await.unwrap();
        assert!(!accepts(&peers[0], &theirs, &[]));
        // 이 노드가 목록에 없다(저장소가 뒤처짐): 파일 그대로
        let before = peers[0].files();
        s.cluster
            .delete::<NodeSpec>(peers[0].node, None)
            .await
            .unwrap();
        let err = orbivisor_api::ensure_ovn_tls(&s.cluster, &peers[0].host, peers[0].node);
        assert!(err.unwrap_err().contains("not known yet"));
        assert!(peers[0].files() == before);
    }

    /// 계획 79 전 판이 둔 노드 신원 키 사본은 OVS 그룹을 거절하는 노드에서도, SDN을 뗀 노드에서도 지운다(리뷰 2 I2).
    #[tokio::test]
    async fn the_old_node_key_copy_is_removed_even_when_refused() {
        let s = setup(false).await;
        let pki = orbivisor_peer::pki::NodeTls::load(&s.root.join("pki"))
            .unwrap()
            .unwrap();
        // SDN을 뗀 노드: 지우기만
        pki.save(&s.root.join("etc")).unwrap();
        assert!(orbivisor_api::remove_node_key_copy(&s.agent.host).unwrap());
        assert!(!s.root.join("etc/node.key").exists());
        assert!(!orbivisor_api::remove_node_key_copy(&s.agent.host).unwrap());

        // RHEL에서 OVS가 공용 그룹으로 도는 노드: 사본을 지운 뒤 거절한다.
        let paths = s.agent.host.paths().clone();
        std::fs::write(
            &paths.ovs_sysconfig,
            "OVS_USER_ID=\"openvswitch:hugetlbfs\"\n",
        )
        .unwrap();
        let rhel = OvnHost::new(
            Arc::new(FakeRunner::new()),
            paths,
            OvnOptions {
                any_os: true,
                distro: orbivisor_driver::distro::Distro::Rhel,
                ..OvnOptions::default()
            },
            TAG.into(),
        );
        pki.save(&s.root.join("etc")).unwrap();
        let err = orbivisor_api::ensure_ovn_tls(&s.cluster, &rhel, s.agent.node).unwrap_err();
        assert!(err.contains("hugetlbfs"), "{err}");
        assert!(!s.root.join("etc/node.key").exists());
    }
}
