//! SDN 라우터의 BGP(계획 184, 기능 `router-bgp`): 라우터가 자기 외부 주소로 물리 라우터와 이야기해 유동 IP·부하 분산 VIP·안쪽
//! 네트워크를 알리고, 받겠다고 적은 접두사만 배운다. 세션은 지금 게이트웨이인 노드의 FRR이 맺는다. 알릴 목록([`advertised`])은
//! 원하는 상태에서 셈하는 순수 함수이고, 화면이 보여 주는 것과 노드가 쓰는 것이 같다.

use std::collections::BTreeSet;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::RouterSpec;
use crate::cloud_init::PASSWORD_MASK;
use crate::floating_ip::FloatingIp;
use crate::load_balancer::LoadBalancer;
use crate::network::Network;
use crate::secret::Secret;
use crate::security_group::Cidr;
use crate::vm::Vm;

/// 라우터 하나의 BGP 이웃 수 상한
pub const MAX_NEIGHBORS: usize = 4;
/// 받을 접두사 수 상한
pub const MAX_ACCEPT: usize = 64;
/// TCP MD5 비밀번호의 길이 상한(Linux 커널 `TCP_MD5SIG_MAXKEYLEN`)
pub const MAX_PASSWORD: usize = 80;
/// 이웃 하나에서 받는 경로 수 상한. 넘으면 세션을 내린다.
pub const MAX_PREFIXES: u32 = 1000;

/// ovn-controller가 게이트웨이 노드에 만드는, 라우터 `router`의 VRF 장치 이름(15자)
pub fn vrf_name(router: Uuid) -> String {
    format!("oplr{:011x}", router.as_u128() & 0xfff_ffff_ffff)
}

/// 그 VRF의 경로 표 번호. 노드의 다른 표(main·local·6081)와 겹치지 않게 2^30부터 쓴다.
pub fn vrf_table(router: Uuid) -> u32 {
    (1 << 30) | (router.as_u128() as u32 & 0x3fff_ffff)
}

/// 라우터의 외부 주소로 온 BGP·BFD를 받는 논리 스위치 포트(노드 장치의 `iface-id`)
pub fn port_name(router: Uuid) -> String {
    format!("opl-bgp-{router}")
}

/// 라우터의 BGP
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RouterBgp {
    /// 이 라우터의 AS 번호
    pub asn: u32,
    /// 물리 라우터(1~4개)
    pub neighbors: Vec<BgpNeighbor>,
    #[serde(default, skip_serializing_if = "is_default")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub advertise: BgpAdvertise,
    /// 받을 접두사(64개까지). 그 안의 더 좁은 경로도 받는다. `0.0.0.0/0`·`::/0`은 기본 경로 하나만 뜻하고, 배우면 외부 서브넷
    /// 게이트웨이 대신 쓴다. 비면 아무것도 배우지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>, default))]
    pub accept: Vec<Cidr>,
}

/// BGP 이웃 하나(외부 서브넷 안의 물리 라우터)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct BgpNeighbor {
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "ip"))]
    pub address: IpAddr,
    pub asn: u32,
    /// TCP MD5 비밀번호(공백 없는 ASCII 80자까지). 응답에서는 `********`로 가리고, 그대로 되보내면 저장한 값을 둔다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = String, nullable = false, default))]
    pub password: Option<Secret>,
    /// BFD로 이웃이 끊긴 것을 빨리 안다. 없으면 참이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub bfd: Option<bool>,
    /// 200자 이하
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub description: Option<String>,
}

impl BgpNeighbor {
    /// BFD를 쓰는지(없으면 참)
    pub fn bfd(&self) -> bool {
        self.bfd.unwrap_or(true)
    }
}

/// 알릴 것
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct BgpAdvertise {
    /// 이 라우터를 지나는 유동 IP. 없으면 참이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub floating_ips: Option<bool>,
    /// 이 라우터를 지나는 부하 분산의 외부 VIP. 없으면 참이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub load_balancers: Option<bool>,
    /// 알려도 되는 내부 서브넷. SNAT를 끈 라우터에서만. 인터페이스 네트워크에 지금 있는 것만 알린다. 이름이 아니라 접두사를
    /// 적는 것은, 네트워크 관리자가 서브넷을 바꿔 허락하지 않은 주소를 물리망에 알리지 못하게 하려는 것이다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>, default))]
    pub subnets: Vec<Cidr>,
}

