//! SDN 경보 평가(계획 67 §11). 모든 SDN 조건은 리더가 평가한다. 입력은 Raft(노드 상태·`SdnStatus`·라우터·부하 분산기)와
//! 리더 OvnSync가 읽어 메모리에 둔 관찰([`SdnObservations`] — DGP `hosting-chassis`, SB `Service_Monitor`)이다.
//!
//! [`evaluate`]는 규칙 하나의 대상마다 [`SdnFinding`]을 낸다. `holds`가 `None`이면 지금은 알 수 없다(오프라인 노드의
//! chassis·physnet, 이번 임기의 관찰이 아직 없음) — 엔진은 단계를 그대로 둔다. SDN이 설정 전이거나 준비되지 않았으면
//! 대상이 없다(경보 없음). `sdn_gateway_failover`는 이벤트라 바뀐 라우터만 `holds: Some(true)`로 낸다.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use uuid::Uuid;

use super::{AlertCondition, AlertRuleSpec, AlertSubject, Severity, SubjectKind};
use crate::lb_proxy::{LbCertRef, ProxyPhase};
use crate::load_balancer::{LbMember, LoadBalancer, member_networks, member_nic};
use crate::metrics::{LbProxyTraffic, member_up};
use crate::network::Network;
use crate::node::Node;
use crate::router::Router;
use crate::sdn::{
    ChassisState, LockdownView, RaftRole, Sdn, SdnPhase, gateway_candidates, port_name,
};
use crate::vm::Vm;

/// `SdnSync.at`(유닉스 초)이 이만큼 넘게 낡으면 동기화가 멈춘 것으로 본다(펜싱으로 멈춤 포함).
pub const SYNC_STALE_SECS: u64 = 300;
/// 관찰이 이만큼(ms) 넘게 낡으면 관찰 조건을 모르는 것으로 본다(OvnSync가 OVN을 읽지 못하는 동안).
pub const OBSERVATION_STALE_MS: i64 = 120_000;

/// 리더 OvnSync가 OVN에서 읽은 것(같은 프로세스의 메모리 — Raft에 쓰지 않는다)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SdnObservations {
    /// 읽은 리더의 Raft 임기. 리더가 바뀌면 새 리더의 첫 관찰까지 관찰 조건을 평가하지 않는다.
    pub term: u64,
    /// 읽은 시각(유닉스 ms)
    pub at: i64,
    /// 라우터 id → 게이트웨이 포트를 가진 chassis 이름(노드 UUID 글, `status:hosting-chassis`가 있는 것만)
    pub hosting: BTreeMap<Uuid, String>,
    /// SB `Service_Monitor` 행
    pub monitors: Vec<MonitorObservation>,
}

/// SB `Service_Monitor` 행 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorObservation {
    pub logical_port: String,
    pub port: u16,
    /// `tcp`·`udp`(비면 tcp로 본다)
    pub protocol: String,
    /// `online`·`offline`·`error`, 아직 없으면 빈 글
    pub status: String,
}

/// 평가 입력
pub struct SdnInputs<'a> {
    pub sdn: Option<&'a Sdn>,
    pub nodes: &'a [Node],
    pub networks: &'a [Network],
    pub routers: &'a [Router],
    pub load_balancers: &'a [LoadBalancer],
    pub vms: &'a [Vm],
    /// 부하 분산기에 붙은 인증서들(이미 받은 것만)
    pub lb_certificates: &'a [LbCertExpiry],
    /// 노드들의 프록시가 본 것(없으면 `proxy` 방식의 멤버와 답을 모른다)
    pub lb_proxies: Option<&'a [LbProxyTraffic]>,
    /// 지금 임기의 마지막 관찰(없으면 관찰 조건을 모른다)
    pub observed: Option<&'a SdnObservations>,
    /// 같은 임기의 그 앞 관찰(`sdn_gateway_failover`가 견준다. 없으면 견주지 않는다)
    pub previous: Option<&'a SdnObservations>,
    /// 지금(유닉스 ms)
    pub now_ms: i64,
}

/// 부하 분산기에 붙은 인증서 하나가 끝나는 때
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LbCertExpiry {
    pub certificate: LbCertRef,
    /// 인증서의 첫 도메인
    pub domain: String,
    /// 유닉스 초
    pub not_after: i64,
}

