//! NIC 주소 할당(계획 65 §9 — SDN NIC, 계획 107 §4.2부터 서브넷이 있는 커널 네트워크(bridge·vxlan) NIC도). 주소의 출처는
//! Raft의 VM 스펙(`NicSpec.ips`)이고, API가 VM을 만들거나 바꿀 때
//! ([`assign`])와 Task가 새 VM을 만들 때(복제·배포·가져오기·복원, [`assign_new`]) 채운다. 쓰고 있는 주소는 그
//! 네트워크를 쓰는 템플릿 아닌 VM 스펙의 `ips`와 예약이다. 두 API 노드가 같은 주소를 동시에 고르면 Raft 상태 머신이
//! 하나를 `InUse { field: "ip" }`로 거절하고([`is_ip_taken`]) 부른 쪽이 다시 고른다([`RETRIES`]번까지).
//!
//! 공급자 네트워크(계획 66 §8)에서는 라우터 외부 주소와 유동 IP도 같은 주소 공간을 쓴다([`HeldIps`] — Raft의 겹침 키도
//! 셋이 하나다). NIC는 유동 IP 풀에서 저절로 받지 않고, SLAAC 계열 IPv6 서브넷의 NIC 주소는 MAC의 EUI-64다.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::cloud_init::CloudInitNet;
use orbivisor_types::floating_ip::{FloatingIp, FloatingIpSpec};
use orbivisor_types::ipam::{self, IpamError};
use orbivisor_types::load_balancer::{LoadBalancer, LoadBalancerSpec};
use orbivisor_types::network::{Network, NetworkSpec, Subnet};
use orbivisor_types::network_migration::{NetworkMigration, NetworkMigrationSpec};
use orbivisor_types::router::{Router, RouterSpec};
use orbivisor_types::vm::{MacAddr, Vm, VmSpec};

use orbivisor_types::authz::Privilege;

use crate::auth::Principal;
use crate::authz::AuthzObject;
use crate::cluster::require_feature;
use crate::error::ApiError;
use crate::state::AppState;

/// 주체 `principal`이 읽을 수 있는 VM인지(오류 문구에 이름을 댈지). 주체가 없으면(요청 밖) 대지 않는다.
pub(crate) fn readable<'a>(
    state: &'a AppState,
    principal: Option<&'a Principal>,
) -> impl Fn(&Vm) -> bool + 'a {
    move |vm: &Vm| {
        principal.is_some_and(|p| {
            state
                .authz
                .allows(p, Privilege::SystemRead, vm.authz_target())
        })
    }
}

/// Raft가 주소 겹침으로 거절했을 때 다시 고르는 횟수
pub(crate) const RETRIES: usize = 5;

/// 쓰기가 다른 VM이 그새 잡은 NIC 주소로 거절되었는지(다시 골라 볼 일)
pub(crate) fn is_ip_taken(e: &ClusterError) -> bool {
    matches!(e, ClusterError::Rejected(Rejection::InUse { field, .. }) if field == "ip")
}

/// 네트워크 이름 → 라우터 외부 주소·유동 IP·부하 분산기(VIP·바깥 VIP·건강 검사 주소 — 계획 67 §6)가 쓰는 주소(계획 66
/// §8). NIC 주소와 같은 주소 공간이다.
pub(crate) type HeldIps = BTreeMap<String, BTreeSet<IpAddr>>;

/// 라우터들 `routers`의 외부 주소, 유동 IP들 `fips`의 주소, 부하 분산기들 `lbs`의 주소(`except`의 것은 뺀다 — 자기
/// 자신을 고쳐 쓸 때)
pub(crate) fn held_ips(
    routers: &[Router],
    fips: &[FloatingIp],
    lbs: &[LoadBalancer],
    except: Option<uuid::Uuid>,
) -> HeldIps {
    let mut out = HeldIps::new();
    for r in routers.iter().filter(|r| Some(r.id) != except) {
        if let Some(e) = &r.spec.external {
            out.entry(e.network.clone())
                .or_default()
                .extend(e.ips.iter().map(|ip| ip.to_canonical()));
        }
    }
    for f in fips.iter().filter(|f| Some(f.id) != except) {
        if let Some(a) = f.spec.address {
            out.entry(f.spec.network.clone())
                .or_default()
                .insert(a.to_canonical());
        }
    }
    for l in lbs.iter().filter(|l| Some(l.id) != except) {
        for (network, ip) in l.spec.addresses() {
            out.entry(network.to_string())
                .or_default()
                .insert(IpAddr::V4(ip));
        }
    }
    out
}

