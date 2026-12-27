//! 길 견주기(계획 180 §5) — 순수 함수 [`compare`]: 기록된 흐름 하나가 네트워크를 바꾸기 전과 뒤에 어느 길로 가나.
//!
//! OvnSync가 NB에 쓰는 규칙(계획 66·67·139-3)을 그대로 따른다: 한 네트워크는 id가 가장 작은 라우터 하나에만 붙고, 게이트웨이
//! 후보가 없으면 외부가 닫히고, NIC에 그 서브넷의 주소가 없으면 유동 IP·LB 구성원에서 빠진다.
//!
//! - 나간 기록(`out`)은 목적지가 분명하므로 길이 하나다. 들어온 기록(`in`)은 손님이 어느 주소로 왔는지 모르므로 가능했던 길
//!   모두를 셈한다(직접, 유동 IP, LB): 모두 남으면 그대로, 모두 사라지면 끊김, 일부만 사라지면 모름.
//! - 응답도 라우터를 지나면 정책과 경로를 따른다: 온 쪽이 아닌 다음 홉으로 돌아가면 그 뒤는 모른다. 상대가 안쪽 다음 홉의
//!   고정 경로에 들면(VPN 뒤의 지사) 그 다음 홉에서 온 것이다.
//! - 우리가 모르는 길(앞에서도 못 찾음, 접힌 상대, 다음 홉 VM 뒤의 바뀜)은 [`PathChange::Unknown`]이다.
//! - 게스트 안의 방화벽과 LB 구성원의 건강은 보지 않는다.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::floating_ip::FloatingIp;
use crate::flow::{FlowDir, FlowKey};
use crate::ipam::nic_subnet;
use crate::load_balancer::{LbProtocol, LoadBalancer, MemberNic, vips};
use crate::network::Network;
use crate::router::{PolicyAction, PolicyProtocol, Router, RouterPolicy};
use crate::vm::{MacAddr, NicSpec, Vm};

const ICMP: u8 = 1;
const TCP: u8 = 6;
const UDP: u8 = 17;
const ICMPV6: u8 = 58;
/// 응답의 목적지 포트(손님이 고른 포트)가 있을 수 있는 가장 작은 값
const EPHEMERAL: u16 = 1024;

/// 길을 셈하는 세계(바꾸기 전이나 뒤)
#[derive(Clone, Copy)]
pub struct NetWorld<'a> {
    pub networks: &'a [Network],
    pub vms: &'a [Vm],
    pub routers: &'a [Router],
    pub fips: &'a [FloatingIp],
    pub lbs: &'a [LoadBalancer],
    /// 라우터 id → 첫 게이트웨이 후보 노드. 없는 라우터는 외부가 닫혔다.
    pub gateways: &'a BTreeMap<Uuid, Uuid>,
    /// 게이트웨이 노드가 NAT를 하는(분산이 아닌) 유동 IP
    pub central: &'a BTreeSet<Uuid>,
    /// 멈추는 VM(노드를 끌 때): 이 VM과의 통신은 끊기고 LB 구성원에서 빠진다.
    pub stopped: &'a BTreeSet<Uuid>,
}

/// 끊기는 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CutReason {
    /// 보안 그룹 규칙이 막는다.
    Rule,
    /// 라우터 정책이 버린다.
    PolicyDrop,
    /// 그 주소로 가는 길이 없다.
    NoRoute,
    /// 유동 IP나 LB 주소(그 포트의 리스너)가 없어진다.
    NoAddress,
    /// LB에 남는 구성원이 없다.
    NoMember,
    /// 외부 네트워크의 게이트웨이 노드가 없다.
    NoGateway,
    /// 한쪽 VM이 멈춘다.
    EndpointStops,
}

/// 흐름 하나의 바뀜
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathChange {
    Same,
    /// 이어지지만 길이나 밖으로 보이는 주소가 달라 지금의 연결은 다시 맺어야 한다.
    Changed,
    Cut(CutReason),
    Unknown,
}

/// 길 하나
#[derive(Debug, Clone, PartialEq, Eq)]
enum Way {
    /// 우리 라우터를 지나지 않는다(단순·공급자 네트워크에서 바깥으로).
    Outside,
    /// 같은 네트워크
    Direct,
    /// 라우터의 다른 인터페이스로. `reply`는 정책이 응답을 돌리는 다음 홉이다.
    Routed { router: Uuid, reply: Option<IpAddr> },
    /// 다음 홉(VNF 따위)까지만 안다.
    Via { router: Uuid, hop: IpAddr },
    /// 외부로. `ip`는 밖에서 보이는 주소, `gateway`는 지나는 게이트웨이 노드다.
    External {
        router: Uuid,
        /// 외부 네트워크
        network: Uuid,
        ip: Option<IpAddr>,
        hop: Option<IpAddr>,
        gateway: Option<Uuid>,
    },
    Fip {
        address: IpAddr,
        target: (Uuid, MacAddr),
        gateway: Option<Uuid>,
        client: Client,
    },
    Lb {
        address: IpAddr,
        port: u16,
        backends: BTreeSet<(IpAddr, u16)>,
        gateway: Option<Uuid>,
        client: Client,
    },
}

/// 우리 라우터의 외부로 나와 유동 IP·LB로 간 손님의 밖에서 보이는 주소와 지난 게이트웨이(그렇게 오지 않았으면 None)
type Client = Option<(Option<IpAddr>, Option<Uuid>)>;

impl Way {
    /// 유동 IP나 LB 주소로 가는 길
    fn owned(&self) -> bool {
        matches!(self, Way::Fip { .. } | Way::Lb { .. })
    }

    /// 외부로 나가거나 외부에서 오는 길. 안쪽 주소가 이 길로 바뀌면 닿지 않는다(밖에는 그 주소가 없다).
    fn outward(&self) -> bool {
        matches!(self, Way::External { .. })
    }

    /// 다음 홉(VNF 따위)을 지나는 길
    fn detour(&self) -> bool {
        matches!(self, Way::Via { .. } | Way::Routed { reply: Some(_), .. })
    }

    /// 손님이 같은 주소로 오는 길(들어온 기록)
    fn same_door(&self, other: &Way) -> bool {
        match (self, other) {
            (Way::Fip { address: a, .. }, Way::Fip { address: b, .. }) => a == b,
            (
                Way::Lb {
                    address: a,
                    port: p,
                    ..
                },
                Way::Lb {
                    address: b,
                    port: q,
                    ..
                },
            ) => a == b && p == q,
            _ => !self.owned() && !other.owned() && self.outward() == other.outward(),
        }
    }

    fn judge(&self, after: &Way) -> PathChange {
        if self == after {
            return PathChange::Same;
        }
        match (self, after) {
            (
                Way::Lb {
                    address: a,
                    backends: b,
                    gateway: g,
                    client: c,
                    ..
                },
                Way::Lb {
                    address,
                    backends,
                    gateway,
                    client,
                    ..
                },
            ) if a == address && g == gateway && c == client && backends.is_superset(b) => {
                PathChange::Same
            }
            _ if self.detour() || after.detour() => PathChange::Unknown,
            // SNAT를 끄면 물리 망에 돌아올 경로가 있는지 모른다.
            (Way::External { ip: Some(_), .. }, Way::External { ip: None, .. }) => {
                PathChange::Unknown
            }
            _ => PathChange::Changed,
        }
    }
}

/// 길 찾기의 답. `Err(None)`은 모름이다.
type Found = Result<Way, Option<CutReason>>;

