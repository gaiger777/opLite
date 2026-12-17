//! 통신 확인(계획 120 §3): "이 VM(또는 주소)에서 저 VM(또는 주소)의 프로토콜·포트로 새 연결이 지나가나, 어느 규칙 때문에".
//! 보낸 NIC의 나가기와 받는 NIC의 들어오기를 노드·OVN이 쓰는 같은 펼치기([`nic_policy`])와 판정([`NicPolicy::decide`])으로
//! 본다. 보안 그룹만 본다 — 라우팅·NAT·게스트 방화벽은 보지 않는다.

use std::net::{IpAddr, Ipv4Addr};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::Side;
use crate::flow::Verdict;
use crate::flow_watch::World;
use crate::security_group::{Direction, NicPolicy, Protocol, RuleOrigin};

/// 통신 확인의 한쪽 끝: VM의 NIC(순번, 0부터) 또는 주소
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathEnd {
    Nic { vm: Uuid, nic: u16 },
    Address(IpAddr),
}

/// 한 쪽 NIC의 판정
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PathSide {
    /// `allow`·`deny`·`would_deny`(기록만 그룹이 막을 것을 기록하고 통과), 그룹이 없는 NIC는 `observe`(거르지 않음).
    /// 상대 주소를 몰라 주소 조건 규칙을 판정하지 못하면 없음.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub verdict: Option<Verdict>,
    /// 판정한 규칙의 그룹 이름(기본 판정·그룹 없음이면 없음)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub group: Option<String>,
    /// 그 그룹 안 규칙 번호(1부터 — 화면·CLI의 번호)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub rule: Option<u32>,
    /// 맞는 규칙이 없어 기본 판정(들어오기 막음·나가기 보냄)
    pub default: bool,
    /// 없는 그룹이 걸려 끝에 더한 나가기 막기
    pub missing_group: bool,
    /// 이 NIC의 보안 그룹(차례대로)
    pub groups: Vec<String>,
}

/// 통신 확인 결과
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PathResult {
    /// 지나간다
    Allow,
    /// 한쪽이 막는다
    Deny,
    /// 지나가지만 기록만 그룹이 "막을 것"으로 기록한다
    WouldDeny,
    /// 주소를 몰라 판정하지 못한다
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PathCheck {
    pub result: PathResult,
    /// 보낸 쪽·받는 쪽 주소(VM NIC는 스펙의 `ips` — SDN NIC만 있다)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, value_type = String))]
    pub from_ip: Option<IpAddr>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, value_type = String))]
    pub to_ip: Option<IpAddr>,
    /// 보낸 VM NIC의 나가기(끝이 주소면 없음)
    #[serde(rename = "out", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub egress: Option<PathSide>,
    /// 받는 VM NIC의 들어오기(끝이 주소면 없음)
    #[serde(rename = "in", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub ingress: Option<PathSide>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    #[error("VM {0} not found")]
    UnknownVm(Uuid),
    #[error("VM {0} has no NIC {1}")]
    UnknownNic(Uuid, u16),
    #[error("give at least one VM NIC end")]
    NoNic,
    #[error("ports apply to tcp and udp only")]
    PortNeedsTcpOrUdp,
}

/// NIC의 주소: 상대와 같은 갈래(IPv4·IPv6)를 먼저, 없으면 첫 주소
fn nic_ip(ips: &[IpAddr], like: Option<IpAddr>) -> Option<IpAddr> {
    like.and_then(|l| ips.iter().find(|ip| ip.is_ipv4() == l.is_ipv4()))
        .or(ips.first())
        .map(|ip| ip.to_canonical())
}

/// 한 NIC 쪽 판정. 상대 주소를 모르면 그 방향에 주소 조건(`remote`·`remote_group`) 규칙이 있을 때만 판정하지 못한다(없으면
/// 주소가 판정을 바꾸지 않는다).
fn judge_side(
    side: &Side<'_>,
    groups: &[String],
    dir: Direction,
    proto: Protocol,
    port: u16,
    peer: Option<IpAddr>,
) -> PathSide {
    let mut out = PathSide {
        verdict: None,
        group: None,
        rule: None,
        default: false,
        missing_group: false,
        groups: groups.to_vec(),
    };
    let Some(policy): Option<NicPolicy> = side.policy(groups) else {
        out.verdict = Some(Verdict::Observe);
        return out;
    };
    let needs_peer = policy
        .rules
        .iter()
        .any(|r| r.direction == dir && (r.remote.is_some() || r.remote_group.is_some()));
    let peer = match (peer, needs_peer) {
        (Some(p), _) => p,
        (None, false) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        (None, true) => return out,
    };
    let (tag, index) = policy.decide(dir, proto, port, peer, &side.members);
    out.verdict = Some(tag.verdict);
    match index.and_then(|i| policy.origins.get(i)) {
        Some(RuleOrigin::Group { id, index, .. }) => {
            out.group = side.group_name(*id).map(str::to_string);
            out.rule = Some(*index as u32 + 1);
        }
        Some(RuleOrigin::Missing) => out.missing_group = true,
        None => out.default = true,
    }
    out
}