/// 끝나지 않은 네트워크 옮기기들 `migrations`가 대상 네트워크에 잡아 둔 주소(리뷰 1 I2): 계획에 적은 NIC 주소(`status.vms[].ips`
/// — 원본에 남은 VM은 아직 그 주소를 쓴다), 계획에 없는 VM이 쓰는 주소(`status.held_ips`, 리뷰 2 I4)와, 원본 네트워크에 NIC가 있는 VM들 `vms`의 cloud-init 고정 주소 가운데 대상
/// 서브넷 안의 것. 다리가 두 L2를 잇는 동안 IPAM이 이 주소를 다른 NIC·부하 분산기·유동 IP에 주면 ARP가 겹친다. `except_vm`의
/// 것은 뺀다(옮기는 VM 자신 — 그 주소로 옮겨 간다).
pub(crate) fn migration_held(
    migrations: &[NetworkMigration],
    vms: &[Vm],
    networks: &[Network],
    except_vm: Option<uuid::Uuid>,
) -> HeldIps {
    let mut out = HeldIps::new();
    for m in migrations.iter().filter(|m| !m.status.is_done()) {
        let held = out.entry(m.spec.target.clone()).or_default();
        held.extend(
            m.status
                .vms
                .iter()
                .filter(|v| Some(v.vm) != except_vm)
                .flat_map(|v| v.ips.iter().map(|ip| ip.to_canonical())),
        );
        // 원본에 남는 VM(읽을 수 없는 VM 포함)이 게스트 에이전트로 알린 주소(리뷰 2 I4)
        held.extend(m.status.held_ips.iter().map(|ip| ip.to_canonical()));
        let Some(target) = networks.iter().find(|n| n.name == m.spec.target) else {
            continue;
        };
        for v in vms
            .iter()
            .filter(|v| !v.spec.template && Some(v.id) != except_vm)
        {
            for (i, _) in v
                .spec
                .nics
                .iter()
                .enumerate()
                .filter(|(_, n)| n.network == m.spec.source)
            {
                let ci = v.spec.cloud_init.as_ref().and_then(|c| c.networks.get(i));
                let (ips, source) = orbivisor_types::network_migration::address_for(
                    None,
                    &target.spec,
                    None,
                    None,
                    ci,
                );
                if source == orbivisor_types::network_migration::AddressSource::CloudInit {
                    held.extend(ips);
                }
            }
        }
    }
    out.retain(|_, ips| !ips.is_empty());
    out
}

/// `held`에 `more`를 더한다.
pub(crate) fn merge_held(held: &mut HeldIps, more: HeldIps) {
    for (network, ips) in more {
        held.entry(network).or_default().extend(ips);
    }
}

/// 저장소의 끝나지 않은 옮기기가 잡아 둔 주소([`migration_held`]). 옮기기가 없으면 VM을 읽지 않는다.
pub(crate) fn load_migration_held(
    cluster: &Cluster,
    except_vm: Option<uuid::Uuid>,
) -> Result<HeldIps, ApiError> {
    let (_, migrations) = cluster.list::<NetworkMigrationSpec>()?;
    if migrations.iter().all(|m| m.status.is_done()) {
        return Ok(HeldIps::new());
    }
    let (_, vms) = cluster.list::<VmSpec>()?;
    let (_, networks) = cluster.list::<NetworkSpec>()?;
    Ok(migration_held(&migrations, &vms, &networks, except_vm))
}

/// 저장소의 라우터·유동 IP·부하 분산기가 쓰는 주소와 끝나지 않은 옮기기가 잡아 둔 주소
pub(crate) fn load_held(cluster: &Cluster) -> Result<HeldIps, ApiError> {
    load_held_except(cluster, None)
}

/// [`load_held`]에서 VM `except_vm`이 옮기기로 잡아 둔 주소는 뺀 것(그 VM을 옮길 때)
pub(crate) fn load_held_except(
    cluster: &Cluster,
    except_vm: Option<uuid::Uuid>,
) -> Result<HeldIps, ApiError> {
    let (_, routers) = cluster.list::<RouterSpec>()?;
    let (_, fips) = cluster.list::<FloatingIpSpec>()?;
    let (_, lbs) = cluster.list::<LoadBalancerSpec>()?;
    let mut held = held_ips(&routers, &fips, &lbs, None);
    merge_held(&mut held, load_migration_held(cluster, except_vm)?);
    Ok(held)
}

