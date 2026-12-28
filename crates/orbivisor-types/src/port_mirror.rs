//! 포트 미러링(계획 183): VM NIC가 보내고 받은 패킷을 센서 VM의 NIC나 외부 수집기로 복사한다. 여기에는 자료형과, 이 노드에
//! 둘 장치·필터의 셈(순수 함수)만 있다. 출발 범위는 흐름 관측(계획 89)과 같고 늘 다시 셈한다.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::flow_watch::{FlowWatchError, FlowWatchScope, NicRef, World, scope_nics};
use crate::network::{Network, tap_name};
use crate::node::Node;
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::vm::{MacAddr, NicSpec, Vm, VmPhase};

/// 미러 수 상한
pub const MAX_PORT_MIRRORS: usize = 32;
/// 미러 하나가 복사하는 NIC 수 상한(넘은 것은 상태에 알린다)
pub const MAX_MIRROR_NICS: usize = 256;
/// NIC 하나에 거는 미러 수 상한(필터 우선순위 자리 수)
pub const MAX_MIRRORS_PER_NIC: usize = 4;
/// 한도의 기본값(Mbit/s)
pub const DEFAULT_LIMIT_MBPS: u32 = 1_000;
/// 한도의 상한(Mbit/s)
pub const MAX_LIMIT_MBPS: u32 = 100_000;
/// ERSPAN 세션 번호의 상한(10비트)
pub const MAX_ERSPAN_ID: u32 = 1_023;
/// 미러 필터의 첫 tc 우선순위. 속도 제한([`crate::qos::TC_PREF`])보다 앞이어야 한도를 넘어 버려지는 패킷도 보인다.
pub const MIRROR_TC_PREF: u32 = 49_100;
/// 미러가 쓰는 VNI는 위에서부터 고른다(사람은 대개 작은 수를 쓴다).
const TOP_VNI: u32 = 0xff_ffff;

/// 포트 미러링 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PortMirrorSpec {
    /// 무엇을 복사하나(칸 하나만 — 흐름 관측의 범위와 같다)
    pub source: FlowWatchScope,
    /// VM 하나를 고른 때(`source.vms`가 하나) 그 VM의 이 NIC만
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default, value_type = String))]
    pub source_mac: Option<MacAddr>,
    #[serde(default)]
    pub direction: MirrorDirection,
    pub destination: MirrorDestination,
    /// 노드마다 이 미러가 내보내는 양의 상한(Mbit/s). 넘은 복사본은 버린다(원본은 그대로 지나간다).
    #[serde(default = "default_limit")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 1000, minimum = 1, maximum = 100000)
    )]
    pub limit_mbps: u32,
    /// 이 시각(유닉스 초)까지. 없으면 지울 때까지.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub until: Option<u64>,
    /// 노드 사이로 복사본을 나르는 VXLAN의 식별자. 서버가 정한다(요청의 값은 버린다).
    #[serde(default)]
    pub vni: u32,
}

fn default_limit() -> u32 {
    DEFAULT_LIMIT_MBPS
}

impl ResourceSpec for PortMirrorSpec {
    const KIND: Kind = Kind::PortMirror;
    type Status = PortMirrorStatus;
}

pub type PortMirror = Resource<PortMirrorSpec, PortMirrorStatus>;

/// 노드마다의 상태는 `NodeStatus.mirrors`에 있다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct PortMirrorStatus {}

/// VM에서 본 방향
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MirrorDirection {
    #[default]
    Both,
    /// VM이 보낸 것
    Out,
    /// VM이 받은 것
    In,
}

