//! SDN 라우터(계획 66 §9): 오버레이 SDN 네트워크(서브넷 게이트웨이)를 잇는 OVN 분산 논리 라우터, 정적 경로, 공급자
//! 네트워크로 나가는 외부 게이트웨이(SNAT). 네트워크 폴더에 산다. 원하는 상태만 Raft에 있고 리더 `OvnSync`가 NB의
//! `Logical_Router`·라우터 포트·경로·NAT·`HA_Chassis_Group`으로 옮겨 쓴다. 게이트웨이 주인 같은 살아 있는 상태는 Raft에
//! 쓰지 않고 보기에서 NB를 읽는다.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::resource::{Kind, Resource, ResourceSpec};
use crate::security_group::{Cidr, PortRange};

pub mod bgp;

pub type Router = Resource<RouterSpec, RouterStatus>;

/// 라우터 하나의 인터페이스 수 상한
pub const MAX_INTERFACES: usize = 16;
/// 라우터 하나의 정적 경로 수 상한
pub const MAX_ROUTES: usize = 64;
/// 설명의 길이 상한(글자)
pub const MAX_DESCRIPTION: usize = 200;
/// 라우터 하나의 정책 수 상한(계획 139-3)
pub const MAX_POLICIES: usize = 64;
/// 정책 우선순위의 가장 큰 값(OVN `Logical_Router_Policy.priority`)
pub const MAX_POLICY_PRIORITY: u16 = 32767;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RouterSpec {
    /// 든 네트워크 폴더(`Folder` id). 없으면 네트워크 트리의 루트다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<Uuid>,
    /// 200자 이하
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub description: Option<String>,
    /// 외부 게이트웨이(공급자 네트워크). 없으면 라우터는 안쪽 네트워크끼리만 잇는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub external: Option<RouterExternal>,
    /// 잇는 오버레이 SDN 네트워크(16개까지). 그 네트워크의 서브넷 게이트웨이가 라우터 포트 주소다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub interfaces: Vec<RouterInterface>,
    /// 정적 경로(64개까지). 외부가 있으면 기본 경로는 외부 서브넷 게이트웨이로 저절로 생긴다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub routes: Vec<StaticRoute>,
    /// 정책(계획 139-3, 64개까지): 들어온 네트워크·주소·프로토콜로 고른 트래픽을 다른 다음 홉(VNF)으로 돌리거나 버리거나
    /// 그대로 보낸다. 기능 `router-policies`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub policies: Vec<RouterPolicy>,
    /// 물리 라우터와의 BGP(계획 184). 켜고 바꾸기는 루트 `cluster.admin`. 기능 `router-bgp`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub bgp: Option<bgp::RouterBgp>,
}

impl ResourceSpec for RouterSpec {
    const KIND: Kind = Kind::Router;
    type Status = RouterStatus;
}

/// 지금은 칸이 없다(게이트웨이 주인·순위는 보기가 NB에서 읽는다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct RouterStatus {}

/// 라우터의 외부 게이트웨이
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RouterExternal {
    /// 공급자 네트워크 이름
    pub network: String,
    /// 라우터의 외부 주소(체계마다 하나). API가 그 네트워크의 유동 IP 풀(없으면 풀)에서 채운다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>, default))]
    pub ips: Vec<IpAddr>,
    /// 안쪽 IPv4 서브넷의 보낸 주소를 외부 주소로 바꾼다(SNAT). 없으면 참이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub snat: Option<bool>,
}

impl RouterExternal {
    /// SNAT를 하는지(없으면 참)
    pub fn snat(&self) -> bool {
        self.snat.unwrap_or(true)
    }
}

/// 라우터 인터페이스 하나(오버레이 SDN 네트워크)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RouterInterface {
    /// 네트워크 이름
    pub network: String,
}

/// 정적 경로
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct StaticRoute {
    #[cfg_attr(feature = "openapi", schema(value_type = String, example = "10.20.0.0/16"))]
    pub destination: Cidr,
    /// 다음 홉(붙은 서브넷 안의 주소, 같은 체계)
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "ip"))]
    pub nexthop: IpAddr,
}

