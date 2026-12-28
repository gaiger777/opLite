//! EVPN 영역(계획 185, 기능 `evpn-zone`): 커널 VXLAN 네트워크를 BGP EVPN으로 클러스터 밖의 VTEP(leaf 스위치 따위)까지 늘린다.
//! 노드 사이는 vxlan 영역처럼 고정 FDB로 잇고, 노드의 FRR은 [`EvpnFabric::vteps`]와만 경로를 주고받는다.

use std::net::{IpAddr, Ipv4Addr};

use serde::{Deserialize, Serialize};

use crate::router::bgp::{
    BgpError, BgpNeighbor, BgpSession, check_asn, check_neighbors, keep_passwords, redact,
};

/// 영역 하나의 VTEP 수 상한
pub const MAX_VTEPS: usize = 64;

/// EVPN 영역이 물리망과 이야기하는 방법
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct EvpnFabric {
    /// 노드들의 AS 번호
    pub asn: u32,
    /// 모든 노드가 세션을 맺는 leaf·route reflector(1~4개, IPv4). BFD는 쓰지 않는다.
    pub neighbors: Vec<BgpNeighbor>,
    /// VXLAN을 주고받을 클러스터 밖의 VTEP 주소(1~64개). 다른 VTEP의 경로는 받지 않는다.
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub vteps: Vec<Ipv4Addr>,
}

/// 노드 하나의 EVPN(`NodeStatus.evpn`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeEvpn {
    pub sessions: Vec<BgpSession>,
    /// EVPN을 돌리지 못하는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EvpnError {
    #[error(transparent)]
    Bgp(#[from] BgpError),
    #[error("an evpn zone needs evpn (asn, neighbors, vteps), and only an evpn zone takes it")]
    Settings,
    #[error("an evpn zone needs tags: the VNIs that may reach the physical network")]
    NoTags,
    #[error("EVPN neighbor {0} must be an IPv4 address")]
    NotV4(IpAddr),
    #[error("EVPN neighbor {0}: BFD is not supported")]
    Bfd(IpAddr),
    #[error("an evpn zone needs between 1 and {MAX_VTEPS} VTEPs")]
    VtepCount,
    #[error("EVPN neighbors must be all in the nodes' AS (iBGP) or all outside it (eBGP)")]
    MixedAs,
    #[error("VTEP {0} is given twice")]
    DuplicateVtep(Ipv4Addr),
    #[error("{0} is not a unicast address")]
    NotUnicast(Ipv4Addr),
}

fn unicast(ip: Ipv4Addr) -> Result<(), EvpnError> {
    let bad = ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_link_local();
    if bad {
        return Err(EvpnError::NotUnicast(ip));
    }
    Ok(())
}

impl EvpnFabric {
    /// 스펙만으로 보는 검사. 노드의 주소와 겹치는지는 API가 본다.
    pub fn validate(&self) -> Result<(), EvpnError> {
        check_asn(self.asn)?;
        check_neighbors(&self.neighbors)?;
        for n in &self.neighbors {
            let IpAddr::V4(ip) = n.address else {
                return Err(EvpnError::NotV4(n.address));
            };
            unicast(ip)?;
            if n.bfd == Some(true) {
                return Err(EvpnError::Bfd(n.address));
            }
        }
        // 섞으면 iBGP로 배운 경로를 eBGP 이웃에게 다시 알린다.
        let ibgp = |n: &BgpNeighbor| n.asn == self.asn;
        if self.neighbors.iter().any(ibgp) && !self.neighbors.iter().all(ibgp) {
            return Err(EvpnError::MixedAs);
        }
        if self.vteps.is_empty() || self.vteps.len() > MAX_VTEPS {
            return Err(EvpnError::VtepCount);
        }
        for (i, ip) in self.vteps.iter().enumerate() {
            unicast(*ip)?;
            if self.vteps[..i].contains(ip) {
                return Err(EvpnError::DuplicateVtep(*ip));
            }
        }
        Ok(())
    }

    /// 노드가 쓸 설정: 클러스터 노드의 주소(`nodes`)와 같은 VTEP은 뺀다(영역을 만든 뒤에 노드의 주소가 바뀌었을 때). 남는 것이
    /// 없으면 None
    pub fn outside(&self, nodes: &[IpAddr]) -> Option<EvpnFabric> {
        let mut out = self.clone();
        out.vteps.retain(|v| !nodes.contains(&IpAddr::from(*v)));
        (!out.vteps.is_empty()).then_some(out)
    }

    /// 응답으로 낼 때: 비밀번호를 가린다.
    pub fn redact(&mut self) {
        redact(&mut self.neighbors);
    }

    /// 가린 비밀번호를 저장한 것(같은 주소·AS)으로 되돌린다. 저장한 것이 없으면 그 이웃의 주소
    pub fn keep_passwords(&mut self, old: Option<&EvpnFabric>) -> Result<(), IpAddr> {
        keep_passwords(&mut self.neighbors, old.map_or(&[], |o| &o.neighbors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fabric(v: serde_json::Value) -> EvpnFabric {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn only_ipv4_unicast_neighbors_and_vteps_pass() {
        let ok = fabric(json!({ "asn": 65010, "vteps": ["10.0.0.3"],
            "neighbors": [{ "address": "10.0.0.3", "asn": 65000, "password": "s" }] }));
        assert_eq!(ok.validate(), Ok(()));
        let with = |f: fn(&mut EvpnFabric)| {
            let mut e = ok.clone();
            f(&mut e);
            e.validate().unwrap_err()
        };
        assert_eq!(with(|e| e.vteps.clear()), EvpnError::VtepCount);
        let zero = Ipv4Addr::UNSPECIFIED;
        assert_eq!(
            with(|e| e.vteps[0] = Ipv4Addr::UNSPECIFIED),
            EvpnError::NotUnicast(zero)
        );
        let twice = with(|e| e.vteps.push(e.vteps[0]));
        assert_eq!(twice, EvpnError::DuplicateVtep("10.0.0.3".parse().unwrap()));
        let v6: IpAddr = "fd00::1".parse().unwrap();
        assert_eq!(
            with(|e| e.neighbors[0].address = "fd00::1".parse().unwrap()),
            EvpnError::NotV4(v6)
        );
        assert!(matches!(
            with(|e| e.neighbors[0].bfd = Some(true)),
            EvpnError::Bfd(_)
        ));
        let mixed = with(|e| {
            let mut n = e.neighbors[0].clone();
            (n.address, n.asn) = ("10.0.0.4".parse().unwrap(), e.asn);
            e.neighbors.push(n);
        });
        assert_eq!(mixed, EvpnError::MixedAs);
        assert_eq!(
            with(|e| e.asn = 0),
            EvpnError::Bgp(BgpError::ReservedAsn(0))
        );
        assert_eq!(
            with(|e| e.neighbors.clear()),
            EvpnError::Bgp(BgpError::NeighborCount)
        );
    }

    #[test]
    fn a_stored_password_stays_with_its_address_and_as() {
        let old = fabric(json!({ "asn": 65010, "vteps": ["10.0.0.3"],
            "neighbors": [{ "address": "10.0.0.3", "asn": 65000, "password": "s" }] }));
        let mut shown = old.clone();
        shown.redact();
        assert!(!serde_json::to_string(&shown).unwrap().contains("\"s\""));
        let mut back = shown.clone();
        assert_eq!(back.keep_passwords(Some(&old)), Ok(()));
        assert_eq!(back, old);
        shown.neighbors[0].asn = 65001;
        assert!(shown.keep_passwords(Some(&old)).is_err());
    }
}