/// 정책이 정한 것
enum Act {
    Normal,
    Drop,
    Via(IpAddr),
    Unknown,
}

struct Attached<'a> {
    router: &'a Router,
    interfaces: Vec<&'a Network>,
    external: Option<&'a Network>,
}

struct FipEntry {
    router: usize,
    target: (Uuid, MacAddr),
    inner: IpAddr,
    central: bool,
}

struct LbEntry {
    router: usize,
    external: bool,
    backends: BTreeSet<(IpAddr, u16)>,
}

/// 세계의 찾기표
pub struct PathIndex<'a> {
    networks: HashMap<&'a str, &'a Network>,
    vms: HashMap<Uuid, &'a Vm>,
    routers: Vec<Attached<'a>>,
    router_of: HashMap<&'a str, usize>,
    fips: BTreeMap<IpAddr, FipEntry>,
    lbs: BTreeMap<(IpAddr, u8, u16), LbEntry>,
    /// LB의 주소(리스너가 없는 포트도 우리 주소다)
    lb_addresses: BTreeSet<IpAddr>,
    gateways: &'a BTreeMap<Uuid, Uuid>,
    stopped: &'a BTreeSet<Uuid>,
    /// 멈추는 VM의 (네트워크, 주소)
    stopped_ips: BTreeSet<(&'a str, IpAddr)>,
}

/// 패킷 하나(새 연결의 방향). `port`가 None이면 응답이라 목적지 포트를 모른다.
#[derive(Clone, Copy)]
struct Packet {
    src: IpAddr,
    dst: IpAddr,
    proto: u8,
    port: Option<u16>,
}

impl Packet {
    fn reply(self) -> Packet {
        Packet {
            src: self.dst,
            dst: self.src,
            proto: self.proto,
            port: None,
        }
    }
}

impl<'a> PathIndex<'a> {
    pub fn new(world: &NetWorld<'a>) -> Self {
        let networks: HashMap<&str, &Network> = world
            .networks
            .iter()
            .map(|n| (n.name.as_str(), n))
            .collect();
        let mut sorted: Vec<&Router> = world.routers.iter().collect();
        sorted.sort_by_key(|r| r.id);
        let mut router_of: HashMap<&str, usize> = HashMap::new();
        let mut routers: Vec<Attached> = Vec::new();
        for router in sorted {
            let mut interfaces = Vec::new();
            for i in &router.spec.interfaces {
                let Some(n) = networks.get(i.network.as_str()).copied() else {
                    continue;
                };
                if overlay(n)
                    && !n.spec.subnets.is_empty()
                    && !router_of.contains_key(n.name.as_str())
                {
                    router_of.insert(n.name.as_str(), routers.len());
                    interfaces.push(n);
                }
            }
            let external = router.spec.external.as_ref().and_then(|e| {
                networks.get(e.network.as_str()).copied().filter(|n| {
                    n.spec.is_provider()
                        && e.ips.iter().any(|ip| nic_subnet(&n.spec, *ip).is_some())
                })
            });
            routers.push(Attached {
                router,
                interfaces,
                external,
            });
        }
        let mut index = PathIndex {
            networks,
            vms: world.vms.iter().map(|v| (v.id, v)).collect(),
            routers,
            router_of,
            fips: BTreeMap::new(),
            lbs: BTreeMap::new(),
            lb_addresses: BTreeSet::new(),
            gateways: world.gateways,
            stopped: world.stopped,
            stopped_ips: world
                .vms
                .iter()
                .filter(|v| world.stopped.contains(&v.id))
                .flat_map(|v| &v.spec.nics)
                .flat_map(|n| {
                    let ip = |ip: &IpAddr| (n.network.as_str(), ip.to_canonical());
                    n.ips.iter().map(ip)
                })
                .collect(),
        };
        index.add_fips(world);
        index.add_lbs(world);
        index
    }

    /// VM `vm`의 MAC이 `mac`인 NIC의, 라우터 `router`에 붙은 네트워크의 IPv4(템플릿은 없음)
    fn routed_v4(&self, router: usize, vm: Uuid, mac: MacAddr) -> Option<(&'a NicSpec, IpAddr)> {
        let vm = self.vms.get(&vm).filter(|v| !v.spec.template)?;
        let nic = vm.spec.nics.iter().find(|n| n.mac == Some(mac))?;
        let net = self.routers[router]
            .interfaces
            .iter()
            .find(|n| n.name == nic.network)?;
        let ip = nic
            .ips
            .iter()
            .copied()
            .find(|ip| ip.is_ipv4() && nic_subnet(&net.spec, *ip).is_some())?;
        Some((nic, ip))
    }

    fn add_fips(&mut self, world: &NetWorld<'a>) {
        let mut taken = BTreeSet::new();
        for f in world.fips {
            let (Some(address), Some(t)) = (f.spec.address, f.spec.target) else {
                continue;
            };
            for r in 0..self.routers.len() {
                if self.routers[r]
                    .external
                    .is_none_or(|n| n.name != f.spec.network)
                {
                    continue;
                }
                let Some((_, inner)) = self.routed_v4(r, t.vm, t.mac) else {
                    continue;
                };
                if taken.insert((r, inner)) {
                    self.fips.insert(
                        address.to_canonical(),
                        FipEntry {
                            router: r,
                            target: (t.vm, t.mac),
                            inner,
                            central: world.central.contains(&f.id),
                        },
                    );
                }
            }
        }
    }

    fn add_lbs(&mut self, world: &NetWorld<'a>) {
        for l in world.lbs {
            let Some(&router) = self.router_of.get(l.spec.network.as_str()) else {
                continue;
            };
            let (Some(vip), at) = (l.spec.vip, &self.routers[router]) else {
                continue;
            };
            let mut spec = l.effective_spec().into_owned();
            if spec
                .external
                .as_ref()
                .is_some_and(|e| at.external.is_none_or(|n| n.name != e.network))
            {
                spec.external = None;
            }
            for listener in &mut spec.listeners {
                listener.members.retain(|m| {
                    m.nic().is_some()
                        || m.ip.is_some_and(|ip| {
                            at.interfaces.iter().any(|n| {
                                nic_subnet(&n.spec, ip.into()).is_some()
                                    && !self.stopped_ips.contains(&(n.name.as_str(), ip.into()))
                            })
                        })
                });
            }
            let mut rows = Vec::new();
            for (proto, number) in [(LbProtocol::Tcp, TCP), (LbProtocol::Udp, UDP)] {
                let resolve = |vm, mac| {
                    if self.stopped.contains(&vm) {
                        return None;
                    }
                    let (nic, ip) = self.routed_v4(router, vm, mac)?;
                    match ip {
                        IpAddr::V4(ip) => Some(MemberNic {
                            ip,
                            network: nic.network.clone(),
                        }),
                        IpAddr::V6(_) => None,
                    }
                };
                for (key, value) in vips(&spec, proto, resolve) {
                    let Some((address, port)) = endpoint(&key) else {
                        continue;
                    };
                    rows.push((
                        (address, number, port),
                        LbEntry {
                            router,
                            external: address != IpAddr::V4(vip),
                            backends: value.split(',').filter_map(endpoint).collect(),
                        },
                    ));
                }
            }
            self.lb_addresses.insert(vip.into());
            self.lb_addresses
                .extend(spec.external.iter().filter_map(|e| e.ip).map(IpAddr::V4));
            self.lbs.extend(rows);
        }
    }