impl RouterBgp {
    /// 응답으로 낼 때: 비밀번호를 [`PASSWORD_MASK`]로 가린다.
    pub fn redact(&mut self) {
        redact(&mut self.neighbors);
    }

    /// 가린 비밀번호를 저장한 것(`old`의 같은 주소·AS 이웃)으로 되돌린다. 저장한 것이 없으면 그 이웃의 주소
    pub fn keep_passwords(&mut self, old: Option<&RouterBgp>) -> Result<(), IpAddr> {
        keep_passwords(&mut self.neighbors, old.map_or(&[], |o| &o.neighbors))
    }
}

pub(crate) fn redact(neighbors: &mut [BgpNeighbor]) {
    for n in neighbors {
        if n.password.is_some() {
            n.password = Some(Secret::new(PASSWORD_MASK));
        }
    }
}

pub(crate) fn keep_passwords(
    neighbors: &mut [BgpNeighbor],
    old: &[BgpNeighbor],
) -> Result<(), IpAddr> {
    for n in neighbors {
        if n.password.as_ref().map(Secret::expose) != Some(PASSWORD_MASK) {
            continue;
        }
        n.password = Some(
            old.iter()
                .find(|o| (o.address, o.asn) == (n.address, n.asn))
                .and_then(|o| o.password.clone())
                .ok_or(n.address)?,
        );
    }
    Ok(())
}

/// 이웃 비밀번호 가리기의 JSON 판(watch 이벤트의 라우터 스펙 `bgp`, 네트워크 영역 스펙 `evpn`)
pub fn redact_json(spec: &mut serde_json::Value, field: &str) {
    let neighbors = spec
        .get_mut(field)
        .and_then(|b| b.get_mut("neighbors"))
        .and_then(serde_json::Value::as_array_mut);
    for n in neighbors.into_iter().flatten() {
        if let Some(p) = n.get_mut("password") {
            *p = PASSWORD_MASK.into();
        }
    }
}

/// 게이트웨이 노드가 알리는 라우터 하나의 BGP(`NodeStatus.bgp`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeBgp {
    pub router: Uuid,
    pub sessions: Vec<BgpSession>,
    /// BGP를 돌리지 못하는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
}

/// 이웃 하나의 세션
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BgpSession {
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = "ip"))]
    pub neighbor: IpAddr,
    pub established: bool,
    /// 지금 상태가 된 때(유닉스 초)
    pub since: u64,
    /// 받아들인 경로와 알린 경로의 수
    pub received: u32,
    pub sent: u32,
}

fn is_default(a: &BgpAdvertise) -> bool {
    *a == BgpAdvertise::default()
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BgpError {
    #[error("BGP needs an external gateway on the router")]
    NoExternal,
    #[error("AS number {0} is reserved")]
    ReservedAsn(u32),
    #[error("BGP needs between 1 and {MAX_NEIGHBORS} neighbors")]
    NeighborCount,
    #[error("BGP neighbor {0} is given twice")]
    DuplicateNeighbor(IpAddr),
    #[error(
        "BGP neighbor {0}: the password must be 1 to {MAX_PASSWORD} printable ASCII characters without spaces"
    )]
    Password(IpAddr),
    #[error("BGP neighbor {0}: description must be at most {max} characters", max = super::MAX_DESCRIPTION)]
    LongDescription(IpAddr),
    #[error("BGP can accept at most {MAX_ACCEPT} prefixes")]
    TooManyAccept,
    #[error("BGP accept prefix {0} is given twice")]
    DuplicateAccept(Cidr),
    #[error("BGP accept prefix {0} needs a neighbor of the same address family")]
    AcceptFamily(Cidr),
    #[error("BGP can advertise subnets only when the router's SNAT is off")]
    SubnetsNeedNoSnat,
    #[error("BGP can advertise at most {MAX_ACCEPT} subnets")]
    TooManySubnets,
    #[error("BGP advertised subnet {0} is given twice")]
    DuplicateSubnet(Cidr),
}

pub(crate) fn check_asn(asn: u32) -> Result<(), BgpError> {
    // 0(RFC 7607), AS_TRANS(RFC 6793), 마지막 16·32비트 번호(RFC 7300)
    if matches!(asn, 0 | 23456 | 65535 | u32::MAX) {
        return Err(BgpError::ReservedAsn(asn));
    }
    Ok(())
}