/// 복사본이 가는 곳
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case", tag = "kind", deny_unknown_fields)]
pub enum MirrorDestination {
    /// 센서 VM의 NIC
    Vm {
        vm: Uuid,
        #[cfg_attr(feature = "openapi", schema(value_type = String))]
        mac: MacAddr,
    },
    /// 외부 수집기(IPv4). 평문 터널이다.
    Collector {
        #[cfg_attr(feature = "openapi", schema(value_type = String))]
        address: IpAddr,
        #[serde(default)]
        protocol: MirrorProtocol,
        /// ERSPAN 세션 번호(1~1023)나 GRE 키
        id: u32,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MirrorProtocol {
    /// ERSPAN II형
    #[default]
    Erspan,
    /// ERSPAN III형
    Erspan3,
    Gre,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PortMirrorError {
    #[error("source: {0}")]
    Source(#[from] FlowWatchError),
    #[error("source_mac needs exactly one VM in source.vms")]
    MacWithoutVm,
    #[error("limit_mbps must be 1-{MAX_LIMIT_MBPS}")]
    Limit,
    #[error("until must be in the future")]
    UntilPast,
    #[error(
        "destination.address must be a unicast IPv4 address other than loopback, link-local and reserved ones"
    )]
    Address,
    #[error("destination.id must be 1-{MAX_ERSPAN_ID} for ERSPAN and at least 1 for GRE")]
    Id,
    #[error("the source and the destination are the same NIC")]
    SameNic,
}

impl PortMirrorSpec {
    /// 모양 검사(시각과 무관한 것)
    pub fn validate(&self) -> Result<(), PortMirrorError> {
        self.source.validate()?;
        if self.source_mac.is_some() && self.source.vms.len() != 1 {
            return Err(PortMirrorError::MacWithoutVm);
        }
        if !(1..=MAX_LIMIT_MBPS).contains(&self.limit_mbps) {
            return Err(PortMirrorError::Limit);
        }
        match &self.destination {
            MirrorDestination::Vm { vm, mac } => {
                if self.source.vms == [*vm] && self.source_mac == Some(*mac) {
                    return Err(PortMirrorError::SameNic);
                }
            }
            MirrorDestination::Collector {
                address,
                protocol,
                id,
            } => {
                if !usable_collector(*address) {
                    return Err(PortMirrorError::Address);
                }
                let max = match protocol {
                    MirrorProtocol::Gre => u32::MAX,
                    MirrorProtocol::Erspan | MirrorProtocol::Erspan3 => MAX_ERSPAN_ID,
                };
                if !(1..=max).contains(id) {
                    return Err(PortMirrorError::Id);
                }
            }
        }
        Ok(())
    }

    /// `now`(유닉스 초)에 끝났나
    pub fn expired(&self, now: u64) -> bool {
        self.until.is_some_and(|t| now >= t)
    }
}

/// IPv6는 받지 않는다: 커널의 IPv6 GRE는 물리망 MTU를 넘는 복사본을 조각내지 않고 버려, 큰 패킷만 빠진 미러가 된다.
fn usable_collector(ip: IpAddr) -> bool {
    let IpAddr::V4(ip) = ip else {
        return false;
    };
    !(ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        // 240.0.0.0/4(예약)
        || ip.octets()[0] >= 240)
}

/// 지금 tap이 있는 순서대로의 NIC. 도는 VM은 QEMU에 붙은 것(`status.hardware.nics`)이 스펙보다 앞선다: 스펙에서 뺐어도 게스트가
/// 내려 주지 않은 NIC는 계속 통신하고, 그 순번의 tap도 그 NIC의 것이다(방화벽과 같다).
pub fn live_nics(vm: &Vm) -> Cow<'_, [NicSpec]> {
    let hw = match &vm.status.hardware {
        Some(hw) if running_on(vm).is_some() => &hw.nics[..],
        _ => &[],
    };
    let spec = &vm.spec.nics;
    let same = hw.len() <= spec.len() && hw.iter().zip(spec).all(|(h, s)| h.mac == s.mac);
    if same {
        return Cow::Borrowed(spec);
    }
    let of = |h: &NicSpec| spec.iter().find(|s| s.mac == h.mac).unwrap_or(h).clone();
    let plugged = hw.iter().map(of);
    Cow::Owned(plugged.chain(spec.iter().skip(hw.len()).cloned()).collect())
}

/// 네트워크와 다른 미러가 쓰지 않는 가장 큰 VNI
pub fn free_vni(networks: &[Network], mirrors: &[PortMirror]) -> u32 {
    let used: BTreeSet<u32> = networks
        .iter()
        .filter_map(|n| n.spec.vni())
        .chain(mirrors.iter().map(|m| m.spec.vni))
        .collect();
    (1..=TOP_VNI)
        .rev()
        .find(|v| !used.contains(v))
        .unwrap_or(TOP_VNI)
}

/// 복사하지 않는 NIC와 그 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MirrorSkip {
    /// 어떤 미러의 도착이다(복사본을 다시 복사하게 된다).
    Destination,
    /// 외부 수집기의 주소를 가졌다.
    Collector,
    /// Orbivisor가 관리하는 VM이다.
    Managed,
    /// NIC마다의 미러 수 상한을 넘었다.
    NicLimit,
    /// 미러마다의 NIC 수 상한을 넘었다.
    MirrorLimit,
}