/// NIC(MAC `mac`)의 주소를 서브넷에서 고른다: SLAAC 계열 IPv6 서브넷은 EUI-64(MAC이 아직 없으면 — 복제 미리 보기 —
/// 원하는 주소는 400, 아니면 고르지 않는다), 아니면 유동 IP 풀을 건너뛰는 [`ipam::allocate`]
fn allocate_nic(
    subnet: &Subnet,
    mac: Option<MacAddr>,
    used: &BTreeSet<IpAddr>,
    want: Option<IpAddr>,
) -> Result<Option<IpAddr>, IpamError> {
    match (ipam::slaac_prefix(subnet), mac) {
        (Some(_), Some(mac)) => ipam::allocate_v6_mode(subnet, mac, used, want).map(Some),
        (Some(_), None) => match want {
            Some(w) => Err(IpamError::NotEui64(
                w,
                IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
            )),
            None => Ok(None),
        },
        (None, _) => ipam::allocate(subnet, used, want).map(Some),
    }
}

/// IPAM이 주소를 관리하는 네트워크인지(계획 107 §4.2): SDN 네트워크(서브넷이 없어도 — 계획 65 그대로)이거나 서브넷이 있는
/// 커널 네트워크
pub(crate) fn managed(spec: &NetworkSpec) -> bool {
    spec.is_sdn() || !spec.subnets.is_empty()
}

/// 이름이 `name`인 IPAM 네트워크([`managed`])
fn ipam_network<'a>(networks: &'a [Network], name: &str) -> Option<&'a Network> {
    networks.iter().find(|n| n.name == name && managed(&n.spec))
}

/// VM `vm`의 NIC `nic`이 쥔 주소: `ips`와 살아 있는 주소 전환의 옛 주소(계획 128 — 게스트가 아직 쓴다. Raft 겹침 키와 같다)
fn nic_held<'a>(
    vm: &Vm,
    nic: &'a orbivisor_types::vm::NicSpec,
) -> impl Iterator<Item = IpAddr> + 'a {
    let old = nic
        .live_transition(vm.status.started_at)
        .map(|t| t.old_ips.as_slice())
        .unwrap_or_default();
    nic.ips.iter().chain(old).map(|ip| ip.to_canonical())
}

/// 네트워크 `network`(이름)에서 VM들 `vms`(템플릿은 주소를 갖지 않는다)와 라우터·유동 IP(`held`)가 쓰는 주소
fn used_ips<'a>(
    vms: impl IntoIterator<Item = &'a Vm>,
    held: &HeldIps,
    network: &str,
) -> BTreeSet<IpAddr> {
    let mut used: BTreeSet<IpAddr> = vms
        .into_iter()
        .filter(|v| !v.spec.template)
        .flat_map(|v| {
            v.spec
                .nics
                .iter()
                .filter(|n| n.network == network)
                .flat_map(move |n| nic_held(v, n))
        })
        .collect();
    used.extend(held.get(network).into_iter().flatten().copied());
    used
}

/// 주소 `ip`를 가진 VM(오류 문구용)
fn holder<'a>(vms: &[&'a Vm], network: &str, ip: IpAddr) -> Option<&'a Vm> {
    vms.iter().copied().find(|v| {
        !v.spec.template
            && v.spec
                .nics
                .iter()
                .any(|n| n.network == network && nic_held(v, n).any(|a| a == ip))
    })
}

/// 주소가 다 쓰인 서브넷: 409 `ip_exhausted`
fn exhausted(network: &str, e: IpamError) -> ApiError {
    ApiError::conflict("ip_exhausted", format!("network {network:?}: {e}"))
}