/// 대상 하나를 본 결과
#[derive(Debug, Clone, PartialEq)]
pub struct SdnFinding {
    pub subject: AlertSubject,
    /// 참·거짓, 모르면 `None`
    pub holds: Option<bool>,
    /// 알림 문구에 붙일 까닭(참일 때)
    pub detail: Option<String>,
}

impl SdnFinding {
    fn new(subject: AlertSubject, holds: Option<bool>, detail: Option<String>) -> Self {
        let detail = if holds == Some(true) { detail } else { None };
        Self {
            subject,
            holds,
            detail,
        }
    }
}

/// 규칙 `rule`(SDN 조건)의 대상마다 본 결과. SDN 조건이 아니거나 SDN이 준비되지 않았으면 빈 목록이다.
pub fn evaluate(rule: &AlertRuleSpec, inputs: &SdnInputs) -> Vec<SdnFinding> {
    // 자동 관리 실패(계획 92)는 첫 세우기 중에도 본다.
    if rule.condition == AlertCondition::SdnAutoFailed {
        let mut out = inputs
            .sdn
            .map(|s| auto_failed(s, inputs.nodes, inputs.now_ms))
            .unwrap_or_default();
        out.retain(|f| rule.applies_to_node(&f.subject.name));
        return out;
    }
    let Some(sdn) = inputs
        .sdn
        .filter(|s| s.status.phase == SdnPhase::Ready && !s.status.centrals.is_empty())
    else {
        return Vec::new();
    };
    // 관찰은 지금 임기의 것이고 낡지 않았을 때만 쓴다.
    let observed = inputs
        .observed
        .filter(|o| inputs.now_ms.saturating_sub(o.at) <= OBSERVATION_STALE_MS);
    let mut out = match &rule.condition {
        AlertCondition::SdnQuorumLost => vec![quorum_lost(sdn, inputs.nodes)],
        AlertCondition::SdnCentralDown => central_down(sdn, inputs.nodes),
        AlertCondition::SdnChassisDown => chassis_down(inputs.nodes),
        AlertCondition::SdnGatewayUnavailable => gateway_unavailable(inputs),
        AlertCondition::SdnGatewayFailover => gateway_failover(inputs, observed),
        AlertCondition::SdnSyncFailed => vec![sync_failed(sdn, inputs)],
        AlertCondition::SdnPhysnetNotReady => physnet_not_ready(inputs.nodes),
        AlertCondition::SdnLbMemberDown => lb_member_down(inputs, observed, false),
        AlertCondition::SdnLbNoMembers => lb_member_down(inputs, observed, true),
        AlertCondition::SdnLbAutoscaleMax => lb_autoscale_max(inputs),
        AlertCondition::SdnLbCertificateExpiring { days } => lb_certificate_expiring(inputs, *days),
        AlertCondition::SdnLbServerErrors { percent } => lb_server_errors(inputs, *percent),
        _ => Vec::new(),
    };
    // 노드 거르기는 대상이 노드인 조건만 받는다(규칙 검증).
    out.retain(|f| f.subject.kind != SubjectKind::Node || rule.applies_to_node(&f.subject.name));
    out
}

fn node_subject(n: &Node) -> AlertSubject {
    AlertSubject {
        kind: SubjectKind::Node,
        id: n.id,
        name: n.name.clone(),
        node: Some(n.name.clone()),
        port: None,
        component: None,
    }
}

fn sdn_subject(sdn: &Sdn) -> AlertSubject {
    AlertSubject {
        kind: SubjectKind::Sdn,
        id: sdn.id,
        name: sdn.name.clone(),
        node: None,
        port: None,
        component: None,
    }
}

fn role_name(r: RaftRole) -> &'static str {
    match r {
        RaftRole::Leader => "leader",
        RaftRole::Follower => "follower",
        RaftRole::Candidate => "candidate",
        RaftRole::Joining => "joining",
        RaftRole::Down => "down",
        RaftRole::Unknown => "unknown",
    }
}

/// 중앙 노드의 (NB, SB) 역할. 알리지 않았으면 `down`이고, 오프라인이면 `None`(모름)이다 — 오프라인 노드의 보고는
/// 낡았고, orbivisord가 내려가도(롤링 재시작) OVN 중앙(`orbivisor-ovn-nb`·`sb`)은 따로 돈다. 노드가 정말 죽었으면
/// `node_offline`·`sdn_central_down`이 알린다.
type Roles = Option<(RaftRole, RaftRole)>;