/// 미러 하나의 출발
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MirrorSources {
    /// 복사하는 NIC와 그 필터 자리(0~[`MAX_MIRRORS_PER_NIC`]-1)
    pub nics: BTreeMap<NicRef, u32>,
    pub skipped: BTreeMap<NicRef, MirrorSkip>,
}

/// 끝나지 않은 미러마다의 출발(미러 id 순). 모든 노드가 같은 답을 낸다.
pub fn mirror_sources(
    mirrors: &[PortMirror],
    world: &World<'_>,
    now: u64,
) -> BTreeMap<Uuid, MirrorSources> {
    let live: BTreeMap<Uuid, &PortMirror> = mirrors
        .iter()
        .filter(|m| !m.spec.expired(now))
        .map(|m| (m.id, m))
        .collect();
    let mut sinks = BTreeSet::new();
    let mut collectors = BTreeSet::new();
    for m in live.values() {
        match m.spec.destination {
            MirrorDestination::Vm { vm, mac } => {
                sinks.insert((vm, mac));
            }
            MirrorDestination::Collector { address, .. } => {
                collectors.insert(address);
            }
        }
    }
    let live_vms: Vec<Vm>;
    let mut world = *world;
    if world
        .vms
        .iter()
        .any(|v| matches!(live_nics(v), Cow::Owned(_)))
    {
        live_vms = world
            .vms
            .iter()
            .map(|v| {
                let mut vm = v.clone();
                vm.spec.nics = live_nics(v).into_owned();
                vm
            })
            .collect();
        world.vms = &live_vms;
    }
    let world = &world;
    let vms: HashMap<Uuid, &Vm> = world.vms.iter().map(|v| (v.id, v)).collect();
    // 테넌트 네트워크(VXLAN·오버레이)의 주소는 물리망의 수집기와 같아도 다른 장비다.
    let tenant: BTreeSet<&str> = world
        .networks
        .iter()
        .filter(|n| n.spec.vni().is_some() || (n.spec.is_sdn() && !n.spec.is_provider()))
        .map(|n| n.name.as_str())
        .collect();
    let mut slots: BTreeMap<NicRef, u32> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for (id, m) in live {
        let mut s = MirrorSources::default();
        for r in scope_nics(&m.spec.source, world) {
            let vm = vms[&r.vm];
            let nic = &vm.spec.nics[r.index as usize];
            if m.spec.source_mac.is_some() && nic.mac != m.spec.source_mac {
                continue;
            }
            let slot = slots.entry(r).or_default();
            let skip = if nic.mac.is_some_and(|mac| sinks.contains(&(r.vm, mac))) {
                Some(MirrorSkip::Destination)
            } else if vm.spec.appliance.is_some() {
                Some(MirrorSkip::Managed)
            } else if !tenant.contains(nic.network.as_str())
                && nic.ips.iter().any(|ip| collectors.contains(ip))
            {
                Some(MirrorSkip::Collector)
            } else if *slot as usize >= MAX_MIRRORS_PER_NIC {
                Some(MirrorSkip::NicLimit)
            } else if s.nics.len() >= MAX_MIRROR_NICS {
                Some(MirrorSkip::MirrorLimit)
            } else {
                None
            };
            match skip {
                Some(why) => {
                    s.skipped.insert(r, why);
                }
                None => {
                    s.nics.insert(r, *slot);
                    *slot += 1;
                }
            }
        }
        out.insert(id, s);
    }
    out
}