/// API의 VM 스펙 `spec`(지금 저장된 스펙 `current`, 다른 VM들 `others`)의 IPAM NIC([`managed`] 네트워크의 NIC) 주소를
/// 검사하고 채운다.
///
/// - 템플릿은 주소를 갖지 않는다(지운다).
/// - IPAM 네트워크가 아닌 네트워크(서브넷 없는 커널 네트워크·`user`)의 NIC에 주소가 있으면 400 `ips_without_subnet`. IPAM
///   NIC에는 cloud-init 주소 항목(400 `cloud_init_managed_nic` — 빈 `{}`만 받는다)을 받지 않는다. SDN NIC의 보안 그룹은
///   계획 66부터 OVN ACL이다(기능 검사는
///   [`crate::vms::check_security_groups`]).
/// - 이미 있던 NIC(같은 MAC·같은 네트워크, 템플릿이 아니던 스펙)가 주소 없이 오면 지금 주소를 그대로 둔다(주소를 모르는
///   클라이언트의 PUT이 주소를 지우지 않게). 그 주소는 다시 보지 않는다(풀을 줄여도 남는다).
/// - 새로 준 주소는 그 네트워크의 서브넷 안(400)이고 예약이 아니며(400) 다른 NIC가 쓰지 않아야 한다(409 `ip_in_use`).
/// - **새 NIC**(새 VM, 새 MAC, 바꾼 네트워크, 템플릿에서 되돌림)만 비어 있는 주소 체계마다 서브넷에서 가장 낮은 빈 주소를
///   받는다(다 쓰였으면 409 `ip_exhausted`, 유동 IP 풀은 건너뜀). SLAAC 계열 IPv6 서브넷(계획 66 §10)은 MAC의 EUI-64이고
///   다른 주소를 주면 400이다. 라우터 외부 주소·유동 IP(`held`)도 쓴 주소다. 이미 있던 NIC는 여기서 채우지 않는다(설계 §9 — 주소가 하나도 없는 NIC는 서브넷을 더하는 `PATCH`가 채운다, 리뷰 2 N-4).
///
/// `sees`는 부른 사용자가 읽을 수 있는 VM인지다: 409 `ip_in_use`는 그런 VM만 이름으로 알린다(리뷰 1 I-2 — 다른
/// 폴더의 VM 이름을 드러내지 않게).
pub(crate) fn assign(
    spec: &mut VmSpec,
    current: Option<&VmSpec>,
    others: &[&Vm],
    networks: &[Network],
    held: &HeldIps,
    sees: &dyn Fn(&Vm) -> bool,
) -> Result<(), ApiError> {
    for (i, nic) in spec.nics.iter().enumerate() {
        let Some(net) = ipam_network(networks, &nic.network) else {
            if !nic.ips.is_empty() {
                return Err(ApiError::bad_request(format!(
                    "NIC {i}: addresses (ips) can be given only on networks with subnets; network {:?} has none",
                    nic.network
                ))
                .with_code("ips_without_subnet"));
            }
            continue;
        };
        if spec
            .cloud_init
            .as_ref()
            .and_then(|ci| ci.networks.get(i))
            .is_some_and(|n| *n != CloudInitNet::default())
        {
            return Err(ApiError::bad_request(format!(
                "cloud_init.networks[{i}]: NIC {i} is on network {:?}, whose addresses come from its subnets (IPAM); leave this entry empty ({{}})",
                net.name
            ))
            .with_code("cloud_init_managed_nic"));
        }
    }
    if spec.template {
        spec.nics.iter_mut().for_each(|n| {
            n.ips.clear();
            n.ip_transition = None;
        });
        return Ok(());
    }
    let current = current.filter(|c| !c.template);
    for i in 0..spec.nics.len() {
        let nic = &spec.nics[i];
        let Some(net) = ipam_network(networks, &nic.network) else {
            continue;
        };
        let kept: Option<Vec<IpAddr>> = current.and_then(|c| {
            c.nics
                .iter()
                .find(|n| n.mac.is_some() && n.mac == nic.mac && n.network == nic.network)
                .map(|n| n.ips.clone())
        });
        // 이 스펙의 앞 NIC가 같은 네트워크에서 쓰는 주소도 쓴 것이다.
        let mut used = used_ips(others.iter().copied(), held, &net.name);
        used.extend(
            spec.nics[..i]
                .iter()
                .filter(|n| n.network == net.name)
                .flat_map(|n| n.ips.iter().copied()),
        );
        // 이 VM의 다른 NIC가 주소 전환으로 아직 받는 옛 주소(계획 128)
        used.extend(
            current
                .into_iter()
                .flat_map(|c| c.nics.iter())
                .filter(|n| n.network == net.name && n.mac != nic.mac)
                .filter_map(|n| n.ip_transition.as_ref())
                .flat_map(|t| t.old_ips.iter().map(|ip| ip.to_canonical())),
        );
        let mac = nic.mac;
        let mut ips: Vec<IpAddr> = if nic.ips.is_empty() {
            kept.clone().unwrap_or_default()
        } else {
            nic.ips.iter().map(|ip| ip.to_canonical()).collect()
        };
        for ip in &ips {
            if kept.as_ref().is_some_and(|k| k.contains(ip)) {
                continue;
            }
            let Some(subnet) = ipam::nic_subnet(&net.spec, *ip) else {
                return Err(ApiError::bad_request(format!(
                    "NIC {i}: address {ip} is not in a subnet of network {:?}",
                    net.name
                )));
            };
            match allocate_nic(subnet, mac, &used, Some(*ip)) {
                Ok(_) => {}
                Err(IpamError::InUse(ip)) => {
                    let by = match holder(others, &net.name, ip) {
                        Some(v) if sees(v) => format!(" by VM {:?}", v.name),
                        None if held.get(&net.name).is_some_and(|h| h.contains(&ip)) => {
                            " by a router, floating IP, load balancer or network migration"
                                .to_string()
                        }
                        _ => String::new(),
                    };
                    return Err(ApiError::conflict(
                        "ip_in_use",
                        format!(
                            "NIC {i}: address {ip} on network {:?} is already in use{by}",
                            net.name
                        ),
                    ));
                }
                Err(e) => return Err(ApiError::bad_request(format!("NIC {i}: {e}"))),
            }
            used.insert(*ip);
        }
        if kept.is_none() {
            for subnet in &net.spec.subnets {
                if ips.iter().any(|ip| ip.is_ipv4() == subnet.is_ipv4()) {
                    continue;
                }
                let Some(ip) =
                    allocate_nic(subnet, mac, &used, None).map_err(|e| exhausted(&net.name, e))?
                else {
                    continue;
                };
                used.insert(ip);
                ips.push(ip);
            }
        }
        ips.sort_by_key(|ip| !ip.is_ipv4());
        spec.nics[i].ips = ips;
    }
    Ok(())
}