fn roles(sdn: &Sdn, nodes: &[Node]) -> Vec<(String, Roles)> {
    sdn.status
        .centrals
        .iter()
        .map(|c| {
            let node = nodes.iter().find(|n| n.id == c.node);
            let name = node.map_or_else(|| c.node.to_string(), |n| n.name.clone());
            let roles = match node {
                Some(n) if !n.status.online => None,
                _ => Some(
                    node.and_then(|n| n.status.sdn.as_ref()?.central)
                        .map_or((RaftRole::Down, RaftRole::Down), |h| (h.nb, h.sb)),
                ),
            };
            (name, roles)
        })
        .collect()
}

/// 정족수: DB(NB·SB)마다 모르는 중앙을 모두 살아 있는 멤버로 쳐도 과반이 아니거나, 모르는 중앙 없이 리더가 없으면
/// 잃음이다. 알리는 중앙만으로 리더가 있고 과반이면 그대로다. 그 사이(모르는 중앙에 달렸다)는 모름이다.
fn quorum_lost(sdn: &Sdn, nodes: &[Node]) -> SdnFinding {
    let roles = roles(sdn, nodes);
    let total = roles.len();
    let unknown = roles.iter().filter(|r| r.1.is_none()).count();
    let mut why = Vec::new();
    let mut known = true;
    for (db, pick) in [
        ("NB", (|h: (RaftRole, RaftRole)| h.0) as fn(_) -> RaftRole),
        ("SB", |h| h.1),
    ] {
        let role = |r: &(String, Roles)| r.1.map(pick);
        let leaders = roles
            .iter()
            .filter(|r| role(r) == Some(RaftRole::Leader))
            .count();
        let members = roles
            .iter()
            .filter(|r| matches!(role(r), Some(RaftRole::Leader | RaftRole::Follower)))
            .count();
        let lost = (members + unknown) * 2 <= total || (unknown == 0 && leaders == 0);
        if lost {
            let detail: Vec<String> = roles
                .iter()
                .map(|r| match role(r) {
                    Some(x) => format!("{} {}", r.0, role_name(x)),
                    None => format!("{} unknown (node offline)", r.0),
                })
                .collect();
            why.push(format!(
                "{db}: {members} of {total} centrals in the cluster{} ({})",
                if leaders == 0 { ", no leader" } else { "" },
                detail.join(", ")
            ));
        } else if leaders == 0 || members * 2 <= total {
            known = false;
        }
    }
    let holds = if !why.is_empty() {
        Some(true)
    } else {
        known.then_some(false)
    };
    SdnFinding::new(
        sdn_subject(sdn),
        holds,
        Some(format!(
            "The OVN central quorum is lost: {}",
            why.join("; ")
        )),
    )
}

fn central_down(sdn: &Sdn, nodes: &[Node]) -> Vec<SdnFinding> {
    sdn.status
        .centrals
        .iter()
        .filter_map(|c| nodes.iter().find(|n| n.id == c.node))
        .map(|n| {
            let why = if !n.status.online {
                Some("the node is offline".to_string())
            } else {
                match n.status.sdn.as_ref().and_then(|s| s.central) {
                    None => Some("the node reports no central state".to_string()),
                    Some(h) => {
                        let bad = |r: RaftRole| matches!(r, RaftRole::Down | RaftRole::Candidate);
                        (bad(h.nb) || bad(h.sb))
                            .then(|| format!("NB {}, SB {}", role_name(h.nb), role_name(h.sb)))
                    }
                }
            };
            SdnFinding::new(
                node_subject(n),
                Some(why.is_some()),
                why.map(|w| format!("OVN central {} is down: {w}", n.name)),
            )
        })
        .collect()
}