    /// 라우터 `r`의 첫 게이트웨이 노드(없으면 외부가 닫혔다)
    fn gateway(&self, r: usize) -> Result<Uuid, Option<CutReason>> {
        self.gateways
            .get(&self.routers[r].router.id)
            .copied()
            .ok_or(Some(CutReason::NoGateway))
    }

    /// 라우터 `r`의 정책 가운데 이 패킷에 처음 맞는 것. `from`은 들어온 인터페이스 네트워크(바깥이면 None)다.
    fn policy(&self, r: usize, from: Option<&str>, p: Packet) -> Act {
        let at = &self.routers[r];
        let mut policies: Vec<&RouterPolicy> = at.router.spec.policies.iter().collect();
        policies.sort_by_key(|x| std::cmp::Reverse(x.priority));
        for policy in policies {
            if let Some(name) = &policy.from_network
                && (from != Some(name.as_str()) || !at.interfaces.iter().any(|n| n.name == *name))
            {
                continue;
            }
            match matches_policy(policy, p) {
                Some(false) => {}
                None => return Act::Unknown,
                Some(true) => {
                    return match policy.action {
                        PolicyAction::Drop {} => Act::Drop,
                        PolicyAction::Allow {} => Act::Normal,
                        PolicyAction::Reroute { nexthop } => Act::Via(nexthop.to_canonical()),
                    };
                }
            }
        }
        Act::Normal
    }