/// 부른 사용자가 공급자·브리지 네트워크 NIC 주소를 마음대로 고를 수 있는지(루트 `cluster.admin` — 리뷰 2 I-1). 요청
/// 밖(주체 없음)은 고를 수 있다.
pub(crate) fn chooses_any_ip(state: &AppState, principal: Option<&Principal>) -> bool {
    principal.is_none_or(|p| {
        state.authz.allows(
            p,
            Privilege::ClusterAdmin,
            orbivisor_types::authz_eval::AuthzTarget::Root,
        )
    })
}

/// 공급자 네트워크(계획 66 §8)와 서브넷이 있는 브리지 네트워크(계획 107 §4.2 — 노드의 물리 망)의 NIC에 준 주소는 풀(없으면
/// CIDR) 안이고 유동 IP 풀 밖이어야 한다(400 — 리뷰 2 I-1). 이런 네트워크에서는 IPAM 주소가 포트 보안의 주소라, 아니면
/// `network.assign`만 받은 테넌트가 물리 망의 다른 장비(DNS·게이트웨이) 주소를 NIC 주소로 잡아 가로챌 수 있다. 루트 `cluster.admin`은 부르지 않는다. 그 NIC가 이미 가진 주소(같은 MAC·같은
/// 네트워크, 템플릿이 아니던 스펙)와 템플릿(주소를 갖지 않음), SLAAC 계열 IPv6 서브넷(EUI-64만 받음)은 보지 않는다.
pub(crate) fn check_provider_ips(
    spec: &VmSpec,
    current: Option<&VmSpec>,
    networks: &[Network],
) -> Result<(), ApiError> {
    if spec.template {
        return Ok(());
    }
    let current = current.filter(|c| !c.template);
    for (i, nic) in spec.nics.iter().enumerate() {
        let Some(net) = networks.iter().find(|n| {
            n.name == nic.network
                && (n.spec.is_provider() || (n.spec.bridge.is_some() && !n.spec.subnets.is_empty()))
        }) else {
            continue;
        };
        let kept: Vec<IpAddr> = current
            .and_then(|c| {
                c.nics
                    .iter()
                    .find(|n| n.mac.is_some() && n.mac == nic.mac && n.network == nic.network)
            })
            .map(|n| n.ips.clone())
            .unwrap_or_default();
        for ip in nic.ips.iter().map(|ip| ip.to_canonical()) {
            if kept.contains(&ip) {
                continue;
            }
            let Some(subnet) = ipam::nic_subnet(&net.spec, ip) else {
                // 서브넷 밖은 [`assign`]이 400으로 알린다.
                continue;
            };
            if ipam::slaac_prefix(subnet).is_none() && !ipam::in_nic_range(subnet, ip) {
                return Err(ApiError::bad_request(format!(
                    "NIC {i}: address {ip} is outside the address pools of subnet {} of {} network {:?}{}; \
                     only a cluster administrator can give a NIC an address outside them",
                    subnet.cidr,
                    if net.spec.is_provider() {
                        "provider"
                    } else {
                        "bridge"
                    },
                    net.name,
                    if subnet.floating_pools.is_empty() {
                        ""
                    } else {
                        " (or inside its floating IP ranges)"
                    }
                )));
            }
        }
    }
    Ok(())
}