fn chassis_down(nodes: &[Node]) -> Vec<SdnFinding> {
    nodes
        .iter()
        .filter(|n| !n.spec.witness)
        .filter_map(|n| {
            let s = n.status.sdn.as_ref()?;
            if matches!(s.chassis, ChassisState::Missing | ChassisState::Unknown) {
                return None;
            }
            // 오프라인 노드의 보고는 낡았다(그 노드는 `node_offline`이 알린다).
            let holds = n.status.online.then_some(matches!(
                s.chassis,
                ChassisState::Down | ChassisState::Configuring
            ));
            let state = match s.chassis {
                ChassisState::Down => "ovn-controller is not running",
                _ => "the chassis is not connected to the southbound DB",
            };
            let mut detail = format!("OVN chassis {} is down: {state}", n.name);
            if let Some(e) = &s.error {
                detail.push_str(&format!(" ({e})"));
            }
            Some(SdnFinding::new(node_subject(n), holds, Some(detail)))
        })
        .collect()
}

/// 자동 관리의 노드 일 기록마다(계획 92 §6.4): 두 번 넘게 실패했거나 멈췄으면 참. 자동 관리가 없으면 대상이 없고, 오프라인
/// 노드는 모른다(그 노드는 `node_offline`이 알린다). 지운 노드의 기록은 대상이 아니다.
fn auto_failed(sdn: &Sdn, nodes: &[Node], now_ms: i64) -> Vec<SdnFinding> {
    if sdn.spec.auto.is_none() {
        return Vec::new();
    }
    let Some(state) = &sdn.status.auto else {
        return Vec::new();
    };
    let now = u64::try_from(now_ms / 1000).unwrap_or(0);
    state
        .nodes
        .iter()
        .filter_map(|(id, r)| {
            let n = nodes.iter().find(|n| n.id == *id)?;
            let holds = n.status.online.then_some(r.attempts >= 2 || r.blocked);
            let why = r.last_error.as_deref().unwrap_or("unknown error");
            let retry = match r.role {
                crate::sdn::AutoRole::Init => format!("orbivisorctl sdn init {}", n.name),
                crate::sdn::AutoRole::Central => format!("orbivisorctl sdn central add {}", n.name),
                crate::sdn::AutoRole::Chassis => {
                    format!("orbivisorctl sdn chassis install {}", n.name)
                }
            };
            let detail = if r.blocked {
                format!(
                    "SDN (OVN) automatic setup on {} stopped: {why}; fix it and run `{retry}`",
                    n.name
                )
            } else {
                let next = r
                    .next_at
                    .map(|t| format!(", next try in {}m", t.saturating_sub(now).div_ceil(60)))
                    .unwrap_or_default();
                format!(
                    "SDN (OVN) automatic setup on {} keeps failing (attempt {}{next}): {why}",
                    n.name, r.attempts
                )
            };
            Some(SdnFinding::new(node_subject(n), holds, Some(detail)))
        })
        .collect()
}

fn router_subject(r: &Router) -> AlertSubject {
    AlertSubject {
        kind: SubjectKind::Router,
        id: r.id,
        name: r.name.clone(),
        node: None,
        port: None,
        component: None,
    }
}

/// 노드 UUID 글 → 노드 이름(모르면 그 글)
fn node_name(nodes: &[Node], chassis: &str) -> String {
    nodes
        .iter()
        .find(|n| n.id.to_string() == chassis)
        .map_or_else(|| chassis.to_string(), |n| n.name.clone())
}

fn gateway_unavailable(inputs: &SdnInputs) -> Vec<SdnFinding> {
    inputs
        .routers
        .iter()
        .filter_map(|r| {
            let ext = r.spec.external.as_ref()?;
            let physnet = inputs
                .networks
                .iter()
                .find(|n| n.name == ext.network)?
                .spec
                .physnet()?;
            let candidates = gateway_candidates(inputs.nodes, physnet);
            let why = if candidates.is_empty() {
                Some(format!("no gateway node has physnet {physnet} ready"))
            } else {
                let online = candidates
                    .iter()
                    .any(|(id, _)| inputs.nodes.iter().any(|n| n.id == *id && n.status.online));
                (!online).then(|| {
                    let names: Vec<String> = candidates
                        .iter()
                        .map(|(id, _)| node_name(inputs.nodes, &id.to_string()))
                        .collect();
                    format!("all gateway candidates are offline ({})", names.join(", "))
                })
            };
            Some(SdnFinding::new(
                router_subject(r),
                Some(why.is_some()),
                why.map(|w| format!("Router {} has no gateway to {}: {w}", r.name, ext.network)),
            ))
        })
        .collect()
}