    /// 라우터 `r`의 경로 가운데 `dst`로 가는 것(정책은 보지 않음)
    fn route(&self, r: usize, dst: IpAddr) -> Option<Hop<'a>> {
        let at = &self.routers[r];
        // (접두 길이, 붙은 네트워크인가) — 길이가 같으면 붙은 네트워크가 먼저다.
        let mut best: Option<((u8, bool), Hop)> = None;
        let mut offer = |prefix: u8, connected: bool, hop: Hop<'a>| {
            if best.as_ref().is_none_or(|(k, _)| (prefix, connected) > *k) {
                best = Some(((prefix, connected), hop));
            }
        };
        for n in &at.interfaces {
            if let Some(s) = nic_subnet(&n.spec, dst) {
                offer(s.cidr.prefix, true, Hop::Interface(n));
            }
        }
        for s in at
            .router
            .spec
            .routes
            .iter()
            .filter(|s| s.destination.contains(dst))
        {
            let hop = s.nexthop.to_canonical();
            let outside = at
                .external
                .is_some_and(|n| nic_subnet(&n.spec, hop).is_some());
            let to = match outside {
                true => Hop::External(Some(hop)),
                false => Hop::Inside(hop),
            };
            offer(s.destination.prefix, false, to);
        }
        if let (Some(n), Some(e)) = (at.external, &at.router.spec.external) {
            if let Some(s) = nic_subnet(&n.spec, dst) {
                offer(s.cidr.prefix, true, Hop::External(None));
            }
            if e.ips
                .iter()
                .any(|ip| ip.is_ipv4() == dst.is_ipv4() && nic_subnet(&n.spec, *ip).is_some())
            {
                offer(0, false, Hop::External(None));
            }
        }
        best.map(|(_, hop)| hop)
    }

    /// 네트워크 `net`(바깥이면 None)에서 라우터 `r`로 들어온 응답의 길: 새 연결이 온 쪽 `came`(바깥이면 None)으로 돌아가면
    /// None, 다른 다음 홉으로 돌면 그 다음 홉. 응답은 새 연결이 아니어도 라우터 정책과 경로를 따른다.
    fn reply(
        &self,
        r: usize,
        net: Option<&str>,
        p: Packet,
        came: Option<&str>,
    ) -> Result<Option<IpAddr>, Option<CutReason>> {
        match self.policy(r, net, p.reply()) {
            Act::Normal => {}
            Act::Via(hop) => return Ok(Some(hop)),
            Act::Drop => return Err(Some(CutReason::PolicyDrop)),
            Act::Unknown => return Err(None),
        }
        match self.route(r, p.src) {
            None => Err(Some(CutReason::NoRoute)),
            Some(Hop::Inside(hop)) => Ok(Some(hop)),
            Some(Hop::Interface(n)) if came == Some(n.name.as_str()) => Ok(None),
            Some(Hop::External(_)) if came.is_none() => Ok(None),
            Some(_) => Err(None),
        }
    }

    /// 네트워크 `from`에서 라우터 `r`로 들어온 패킷의 길
    fn leg(&self, r: usize, from: &str, p: Packet) -> Found {
        let at = &self.routers[r];
        let router = at.router.id;
        match self.policy(r, Some(from), p) {
            Act::Drop => return Err(Some(CutReason::PolicyDrop)),
            Act::Unknown => return Err(None),
            Act::Via(hop) => return Ok(Way::Via { router, hop }),
            Act::Normal => {}
        }
        match self.route(r, p.dst) {
            None => Err(Some(CutReason::NoRoute)),
            Some(Hop::Inside(hop)) => Ok(Way::Via { router, hop }),
            Some(Hop::Interface(n)) => Ok(Way::Routed {
                router,
                reply: self.reply(r, Some(n.name.as_str()), p, Some(from))?,
            }),
            Some(Hop::External(hop)) => {
                let gateway = self.gateway(r)?;
                let network = at.external.ok_or(None)?.id;
                if self.reply(r, None, p, Some(from))?.is_some() {
                    return Err(None);
                }
                let fip = self
                    .fips
                    .iter()
                    .find(|(_, f)| f.router == r && f.inner == p.src);
                let snat = at.router.spec.external.as_ref().and_then(|e| {
                    e.ips
                        .iter()
                        .copied()
                        .find(|ip| {
                            ip.is_ipv4()
                                && at
                                    .external
                                    .is_some_and(|n| nic_subnet(&n.spec, *ip).is_some())
                        })
                        .filter(|_| e.snat() && p.src.is_ipv4())
                });
                Ok(match fip {
                    Some((address, f)) => Way::External {
                        router,
                        network,
                        ip: Some(*address),
                        hop,
                        gateway: f.central.then_some(gateway),
                    },
                    None => Way::External {
                        router,
                        network,
                        ip: snat,
                        hop,
                        gateway: Some(gateway),
                    },
                })
            }
        }
    }

    /// LB `l`의 백엔드 가운데 네트워크 `from`(바깥이면 None)에서 닿는 것
    fn balanced(&self, address: IpAddr, l: &LbEntry, from: Option<&str>, p: Packet) -> Found {
        let mut backends = BTreeSet::new();
        let mut why = CutReason::NoMember;
        for (ip, port) in &l.backends {
            let to = Packet {
                dst: *ip,
                port: Some(*port),
                ..p
            };
            let direct = from
                .and_then(|n| self.networks.get(n))
                .is_some_and(|n| nic_subnet(&n.spec, *ip).is_some());
            let way = match from {
                _ if direct => Ok(Way::Direct),
                Some(name) => self.leg(l.router, name, to),
                None => self.inward(l.router, to).map(|()| Way::Direct),
            };
            match way {
                Ok(Way::Via { .. }) | Err(None) => return Err(None),
                Ok(_) => {
                    backends.insert((*ip, *port));
                }
                Err(Some(reason)) => why = reason,
            }
        }
        if backends.is_empty() {
            return Err(Some(why));
        }
        Ok(Way::Lb {
            address,
            port: p.port.unwrap_or_default(),
            backends,
            gateway: match from {
                None => Some(self.gateway(l.router)?),
                Some(_) => None,
            },
            client: None,
        })
    }

    /// 바깥에서 라우터 `r`로 들어와 안쪽 주소 `p.dst`로 가는 패킷과 바깥으로 돌아가는 응답
    fn inward(&self, r: usize, p: Packet) -> Result<(), Option<CutReason>> {
        self.gateway(r)?;
        match self.policy(r, None, p) {
            Act::Normal => {}
            Act::Drop => return Err(Some(CutReason::PolicyDrop)),
            Act::Via(_) | Act::Unknown => return Err(None),
        }
        let net = self.routers[r]
            .interfaces
            .iter()
            .find(|n| nic_subnet(&n.spec, p.dst).is_some())
            .ok_or(Some(CutReason::NoRoute))?;
        match self.reply(r, Some(net.name.as_str()), p, None)? {
            None => Ok(()),
            Some(_) => Err(None),
        }
    }

    /// 바깥에서 보이는 우리 주소(유동 IP, LB 바깥 주소)로 가는 길. 우리 주소가 아니면 None
    fn arriving(&self, p: Packet) -> Option<Found> {
        let port = p.port.unwrap_or_default();
        if let Some(l) = self.lbs.get(&(p.dst, p.proto, port)).filter(|l| l.external) {
            return Some(self.balanced(p.dst, l, None, p));
        }
        let f = self.fips.get(&p.dst)?;
        Some(self.floating(p.dst, f, p))
    }

    fn floating(&self, address: IpAddr, f: &FipEntry, p: Packet) -> Found {
        self.inward(f.router, Packet { dst: f.inner, ..p })?;
        Ok(Way::Fip {
            address,
            target: f.target,
            gateway: match f.central {
                true => Some(self.gateway(f.router)?),
                false => None,
            },
            client: None,
        })
    }

    /// 네트워크 `net`의 NIC에서 나간 패킷의 길
    fn outgoing(&self, net: &Network, p: Packet) -> Found {
        if !overlay(net) {
            return self.arriving(p).unwrap_or(Ok(Way::Outside));
        }
        let name = net.name.as_str();
        let router = self.router_of.get(name).copied();
        if let (Some(r), Some(l)) = (
            router,
            self.lbs.get(&(p.dst, p.proto, p.port.unwrap_or_default())),
        ) && l.router == r
        {
            return self.balanced(p.dst, l, Some(name), p);
        }
        if self.lb_addresses.contains(&p.dst) && nic_subnet(&net.spec, p.dst).is_some() {
            return Err(Some(CutReason::NoAddress));
        }
        if nic_subnet(&net.spec, p.dst).is_some() {
            return Ok(Way::Direct);
        }
        let way = self.leg(router.ok_or(Some(CutReason::NoRoute))?, name, p)?;
        match &way {
            Way::External { ip, gateway, .. } => {
                let from = Some((*ip, *gateway));
                let seen = Packet {
                    src: ip.unwrap_or(p.src),
                    ..p
                };
                let mut to = self.arriving(seen).unwrap_or(Ok(way))?;
                if let Way::Fip { client, .. } | Way::Lb { client, .. } = &mut to {
                    *client = from;
                }
                Ok(to)
            }
            _ => Ok(way),
        }
    }

    /// `net`의 NIC(주소 `p.dst`)로 들어온 패킷이 올 수 있었던 길들. 막힌 길은 까닭만 남긴다.
    fn incoming(&self, net: &Network, p: Packet) -> Vec<Found> {
        if !overlay(net) {
            return vec![Ok(Way::Outside)];
        }
        let name = net.name.as_str();
        let port = p.port.unwrap_or_default();
        let near = nic_subnet(&net.spec, p.src).is_some();
        let mut ways = Vec::new();
        let Some(&r) = self.router_of.get(name) else {
            return vec![match near {
                true => Ok(Way::Direct),
                false => Err(Some(CutReason::NoRoute)),
            }];
        };
        let at = &self.routers[r];
        let from = at
            .interfaces
            .iter()
            .find(|n| nic_subnet(&n.spec, p.src).is_some())
            .map(|n| n.name.as_str());
        // 안쪽 다음 홉 뒤의 상대: 그 다음 홉의 네트워크에서 왔다.
        let hop = match (from, self.route(r, p.src)) {
            (None, Some(Hop::Inside(hop))) => Some(hop),
            _ => None,
        };
        let behind = hop.and_then(|hop| {
            let n = at.interfaces.iter();
            let mut n = n.filter(|n| nic_subnet(&n.spec, hop).is_some());
            Some((hop, n.next()?.name.as_str()))
        });
        let from = from.or(behind.map(|(_, n)| n));
        match from {
            _ if near => ways.push(Ok(Way::Direct)),
            // 같은 네트워크의 다음 홉은 라우터를 거치지 않고 건네준다. 응답만 라우터를 지난다.
            Some(from) if from == name && behind.is_some() => {
                ways.push(match self.reply(r, Some(name), p, None) {
                    Ok(Some(hop)) => Ok(Way::Via {
                        router: at.router.id,
                        hop,
                    }),
                    Ok(None) => Err(None),
                    Err(e) => Err(e),
                });
            }
            Some(from) => ways.push(self.leg(r, from, p)),
            None if hop.is_some() => ways.push(Err(None)),
            None => {
                for (address, f) in self
                    .fips
                    .iter()
                    .filter(|(_, f)| f.inner == p.dst && f.router == r)
                {
                    ways.push(self.floating(*address, f, p));
                }
                let translated = at.router.spec.external.as_ref().is_some_and(|e| e.snat());
                let Some(external) = at.external else {
                    ways.push(Err(Some(CutReason::NoRoute)));
                    return ways;
                };
                if p.dst.is_ipv6() || !translated {
                    ways.push(self.inward(r, p).and_then(|()| {
                        Ok(Way::External {
                            router: at.router.id,
                            network: external.id,
                            ip: None,
                            hop: None,
                            gateway: Some(self.gateway(r)?),
                        })
                    }));
                }
            }
        }
        for ((address, proto, vport), l) in &self.lbs {
            if *proto == p.proto
                && l.router == r
                && (from.is_some() || l.external)
                && l.backends.contains(&(p.dst, port))
            {
                let to = Packet {
                    dst: *address,
                    port: Some(*vport),
                    ..p
                };
                // 이 NIC로 들어온 연결이므로 다른 구성원은 보지 않는다.
                let mine = LbEntry {
                    router: l.router,
                    external: l.external,
                    backends: BTreeSet::from([(p.dst, port)]),
                };
                ways.push(self.balanced(*address, &mine, from, to));
            }
        }
        ways
    }

    /// 셈에 쓰는 주소 바꿈: 유동 IP → 안쪽 주소, `"LB 주소:포트"` → 백엔드. OvnSync의 행과 견주는 시험이 쓴다.
    pub fn translations(&self) -> (BTreeMap<IpAddr, IpAddr>, BTreeMap<String, BTreeSet<String>>) {
        let fips = self.fips.iter().map(|(a, f)| (*a, f.inner)).collect();
        let lbs = self
            .lbs
            .iter()
            .map(|((ip, _, port), l)| {
                let backends = l.backends.iter().map(|(ip, port)| format!("{ip}:{port}"));
                (format!("{ip}:{port}"), backends.collect())
            })
            .collect();
        (fips, lbs)
    }

    fn nic(&self, key: &FlowKey) -> Option<(&'a Network, &'a NicSpec)> {
        let nic = self.vms.get(&key.vm)?.spec.nics.get(usize::from(key.nic))?;
        Some((self.networks.get(nic.network.as_str()).copied()?, nic))
    }

    /// 네트워크 `net`에서 본 상대 `ip`가 멈추는 VM인지(그 네트워크나 라우터 너머의 주소, 유동 IP)
    fn peer_stops(&self, net: &'a Network, ip: IpAddr) -> bool {
        if self.stopped.is_empty() {
            return false;
        }
        let router = self.router_of.get(net.name.as_str());
        let near = nic_subnet(&net.spec, ip).is_some();
        let across = router
            .filter(|_| !near)
            .into_iter()
            .flat_map(|r| &self.routers[*r].interfaces);
        std::iter::once(&net)
            .chain(across)
            .any(|n| self.stopped_ips.contains(&(n.name.as_str(), ip)))
            || self
                .fips
                .get(&ip)
                .is_some_and(|f| self.stopped.contains(&f.target.0))
    }

    /// LB로 가던 길 `way`의 구성원 `me`만 빠지고 다른 구성원이 남았는지(손님은 거기에 다시 붙는다)
    fn others_serve(&self, way: &Way, proto: u8, me: (IpAddr, u16)) -> bool {
        let Way::Lb { address, port, .. } = way else {
            return false;
        };
        self.lbs
            .get(&(*address, proto, *port))
            .is_some_and(|l| !l.backends.is_empty() && !l.backends.contains(&me))
    }

    /// 사라진 길 `way`의 까닭
    fn lost(&self, way: &Way, proto: u8) -> CutReason {
        match way {
            Way::Fip {
                address, target, ..
            } if self.fips.get(address).is_some_and(|f| f.target == *target) => {
                CutReason::NoGateway
            }
            Way::Fip { .. } => CutReason::NoAddress,
            Way::Lb { address, port, .. } => match self.lbs.contains_key(&(*address, proto, *port))
            {
                true => CutReason::NoMember,
                false => CutReason::NoAddress,
            },
            _ => CutReason::NoRoute,
        }
    }
}