/// SDN NIC에 보안 그룹을 걸 수 있는지(모든 노드가 `sdn-routing`을 앎 — 계획 66 §11.4)
pub(crate) fn sdn_groups_allowed(cluster: &Cluster) -> Result<bool, ApiError> {
    Ok(crate::cluster::missing_feature(cluster, orbivisor_types::node::SDN_ROUTING)?.is_empty())
}

/// 복제·배포·가져오기 요청이 NIC 순번별로 준 주소 `requested`(새 VM의 스펙 `spec`)를 미리 본다(설계 §12). 옛 노드가
/// 있으면 409 `cluster_upgrading`, NIC보다 많으면·서브넷 없는 네트워크·서브넷 밖·예약 주소는 400, 다른 NIC가 쓰면 409
/// `ip_in_use`, 서브넷이 다 쓰였으면 409 `ip_exhausted`. 새 VM의 다른 NIC는 Task가 새로 받으므로 주소 없이 본다.
/// Task가 VM을 만들 때 다시 보고, 그새 쓰였으면 실패한다.
/// 권한 검사 뒤에 부른다(리뷰 1 I-2 — 권한 없는 요청이 주소의 쓰임을 캐 보지 못하게). `sees`는 [`assign`]과 같다.
/// `any_ip`가 거짓이면 공급자 네트워크 NIC 주소는 풀 안이어야 한다([`check_provider_ips`]).
pub(crate) fn check_requested(
    cluster: &Cluster,
    spec: &VmSpec,
    requested: &[Vec<IpAddr>],
    sees: &dyn Fn(&Vm) -> bool,
    any_ip: bool,
) -> Result<(), ApiError> {
    if requested.iter().all(Vec::is_empty) {
        return Ok(());
    }
    require_feature(cluster, orbivisor_types::node::SDN)?;
    if requested.len() > spec.nics.len() {
        return Err(ApiError::bad_request(format!(
            "ips: {} given but the VM has {} NIC(s)",
            requested.len(),
            spec.nics.len()
        )));
    }
    let mut new = spec.clone();
    new.template = false;
    for (i, nic) in new.nics.iter_mut().enumerate() {
        nic.mac = None;
        nic.ips = requested
            .get(i)
            .map(|ips| ips.iter().map(|ip| ip.to_canonical()).collect())
            .unwrap_or_default();
    }
    // 주소 체계마다 하나(대응 IPv6를 IPv4로 바꾼 뒤 — 리뷰 1 I-3)
    for (i, nic) in new.nics.iter().enumerate() {
        if nic.ips.len() > 2 || (nic.ips.len() == 2 && nic.ips[0].is_ipv4() == nic.ips[1].is_ipv4())
        {
            return Err(ApiError::bad_request(format!(
                "ips: {}",
                orbivisor_types::vm::ValidationError::NicIps(i)
            )));
        }
    }
    let (_, vms) = cluster.list::<VmSpec>()?;
    let (_, networks) = cluster.list::<NetworkSpec>()?;
    // Task가 SDN NIC의 cloud-init 주소 항목(섞인 클러스터면 보안 그룹도)을 뺀다(아래 [`strip_sdn_nic_config`]) — 미리
    // 보기도 같게.
    let groups = sdn_groups_allowed(cluster)?;
    strip_sdn_nic_config(&mut new, &networks, groups);
    if !any_ip {
        check_provider_ips(&new, None, &networks)?;
    }
    let others: Vec<&Vm> = vms.iter().collect();
    assign(
        &mut new,
        None,
        &others,
        &networks,
        &load_held(cluster)?,
        sees,
    )
}