fn gateway_failover(inputs: &SdnInputs, observed: Option<&SdnObservations>) -> Vec<SdnFinding> {
    let (Some(now), Some(before)) = (observed, inputs.previous) else {
        return Vec::new();
    };
    if now.term != before.term || now.at == before.at {
        return Vec::new();
    }
    inputs
        .routers
        .iter()
        .filter_map(|r| {
            let (old, new) = (before.hosting.get(&r.id)?, now.hosting.get(&r.id)?);
            (old != new).then(|| {
                let (old, new) = (node_name(inputs.nodes, old), node_name(inputs.nodes, new));
                SdnFinding::new(
                    router_subject(r),
                    Some(true),
                    Some(format!(
                        "The gateway of router {} moved from {old} to {new}",
                        r.name
                    )),
                )
            })
        })
        .collect()
}

fn sync_failed(sdn: &Sdn, inputs: &SdnInputs) -> SdnFinding {
    let mut why = Vec::new();
    let now_secs = u64::try_from(inputs.now_ms / 1000).unwrap_or(0);
    // 기록이 없으면(한 번도 맞추지 않음) 언제부터인지 모르므로 보지 않는다.
    if let Some(sync) = &sdn.status.sync {
        if let Some(e) = &sync.error {
            why.push(format!("the last sync failed: {e}"));
        } else if now_secs.saturating_sub(sync.at) > SYNC_STALE_SECS {
            why.push(format!(
                "no sync for {} s (the leader may be fenced)",
                now_secs.saturating_sub(sync.at)
            ));
        }
        if !sync.failed.is_empty() {
            why.push(format!("failed batches: {}", sync.failed.join("; ")));
        }
    }
    // 잠금(§10.5): 모든 중앙이 바뀐 뒤 노드가 표를 맞추지 못했다.
    if sdn.spec.lockdown
        && let Some(view) = LockdownView::new(sdn, inputs.nodes)
        && !view.pending
        && sdn
            .status
            .centrals
            .iter()
            .all(|c| view.applied.contains(&c.node))
    {
        let online: BTreeSet<Uuid> = inputs
            .nodes
            .iter()
            .filter(|n| n.status.online)
            .map(|n| n.id)
            .collect();
        let bad: Vec<String> = view
            .nodes
            .iter()
            .filter(|n| online.contains(&n.node) && !n.firewall)
            .map(|n| match &n.error {
                Some(e) => format!("{} ({e})", n.name),
                None => n.name.clone(),
            })
            .collect();
        if !bad.is_empty() {
            why.push(format!(
                "the OVN allow-list is not applied on {}",
                bad.join(", ")
            ));
        }
    }
    SdnFinding::new(
        sdn_subject(sdn),
        Some(!why.is_empty()),
        Some(format!("OVN sync is failing: {}", why.join("; "))),
    )
}

fn physnet_not_ready(nodes: &[Node]) -> Vec<SdnFinding> {
    nodes
        .iter()
        .filter(|n| !n.spec.witness)
        .filter_map(|n| {
            let s = n.status.sdn.as_ref()?;
            // 설정한 physnet도 옮기기 다리도 없는 노드는 대상이 아니다.
            let configured = n.spec.sdn.as_ref().is_some_and(|c| !c.physnets.is_empty());
            if !configured && s.physnets.is_empty() {
                return None;
            }
            let bad: Vec<String> = s
                .physnets
                .iter()
                .filter(|p| !p.ready)
                .map(|p| match &p.error {
                    Some(e) => format!("{} ({e})", p.name),
                    None => p.name.clone(),
                })
                .collect();
            let holds = n.status.online.then_some(!bad.is_empty());
            Some(SdnFinding::new(
                node_subject(n),
                holds,
                Some(format!(
                    "physnets not ready on {}: {}",
                    n.name,
                    bad.join(", ")
                )),
            ))
        })
        .collect()
}

fn lb_subject(lb: &LoadBalancer) -> AlertSubject {
    AlertSubject {
        kind: SubjectKind::LoadBalancer,
        id: lb.id,
        name: lb.name.clone(),
        node: None,
        port: None,
        component: None,
    }
}