enum Hop<'a> {
    Interface(&'a Network),
    Inside(IpAddr),
    External(Option<IpAddr>),
}

/// 라우터에 붙을 수 있는 오버레이 SDN 네트워크
fn overlay(n: &Network) -> bool {
    n.spec.is_sdn() && !n.spec.is_provider()
}

/// `"10.0.0.1:80"`
fn endpoint(s: &str) -> Option<(IpAddr, u16)> {
    let (ip, port) = s.rsplit_once(':')?;
    Some((ip.parse().ok()?, port.parse().ok()?))
}

/// 정책의 조건이 맞는지(OvnSync의 `policy_match` 글과 같은 뜻). 응답의 포트를 몰라 정할 수 없으면 None
fn matches_policy(policy: &RouterPolicy, p: Packet) -> Option<bool> {
    if policy.family_v4().is_some_and(|v4| v4 != p.dst.is_ipv4())
        || policy.source.is_some_and(|c| !c.contains(p.src))
        || policy.destination.is_some_and(|c| !c.contains(p.dst))
    {
        return Some(false);
    }
    let proto = match policy.protocol {
        None => true,
        Some(PolicyProtocol::Tcp) => p.proto == TCP,
        Some(PolicyProtocol::Udp) => p.proto == UDP,
        Some(PolicyProtocol::Icmp) => p.proto == ICMP || p.proto == ICMPV6,
    };
    if !proto {
        return Some(false);
    }
    match (policy.ports, p.port) {
        (None, _) => Some(true),
        (Some(r), Some(port)) => Some((r.start..=r.end).contains(&port)),
        (Some(r), None) if r.end < EPHEMERAL => Some(false),
        (Some(_), None) => None,
    }
}