/// 복제·배포·가져오기·복원이 만드는 새 VM `spec`에서 IPAM 네트워크([`managed`] — 계획 107부터 서브넷 있는 커널 네트워크도)
/// NIC의 cloud-init 주소 항목을 뺀다(리뷰 1 웹 #2 —
/// 배포의 네트워크 바꾸기가 고정 주소를 가진 템플릿 NIC를 SDN으로 옮기면 그 VM은 저장할 수 없는 스펙이 된다). 보안 그룹은
/// `keep_groups`(모든 노드가 `sdn-routing`을 앎 — 계획 66 §11.4, OVN ACL로 그대로 집행)가 거짓일 때만 뺀다(섞인
/// 클러스터는 계획 65 동작). 뺀 것마다 경고 한 줄을 돌려준다.
pub(crate) fn strip_sdn_nic_config(
    spec: &mut VmSpec,
    networks: &[Network],
    keep_groups: bool,
) -> Vec<String> {
    let mut warnings = Vec::new();
    for i in 0..spec.nics.len() {
        let Some(net) = ipam_network(networks, &spec.nics[i].network) else {
            continue;
        };
        let nic = &mut spec.nics[i];
        if net.spec.is_sdn() && !keep_groups && !nic.security_groups.is_empty() {
            warnings.push(format!(
                "NIC {i}: dropped security groups {} — SDN network {:?} protects NICs with port security only",
                nic.security_groups.join(", "),
                net.name
            ));
            nic.security_groups.clear();
        }
        if let Some(entry) = spec
            .cloud_init
            .as_mut()
            .and_then(|ci| ci.networks.get_mut(i))
            .filter(|n| **n != CloudInitNet::default())
        {
            *entry = CloudInitNet::default();
            warnings.push(format!(
                "NIC {i}: dropped its cloud-init address settings — network {:?} gives addresses from its subnets (IPAM)",
                net.name
            ));
        }
    }
    warnings
}