/// 죽은 대상. `all`이면 대상이 모두 죽은 리스너만 본다(검사하지 못하는 주소 대상이 있는 리스너는 모두 죽었다고 보지 않는다).
fn lb_member_down(
    inputs: &SdnInputs,
    observed: Option<&SdnObservations>,
    all: bool,
) -> Vec<SdnFinding> {
    inputs
        .load_balancers
        .iter()
        .filter_map(|lb| {
            let spec = lb.front_spec();
            let listeners: Vec<_> = spec
                .listeners
                .iter()
                .filter(|l| l.health.is_some() && l.members.iter().any(|m| m.nic().is_some()))
                .collect();
            let behind = proxied_members_down(inputs, lb, all);
            if listeners.is_empty() && behind.is_none() {
                return None;
            }
            let subject = lb_subject(lb);
            // 프록시들이 답하지 않아도 OVN은 죽은 프록시를 본다.
            let unknown = behind == Some(None);
            let mut down = behind.flatten().unwrap_or_default();
            let Some(obs) = observed else {
                return Some(SdnFinding::new(subject, None, None));
            };
            for l in listeners {
                let proto = l.protocol.as_str();
                let dead: Vec<String> = l
                    .members
                    .iter()
                    .filter_map(|m| {
                        let (vm, mac) = m.nic()?;
                        let lport = port_name(vm, mac);
                        let seen = obs.monitors.iter().find(|o| {
                            o.logical_port == lport
                                && o.port == m.port
                                && (o.protocol == proto
                                    || (o.protocol.is_empty() && proto == "tcp"))
                        })?;
                        if !matches!(seen.status.as_str(), "offline" | "error") {
                            return None;
                        }
                        let name = inputs
                            .vms
                            .iter()
                            .find(|v| v.id == vm)
                            .map_or_else(|| vm.to_string(), |v| v.name.clone());
                        Some(format!(
                            "{name}:{} ({proto}/{}) {}",
                            m.port, l.port, seen.status
                        ))
                    })
                    .collect();
                if !all {
                    down.extend(dead);
                } else if dead.len() == l.members.len() {
                    down.push(format!("{proto}/{}", l.port));
                }
            }
            let what = if all {
                "no live members on"
            } else {
                "members down:"
            };
            Some(SdnFinding::new(
                subject,
                (!down.is_empty() || !unknown).then_some(!down.is_empty()),
                Some(format!(
                    "Load balancer {} has {what} {}",
                    lb.name,
                    down.join(", ")
                )),
            ))
        })
        .collect()
}

/// 프록시 뒤의 멤버 가운데 죽은 것(`all`이면 살아 있는 멤버가 없는 리스너와 규칙). 프록시가 나누지 않거나 검사하는 멤버가 없으면
/// 바깥이 `None`, 답하지 않은 프록시가 있어 정할 수 없으면 안이 `None`이다.
fn proxied_members_down(
    inputs: &SdnInputs,
    lb: &LoadBalancer,
    all: bool,
) -> Option<Option<Vec<String>>> {
    lb.status.proxy.as_ref().filter(|p| p.serving)?;
    let spec = lb.effective_spec();
    spec.proxy.as_ref()?;
    let mut lists: Vec<(u16, Option<u32>, &[LbMember])> = Vec::new();
    for l in spec.listeners.iter().filter(|l| l.health.is_some()) {
        lists.push((l.port, None, &l.members));
        let rules = l.http.iter().flat_map(|h| &h.rules).zip(1u32..);
        lists.extend(rules.map(|(r, n)| (l.port, Some(n), r.members.as_slice())));
    }
    lists.retain(|(.., members)| !members.is_empty());
    if lists.is_empty() {
        return None;
    }
    let seen = inputs.lb_proxies.unwrap_or_default();
    let complete = all_proxies_answered(lb, seen);
    let near = member_networks(inputs.routers, &lb.spec.network);
    let mut down = Vec::new();
    for (port, rule, members) in lists {
        let place = match rule {
            Some(n) => format!("tcp/{port} rule {n}"),
            None => format!("tcp/{port}"),
        };
        // 주소를 찾지 못했거나 닿지 않는 네트워크에 있는 멤버는 프록시에 없다.
        let there: Vec<_> = (members.iter())
            .filter_map(|m| match m.nic() {
                Some((vm, mac)) => {
                    let nic = member_nic(inputs.vms, vm, mac)?;
                    near.contains(nic.network.as_str()).then_some((m, nic.ip))
                }
                None => Some((m, m.ip?)),
            })
            .collect();
        let up = |&(m, ip): &(&LbMember, _)| member_up(seen, lb.id, port, rule, (ip, m.port));
        // 답하지 않은 프록시에는 닿는 멤버일 수 있다.
        let sure = if all {
            there.iter().any(|m| up(m) == Some(true))
        } else {
            there.iter().all(|m| up(m) == Some(true))
        };
        if !complete && !sure {
            return Some(None);
        }
        let dead: Vec<String> = (there.iter())
            .filter(|m| up(m) == Some(false))
            .map(|&(m, ip)| {
                let vm = inputs.vms.iter().find(|v| Some(v.id) == m.vm);
                let name = vm.map_or_else(|| ip.to_string(), |v| v.name.clone());
                format!("{name}:{} ({place}) offline", m.port)
            })
            .collect();
        if !all {
            down.extend(dead);
        } else if !dead.is_empty() && dead.len() == there.len() {
            down.push(place);
        }
    }
    Some(Some(down))
}

