//! 상대 풀기 표(설계 §6.3): 기록 때 그 시각의 Raft로 상대 주소·MAC을 푼다(주소가 나중에 다른 VM에 가도 기록은 그때의
//! 정체를 지닌다). 차례: (1) 같은 L2의 MAC → VM NIC, (2) SDN IPAM 주소 → VM NIC, (3) LB VIP·검사 주소, 유동 IP(→ 그 VM),
//! (4) 라우터 외부 주소·게이트웨이, 노드 주소, (5) 그 밖은 `external`(사설 대역이면 `external_private`).
//! tap 이름 → 기록한 NIC 표도 함께 둔다. 순수 자료 구조라 수집기 둘(nftables·OVN)이 같이 쓴다.

use std::collections::HashMap;
use std::net::IpAddr;

use orbivisor_types::floating_ip::FloatingIp;
use orbivisor_types::flow::{PeerKind, PeerRef};
use orbivisor_types::flow_watch::NicRef;
use orbivisor_types::load_balancer::LoadBalancer;
use orbivisor_types::network::{Network, tap_name};
use orbivisor_types::node::Node;
use orbivisor_types::router::Router;
use orbivisor_types::vm::{MacAddr, Vm};

/// 표를 만드는 클러스터 상태
#[derive(Debug, Clone, Copy, Default)]
pub struct Inputs<'a> {
    pub vms: &'a [Vm],
    pub networks: &'a [Network],
    pub load_balancers: &'a [LoadBalancer],
    pub floating_ips: &'a [FloatingIp],
    pub routers: &'a [Router],
    pub nodes: &'a [Node],
}

/// 상대 풀기 표와 tap → NIC 표
#[derive(Debug, Clone, Default)]
pub struct Table {
    taps: HashMap<String, NicRef>,
    macs: HashMap<MacAddr, PeerRef>,
    ips: HashMap<IpAddr, PeerRef>,
}

fn vm_peer(vm: &Vm, index: usize) -> PeerRef {
    PeerRef {
        kind: PeerKind::Vm,
        id: Some(vm.id),
        nic: u16::try_from(index).ok(),
    }
}

impl Table {
    pub fn build(inputs: Inputs<'_>) -> Self {
        let mut t = Table::default();
        let sdn: std::collections::HashSet<&str> = inputs
            .networks
            .iter()
            .filter(|n| n.spec.is_sdn())
            .map(|n| n.name.as_str())
            .collect();
        // 더 앞 차례의 것이 이기도록 `ips`는 뒤 차례부터 넣는다(같은 주소면 덮어씀).
        let mut ips: Vec<(IpAddr, PeerRef)> = Vec::new();
        for node in inputs.nodes {
            let peer = PeerRef {
                kind: PeerKind::Node,
                id: Some(node.id),
                nic: None,
            };
            if let Ok(ip) = node.spec.address.parse::<IpAddr>() {
                ips.push((ip, peer.clone()));
            }
            if let Some(ip) = node.status.underlay {
                ips.push((ip, peer.clone()));
            }
        }
        for router in inputs.routers {
            let peer = PeerRef {
                kind: PeerKind::Router,
                id: Some(router.id),
                nic: None,
            };
            for ip in router.spec.external.iter().flat_map(|e| e.ips.iter()) {
                ips.push((*ip, peer.clone()));
            }
            for iface in &router.spec.interfaces {
                let gateways = inputs
                    .networks
                    .iter()
                    .filter(|n| n.name == iface.network)
                    .flat_map(|n| n.spec.subnets.iter().map(|s| s.gateway()));
                for ip in gateways {
                    ips.push((ip, peer.clone()));
                }
            }
        }
        for fip in inputs.floating_ips {
            let (Some(ip), Some(target)) = (fip.spec.address, fip.spec.target) else {
                continue;
            };
            let Some(vm) = inputs.vms.iter().find(|v| v.id == target.vm) else {
                continue;
            };
            let index = vm
                .spec
                .nics
                .iter()
                .position(|n| n.mac == Some(target.mac))
                .unwrap_or(0);
            ips.push((ip, vm_peer(vm, index)));
        }
        for lb in inputs.load_balancers {
            let peer = |kind| PeerRef {
                kind,
                id: Some(lb.id),
                nic: None,
            };
            for m in &lb.spec.monitors {
                ips.push((m.ip.into(), peer(PeerKind::LbMonitor)));
            }
            if let Some(ip) = lb.spec.external.as_ref().and_then(|e| e.ip) {
                ips.push((ip.into(), peer(PeerKind::Lb)));
            }
            if let Some(ip) = lb.spec.vip {
                ips.push((ip.into(), peer(PeerKind::Lb)));
            }
        }
        for vm in inputs.vms {
            for (i, nic) in vm.spec.nics.iter().enumerate() {
                if sdn.contains(nic.network.as_str()) {
                    for ip in &nic.ips {
                        ips.push((*ip, vm_peer(vm, i)));
                    }
                }
            }
        }
        t.ips = ips
            .into_iter()
            .map(|(ip, p)| (ip.to_canonical(), p))
            .collect();
        for vm in inputs.vms {
            // 실행 중인 QEMU에 아직 붙은 NIC(스펙에서 뺀 것)의 tap도 그 순번이다.
            let hardware = vm.status.hardware.iter().flat_map(|hw| hw.nics.iter());
            let running = hardware.enumerate().filter_map(|(i, n)| Some((i, n.mac?)));
            let wanted = vm
                .spec
                .nics
                .iter()
                .enumerate()
                .filter_map(|(i, n)| Some((i, n.mac?)));
            for (i, mac) in running.chain(wanted) {
                t.taps.insert(
                    tap_name(vm.id, i),
                    NicRef {
                        vm: vm.id,
                        index: i as u32,
                    },
                );
                t.macs.insert(mac, vm_peer(vm, i));
            }
        }
        t
    }