/// 노드에 두는 미러 장치
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MirrorDevice {
    /// 다른 노드의 센서로 보낸다.
    VxlanOut {
        name: String,
        vni: u32,
        local: IpAddr,
        remote: IpAddr,
        limit_mbps: u32,
    },
    /// 다른 노드의 복사본을 받아 센서의 tap으로 넘긴다.
    VxlanIn {
        name: String,
        vni: u32,
        local: IpAddr,
        tap: String,
    },
    /// 같은 노드의 센서로: `name`으로 들어간 것이 `peer`에서 나와 센서의 tap으로 간다.
    Pair {
        name: String,
        peer: String,
        tap: String,
        limit_mbps: u32,
    },
    /// 외부 수집기로 보낸다.
    Collector {
        name: String,
        protocol: MirrorProtocol,
        id: u32,
        local: IpAddr,
        remote: IpAddr,
        limit_mbps: u32,
    },
}

impl MirrorDevice {
    pub fn name(&self) -> &str {
        match self {
            Self::VxlanOut { name, .. }
            | Self::VxlanIn { name, .. }
            | Self::Pair { name, .. }
            | Self::Collector { name, .. } => name,
        }
    }
}

/// tap의 필터 하나. tc에서 `ingress`가 VM이 보낸 것, `egress`가 VM이 받은 것이다.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TapMirror {
    /// 자리(우선순위 [`MIRROR_TC_PREF`] + 자리)
    pub slot: u32,
    /// 복사본을 보낼 장치
    pub to: String,
    pub out: bool,
    pub r#in: bool,
}

/// 노드가 알리는 미러의 상태(`NodeStatus.mirrors`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeMirror {
    pub id: Uuid,
    /// 이 노드에서 복사하는 NIC 수
    pub nics: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<MirrorProblem>,
}

/// 복사하지 못하는 까닭
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum MirrorProblem {
    /// 도착 VM이나 그 NIC가 지워졌다.
    #[error("the destination VM or its NIC is gone")]
    DestinationMissing,
    /// 도착 VM이 꺼져 있다.
    #[error("the destination VM is not running")]
    DestinationStopped,
    /// 이 노드나 도착 노드에 IPv4 터널 주소가 없다.
    #[error("a node has no IPv4 tunnel address")]
    NoTunnelAddress,
    /// 장치나 필터를 만들지 못했다.
    #[error("{message}")]
    Failed { message: String },
}

/// 노드 하나에 둘 것
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MirrorPlan {
    /// 이름 순
    pub devices: Vec<MirrorDevice>,
    /// tap마다의 필터(자리 순). 여기에 없는 tap의 미러 필터는 지운다.
    pub taps: BTreeMap<String, Vec<TapMirror>>,
    pub report: Vec<NodeMirror>,
}

/// 미러 장치의 이름(`oplm<id의 뒤 8자리><쓰임>`). UUIDv7의 앞부분은 만든 시각이라 뒷부분을 쓴다.
fn device_name(id: Uuid, role: char) -> String {
    let hex = id.simple().to_string();
    format!("oplm{}{role}", &hex[hex.len() - 8..])
}

/// 미러 장치의 이름인지
pub fn is_mirror_device(name: &str) -> bool {
    name.strip_prefix("oplm").is_some_and(|rest| {
        rest.len() == 9
            && rest[..8].bytes().all(|c| c.is_ascii_hexdigit())
            && matches!(&rest[8..], "o" | "i" | "p" | "q" | "e")
    })
}

/// VM의 NIC 장치가 있는 노드. 꺼져 있으면 없다.
fn running_on(vm: &Vm) -> Option<Uuid> {
    matches!(
        vm.status.phase,
        VmPhase::Starting | VmPhase::Running | VmPhase::Migrating | VmPhase::Stopping
    )
    .then_some(vm.status.node)
    .flatten()
}