pub(crate) fn check_neighbors(neighbors: &[BgpNeighbor]) -> Result<(), BgpError> {
    if neighbors.is_empty() || neighbors.len() > MAX_NEIGHBORS {
        return Err(BgpError::NeighborCount);
    }
    let mut seen = BTreeSet::new();
    for n in neighbors {
        check_asn(n.asn)?;
        if !seen.insert(n.address.to_canonical()) {
            return Err(BgpError::DuplicateNeighbor(n.address));
        }
        // 노드의 FRR 설정 한 줄에 들어간다: 공백·줄바꿈이 있으면 다른 설정이 된다.
        if let Some(p) = n.password.as_ref().map(Secret::expose)
            && (p.is_empty() || p.len() > MAX_PASSWORD || !p.bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err(BgpError::Password(n.address));
        }
        if n.description
            .as_ref()
            .is_some_and(|d| d.chars().count() > super::MAX_DESCRIPTION)
        {
            return Err(BgpError::LongDescription(n.address));
        }
    }
    Ok(())
}

impl RouterBgp {
    /// 라우터 스펙만으로 보는 검사. 이웃이 외부 서브넷 안인지는 API가 본다.
    pub(super) fn validate(&self, router: &RouterSpec) -> Result<(), BgpError> {
        let external = router.external.as_ref().ok_or(BgpError::NoExternal)?;
        check_asn(self.asn)?;
        check_neighbors(&self.neighbors)?;
        if self.accept.len() > MAX_ACCEPT {
            return Err(BgpError::TooManyAccept);
        }
        for (i, c) in self.accept.iter().enumerate() {
            if self.accept[..i].contains(c) {
                return Err(BgpError::DuplicateAccept(*c));
            }
            // 받을 이웃이 없는데 기본 경로를 적으면 자동 기본 경로만 없어진다.
            if !self.speaks(c) {
                return Err(BgpError::AcceptFamily(*c));
            }
        }
        let subnets = &self.advertise.subnets;
        if !subnets.is_empty() && external.snat() {
            return Err(BgpError::SubnetsNeedNoSnat);
        }
        if subnets.len() > MAX_ACCEPT {
            return Err(BgpError::TooManySubnets);
        }
        for (i, c) in subnets.iter().enumerate() {
            if subnets[..i].contains(c) {
                return Err(BgpError::DuplicateSubnet(*c));
            }
        }
        Ok(())
    }

    /// `c`와 같은 주소 체계의 이웃이 있는지. 체계마다 그 체계의 이웃과만 주고받는다.
    fn speaks(&self, c: &Cidr) -> bool {
        let mut all = self.neighbors.iter().map(|n| n.address.to_canonical());
        all.any(|ip| ip.is_ipv4() == c.addr.is_ipv4())
    }
}