/// VIP 뒤의 프록시가 모두 답했다.
fn all_proxies_answered(lb: &LoadBalancer, seen: &[LbProxyTraffic]) -> bool {
    let mut vms = lb.status.proxy.iter().flat_map(|p| &p.vms);
    seen.iter().any(|t| t.lb == lb.id)
        && vms.all(|p| p.phase != ProxyPhase::InService || seen.iter().any(|t| t.vm == p.vm))
}

/// 5xx 비율을 보기 시작하는 답의 수. 적으면 하나의 실패가 큰 비율이 된다.
const MIN_ANSWERS: f64 = 20.0;

/// HTTP 리스너가 있는 `proxy` 방식의 부하 분산기마다 하나(계획 178-4)
fn lb_server_errors(inputs: &SdnInputs, percent: u8) -> Vec<SdnFinding> {
    (inputs.load_balancers.iter())
        .filter(|lb| {
            lb.spec.proxy.is_some() && lb.spec.listeners.iter().any(|l| l.http.is_some())
        })
        .map(|lb| {
            let seen: Vec<_> = (inputs.lb_proxies.unwrap_or_default().iter())
                .filter(|t| t.lb == lb.id)
                .collect();
            // 프록시가 말한 수를 믿지 않는다(넘치지 않게 실수로 더한다).
            let sum = |f: fn(&LbProxyTraffic) -> u64| seen.iter().map(|t| f(t) as f64).sum::<f64>();
            let (answers, errors) = (sum(|t| t.answers), sum(|t| t.errors));
            // 못 본 프록시나 못 본 때가 있으면 낮다고 정하지 않는다.
            let sure = seen.iter().all(|t| t.whole)
                && all_proxies_answered(lb, inputs.lb_proxies.unwrap_or_default());
            let high = answers >= MIN_ANSWERS && errors * 100.0 >= f64::from(percent) * answers;
            SdnFinding::new(
                lb_subject(lb),
                (high || sure).then_some(high),
                Some(format!(
                    "Load balancer {} answered {errors} of {answers} requests with a 5xx error in the last 5 minutes",
                    lb.name
                )),
            )
        })
        .collect()
}

/// 자동 확장이 최대 수인데 늘리기 조건이 이어진 부하 분산기(리더가 상태에 적은 `capped_since`)
fn lb_autoscale_max(inputs: &SdnInputs) -> Vec<SdnFinding> {
    inputs
        .load_balancers
        .iter()
        .filter_map(|lb| {
            let cfg = lb.spec.autoscale.as_ref().filter(|a| a.enabled)?;
            let capped = lb
                .status
                .autoscale
                .as_ref()
                .is_some_and(|s| s.capped_since.is_some());
            Some(SdnFinding::new(
                lb_subject(lb),
                Some(capped),
                Some(format!(
                    "Load balancer {} is still busy with the most clones allowed ({})",
                    lb.name, cfg.max_clones
                )),
            ))
        })
        .collect()
}