/// 노드 `me`에 둘 장치와 필터. 받는 장치는 다른 노드에 출발이 있을 때만 둔다.
pub fn node_plan(
    mirrors: &[PortMirror],
    sources: &BTreeMap<Uuid, MirrorSources>,
    vms: &[Vm],
    nodes: &[Node],
    me: Uuid,
) -> MirrorPlan {
    let vms: HashMap<Uuid, &Vm> = vms.iter().map(|v| (v.id, v)).collect();
    // IPv6 물리망에서는 커널이 물리망 MTU를 넘는 복사본을 버린다. IPv4만 쓴다.
    let underlay = |id: Uuid| {
        let node = nodes.iter().find(|n| n.id == id)?;
        node.status.underlay.filter(|a| a.is_ipv4())
    };
    let mut plan = MirrorPlan::default();
    for (id, src) in sources {
        let Some(m) = mirrors.iter().find(|m| m.id == *id) else {
            continue;
        };
        let here: Vec<_> = src
            .nics
            .iter()
            .filter(|(r, _)| vms.get(&r.vm).and_then(|v| running_on(v)) == Some(me))
            .collect();
        let elsewhere = src.nics.keys().any(|r| {
            let on = vms.get(&r.vm).and_then(|v| running_on(v));
            on.is_some_and(|n| n != me)
        });
        let limit_mbps = m.spec.limit_mbps;
        let mut problem = None;
        let mut target = None;
        let mut sink_here = false;
        match &m.spec.destination {
            MirrorDestination::Vm { vm, mac } => {
                let found = vms.get(vm).and_then(|v| {
                    let index = live_nics(v).iter().position(|n| n.mac == Some(*mac))?;
                    Some((running_on(v), tap_name(*vm, index)))
                });
                match found {
                    None => problem = Some(MirrorProblem::DestinationMissing),
                    Some((None, _)) => problem = Some(MirrorProblem::DestinationStopped),
                    Some((Some(node), tap)) if node == me => {
                        sink_here = true;
                        match underlay(me).filter(|_| elsewhere) {
                            Some(local) => plan.devices.push(MirrorDevice::VxlanIn {
                                name: device_name(*id, 'i'),
                                vni: m.spec.vni,
                                local,
                                tap: tap.clone(),
                            }),
                            None if elsewhere => problem = Some(MirrorProblem::NoTunnelAddress),
                            None => {}
                        }
                        target = Some(MirrorDevice::Pair {
                            name: device_name(*id, 'p'),
                            peer: device_name(*id, 'q'),
                            tap,
                            limit_mbps,
                        });
                    }
                    Some((Some(node), _)) => match (underlay(me), underlay(node)) {
                        (Some(local), Some(remote)) => {
                            target = Some(MirrorDevice::VxlanOut {
                                name: device_name(*id, 'o'),
                                vni: m.spec.vni,
                                local,
                                remote,
                                limit_mbps,
                            });
                        }
                        _ => problem = Some(MirrorProblem::NoTunnelAddress),
                    },
                }
            }
            MirrorDestination::Collector {
                address,
                protocol,
                id: session,
            } => match underlay(me) {
                Some(local) => {
                    target = Some(MirrorDevice::Collector {
                        name: device_name(*id, 'e'),
                        protocol: *protocol,
                        id: *session,
                        local,
                        remote: *address,
                        limit_mbps,
                    });
                }
                _ => problem = Some(MirrorProblem::NoTunnelAddress),
            },
        }
        // 이 미러와 상관없는 노드는 아무것도 두지 않고 알리지도 않는다.
        if here.is_empty() && !sink_here {
            continue;
        }
        let mut nics = 0;
        if let Some(dev) = target.filter(|_| !here.is_empty()) {
            for (r, slot) in &here {
                plan.taps
                    .entry(tap_name(r.vm, r.index as usize))
                    .or_default()
                    .push(TapMirror {
                        slot: **slot,
                        to: dev.name().to_owned(),
                        out: m.spec.direction != MirrorDirection::In,
                        r#in: m.spec.direction != MirrorDirection::Out,
                    });
            }
            nics = here.len() as u32;
            plan.devices.push(dev);
        }
        plan.report.push(NodeMirror {
            id: *id,
            nics,
            error: problem,
        });
    }
    plan.devices.sort_by(|a, b| a.name().cmp(b.name()));
    for t in plan.taps.values_mut() {
        t.sort();
    }
    plan
}

#[cfg(test)]
mod tests;