    /// tap 이름의 NIC
    pub fn tap(&self, name: &str) -> Option<NicRef> {
        self.taps.get(name).copied()
    }

    /// VM NIC MAC의 NIC(OVN 기록 줄의 `dl_src`·`dl_dst` → 기록한 NIC)
    pub fn nic_of_mac(&self, mac: &MacAddr) -> Option<NicRef> {
        let p = self.macs.get(mac)?;
        match (p.kind, p.id, p.nic) {
            (PeerKind::Vm, Some(vm), Some(index)) => Some(NicRef {
                vm,
                index: u32::from(index),
            }),
            _ => None,
        }
    }

    /// 상대 주소 `ip`(같은 L2면 MAC `mac`도)를 푼다.
    pub fn peer(&self, ip: IpAddr, mac: Option<MacAddr>) -> PeerRef {
        if let Some(p) = mac.and_then(|m| self.macs.get(&m)) {
            return p.clone();
        }
        if let Some(p) = self.ips.get(&ip.to_canonical()) {
            return p.clone();
        }
        PeerRef {
            kind: if is_private(ip.to_canonical()) {
                PeerKind::ExternalPrivate
            } else {
                PeerKind::External
            },
            id: None,
            nic: None,
        }
    }
}

/// 사설·링크 로컬·공유(CGNAT)·루프백 대역
fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private()
                || v4.is_link_local()
                || v4.is_loopback()
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments()[0];
            v6.is_loopback() || (s & 0xfe00) == 0xfc00 || (s & 0xffc0) == 0xfe80
        }
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::resource::Resource;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    fn vm(nics: serde_json::Value) -> Vm {
        Resource::new(
            "v",
            serde_json::from_value(json!({
                "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "virt", "nics": nics,
            }))
            .unwrap(),
        )
    }

    #[test]
    fn peers_resolve_in_design_order() {
        let tenant: Network = Resource::new(
            "tenant",
            serde_json::from_value(json!({ "sdn": {}, "subnets": [{ "cidr": "10.1.0.0/24" }] }))
                .unwrap(),
        );
        let lan: Network = Resource::new(
            "lan",
            serde_json::from_value(json!({ "bridge": "vmbr0" })).unwrap(),
        );
        let a = vm(json!([
            { "network": "lan", "model": "virtio", "mac": "52:54:00:00:00:01" },
            { "network": "tenant", "model": "virtio", "mac": "52:54:00:00:00:02", "ips": ["10.1.0.5"] },
        ]));
        // 단순 NIC의 ips는 쓰지 않는다(정체가 약함).
        let b = vm(json!([
            { "network": "lan", "model": "virtio", "mac": "52:54:00:00:00:03", "ips": ["192.168.0.9"] },
        ]));
        let fip: FloatingIp = Resource::new(
            "f",
            serde_json::from_value(json!({
                "network": "pub", "address": "203.0.113.7",
                "target": { "vm": a.id, "mac": "52:54:00:00:00:02" },
            }))
            .unwrap(),
        );
        let lb: LoadBalancer = Resource::new(
            "lb",
            serde_json::from_value(json!({
                "network": "tenant", "vip": "10.1.0.100",
                "listeners": [{ "protocol": "tcp", "port": 80, "members": [] }],
                "monitors": [{ "network": "tenant", "ip": "10.1.0.200" }],
            }))
            .unwrap(),
        );
        let router: Router = Resource::new(
            "r",
            serde_json::from_value(json!({ "interfaces": [{ "network": "tenant" }] })).unwrap(),
        );
        let node: Node = Resource::new(
            "n1",
            serde_json::from_value(json!({ "address": "192.168.0.181" })).unwrap(),
        );
        let vms = [a.clone(), b.clone()];
        let networks = [tenant, lan];
        let lbs = [lb.clone()];
        let fips = [fip];
        let routers = [router.clone()];
        let nodes = [node.clone()];
        let t = Table::build(Inputs {
            vms: &vms,
            networks: &networks,
            load_balancers: &lbs,
            floating_ips: &fips,
            routers: &routers,
            nodes: &nodes,
        });
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let mac = |s: &str| Some(s.parse::<MacAddr>().unwrap());
        let vm_nic = |vm: &Vm, nic| PeerRef {
            kind: PeerKind::Vm,
            id: Some(vm.id),
            nic: Some(nic),
        };
        let other = |kind, id: Uuid| PeerRef {
            kind,
            id: Some(id),
            nic: None,
        };
        // MAC이 먼저(같은 L2)
        assert_eq!(
            t.peer(ip("192.168.0.50"), mac("52:54:00:00:00:03")),
            vm_nic(&b, 0)
        );
        assert_eq!(t.peer(ip("10.1.0.5"), None), vm_nic(&a, 1));
        assert_eq!(t.peer(ip("203.0.113.7"), None), vm_nic(&a, 1));
        assert_eq!(t.peer(ip("10.1.0.100"), None), other(PeerKind::Lb, lb.id));
        assert_eq!(
            t.peer(ip("10.1.0.200"), None),
            other(PeerKind::LbMonitor, lb.id)
        );
        assert_eq!(
            t.peer(ip("10.1.0.1"), None),
            other(PeerKind::Router, router.id)
        );
        assert_eq!(
            t.peer(ip("192.168.0.181"), None),
            other(PeerKind::Node, node.id)
        );
        // 모르는 MAC은 주소로
        assert_eq!(
            t.peer(ip("192.168.0.9"), mac("52:54:00:99:99:99")).kind,
            PeerKind::ExternalPrivate
        );
        assert_eq!(t.peer(ip("8.8.8.8"), None).kind, PeerKind::External);
        assert_eq!(t.peer(ip("fd00::1"), None).kind, PeerKind::ExternalPrivate);
        assert_eq!(
            t.peer(ip("100.64.1.1"), None).kind,
            PeerKind::ExternalPrivate
        );
        assert_eq!(t.peer(ip("2001:db8::1"), None).kind, PeerKind::External);
        // tap → NIC
        assert_eq!(
            t.tap(&tap_name(a.id, 1)),
            Some(NicRef { vm: a.id, index: 1 })
        );
        assert_eq!(t.tap("op0000000000n0"), None);
    }
}