/// 통신 확인(순수 함수). 끝 하나는 VM NIC여야 한다. 포트는 tcp·udp에서만(아니면 0을 준다).
pub fn check_path(
    world: &World<'_>,
    from: PathEnd,
    to: PathEnd,
    protocol: Protocol,
    port: u16,
) -> Result<PathCheck, PathError> {
    if port != 0 && !matches!(protocol, Protocol::Tcp | Protocol::Udp) {
        return Err(PathError::PortNeedsTcpOrUdp);
    }
    if !matches!(from, PathEnd::Nic { .. }) && !matches!(to, PathEnd::Nic { .. }) {
        return Err(PathError::NoNic);
    }
    let side = Side::new(*world);
    let nic = |end: PathEnd| -> Result<Option<&[String]>, PathError> {
        match end {
            PathEnd::Address(_) => Ok(None),
            PathEnd::Nic { vm, nic } => {
                let v = side.vm(vm).ok_or(PathError::UnknownVm(vm))?;
                let n = v
                    .spec
                    .nics
                    .get(usize::from(nic))
                    .ok_or(PathError::UnknownNic(vm, nic))?;
                Ok(Some(n.security_groups.as_slice()))
            }
        }
    };
    let ips = |end: PathEnd| -> &[IpAddr] {
        match end {
            PathEnd::Nic { vm, nic } => side
                .vm(vm)
                .and_then(|v| v.spec.nics.get(usize::from(nic)))
                .map_or(&[], |n| n.ips.as_slice()),
            PathEnd::Address(_) => &[],
        }
    };
    let (from_groups, to_groups) = (nic(from)?, nic(to)?);
    let fixed = |end: PathEnd| match end {
        PathEnd::Address(ip) => Some(ip.to_canonical()),
        PathEnd::Nic { .. } => None,
    };
    let from_ip = fixed(from).or_else(|| nic_ip(ips(from), fixed(to)));
    let to_ip = fixed(to).or_else(|| nic_ip(ips(to), from_ip));
    let egress = from_groups.map(|g| judge_side(&side, g, Direction::Out, protocol, port, to_ip));
    let ingress = to_groups.map(|g| judge_side(&side, g, Direction::In, protocol, port, from_ip));
    let verdicts: Vec<Option<Verdict>> = [&egress, &ingress]
        .into_iter()
        .flatten()
        .map(|s| s.verdict)
        .collect();
    let result = if verdicts.contains(&Some(Verdict::Deny)) {
        PathResult::Deny
    } else if verdicts.contains(&None) {
        PathResult::Unknown
    } else if verdicts.contains(&Some(Verdict::WouldDeny)) {
        PathResult::WouldDeny
    } else {
        PathResult::Allow
    };
    Ok(PathCheck {
        result,
        from_ip,
        to_ip,
        egress,
        ingress,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::flow_simulate::{GroupChange, PolicyChange, apply_change};
    use crate::folder::Folder;
    use crate::network::Network;
    use crate::resource::Resource;
    use crate::security_group::SecurityGroup;
    use crate::vm::Vm;

    fn net(name: &str, sdn: bool) -> Network {
        let spec = if sdn {
            json!({ "sdn": {} })
        } else {
            json!({ "bridge": "br0" })
        };
        Resource::new(name, serde_json::from_value(spec).unwrap())
    }

    fn vm(name: &str, nics: serde_json::Value) -> Vm {
        let req = json!({ "cpu": { "sockets": 1, "cores": 1, "model": "host" }, "memory_mib": 64,
                          "firmware": "uefi", "machine": "q35", "disks": [], "nics": nics, "power": "running" });
        Resource::new(name, serde_json::from_value(req).unwrap())
    }

    fn group(name: &str, rules: serde_json::Value) -> SecurityGroup {
        Resource::new(
            name,
            serde_json::from_value(json!({ "rules": rules })).unwrap(),
        )
    }

    struct W {
        vms: Vec<Vm>,
        networks: Vec<Network>,
        folders: Vec<Folder>,
        groups: Vec<SecurityGroup>,
    }

    impl W {
        fn world(&self) -> World<'_> {
            World {
                vms: &self.vms,
                folders: &self.folders,
                networks: &self.networks,
                groups: &self.groups,
            }
        }

        fn nic(&self, name: &str) -> PathEnd {
            PathEnd::Nic {
                vm: self.vms.iter().find(|v| v.name == name).unwrap().id,
                nic: 0,
            }
        }
    }

    fn world() -> W {
        W {
            vms: vec![
                vm(
                    "web",
                    json!([{ "network": "ovn", "model": "virtio", "ips": ["10.0.0.5"], "security_groups": ["web"] }]),
                ),
                vm(
                    "db",
                    json!([{ "network": "ovn", "model": "virtio", "ips": ["10.0.0.7"], "security_groups": ["db"] }]),
                ),
                vm(
                    "plain",
                    json!([{ "network": "lan", "model": "virtio", "security_groups": ["db"] }]),
                ),
                vm("open", json!([{ "network": "lan", "model": "virtio" }])),
            ],
            networks: vec![net("ovn", true), net("lan", false)],
            folders: vec![],
            groups: vec![
                group(
                    "web",
                    json!([{ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "443" }]),
                ),
                group(
                    "db",
                    json!([
                        { "direction": "in", "action": "drop", "protocol": "tcp", "ports": "22" },
                        { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "5432", "remote_group": "web" }
                    ]),
                ),
            ],
        }
    }

    #[test]
    fn a_rule_admits_and_the_default_denies() {
        let w = world();
        let ok = check_path(&w.world(), w.nic("web"), w.nic("db"), Protocol::Tcp, 5432).unwrap();
        assert_eq!(ok.result, PathResult::Allow);
        assert_eq!(ok.from_ip, Some("10.0.0.5".parse().unwrap()));
        let side = ok.ingress.unwrap();
        assert_eq!((side.group.as_deref(), side.rule), (Some("db"), Some(2)));
        let out = ok.egress.unwrap();
        assert!(out.default && out.verdict == Some(Verdict::Allow));

        let no = check_path(&w.world(), w.nic("web"), w.nic("db"), Protocol::Tcp, 3306).unwrap();
        assert_eq!(no.result, PathResult::Deny);
        assert!(no.ingress.unwrap().default);

        let ssh = check_path(&w.world(), w.nic("web"), w.nic("db"), Protocol::Tcp, 22).unwrap();
        assert_eq!(ssh.result, PathResult::Deny);
        assert_eq!(ssh.ingress.unwrap().rule, Some(1));
    }

    #[test]
    fn addresses_and_unknown_peers() {
        let w = world();
        let outside: IpAddr = "192.0.2.9".parse().unwrap();
        let r = check_path(
            &w.world(),
            PathEnd::Address(outside),
            w.nic("web"),
            Protocol::Tcp,
            443,
        )
        .unwrap();
        assert_eq!(r.result, PathResult::Allow);
        assert!(r.egress.is_none());
        // 원격 그룹 규칙: 주소가 web 구성원이 아니면 맞지 않아 기본 막기
        let r = check_path(
            &w.world(),
            PathEnd::Address(outside),
            w.nic("db"),
            Protocol::Tcp,
            5432,
        )
        .unwrap();
        assert_eq!(r.result, PathResult::Deny);
        // 주소 없는 단순 NIC에서 원격 그룹 규칙 앞으로는 판정하지 못한다.
        let r = check_path(&w.world(), w.nic("open"), w.nic("db"), Protocol::Tcp, 5432).unwrap();
        assert_eq!(r.result, PathResult::Unknown);
        assert_eq!(r.egress.unwrap().verdict, Some(Verdict::Observe));
        // 주소 조건이 없는 방향은 주소를 몰라도 판정한다.
        let r = check_path(&w.world(), w.nic("db"), w.nic("plain"), Protocol::Tcp, 22).unwrap();
        assert_eq!(r.result, PathResult::Deny);
        assert!(
            check_path(
                &w.world(),
                PathEnd::Address(outside),
                PathEnd::Address(outside),
                Protocol::Tcp,
                1
            )
            .is_err()
        );
        assert_eq!(
            check_path(&w.world(), w.nic("web"), w.nic("db"), Protocol::Icmp, 22),
            Err(PathError::PortNeedsTcpOrUdp)
        );
    }

    #[test]
    fn unsaved_edits_and_audit_groups() {
        let w = world();
        let change = PolicyChange {
            groups: vec![GroupChange {
                name: "db".into(),
                spec: serde_json::from_value(json!({
                    "mode": "audit",
                    "rules": [{ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "5432", "remote_group": "web" }]
                }))
                .unwrap(),
            }],
            nics: vec![],
        };
        let base = w.world();
        let changed = apply_change(&base, &change).unwrap();
        let after = changed.world(&base);
        let r = check_path(&after, w.nic("web"), w.nic("db"), Protocol::Tcp, 3306).unwrap();
        assert_eq!(r.result, PathResult::WouldDeny);
        // 저장된 것은 그대로 막는다.
        let r = check_path(&base, w.nic("web"), w.nic("db"), Protocol::Tcp, 3306).unwrap();
        assert_eq!(r.result, PathResult::Deny);
    }
}