/// TLS 리스너가 있는 부하 분산기마다 하나(계획 178-3). 문구에는 인증서의 이름 대신 도메인을 적는다: 부하 분산기를 보는 사람이
/// 인증서는 볼 수 없을 수 있다. 아직 받지 않은 인증서는 세지 않는다.
fn lb_certificate_expiring(inputs: &SdnInputs, days: u16) -> Vec<SdnFinding> {
    let mut out = Vec::new();
    for lb in inputs.load_balancers {
        let tls = lb.spec.listeners.iter().filter_map(|l| l.tls.as_ref());
        let used: HashSet<LbCertRef> = tls.flat_map(|t| t.certificates.clone()).collect();
        if used.is_empty() {
            continue;
        }
        let expiring: Vec<String> = inputs
            .lb_certificates
            .iter()
            .filter(|c| used.contains(&c.certificate))
            .filter_map(|c| {
                let left = (c.not_after - inputs.now_ms / 1000).div_euclid(86_400);
                match left {
                    ..0 => Some(format!("{} has expired", c.domain)),
                    l if l < i64::from(days) => Some(format!("{} expires in {l} day(s)", c.domain)),
                    _ => None,
                }
            })
            .collect();
        out.push(SdnFinding::new(
            lb_subject(lb),
            Some(!expiring.is_empty()),
            Some(format!(
                "Certificates of load balancer {}: {}",
                lb.name,
                expiring.join(", ")
            )),
        ));
    }
    out
}

/// "SDN 경보 켜기"(§11)의 권하는 규칙: (이름, 스펙). 대상은 `targets`다.
pub fn default_rules(targets: &[String]) -> Vec<(&'static str, AlertRuleSpec)> {
    let rule = |condition, severity, for_secs| AlertRuleSpec {
        enabled: true,
        condition,
        for_secs,
        severity,
        targets: targets.to_vec(),
        repeat_secs: super::DEFAULT_REPEAT_SECS,
        send_resolved: true,
        nodes: Vec::new(),
        vms: Vec::new(),
    };
    vec![
        (
            "sdn-quorum-lost",
            rule(AlertCondition::SdnQuorumLost, Severity::Critical, 0),
        ),
        (
            "sdn-central-down",
            rule(AlertCondition::SdnCentralDown, Severity::Warning, 60),
        ),
        (
            "sdn-chassis-down",
            rule(AlertCondition::SdnChassisDown, Severity::Warning, 60),
        ),
        (
            "sdn-gateway-unavailable",
            rule(
                AlertCondition::SdnGatewayUnavailable,
                Severity::Critical,
                30,
            ),
        ),
        (
            "sdn-gateway-failover",
            rule(AlertCondition::SdnGatewayFailover, Severity::Info, 0),
        ),
        (
            "sdn-sync-failed",
            rule(AlertCondition::SdnSyncFailed, Severity::Warning, 120),
        ),
        (
            "sdn-physnet-not-ready",
            rule(AlertCondition::SdnPhysnetNotReady, Severity::Warning, 60),
        ),
        (
            "sdn-lb-member-down",
            rule(AlertCondition::SdnLbMemberDown, Severity::Warning, 30),
        ),
        (
            "sdn-lb-no-members",
            rule(AlertCondition::SdnLbNoMembers, Severity::Critical, 30),
        ),
        (
            "sdn-lb-autoscale-max",
            rule(AlertCondition::SdnLbAutoscaleMax, Severity::Warning, 0),
        ),
        (
            "sdn-lb-certificate-expiring",
            rule(
                AlertCondition::SdnLbCertificateExpiring { days: 14 },
                Severity::Warning,
                0,
            ),
        ),
        (
            "sdn-lb-server-errors",
            rule(
                AlertCondition::SdnLbServerErrors { percent: 5 },
                Severity::Warning,
                60,
            ),
        ),
    ]
}

/// 기본 안전 규칙(계획 79 [`super::default_safety_rules`])이 같은 조건을 맡는 권하는 규칙: (권하는 이름, 기본 규칙 이름). 그
/// 기본 규칙이 있으면 권하는 쪽은 만들지 않는다 — 같은 사건에 경보가 두 벌 울린다. 앞 판이 이미 만든 것은 리더 경보 엔진이
/// 걷는다(권하는 그대로일 때만 — 대상은 기본 규칙에 옮긴다).
pub const COVERED_BY_DEFAULT: &[(&str, &str)] = &[("sdn-quorum-lost", "default-sdn-quorum-lost")];

#[cfg(test)]
mod tests;