/// 기록 하나(기록한 NIC 쪽)의 길을 앞뒤로 견준다.
pub fn compare(before: &PathIndex<'_>, after: &PathIndex<'_>, key: &FlowKey) -> PathChange {
    if after.stopped.contains(&key.vm) {
        return PathChange::Cut(CutReason::EndpointStops);
    }
    let Some(peer) = key
        .peer
        .filter(|c| c.prefix == if c.addr.is_ipv4() { 32 } else { 128 })
    else {
        return PathChange::Unknown;
    };
    let peer = peer.addr.to_canonical();
    let (Some((net, nic)), Some((net_after, nic_after))) = (before.nic(key), after.nic(key)) else {
        return PathChange::Unknown;
    };
    let own = |nic: &NicSpec| {
        nic.ips
            .iter()
            .map(|ip| ip.to_canonical())
            .find(|ip| ip.is_ipv4() == peer.is_ipv4())
    };
    // 단순·공급자 네트워크의 NIC는 주소를 모를 수 있다(우리 라우터의 정책도 보낸 주소로 고를 수 있으나 그때는 안 맞는다).
    let unspecified = match peer {
        IpAddr::V4(_) => IpAddr::from([0u8; 4]),
        IpAddr::V6(_) => IpAddr::from([0u16; 8]),
    };
    let (Some(me), Some(me_after)) = (
        own(nic).or((!overlay(net)).then_some(unspecified)),
        own(nic_after).or((!overlay(net_after)).then_some(unspecified)),
    ) else {
        return PathChange::Unknown;
    };
    let packet = |me: IpAddr| match key.dir {
        FlowDir::Out => Packet {
            src: me,
            dst: peer,
            proto: key.proto,
            port: Some(key.port),
        },
        FlowDir::In => Packet {
            src: peer,
            dst: me,
            proto: key.proto,
            port: Some(key.port),
        },
    };
    match key.dir {
        FlowDir::Out => {
            let Ok(old) = before.outgoing(net, packet(me)) else {
                return PathChange::Unknown;
            };
            if after.peer_stops(net_after, peer) {
                return PathChange::Cut(CutReason::EndpointStops);
            }
            match after.outgoing(net_after, packet(me_after)) {
                Ok(new) if new != old && (new.detour() || old.detour()) => PathChange::Unknown,
                Ok(new) if old.owned() && !new.owned() => {
                    PathChange::Cut(after.lost(&old, key.proto))
                }
                Ok(new) if new.outward() && !old.outward() => PathChange::Cut(CutReason::NoRoute),
                Ok(new) => old.judge(&new),
                Err(Some(reason)) => PathChange::Cut(reason),
                Err(None) => PathChange::Unknown,
            }
        }
        FlowDir::In => {
            let old = before.incoming(net, packet(me));
            let new = after.incoming(net_after, packet(me_after));
            let unknown = |ways: &[Found]| ways.iter().any(|w| matches!(w, Err(None)));
            if unknown(&old) || unknown(&new) {
                return PathChange::Unknown;
            }
            let old: Vec<Way> = old.into_iter().flatten().collect();
            if !old.is_empty() && after.peer_stops(net_after, peer) {
                return PathChange::Cut(CutReason::EndpointStops);
            }
            let (mut lost, mut worst) = (Vec::new(), PathChange::Same);
            for way in &old {
                match new.iter().flatten().find(|n| way.same_door(n)) {
                    None if after.others_serve(way, key.proto, (me_after, key.port)) => {
                        if worst == PathChange::Same {
                            worst = PathChange::Changed;
                        }
                    }
                    None => lost.push(way),
                    Some(n) => match (way.judge(n), worst) {
                        (PathChange::Same, _) | (_, PathChange::Unknown) => {}
                        (change, _) => worst = change,
                    },
                }
            }
            if old.is_empty() {
                return PathChange::Unknown;
            }
            if lost.is_empty() {
                return match old.len() {
                    1 => worst,
                    // 여러 길 가운데 하나만 달라졌으면 어느 길로 왔는지 모른다.
                    _ if worst == PathChange::Same => worst,
                    _ => PathChange::Unknown,
                };
            }
            // 남은 길이 있거나, 응답이 다른 다음 홉으로 돈다.
            if lost.len() < old.len() || new.iter().flatten().any(Way::detour) {
                return PathChange::Unknown;
            }
            let blocked = new.iter().find_map(|w| match w {
                Err(Some(CutReason::PolicyDrop)) => Some(CutReason::PolicyDrop),
                Err(Some(CutReason::NoGateway)) => Some(CutReason::NoGateway),
                _ => None,
            });
            PathChange::Cut(blocked.unwrap_or_else(|| after.lost(lost[0], key.proto)))
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::flow::{RuleRef, Verdict};
    use crate::resource::Resource;

    const W1: &str = "52:54:00:00:00:01";
    const W2: &str = "52:54:00:00:00:02";
    const W3: &str = "52:54:00:00:00:03";
    const OUT: &str = "198.51.100.1";

    #[derive(Clone)]
    struct Sample {
        networks: Vec<Network>,
        vms: Vec<Vm>,
        routers: Vec<Router>,
        fips: Vec<FloatingIp>,
        lbs: Vec<LoadBalancer>,
        gateways: BTreeMap<Uuid, Uuid>,
        central: BTreeSet<Uuid>,
        stopped: BTreeSet<Uuid>,
    }

    impl Sample {
        fn index(&self) -> PathIndex<'_> {
            PathIndex::new(&NetWorld {
                networks: &self.networks,
                vms: &self.vms,
                routers: &self.routers,
                fips: &self.fips,
                lbs: &self.lbs,
                gateways: &self.gateways,
                central: &self.central,
                stopped: &self.stopped,
            })
        }

        /// 바뀜 `change` 뒤의 `vm`의 기록
        fn after(
            &self,
            change: impl FnOnce(&mut Sample),
            (vm, dir, peer, port): (usize, FlowDir, &str, u16),
        ) -> PathChange {
            let mut after = self.clone();
            change(&mut after);
            let key = FlowKey {
                vm: self.vms[vm].id,
                nic: 0,
                dir,
                peer: match peer {
                    "" => None,
                    p if p.contains('/') => Some(p.parse().unwrap()),
                    p if p.contains(':') => Some(format!("{p}/128").parse().unwrap()),
                    p => Some(format!("{p}/32").parse().unwrap()),
                },
                proto: TCP,
                port,
                verdict: Verdict::Allow,
                rule: RuleRef::DefaultIn,
            };
            compare(&self.index(), &after.index(), &key)
        }
    }

    fn res<S, T>(name: &str, spec: Value) -> Resource<S, T>
    where
        S: crate::resource::ResourceSpec<Status = T> + serde::de::DeserializeOwned,
        T: Default,
    {
        Resource::new(name, serde_json::from_value(spec).unwrap())
    }

    fn vm(name: &str, network: &str, mac: &str, ips: &[&str]) -> Vm {
        res(
            name,
            json!({"cpu": {"cores": 1}, "memory_mib": 256, "machine": "virt", "disks": [],
                   "nics": [{"network": network, "model": "virtio", "mac": mac, "ips": ips}]}),
        )
    }

    /// 0 w1, 1 w2, 2 w3(web), 3 d1(db), 4 p1(단순 네트워크)
    fn sample() -> Sample {
        let vms = vec![
            vm("w1", "web", W1, &["10.10.0.11", "2001:db8:10::11"]),
            vm("w2", "web", W2, &["10.10.0.12"]),
            vm("w3", "web", W3, &["10.10.0.13"]),
            vm(
                "d1",
                "db",
                "52:54:00:00:00:04",
                &["10.20.0.11", "2001:db8:20::11"],
            ),
            vm("p1", "plain", "52:54:00:00:00:05", &[]),
        ];
        let r1: Router = res(
            "r1",
            json!({"interfaces": [{"network": "web"}, {"network": "db"}],
                   "external": {"network": "ext", "ips": ["203.0.113.10"]}}),
        );
        let gateways = BTreeMap::from([(r1.id, Uuid::from_u128(1))]);
        Sample {
            networks: vec![
                res(
                    "web",
                    json!({"sdn": {}, "subnets": [{"cidr": "10.10.0.0/24"}, {"cidr": "2001:db8:10::/64"}]}),
                ),
                res(
                    "db",
                    json!({"sdn": {}, "subnets": [{"cidr": "10.20.0.0/24"}, {"cidr": "2001:db8:20::/64"}]}),
                ),
                res(
                    "ext",
                    json!({"sdn": {"provider": {"physnet": "ext"}}, "subnets": [{"cidr": "203.0.113.0/24"}]}),
                ),
                res("plain", json!({"bridge": "vmbr0"})),
            ],
            fips: vec![res(
                "f1",
                json!({"network": "ext", "address": "203.0.113.50", "target": {"vm": vms[0].id, "mac": W1}}),
            )],
            lbs: vec![res(
                "lb1",
                json!({"network": "web", "vip": "10.10.0.100",
                       "external": {"network": "ext", "ip": "203.0.113.60"},
                       "listeners": [{"protocol": "tcp", "port": 80, "members": [
                           {"vm": vms[0].id, "mac": W1, "port": 8080},
                           {"vm": vms[1].id, "mac": W2, "port": 8080}]}]}),
            )],
            vms,
            routers: vec![r1],
            gateways,
            central: BTreeSet::new(),
            stopped: BTreeSet::new(),
        }
    }

    fn no_router(s: &mut Sample) {
        s.routers.clear();
    }

    fn policy(p: Value) -> impl FnOnce(&mut Sample) {
        move |s| s.routers[0].spec.policies = vec![serde_json::from_value(p).unwrap()]
    }

    use FlowDir::{In, Out};
    use PathChange::{Changed, Cut, Same, Unknown};

    #[test]
    fn same_network_is_direct() {
        let s = sample();
        assert_eq!(s.after(no_router, (0, Out, "10.10.0.12", 5432)), Same);
        assert_eq!(s.after(no_router, (0, In, "10.10.0.12", 5432)), Same);
    }

    #[test]
    fn losing_an_interface_cuts() {
        let s = sample();
        let drop_db = |s: &mut Sample| {
            s.routers[0].spec.interfaces.pop();
        };
        // 외부로 나가 버리는 것도 길이 없는 것이다: 안쪽 주소는 밖에서 닿지 않는다.
        assert_eq!(
            s.after(drop_db, (0, Out, "10.20.0.11", 5432)),
            Cut(CutReason::NoRoute)
        );
        assert_eq!(
            s.after(drop_db, (3, In, "10.10.0.11", 5432)),
            Cut(CutReason::NoRoute)
        );
        assert_eq!(
            s.after(drop_db, (0, Out, "2001:db8:20::11", 5432)),
            Cut(CutReason::NoRoute)
        );
        assert_eq!(s.after(drop_db, (0, Out, "10.10.0.12", 5432)), Same);
    }

    #[test]
    fn drop_policy_cuts() {
        let s = sample();
        let p = || {
            policy(
                json!({"priority": 10, "from_network": "web", "destination": "10.20.0.0/24",
                          "protocol": "tcp", "ports": "5432", "action": {"type": "drop"}}),
            )
        };
        assert_eq!(
            s.after(p(), (0, Out, "10.20.0.11", 5432)),
            Cut(CutReason::PolicyDrop)
        );
        assert_eq!(
            s.after(p(), (3, In, "10.10.0.11", 5432)),
            Cut(CutReason::PolicyDrop)
        );
        assert_eq!(s.after(p(), (0, Out, "10.20.0.11", 5433)), Same);
    }

    #[test]
    fn a_higher_allow_policy_wins() {
        let s = sample();
        let p = |s: &mut Sample| {
            s.routers[0].spec.policies = serde_json::from_value(json!([
                {"priority": 10, "destination": "10.20.0.0/24", "action": {"type": "drop"}},
                {"priority": 20, "destination": "10.20.0.11/32", "action": {"type": "allow"}}]))
            .unwrap()
        };
        assert_eq!(s.after(p, (0, Out, "10.20.0.11", 5432)), Same);
    }

    #[test]
    fn reply_policies_count() {
        let s = sample();
        let drop =
            policy(json!({"priority": 10, "from_network": "db", "action": {"type": "drop"}}));
        assert_eq!(
            s.after(drop, (0, Out, "10.20.0.11", 5432)),
            Cut(CutReason::PolicyDrop)
        );
        let ports = policy(
            json!({"priority": 10, "from_network": "db", "protocol": "tcp",
                                  "ports": "1024-65535", "action": {"type": "drop"}}),
        );
        assert_eq!(s.after(ports, (0, Out, "10.20.0.11", 5432)), Unknown);
        let low = policy(
            json!({"priority": 10, "from_network": "db", "protocol": "tcp",
                                "ports": "22", "action": {"type": "drop"}}),
        );
        assert_eq!(s.after(low, (0, Out, "10.20.0.11", 5432)), Same);
    }

    #[test]
    fn reroute_to_a_vnf_is_unknown() {
        let s = sample();
        let p = policy(
            json!({"priority": 10, "from_network": "web", "destination": "10.20.0.0/24",
                              "action": {"type": "reroute", "nexthop": "10.10.0.9"}}),
        );
        assert_eq!(s.after(p, (0, Out, "10.20.0.11", 5432)), Unknown);
    }

    #[test]
    fn longest_static_route_wins() {
        let mut s = sample();
        s.routers[0].spec.routes = serde_json::from_value(json!([
            {"destination": "10.99.0.0/16", "nexthop": "10.10.0.9"},
            {"destination": "10.99.1.0/24", "nexthop": "10.10.0.8"}]))
        .unwrap();
        // 다음 홉까지의 길이 그대로면 바뀜이 닿지 않는다.
        assert_eq!(s.after(|_| {}, (3, Out, "10.99.1.5", 443)), Same);
        let pop = |s: &mut Sample| {
            s.routers[0].spec.routes.pop();
        };
        assert_eq!(s.after(pop, (3, Out, "10.99.1.5", 443)), Unknown);
        assert_eq!(s.after(pop, (3, Out, "10.99.2.5", 443)), Same);
        // 붙은 네트워크와 길이가 같은 고정 경로는 쓰이지 않는다.
        let shadow = |s: &mut Sample| {
            s.routers[0].spec.routes = serde_json::from_value(
                json!([{"destination": "10.20.0.0/24", "nexthop": "10.10.0.9"}]),
            )
            .unwrap()
        };
        assert_eq!(s.after(shadow, (0, Out, "10.20.0.11", 5432)), Same);
    }

    #[test]
    fn detaching_a_fip() {
        let s = sample();
        let detach = |s: &mut Sample| s.fips[0].spec.target = None;
        assert_eq!(s.after(detach, (0, Out, OUT, 443)), Changed);
        assert_eq!(s.after(detach, (1, Out, OUT, 443)), Same);
        assert_eq!(s.after(detach, (0, In, OUT, 22)), Cut(CutReason::NoAddress));
        // 유동 IP로 찾아가던 손님 쪽 기록
        assert_eq!(
            s.after(detach, (4, Out, "203.0.113.50", 22)),
            Cut(CutReason::NoAddress)
        );
        assert_eq!(
            s.after(detach, (3, Out, "203.0.113.50", 22)),
            Cut(CutReason::NoAddress)
        );
    }

    #[test]
    fn losing_external() {
        let s = sample();
        let close = |s: &mut Sample| s.routers[0].spec.external = None;
        assert_eq!(s.after(close, (1, Out, OUT, 443)), Cut(CutReason::NoRoute));
        assert_eq!(s.after(close, (1, Out, "10.20.0.11", 443)), Same);
    }

    #[test]
    fn gateways_matter() {
        let mut s = sample();
        let none = |s: &mut Sample| s.gateways.clear();
        assert_eq!(s.after(none, (1, Out, OUT, 443)), Cut(CutReason::NoGateway));
        assert_eq!(s.after(none, (0, In, OUT, 22)), Cut(CutReason::NoGateway));
        let moved = |s: &mut Sample| {
            s.gateways.insert(s.routers[0].id, Uuid::from_u128(2));
        };
        assert_eq!(s.after(moved, (1, Out, OUT, 443)), Changed);
        assert_eq!(s.after(moved, (0, Out, OUT, 443)), Same);
        s.central.insert(s.fips[0].id);
        assert_eq!(s.after(moved, (0, Out, OUT, 443)), Changed);
        assert_eq!(s.after(moved, (0, In, OUT, 22)), Changed);
    }

    #[test]
    fn lb_members() {
        let s = sample();
        let vip = |f: fn(&mut Sample)| s.after(f, (0, Out, "10.10.0.100", 80));
        assert_eq!(
            vip(|s| {
                s.lbs[0].spec.listeners[0].members.pop();
            }),
            Changed
        );
        assert_eq!(
            vip(|s| s.lbs[0].spec.listeners[0].members.clear()),
            Cut(CutReason::NoMember)
        );
        assert_eq!(
            vip(|s| {
                let m = json!({"vm": s.vms[2].id, "mac": W3, "port": 8080});
                s.lbs[0].spec.listeners[0]
                    .members
                    .push(serde_json::from_value(m).unwrap());
            }),
            Same
        );
        assert_eq!(
            vip(|s| s.lbs[0].spec.listeners[0].port = 81),
            Cut(CutReason::NoAddress)
        );
        assert_eq!(vip(|s| s.lbs.clear()), Cut(CutReason::NoAddress));
        // 바깥 주소로 온 손님(w2는 유동 IP가 없어 LB로만 올 수 있다)
        assert_eq!(
            s.after(|s| s.lbs.clear(), (1, In, OUT, 8080)),
            Cut(CutReason::NoAddress)
        );
        assert_eq!(
            s.after(
                |s| {
                    s.lbs[0].spec.listeners[0].members.pop();
                },
                (1, In, OUT, 8080)
            ),
            // 손님은 남은 구성원에 다시 붙는다.
            Changed
        );
        assert_eq!(
            s.after(
                |s| s.lbs[0].spec.listeners[0].members.clear(),
                (1, In, OUT, 8080)
            ),
            Cut(CutReason::NoMember)
        );
        // 다른 구성원의 바뀜은 이 NIC로 온 연결과 무관하다.
        assert_eq!(
            s.after(
                |s| {
                    s.lbs[0].spec.listeners[0].members.remove(0);
                },
                (1, In, OUT, 8080)
            ),
            Same
        );
        assert_eq!(
            s.after(|s| s.lbs.clear(), (4, Out, "203.0.113.60", 80)),
            Cut(CutReason::NoAddress)
        );
    }

    #[test]
    fn one_of_two_ways_in_is_unknown() {
        let s = sample();
        let detach = |s: &mut Sample| s.fips[0].spec.target = None;
        assert_eq!(s.after(detach, (0, In, OUT, 8080)), Unknown);
        // 안쪽 손님은 직접 왔을 수도, LB로 왔을 수도 있다.
        assert_eq!(
            s.after(|s| s.lbs.clear(), (1, In, "10.20.0.11", 8080)),
            Unknown
        );
        assert_eq!(s.after(|s| s.lbs.clear(), (1, In, "10.20.0.11", 22)), Same);
    }

    #[test]
    fn what_we_cannot_judge_is_unknown() {
        let s = sample();
        assert_eq!(s.after(no_router, (0, Out, "10.20.0.0/24", 5432)), Unknown);
        assert_eq!(s.after(no_router, (0, Out, "", 5432)), Unknown);
        // 앞에서도 길을 못 찾은 흐름(밖에서 유동 IP 없는 VM으로)
        assert_eq!(s.after(|_| {}, (2, In, OUT, 22)), Unknown);
    }

    #[test]
    fn simple_network_is_outside() {
        let s = sample();
        assert_eq!(s.after(no_router, (4, Out, OUT, 443)), Same);
        assert_eq!(s.after(no_router, (4, In, OUT, 443)), Same);
    }

    fn routes(v: Value) -> impl FnOnce(&mut Sample) {
        move |s| s.routers[0].spec.routes = serde_json::from_value(v).unwrap()
    }

    /// 응답도 라우터의 경로를 따른다: 지사(10.99.0.0/16)는 web의 VPN VM(10.10.0.9) 뒤에 있다.
    #[test]
    fn replies_follow_the_routes() {
        let mut s = sample();
        routes(json!([{"destination": "10.99.0.0/16", "nexthop": "10.10.0.9"}]))(&mut s);
        let branch = (0, In, "10.99.1.5", 22);
        assert_eq!(s.after(|_| {}, branch), Same);
        assert_eq!(s.after(routes(json!([])), branch), Cut(CutReason::NoRoute));
        // 지사는 유동 IP로 온 것이 아니다.
        assert_eq!(s.after(|s| s.fips[0].spec.target = None, branch), Same);
        // db의 VM으로 오는 것도(라우터를 지난다)
        assert_eq!(
            s.after(routes(json!([])), (3, In, "10.99.1.5", 22)),
            Cut(CutReason::NoRoute)
        );
        // 바깥 손님이나 안쪽 손님에게 가는 응답을 다른 다음 홉으로 돌리면 모른다.
        let s = sample();
        let astray = json!([{"destination": "198.51.100.0/24", "nexthop": "10.10.0.9"}]);
        assert_eq!(s.after(routes(astray), (0, In, OUT, 22)), Unknown);
        let astray = || routes(json!([{"destination": "10.20.0.11/32", "nexthop": "10.10.0.9"}]));
        assert_eq!(s.after(astray(), (3, Out, "10.10.0.11", 5432)), Unknown);
        assert_eq!(s.after(astray(), (0, In, "10.20.0.11", 5432)), Unknown);
    }

    #[test]
    fn another_external_network_is_another_way() {
        let mut s = sample();
        s.networks.push(res(
            "ext6",
            json!({"sdn": {"provider": {"physnet": "ext6"}},
                   "subnets": [{"cidr": "192.0.2.0/24"}, {"cidr": "2001:db8:f::/64"}]}),
        ));
        s.routers[0].spec.external = serde_json::from_value(
            json!({"network": "ext6", "ips": ["192.0.2.10", "2001:db8:f::10"]}),
        )
        .unwrap();
        let v4_only = |s: &mut Sample| {
            s.routers[0].spec.external =
                serde_json::from_value(json!({"network": "ext", "ips": ["203.0.113.10"]})).unwrap();
        };
        assert_eq!(
            s.after(v4_only, (0, In, "2001:db8:99::1", 22)),
            Cut(CutReason::NoRoute)
        );
    }

    #[test]
    fn a_vnf_on_either_side_is_unknown() {
        let vnf = || {
            policy(json!({"priority": 10, "from_network": "web",
                          "action": {"type": "reroute", "nexthop": "10.10.0.9"}}))
        };
        let mut s = sample();
        assert_eq!(s.after(vnf(), (1, Out, "203.0.113.50", 22)), Unknown);
        vnf()(&mut s);
        let open = |s: &mut Sample| s.routers[0].spec.policies.clear();
        assert_eq!(s.after(open, (1, Out, OUT, 443)), Unknown);
        assert_eq!(s.after(|_| {}, (1, Out, OUT, 443)), Same);
    }

    /// 유동 IP로 가는 손님도 자기 쪽 주소나 게이트웨이가 바뀌면 다시 맺는다.
    #[test]
    fn the_clients_own_side_counts() {
        let s = sample();
        let moved = |s: &mut Sample| {
            s.gateways.insert(s.routers[0].id, Uuid::from_u128(2));
        };
        assert_eq!(s.after(moved, (3, Out, "203.0.113.50", 22)), Changed);
        let address = |s: &mut Sample| {
            s.routers[0].spec.external.as_mut().unwrap().ips = vec!["203.0.113.11".parse().unwrap()]
        };
        assert_eq!(s.after(address, (3, Out, "203.0.113.50", 22)), Changed);
    }

    /// SNAT를 끄면 물리 망에 돌아올 경로가 있는지 모른다.
    #[test]
    fn snat_off_is_unknown() {
        let s = sample();
        let off = |s: &mut Sample| {
            s.routers[0].spec.external = serde_json::from_value(
                json!({"network": "ext", "ips": ["203.0.113.10"], "snat": false}),
            )
            .unwrap();
        };
        assert_eq!(s.after(off, (1, Out, OUT, 443)), Unknown);
    }

    #[test]
    fn a_moved_fip_leaves_the_old_vm() {
        let s = sample();
        let other = |s: &mut Sample| {
            s.fips[0].spec.target =
                serde_json::from_value(json!({"vm": s.vms[2].id, "mac": W3})).unwrap()
        };
        assert_eq!(s.after(other, (0, In, OUT, 22)), Cut(CutReason::NoAddress));
    }

    #[test]
    fn stopped_vms_cut_their_peers() {
        let s = sample();
        let stop = |i: usize| {
            move |s: &mut Sample| {
                s.stopped.insert(s.vms[i].id);
            }
        };
        let gone = Cut(CutReason::EndpointStops);
        assert_eq!(s.after(stop(3), (3, Out, "", 1)), gone);
        assert_eq!(s.after(stop(3), (0, Out, "10.20.0.11", 5432)), gone);
        assert_eq!(s.after(stop(3), (0, In, "10.20.0.11", 22)), gone);
        assert_eq!(s.after(stop(1), (0, Out, "10.10.0.12", 5432)), gone);
        assert_eq!(s.after(stop(0), (4, Out, "203.0.113.50", 22)), gone);
        assert_eq!(s.after(stop(1), (0, Out, "10.20.0.11", 5432)), Same);
        // LB는 남은 구성원으로 이어지고, 모두 멈추면 끊긴다.
        let vip = (2, Out, "10.10.0.100", 80);
        assert_eq!(s.after(stop(1), vip), Changed);
        let both = |s: &mut Sample| s.stopped.extend([s.vms[0].id, s.vms[1].id]);
        assert_eq!(s.after(both, vip), Cut(CutReason::NoMember));
    }
}