/// 라우터 정책 하나(계획 139-3). 조건은 모두 맞아야 한다(그리고). 사용자는 OVN 조건식을 쓰지 않고, 서버가 이 칸들로
/// `match`를 만든다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RouterPolicy {
    /// 1~32767, 클수록 먼저. 라우터 안에서 겹치지 않는다.
    pub priority: u16,
    /// 이 네트워크(이 라우터의 인터페이스)에서 들어온 트래픽만
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub from_network: Option<String>,
    /// 보낸 주소(CIDR)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, value_type = String, example = "10.10.0.0/24")
    )]
    pub source: Option<Cidr>,
    /// 받는 주소(CIDR)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, value_type = String, example = "0.0.0.0/0")
    )]
    pub destination: Option<Cidr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub protocol: Option<PolicyProtocol>,
    /// 목적지 포트 `"80"` 또는 `"80-443"`. tcp·udp에서만.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, value_type = String, example = "80-443")
    )]
    pub ports: Option<PortRange>,
    pub action: PolicyAction,
    /// 200자 이하
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub description: Option<String>,
}

/// 정책의 프로토콜. `icmp`는 체계를 따른다(IPv4면 ICMP, IPv6이면 ICMPv6, 모르면 둘 다).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum PolicyProtocol {
    Tcp,
    Udp,
    Icmp,
}

/// 정책의 동작
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum PolicyAction {
    /// 다음 홉(붙은 서브넷 안의 주소 — 보통 VNF VM)으로 돌린다.
    Reroute {
        #[cfg_attr(feature = "openapi", schema(value_type = String, format = "ip"))]
        nexthop: IpAddr,
    },
    /// 버린다. (빈 칸 모양은 모르는 칸을 거절하려고 — 꼬리표 enum의 단위 변형은 남는 칸을 버린다)
    Drop {},
    /// 보통 경로로 보낸다(낮은 우선순위의 정책을 건너뛴다).
    Allow {},
}

impl RouterPolicy {
    /// 출발·목적지·다음 홉으로 정해진 주소 체계(IPv4면 참). 셋 다 없으면 None.
    pub fn family_v4(&self) -> Option<bool> {
        self.families().into_iter().flatten().next()
    }

    /// 출발·목적지·다음 홉 각각의 체계(IPv4면 참)
    fn families(&self) -> [Option<bool>; 3] {
        let hop = match self.action {
            PolicyAction::Reroute { nexthop } => Some(nexthop.to_canonical().is_ipv4()),
            _ => None,
        };
        [
            self.source.map(|c| c.addr.is_ipv4()),
            self.destination.map(|c| c.addr.is_ipv4()),
            hop,
        ]
    }