/// Task가 만드는 새 VM(복제·템플릿 배포·가져오기·복원·템플릿 되돌리기)의 스펙 `spec`에 주소를 채운다. `vms`는 이미 있는
/// VM들(이 VM은 빼고)이다. 템플릿이면 주소를 지운다. 스펙에 있던 주소(복원)는 SDN 네트워크의 서브넷 안이고 비어 있으면
/// 그대로, 아니면 버리고 새로 받는다 — 바뀐 것마다 경고 한 줄을 돌려준다. 그 뒤 SDN NIC마다 빈 주소 체계를 채운다.
/// 서브넷에 빈 주소가 없으면 오류다.
pub(crate) fn assign_new(
    spec: &mut VmSpec,
    vms: &[&Vm],
    networks: &[Network],
    held: &HeldIps,
) -> Result<Vec<String>, String> {
    let mut warnings = Vec::new();
    // 새 VM에는 주소 전환이 없다(계획 128 — 복제·복원이 옮겨 온 칸)
    spec.nics.iter_mut().for_each(|n| n.ip_transition = None);
    if spec.template {
        spec.nics.iter_mut().for_each(|n| n.ips.clear());
        return Ok(warnings);
    }
    for i in 0..spec.nics.len() {
        let nic = &spec.nics[i];
        let Some(net) = ipam_network(networks, &nic.network) else {
            if !nic.ips.is_empty() {
                warnings.push(format!(
                    "NIC {i}: network {:?} has no subnets; dropped its addresses",
                    nic.network
                ));
                spec.nics[i].ips.clear();
            }
            continue;
        };
        let mut used = used_ips(vms.iter().copied(), held, &net.name);
        used.extend(
            spec.nics[..i]
                .iter()
                .filter(|n| n.network == net.name)
                .flat_map(|n| n.ips.iter().copied()),
        );
        let mac = nic.mac;
        let mut ips = Vec::new();
        let mut dropped = Vec::new();
        for ip in nic.ips.iter().map(|ip| ip.to_canonical()) {
            let fits = ipam::nic_subnet(&net.spec, ip)
                .is_some_and(|s| allocate_nic(s, mac, &used, Some(ip)).is_ok())
                && !ips.iter().any(|a: &IpAddr| a.is_ipv4() == ip.is_ipv4());
            if fits {
                used.insert(ip);
                ips.push(ip);
            } else {
                dropped.push(ip);
            }
        }
        for subnet in &net.spec.subnets {
            if ips.iter().any(|ip| ip.is_ipv4() == subnet.is_ipv4()) {
                continue;
            }
            let Some(ip) = allocate_nic(subnet, mac, &used, None)
                .map_err(|e| format!("network {:?}: {e}", net.name))?
            else {
                continue;
            };
            used.insert(ip);
            ips.push(ip);
        }
        ips.sort_by_key(|ip| !ip.is_ipv4());
        if !dropped.is_empty() {
            let list = |v: &[IpAddr]| {
                v.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let gave = if ips.is_empty() {
                "no address".to_string()
            } else {
                list(&ips)
            };
            warnings.push(format!(
                "NIC {i}: address {} on network {:?} is taken or no longer in a subnet; the VM got {gave}",
                list(&dropped),
                net.name
            ));
        }
        spec.nics[i].ips = ips;
    }
    Ok(warnings)
}

/// 네트워크 `network`의 NIC 가운데 주소가 하나도 없는 것에 새로 더한 서브넷 `added`(체계마다 하나)의 가장 낮은 빈 주소를
/// 넣는다(리뷰 2 N-4 — 서브넷을 더하는 `PATCH`가 채운다). 고른 주소는 `used`에 넣고, 채운 NIC 수를 돌려준다. 이미 주소가
/// 있는 NIC는 건드리지 않는다(켜진 VM에서 바꾸면 게스트가 쓰는 주소가 막힌다). 빈 주소가 없으면 오류다.
pub(crate) fn fill_empty(
    spec: &mut VmSpec,
    network: &str,
    added: &[Subnet],
    used: &mut BTreeSet<IpAddr>,
) -> Result<usize, IpamError> {
    if spec.template {
        return Ok(0);
    }
    let mut filled = 0;
    for nic in spec
        .nics
        .iter_mut()
        .filter(|n| n.network == network && n.ips.is_empty())
    {
        let mut ips = Vec::new();
        for subnet in added {
            let Some(ip) = allocate_nic(subnet, nic.mac, used, None)? else {
                continue;
            };
            used.insert(ip);
            ips.push(ip);
        }
        if !ips.is_empty() {
            ips.sort_by_key(|ip| !ip.is_ipv4());
            nic.ips = ips;
            filled += 1;
        }
    }
    Ok(filled)
}

/// 네트워크 `network`에서 VM들 `vms`와 라우터·유동 IP(`held`)가 쓰는 주소([`fill_empty`]의 `used`)
pub(crate) fn network_used(vms: &[Vm], held: &HeldIps, network: &str) -> BTreeSet<IpAddr> {
    used_ips(vms, held, network)
}

/// 주소가 하나도 없는 NIC(템플릿 아닌 VM) 수와, 더한 서브넷 `added` 가운데 그만큼 줄 수 없는 것마다 "CIDR (n free)".
/// 비어 있으면 모두 채울 수 있다.
pub(crate) fn fill_shortages(
    vms: &[Vm],
    held: &HeldIps,
    network: &str,
    added: &[Subnet],
) -> (usize, Vec<String>) {
    let needed = vms
        .iter()
        .filter(|v| !v.spec.template)
        .flat_map(|v| v.spec.nics.iter())
        .filter(|n| n.network == network && n.ips.is_empty())
        .count();
    let mut short = Vec::new();
    if needed == 0 {
        return (0, short);
    }
    // EUI-64 서브넷(MAC에서 정함)은 모자라지 않는다.
    for subnet in added.iter().filter(|s| ipam::slaac_prefix(s).is_none()) {
        let mut used = used_ips(vms, held, network);
        let mut free = 0;
        while free < needed {
            match ipam::allocate(subnet, &used, None) {
                Ok(ip) => {
                    used.insert(ip);
                    free += 1;
                }
                Err(_) => break,
            }
        }
        if free < needed {
            short.push(format!("{} ({free} free)", subnet.cidr));
        }
    }
    (needed, short)
}

#[cfg(test)]
mod tests;