/// 라우터 `router`가 알릴 접두사(정렬, 겹침 없음). BGP나 외부가 없으면 비어 있다. 정적 경로와 배운 경로는 알리지 않는다.
pub fn advertised(
    router: &RouterSpec,
    networks: &[Network],
    vms: &[Vm],
    floating_ips: &[FloatingIp],
    load_balancers: &[LoadBalancer],
) -> Vec<Cidr> {
    let (Some(bgp), Some(external)) = (&router.bgp, &router.external) else {
        return Vec::new();
    };
    let inside = |network: &str| router.interfaces.iter().any(|i| i.network == network);
    let host = |ip: IpAddr| Cidr {
        addr: ip,
        prefix: if ip.is_ipv4() { 32 } else { 128 },
    };
    let mut out = BTreeSet::new();
    if bgp.advertise.floating_ips.unwrap_or(true) {
        for f in floating_ips
            .iter()
            .filter(|f| f.spec.network == external.network)
        {
            let (Some(address), Some(t)) = (f.spec.address, f.spec.target) else {
                continue;
            };
            let routed = vms
                .iter()
                .filter(|v| v.id == t.vm && !v.spec.template)
                .flat_map(|v| &v.spec.nics)
                .any(|n| n.mac == Some(t.mac) && inside(&n.network));
            if routed {
                out.insert(host(address.to_canonical()));
            }
        }
    }
    if bgp.advertise.load_balancers.unwrap_or(true) {
        out.extend(
            load_balancers
                .iter()
                .filter(|l| inside(&l.spec.network))
                .filter_map(|l| l.spec.external.as_ref())
                .filter(|e| e.network == external.network)
                .filter_map(|e| e.ip)
                .map(|ip| host(ip.into())),
        );
    }
    out.extend(
        networks
            .iter()
            .filter(|n| inside(&n.name))
            .flat_map(|n| n.spec.subnets.iter().map(|s| s.cidr))
            .filter(|c| bgp.advertise.subnets.contains(c)),
    );
    out.into_iter().filter(|c| bgp.speaks(c)).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::router::RouterError;

    fn spec(bgp: Value) -> RouterSpec {
        serde_json::from_value(json!({
            "external": { "network": "ext", "ips": ["172.24.4.10"], "snat": false },
            "interfaces": [{ "network": "t1" }],
            "bgp": bgp
        }))
        .unwrap()
    }

    fn one() -> Value {
        json!({ "asn": 65010, "neighbors": [{ "address": "172.24.4.1", "asn": 65000 }] })
    }

    #[test]
    fn storage_format_round_trips() {
        for v in [
            one(),
            json!({ "asn": 4200000001u32,
                "neighbors": [{ "address": "172.24.4.1", "asn": 65000, "password": "s3cret!", "bfd": false, "description": "tor" }],
                "advertise": { "floating_ips": false, "load_balancers": false, "subnets": ["10.10.0.0/24"] },
                "accept": ["0.0.0.0/0", "10.0.0.0/8"] }),
        ] {
            let r = spec(v.clone());
            assert_eq!(serde_json::to_value(&r.bgp).unwrap(), v);
            assert_eq!(r.validate(), Ok(()));
            assert!(!format!("{r:?}").contains("s3cret"));
        }
        assert!(spec(one()).bgp.unwrap().neighbors[0].bfd());
    }

    #[test]
    fn passwords_are_hidden_and_kept_for_the_same_neighbor() {
        let mut old = one();
        old["neighbors"][0]["password"] = json!("s3cret");
        let old = spec(old);
        let mut shown = old.clone();
        shown.bgp.as_mut().unwrap().redact();
        let mut json = serde_json::to_value(&old).unwrap();
        redact_json(&mut json, "bgp");
        assert_eq!(json, serde_json::to_value(&shown).unwrap());
        assert_eq!(json["bgp"]["neighbors"][0]["password"], PASSWORD_MASK);
        let (old, mut back) = (old.bgp.unwrap(), shown.bgp.unwrap());
        let ip = back.neighbors[0].address;
        assert_eq!(back.clone().keep_passwords(None), Err(ip));
        // 다른 상대에게 저장한 비밀번호를 보내지 않는다.
        let mut moved = back.clone();
        moved.neighbors[0].asn = 65001;
        assert_eq!(moved.keep_passwords(Some(&old)), Err(ip));
        assert_eq!(back.keep_passwords(Some(&old)), Ok(()));
        assert_eq!(back, old);
    }

    #[test]
    fn device_names_fit_and_tables_stay_out_of_the_way() {
        let id = Uuid::from_u128(u128::MAX);
        assert_eq!(vrf_name(id), "oplrfffffffffff");
        assert_eq!(vrf_name(Uuid::from_u128(1)).len(), 15);
        assert_eq!(vrf_table(id), i32::MAX as u32);
        assert_eq!(vrf_table(Uuid::from_u128(1)), (1 << 30) + 1);
    }

    #[test]
    fn validates() {
        let set = |at: &str, v: Value| {
            let mut b = one();
            b[at] = v;
            spec(b)
        };
        let peer = |v: Value| {
            let mut n = json!({ "address": "172.24.4.1", "asn": 65000 });
            for (k, v) in v.as_object().unwrap() {
                n[k] = v.clone();
            }
            set("neighbors", json!([n]))
        };
        let ip: IpAddr = "172.24.4.1".parse().unwrap();
        let n = |i: usize| json!({ "address": format!("172.24.4.{i}"), "asn": 65000 });
        let mut cases = vec![
            (set("neighbors", json!([])), BgpError::NeighborCount),
            (
                set("neighbors", json!((1..=5).map(n).collect::<Vec<_>>())),
                BgpError::NeighborCount,
            ),
            (
                set("neighbors", json!([n(1), n(1)])),
                BgpError::DuplicateNeighbor(ip),
            ),
            (peer(json!({ "asn": 0 })), BgpError::ReservedAsn(0)),
            (
                peer(json!({ "description": "x".repeat(201) })),
                BgpError::LongDescription(ip),
            ),
            (
                set("accept", json!(["10.0.0.0/8", "10.0.0.0/8"])),
                BgpError::DuplicateAccept("10.0.0.0/8".parse().unwrap()),
            ),
            (
                set(
                    "accept",
                    json!(
                        (0..65)
                            .map(|i| format!("10.{i}.0.0/16"))
                            .collect::<Vec<_>>()
                    ),
                ),
                BgpError::TooManyAccept,
            ),
            (
                set("accept", json!(["::/0"])),
                BgpError::AcceptFamily("::/0".parse().unwrap()),
            ),
            (
                set(
                    "advertise",
                    json!({ "subnets": ["10.10.0.0/24", "10.10.0.0/24"] }),
                ),
                BgpError::DuplicateSubnet("10.10.0.0/24".parse().unwrap()),
            ),
        ];
        for asn in [0, 23456, 65535, u32::MAX] {
            cases.push((set("asn", json!(asn)), BgpError::ReservedAsn(asn)));
        }
        // 설정 줄을 늘리거나 가를 수 있는 글자는 받지 않는다.
        for p in ["", "a b", "a\nneighbor", "비밀", &"x".repeat(81)] {
            cases.push((peer(json!({ "password": p })), BgpError::Password(ip)));
        }
        let mut snat = set("advertise", json!({ "subnets": ["10.10.0.0/24"] }));
        snat.external.as_mut().unwrap().snat = None;
        cases.push((snat, BgpError::SubnetsNeedNoSnat));
        let mut inside = spec(one());
        inside.external = None;
        cases.push((inside, BgpError::NoExternal));
        for (s, e) in cases {
            assert_eq!(s.validate(), Err(RouterError::Bgp(e)), "{s:?}");
        }
    }

    #[test]
    fn advertises_only_what_goes_through_the_router() {
        use crate::resource::Resource;
        let vm = |name: &str, net: &str, mac: &str| -> Vm {
            Resource::new(
                name.to_string(),
                serde_json::from_value(json!({ "cpu": { "cores": 1 }, "memory_mib": 512, "firmware": "bios", "machine": "virt",
                    "nics": [{ "network": net, "mac": mac, "model": "virtio" }] }))
                .unwrap(),
            )
        };
        let vms = [
            vm("a", "t1", "0a:00:00:00:00:01"),
            vm("b", "other", "0a:00:00:00:00:02"),
        ];
        let fip = |net: &str, ip: &str, to: Option<usize>| -> FloatingIp {
            let target = to.map(|i| json!({ "vm": vms[i].id, "mac": vms[i].spec.nics[0].mac }));
            let mut v = json!({ "network": net, "address": ip });
            if let Some(t) = target {
                v["target"] = t;
            }
            Resource::new(ip.to_string(), serde_json::from_value(v).unwrap())
        };
        let fips = [
            fip("ext", "172.24.4.100", Some(0)),
            fip("ext", "172.24.4.101", Some(1)),
            fip("ext", "172.24.4.102", None),
            fip("ext2", "172.24.5.100", Some(0)),
        ];
        let lb = |net: &str, ext: &str, ip: &str| -> LoadBalancer {
            Resource::new(
                ip.to_string(),
                serde_json::from_value(json!({ "network": net,
                    "external": { "network": ext, "ip": ip }, "listeners": [] }))
                .unwrap(),
            )
        };
        let lbs = [
            lb("t1", "ext", "172.24.4.200"),
            lb("other", "ext", "172.24.4.201"),
            lb("t1", "ext2", "172.24.5.200"),
        ];
        let nets: Vec<Network> = vec![Resource::new(
            "t1".to_string(),
            serde_json::from_value(json!({ "sdn": {},
                "subnets": [{ "cidr": "10.10.0.0/24" }, { "cidr": "fd10::/64" }] }))
            .unwrap(),
        )];
        let list = |r: &RouterSpec| {
            advertised(r, &nets, &vms, &fips, &lbs)
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        };
        let mut r = spec(one());
        assert_eq!(list(&r), ["172.24.4.100/32", "172.24.4.200/32"]);
        let b = r.bgp.as_mut().unwrap();
        b.advertise.floating_ips = Some(false);
        b.advertise.load_balancers = Some(false);
        assert!(list(&r).is_empty());
        // 허락한 접두사 가운데 지금 있는 것만, 이웃이 있는 체계만
        r.bgp.as_mut().unwrap().advertise.subnets = ["10.10.0.0/24", "10.0.5.0/24", "fd10::/64"]
            .map(|c| c.parse().unwrap())
            .to_vec();
        assert_eq!(list(&r), ["10.10.0.0/24"]);
        r.bgp = None;
        assert!(list(&r).is_empty());
    }
}