    fn validate(&self, interfaces: &[RouterInterface]) -> Result<(), RouterError> {
        let p = self.priority;
        if p == 0 || p > MAX_POLICY_PRIORITY {
            return Err(RouterError::PolicyPriority(p));
        }
        if self
            .description
            .as_ref()
            .is_some_and(|d| d.chars().count() > MAX_DESCRIPTION)
        {
            return Err(RouterError::LongDescription);
        }
        if self.from_network.is_none()
            && self.source.is_none()
            && self.destination.is_none()
            && self.protocol.is_none()
        {
            return Err(RouterError::PolicyNoCondition(p));
        }
        if let Some(n) = &self.from_network
            && !interfaces.iter().any(|i| &i.network == n)
        {
            return Err(RouterError::PolicyNotInterface(p, n.clone()));
        }
        if self.ports.is_some()
            && !matches!(
                self.protocol,
                Some(PolicyProtocol::Tcp | PolicyProtocol::Udp)
            )
        {
            return Err(RouterError::PolicyPortsNeedTcpOrUdp(p));
        }
        let families = self.families();
        let mut known = families.iter().flatten();
        if let Some(first) = known.next()
            && known.any(|f| f != first)
        {
            return Err(RouterError::PolicyFamily(p));
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RouterError {
    #[error("a router can have at most {MAX_INTERFACES} interfaces")]
    TooManyInterfaces,
    #[error("network {0:?} is a router interface twice")]
    DuplicateInterface(String),
    #[error("a router can have at most {MAX_ROUTES} routes")]
    TooManyRoutes,
    #[error("route {0}: the nexthop {1} is not of the destination's address family")]
    RouteFamily(Cidr, IpAddr),
    #[error("route {0} is given twice")]
    DuplicateRoute(Cidr),
    #[error(
        "route {0}: a router with an external gateway gets its default route from the external subnet's gateway"
    )]
    DefaultRouteWithExternal(Cidr),
    #[error("the external gateway can have at most one IPv4 and one IPv6 address")]
    ExternalIps,
    #[error("description must be at most {MAX_DESCRIPTION} characters")]
    LongDescription,
    #[error("a router can have at most {MAX_POLICIES} policies")]
    TooManyPolicies,
    #[error("policy priority {0} must be between 1 and {MAX_POLICY_PRIORITY}")]
    PolicyPriority(u16),
    #[error("policy priority {0} is given twice")]
    DuplicatePolicy(u16),
    #[error(
        "policy {0}: give at least one condition (from network, source, destination or protocol); to match everything use destination 0.0.0.0/0"
    )]
    PolicyNoCondition(u16),
    #[error("policy {0}: network {1:?} is not an interface of this router")]
    PolicyNotInterface(u16, String),
    #[error("policy {0}: ports need protocol tcp or udp")]
    PolicyPortsNeedTcpOrUdp(u16),
    #[error("policy {0}: source, destination and nexthop must be of the same address family")]
    PolicyFamily(u16),
    #[error(transparent)]
    Bgp(#[from] bgp::BgpError),
}

impl RouterSpec {
    /// 스펙만으로 보는 검사. 네트워크를 알아야 하는 검사(인터페이스가 서브넷 있는 오버레이 SDN, 외부가 공급자 네트워크,
    /// 서브넷끼리 겹치지 않음, 다음 홉이 붙은 서브넷 안)는 API가 한다.
    pub fn validate(&self) -> Result<(), RouterError> {
        if self
            .description
            .as_ref()
            .is_some_and(|d| d.chars().count() > MAX_DESCRIPTION)
        {
            return Err(RouterError::LongDescription);
        }
        if self.interfaces.len() > MAX_INTERFACES {
            return Err(RouterError::TooManyInterfaces);
        }
        for (i, a) in self.interfaces.iter().enumerate() {
            if self.interfaces[..i].iter().any(|b| b.network == a.network) {
                return Err(RouterError::DuplicateInterface(a.network.clone()));
            }
        }
        if self.routes.len() > MAX_ROUTES {
            return Err(RouterError::TooManyRoutes);
        }
        for (i, r) in self.routes.iter().enumerate() {
            if r.destination.addr.is_ipv4() != r.nexthop.to_canonical().is_ipv4() {
                return Err(RouterError::RouteFamily(r.destination, r.nexthop));
            }
            if self.routes[..i]
                .iter()
                .any(|o| o.destination == r.destination)
            {
                return Err(RouterError::DuplicateRoute(r.destination));
            }
            if self.external.is_some() && r.destination.prefix == 0 {
                return Err(RouterError::DefaultRouteWithExternal(r.destination));
            }
        }
        if self.policies.len() > MAX_POLICIES {
            return Err(RouterError::TooManyPolicies);
        }
        for (i, p) in self.policies.iter().enumerate() {
            p.validate(&self.interfaces)?;
            if self.policies[..i].iter().any(|o| o.priority == p.priority) {
                return Err(RouterError::DuplicatePolicy(p.priority));
            }
        }
        if let Some(ext) = &self.external {
            let v4 = ext.ips.iter().filter(|ip| ip.to_canonical().is_ipv4());
            if v4.count() > 1 || ext.ips.iter().filter(|ip| ip.is_ipv6()).count() > 1 {
                return Err(RouterError::ExternalIps);
            }
        }
        if let Some(b) = &self.bgp {
            b.validate(self)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(v: serde_json::Value) -> RouterSpec {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn storage_format_round_trips() {
        assert_eq!(serde_json::to_string(&RouterSpec::default()).unwrap(), "{}");
        let json = serde_json::json!({
            "folder": "00000000-0000-0000-0000-000000000003",
            "description": "edge",
            "external": { "network": "ext", "ips": ["203.0.113.10", "2001:db8::10"], "snat": false },
            "interfaces": [{ "network": "t1" }, { "network": "t2" }],
            "routes": [{ "destination": "10.20.0.0/16", "nexthop": "10.10.0.5" }]
        });
        let r = spec(json.clone());
        assert_eq!(serde_json::to_value(&r).unwrap(), json);
        assert!(!r.external.as_ref().unwrap().snat());
        assert_eq!(r.validate(), Ok(()));
        let ext: RouterExternal =
            serde_json::from_value(serde_json::json!({ "network": "ext" })).unwrap();
        assert!(ext.snat());
        assert_eq!(
            serde_json::to_value(&ext).unwrap(),
            serde_json::json!({ "network": "ext" })
        );
        assert!(serde_json::from_value::<RouterSpec>(serde_json::json!({ "peer": "r2" })).is_err());
        assert_eq!(RouterSpec::KIND.as_str(), "router");
    }

    #[test]
    fn validates() {
        let cases = [
            (
                serde_json::json!({ "interfaces": [{ "network": "a" }, { "network": "a" }] }),
                RouterError::DuplicateInterface("a".into()),
            ),
            (
                serde_json::json!({
                    "interfaces": (0..17).map(|i| serde_json::json!({ "network": format!("n{i}") })).collect::<Vec<_>>()
                }),
                RouterError::TooManyInterfaces,
            ),
            (
                serde_json::json!({ "routes": [{ "destination": "10.0.0.0/8", "nexthop": "2001:db8::1" }] }),
                RouterError::RouteFamily(
                    "10.0.0.0/8".parse().unwrap(),
                    "2001:db8::1".parse().unwrap(),
                ),
            ),
            (
                serde_json::json!({ "routes": [
                    { "destination": "10.0.0.0/8", "nexthop": "10.1.0.1" },
                    { "destination": "10.0.0.0/8", "nexthop": "10.1.0.2" }
                ] }),
                RouterError::DuplicateRoute("10.0.0.0/8".parse().unwrap()),
            ),
            (
                serde_json::json!({
                    "external": { "network": "ext" },
                    "routes": [{ "destination": "::/0", "nexthop": "2001:db8::1" }]
                }),
                RouterError::DefaultRouteWithExternal("::/0".parse().unwrap()),
            ),
            (
                serde_json::json!({ "external": { "network": "ext", "ips": ["203.0.113.1", "203.0.113.2"] } }),
                RouterError::ExternalIps,
            ),
            (
                serde_json::json!({ "description": "x".repeat(201) }),
                RouterError::LongDescription,
            ),
        ];
        for (v, err) in cases {
            assert_eq!(spec(v.clone()).validate(), Err(err), "{v}");
        }
        // 외부가 없으면 기본 경로를 직접 줄 수 있다.
        let r = spec(serde_json::json!({
            "routes": [{ "destination": "0.0.0.0/0", "nexthop": "10.0.0.254" }]
        }));
        assert_eq!(r.validate(), Ok(()));
        let routes = (0..65)
            .map(|i| serde_json::json!({ "destination": format!("10.{i}.0.0/16"), "nexthop": "10.0.0.1" }))
            .collect::<Vec<_>>();
        assert_eq!(
            spec(serde_json::json!({ "routes": routes })).validate(),
            Err(RouterError::TooManyRoutes)
        );
    }

    #[test]
    fn policies_round_trip_and_validate() {
        let json = serde_json::json!({
            "interfaces": [{ "network": "t1" }, { "network": "svc1" }],
            "policies": [
                { "priority": 100, "from_network": "t1", "source": "10.10.0.0/24",
                  "destination": "0.0.0.0/0", "protocol": "tcp", "ports": "80-443",
                  "action": { "type": "reroute", "nexthop": "10.30.0.5" }, "description": "fw" },
                { "priority": 90, "destination": "2001:db8::/32", "action": { "type": "drop" } },
                { "priority": 80, "protocol": "icmp", "action": { "type": "allow" } }
            ]
        });
        let r = spec(json.clone());
        assert_eq!(serde_json::to_value(&r).unwrap(), json);
        assert_eq!(r.validate(), Ok(()));
        assert_eq!(r.policies[0].family_v4(), Some(true));
        assert_eq!(r.policies[1].family_v4(), Some(false));
        assert_eq!(r.policies[2].family_v4(), None);
        // 빈 목록은 쓰지 않는다(옛 자료와 같은 모양).
        assert!(
            !serde_json::to_string(&spec(serde_json::json!({ "routes": [] })))
                .unwrap()
                .contains("policies")
        );
        // OVN 조건식이나 모르는 칸·동작은 받지 않는다.
        for bad in [
            serde_json::json!({ "priority": 1, "match": "1", "action": { "type": "drop" } }),
            serde_json::json!({ "priority": 1, "protocol": "sctp", "action": { "type": "drop" } }),
            serde_json::json!({ "priority": 1, "protocol": "tcp", "action": { "type": "next" } }),
            serde_json::json!({ "priority": 1, "protocol": "tcp", "action": { "type": "drop", "nexthop": "10.0.0.1" } }),
            serde_json::json!({ "priority": 1, "source": "10.0.0.1/8", "action": { "type": "drop" } }),
            serde_json::json!({ "priority": 1, "protocol": "tcp", "ports": "0-5", "action": { "type": "drop" } }),
        ] {
            assert!(
                serde_json::from_value::<RouterPolicy>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn policies_are_checked() {
        let with = |policies: serde_json::Value| {
            spec(serde_json::json!({ "interfaces": [{ "network": "t1" }], "policies": policies }))
                .validate()
        };
        let drop = serde_json::json!({ "type": "drop" });
        let cases = [
            (
                serde_json::json!([{ "priority": 0, "protocol": "tcp", "action": drop }]),
                RouterError::PolicyPriority(0),
            ),
            (
                serde_json::json!([{ "priority": 32768, "protocol": "tcp", "action": drop }]),
                RouterError::PolicyPriority(32768),
            ),
            (
                serde_json::json!([
                    { "priority": 5, "protocol": "tcp", "action": drop },
                    { "priority": 5, "protocol": "udp", "action": drop }
                ]),
                RouterError::DuplicatePolicy(5),
            ),
            (
                serde_json::json!([{ "priority": 5, "action": drop }]),
                RouterError::PolicyNoCondition(5),
            ),
            (
                serde_json::json!([{ "priority": 5, "from_network": "t9", "action": drop }]),
                RouterError::PolicyNotInterface(5, "t9".into()),
            ),
            (
                serde_json::json!([{ "priority": 5, "protocol": "icmp", "ports": "80", "action": drop }]),
                RouterError::PolicyPortsNeedTcpOrUdp(5),
            ),
            (
                serde_json::json!([{ "priority": 5, "source": "10.0.0.0/8", "destination": "::/0", "action": drop }]),
                RouterError::PolicyFamily(5),
            ),
            (
                serde_json::json!([{ "priority": 5, "destination": "10.0.0.0/8",
                    "action": { "type": "reroute", "nexthop": "2001:db8::1" } }]),
                RouterError::PolicyFamily(5),
            ),
            (
                serde_json::json!([{ "priority": 5, "protocol": "tcp", "action": drop,
                    "description": "x".repeat(201) }]),
                RouterError::LongDescription,
            ),
        ];
        for (v, err) in cases {
            assert_eq!(with(v.clone()), Err(err), "{v}");
        }
        let many = (1..=65)
            .map(|i| serde_json::json!({ "priority": i, "protocol": "tcp", "action": drop }))
            .collect::<Vec<_>>();
        assert_eq!(
            with(serde_json::json!(many)),
            Err(RouterError::TooManyPolicies)
        );
        assert_eq!(
            with(
                serde_json::json!([{ "priority": 32767, "from_network": "t1",
                "action": { "type": "reroute", "nexthop": "10.10.0.5" } }])
            ),
            Ok(())
        );
    }
}
