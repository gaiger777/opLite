//! SDN 라우터와 유동 IP의 API(계획 66 §9·§13): `/routers`, `/floating-ips`. 원하는 상태만 Raft에 쓰고 리더 `OvnSync`가 NB로
//! 옮긴다. 라우터 외부 주소와 유동 IP는 공급자 네트워크의 주소를 API가 고른다(`floating_pools`가 있으면 거기서만, 없으면
//! 풀 — §8). 두 API 노드가 같은 주소를 고르면 Raft의 겹침 키 `("ip", "<네트워크>/<주소>")`가 하나를 거절하고 다시 고른다.
//!
//! 권한(§12): 라우터·유동 IP는 네트워크 폴더에 산다. 쓰기는 그 객체(만들기는 폴더)의 `network.config`, 인터페이스로 잇는
//! 네트워크는 그 네트워크의 `network.config`(그 네트워크 VM 모두의 기본 경로가 바뀐다 — 리뷰 1 #1), 외부 네트워크와 유동
//! IP의 네트워크는 `network.assign`, 유동 IP를 붙이는 VM은 그 VM의 `vm.config`다. 유동 IP 풀(없으면 풀) 밖의 주소를
//! 고르는 것은 루트 `cluster.admin`만이다. 보기는 `system.read`이고, 읽을 수 없는 VM(다른 폴더)의 이름과 루트
//! `cluster.read`가 없는 사용자에게 노드 이름은 보이지 않는다.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::floating_ip::{FipTarget, FloatingIp, FloatingIpSpec, FloatingIpStatus};
use orbivisor_types::ipam;
use orbivisor_types::load_balancer::{LoadBalancer, LoadBalancerSpec};
use orbivisor_types::network::{Network, NetworkSpec};
use orbivisor_types::network_migration::{NetworkMigration, NetworkMigrationSpec};
use orbivisor_types::node::{Node, NodeSpec, ROUTER_BGP, ROUTER_POLICIES, SDN_ROUTING};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::router::bgp::{BgpSession, NodeBgp, RouterBgp, advertised};
use orbivisor_types::router::{
    PolicyAction, Router, RouterExternal, RouterInterface, RouterPolicy, RouterSpec, StaticRoute,
};
use orbivisor_types::sdn::gateway_ranking;
use orbivisor_types::vm::{Vm, VmSpec};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::authz::AuthzObject;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::ipam::{HeldIps, RETRIES, held_ips, is_ip_taken};
use crate::ovn_sync::nb;
use crate::resources::{check_name, if_match, lookup};
use crate::revision::WARNING;
use crate::state::AppState;

// ---- 공통 ----

fn invalid_router(message: impl Into<String>) -> ApiError {
    ApiError::bad_request(message).with_code("invalid_router")
}

/// 라우터·유동 IP를 쓰려면 모든 노드가 `sdn-routing`을 알고(409 `cluster_upgrading` — 검증보다 먼저) SDN이 세워졌어야
/// 한다(409 `sdn_not_ready`).
fn require_routing(state: &AppState) -> Result<(), ApiError> {
    require_feature(&state.cluster, SDN_ROUTING)?;
    crate::sdn::require_ready(&state.cluster)?;
    Ok(())
}

/// 정책을 쓰는 요청(`policies`가 빈 목록이 아님)은 모든 노드가 `router-policies`를 알아야 한다(계획 139-3 — 옛 노드는 라우터
/// 스펙의 모르는 칸을 거절한다). 409 `cluster_upgrading`, SDN 확인보다 먼저.
fn require_policies(state: &AppState, policies: Option<&[RouterPolicy]>) -> Result<(), ApiError> {
    if policies.is_some_and(|p| !p.is_empty()) {
        require_feature(&state.cluster, ROUTER_POLICIES)?;
    }
    Ok(())
}

/// BGP(계획 184)를 `old`에서 `new`로 바꾸려면 루트 `cluster.admin`(물리망의 경로가 바뀐다)이고, 켜려면 모든 노드가 `router-bgp`를
/// 알아야 한다. 가린 비밀번호는 저장한 것으로 되돌린다.
fn change_bgp(
    state: &AppState,
    principal: &Principal,
    old: Option<&RouterBgp>,
    spec: &mut RouterSpec,
) -> Result<(), ApiError> {
    if spec.bgp.is_some() {
        require_feature(&state.cluster, ROUTER_BGP)?;
    }
    // 가린 것끼리 견준다: 저장한 비밀번호와 견주면 답(200·403)으로 비밀번호를 맞혀 볼 수 있다.
    let mut hidden = old.cloned();
    if let Some(b) = &mut hidden {
        b.redact();
    }
    if hidden == spec.bgp {
        spec.bgp = old.cloned();
        return Ok(());
    }
    require_bgp_admin(state, principal)?;
    let Some(b) = &mut spec.bgp else {
        return Ok(());
    };
    b.keep_passwords(old).map_err(|ip| {
        invalid_router(format!(
            "BGP neighbor {ip}: no password is stored for this address and AS number; give the password"
        ))
    })?;
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    let inside = |n: &&Network| spec.interfaces.iter().any(|i| i.network == n.name);
    let subnets: Vec<_> = (networks.iter().filter(inside))
        .flat_map(|n| n.spec.subnets.iter().map(|s| s.cidr))
        .collect();
    match b.advertise.subnets.iter().find(|c| !subnets.contains(c)) {
        Some(c) => Err(invalid_router(format!(
            "BGP advertised subnet {c} is not a subnet of this router's interface networks"
        ))),
        None => Ok(()),
    }
}

fn require_bgp_admin(state: &AppState, principal: &Principal) -> Result<(), ApiError> {
    state.authz.require_root(principal, Privilege::ClusterAdmin)
}

/// BGP를 켠 라우터의 외부 네트워크를 바꾸면 세션과 광고가 다른 물리망으로 간다.
fn check_bgp_moves(
    state: &AppState,
    principal: &Principal,
    old: &RouterSpec,
    new: &RouterSpec,
) -> Result<(), ApiError> {
    let network = |s: &RouterSpec| s.external.as_ref().map(|e| e.network.clone());
    if new.bgp.is_some() && old.bgp.is_some() && network(old) != network(new) {
        require_bgp_admin(state, principal)?;
    }
    Ok(())
}

/// 응답으로 낼 라우터(BGP 비밀번호를 가린다)
fn shown(mut router: Router) -> Router {
    if let Some(b) = &mut router.spec.bgp {
        b.redact();
    }
    router
}

/// 클러스터의 라우터·유동 IP·네트워크·VM·노드(한 번 떠 쓴다)
#[derive(Clone)]
pub(crate) struct World {
    pub(crate) routers: Vec<Router>,
    pub(crate) fips: Vec<FloatingIp>,
    /// 부하 분산기(계획 67 — 주소 고르기와 `lb_in_use`)
    pub(crate) lbs: Vec<LoadBalancer>,
    pub(crate) networks: Vec<Network>,
    pub(crate) vms: Vec<Vm>,
    pub(crate) nodes: Vec<Node>,
    /// 옮기기 다리가 놓인 대상 네트워크(계획 67 §9.5 — 라우터 인터페이스로 붙이지 못한다)
    bridged: BTreeSet<String>,
    /// 끝나지 않은 옮기기가 대상 네트워크에 잡아 둔 주소(리뷰 1 I2 — 주소 고르기에서 쓴 것)
    pub(crate) migrating: HeldIps,
}

impl World {
    pub(crate) fn load(state: &AppState) -> Result<Self, ApiError> {
        Self::load_from(&state.cluster)
    }

    fn load_from(cluster: &orbivisor_cluster::Cluster) -> Result<Self, ApiError> {
        Ok(World {
            routers: cluster.list::<RouterSpec>()?.1,
            fips: cluster.list::<FloatingIpSpec>()?.1,
            lbs: cluster.list::<LoadBalancerSpec>()?.1,
            networks: cluster.list::<NetworkSpec>()?.1,
            vms: cluster.list::<VmSpec>()?.1,
            nodes: cluster.list::<NodeSpec>()?.1,
            bridged: crate::tasks::network_migrate::bridged_networks(cluster)?,
            migrating: crate::ipam::load_migration_held(cluster, None)?,
        })
    }

    /// 유동 IP 보기용: VM은 `fips`가 붙은 것만 읽는다(모든 VM을 풀지 않는다 — 리뷰 1 웹 I1). 주소 고르기(`used`)에는 쓰지
    /// 않는다.
    fn load_for_fips(state: &AppState, fips: &[FloatingIp]) -> Result<Self, ApiError> {
        let targets: BTreeSet<Uuid> = fips
            .iter()
            .filter_map(|f| f.spec.target)
            .map(|t| t.vm)
            .collect();
        let mut vms = Vec::new();
        for id in targets {
            if let Some(vm) = state.cluster.get::<VmSpec>(id)? {
                vms.push(vm);
            }
        }
        Ok(World {
            routers: state.cluster.list::<RouterSpec>()?.1,
            fips: Vec::new(),
            lbs: Vec::new(),
            networks: state.cluster.list::<NetworkSpec>()?.1,
            vms,
            nodes: state.cluster.list::<NodeSpec>()?.1,
            bridged: BTreeSet::new(),
            migrating: HeldIps::new(),
        })
    }

    fn network(&self, name: &str) -> Option<&Network> {
        self.networks.iter().find(|n| n.name == name)
    }

    fn node_name(&self, id: Uuid) -> String {
        self.nodes
            .iter()
            .find(|n| n.id == id)
            .map_or_else(|| id.to_string(), |n| n.name.clone())
    }

    /// 공급자 네트워크 `network`에서 VM NIC·라우터 외부·유동 IP가 쓰는 주소(`except`의 것은 뺀다)
    fn used(&self, network: &str, except: Option<Uuid>) -> BTreeSet<IpAddr> {
        let held: HeldIps = held_ips(&self.routers, &self.fips, &self.lbs, except);
        let mut used: BTreeSet<IpAddr> = held.get(network).cloned().unwrap_or_default();
        used.extend(self.migrating.get(network).into_iter().flatten().copied());
        used.extend(
            self.vms
                .iter()
                .filter(|v| !v.spec.template)
                .flat_map(|v| v.spec.nics.iter())
                .filter(|n| n.network == network)
                .flat_map(|n| n.ips.iter().map(|ip| ip.to_canonical())),
        );
        used
    }

    /// 네트워크 `network`를 인터페이스로 가진 라우터(`except` 말고)
    fn router_of(&self, network: &str, except: Option<Uuid>) -> Option<&Router> {
        self.routers.iter().find(|r| {
            Some(r.id) != except && r.spec.interfaces.iter().any(|i| i.network == network)
        })
    }
}

/// 응답 헤더 `orbivisor-warning`(있을 때만)
pub(crate) fn warning_header(warnings: &[String]) -> HeaderMap {
    let mut out = HeaderMap::new();
    if !warnings.is_empty()
        && let Ok(v) = HeaderValue::from_str(&warnings.join("; "))
    {
        out.insert(WARNING, v);
    }
    out
}

/// 공급자 네트워크 `external`로 나가는 라우터의 게이트웨이 후보가 없을 때의 문구
fn no_gateway(world: &World, external: &Network) -> Option<String> {
    let physnet = external.spec.physnet()?;
    nb::gateway_candidates(&world.nodes, physnet)
        .is_empty()
        .then(|| format!("no gateway node has physnet {physnet} ready"))
}

/// 주소 고르기의 오류: 다 쓰였으면 409 `ip_exhausted`, 쓰이면 409 `ip_in_use`, 나머지(서브넷 밖·예약)는 400
pub(crate) fn ipam_error(network: &str, e: ipam::IpamError) -> ApiError {
    match e {
        ipam::IpamError::Exhausted(_) => {
            ApiError::conflict("ip_exhausted", format!("network {network:?}: {e}"))
        }
        ipam::IpamError::InUse(_) => {
            ApiError::conflict("ip_in_use", format!("network {network:?}: {e}"))
        }
        _ => ApiError::bad_request(format!("network {network:?}: {e}")),
    }
}

/// 공급자 네트워크에서 유동 IP·라우터 외부 주소를 고른다(`v4`면 IPv4, 아니면 IPv6). `want`가 있으면 그것을 본다:
/// 서브넷 안의 예약이 아닌 빈 주소이고, 루트 `cluster.admin`이 아니면(`admin` 거짓) 유동 IP 풀(없으면 풀) 안이어야 한다
/// (§9.5, 리뷰 1 #2 — 물리 망의 다른 장비 주소를 테넌트가 가로채지 못하게. Neutron도 고른 주소는 관리자만). 없으면 그
/// 체계의 서브넷에서 고른다. `keep`은 이미 가진 주소(다시 보지 않는다).
fn pick_address(
    world: &World,
    network: &Network,
    v4: bool,
    want: Option<IpAddr>,
    keep: Option<IpAddr>,
    except: Option<Uuid>,
    admin: bool,
) -> Result<Option<IpAddr>, ApiError> {
    if let Some(w) = want.map(|w| w.to_canonical())
        && keep == Some(w)
    {
        return Ok(Some(w));
    }
    if let Some(w) = want.map(|w| w.to_canonical()) {
        let Some(subnet) = ipam::nic_subnet(&network.spec, w) else {
            return Err(ApiError::bad_request(format!(
                "address {w} is not in a subnet of network {:?}",
                network.name
            )));
        };
        if !admin && !ipam::in_floating_range(subnet, w) {
            return Err(ApiError::bad_request(format!(
                "address {w} is outside the {} of subnet {} of network {:?}; only a cluster administrator \
                 can choose an address outside them",
                if subnet.floating_pools.is_empty() {
                    "address pools"
                } else {
                    "floating IP ranges"
                },
                subnet.cidr,
                network.name
            )));
        }
        let used = world.used(&network.name, except);
        return ipam::allocate_from(subnet, &used, Some(w))
            .map(Some)
            .map_err(|e| ipam_error(&network.name, e));
    }
    // 네트워크는 체계마다 서브넷이 하나다(`NetworkSpec` 검증).
    let Some(subnet) = network.spec.subnets.iter().find(|s| s.is_ipv4() == v4) else {
        return Ok(None);
    };
    let used = world.used(&network.name, except);
    ipam::allocate_from(subnet, &used, None)
        .map(Some)
        .map_err(|e| ipam_error(&network.name, e))
}

/// 부른 사용자가 읽을 수 있는 객체인지(오류 문구에 이름을 댈지 — 리뷰 2 m-5)
fn reads<'a, T: AuthzObject>(
    state: &'a AppState,
    principal: &'a Principal,
) -> impl Fn(&T) -> bool + 'a {
    move |o: &T| {
        state
            .authz
            .allows(principal, Privilege::SystemRead, o.authz_target())
    }
}

/// 부른 사용자가 루트 `cluster.admin`인지(유동 IP 풀 밖의 주소를 고를 수 있다)
pub(crate) fn is_admin(state: &AppState, principal: &Principal) -> bool {
    state
        .authz
        .allows(principal, Privilege::ClusterAdmin, AuthzTarget::Root)
}

/// 채운 외부 주소 중 API가 고른 것이 있는지(준 주소도 지금 주소도 아닌 것). 그때만 Raft의 주소 겹침 거절을 다시
/// 고르기로 받는다(리뷰 1 M-6 — 준 주소의 겹침은 곧바로 409).
fn auto_picked(filled: &RouterExternal, given: &[IpAddr], old: Option<&RouterExternal>) -> bool {
    filled.ips.iter().any(|ip| {
        !given.iter().any(|g| g.to_canonical() == *ip)
            && !old.is_some_and(|o| o.network == filled.network && o.ips.contains(ip))
    })
}

// ---- 라우터 ----

/// 라우터 스펙을 네트워크와 함께 본다(§6·§9.1): 스펙 검증(400 `invalid_router`), 인터페이스는 서브넷이 있는 오버레이 SDN
/// 네트워크(400)이고 다른 라우터가 갖지 않음(409 `network_in_use`), 외부는 공급자 네트워크(400), 인터페이스·외부 서브넷
/// CIDR이 서로 겹치지 않음(400), 경로와 정책(계획 139-3)의 다음 홉은 붙은 서브넷 안(400).
fn check_router(
    world: &World,
    spec: &RouterSpec,
    me: Option<Uuid>,
    sees: &dyn Fn(&Router) -> bool,
) -> Result<(), ApiError> {
    spec.validate().map_err(|e| invalid_router(e.to_string()))?;
    let mut cidrs: Vec<(orbivisor_types::security_group::Cidr, &str)> = Vec::new();
    for i in &spec.interfaces {
        let Some(n) = world.network(&i.network) else {
            return Err(invalid_router(format!("network {:?} not found", i.network)));
        };
        if !n.spec.is_sdn() || n.spec.is_provider() {
            return Err(invalid_router(format!(
                "network {:?} is not an overlay SDN network; a router interface must be one",
                n.name
            )));
        }
        if n.spec.subnets.is_empty() {
            return Err(invalid_router(format!(
                "network {:?} has no subnet; its subnet gateways are the router's addresses",
                n.name
            )));
        }
        if world.bridged.contains(&n.name) {
            return Err(ApiError::conflict(
                "network_migrating",
                format!(
                    "network {:?} has a network migration bridge; finish the migration with this router instead (`network migration finish --router`)",
                    n.name
                ),
            ));
        }
        if let Some(other) = world.router_of(&n.name, me) {
            // 읽을 수 없는 라우터의 이름은 대지 않는다(리뷰 2 m-5).
            let which = if sees(other) {
                format!("router {:?}", other.name)
            } else {
                "a router you cannot see".to_string()
            };
            return Err(ApiError::conflict(
                "network_in_use",
                format!("network {:?} is already an interface of {which}", n.name),
            ));
        }
        cidrs.extend(n.spec.subnets.iter().map(|s| (s.cidr, n.name.as_str())));
    }
    if let Some(e) = &spec.external {
        let Some(n) = world.network(&e.network) else {
            return Err(invalid_router(format!("network {:?} not found", e.network)));
        };
        if !n.spec.is_provider() {
            return Err(invalid_router(format!(
                "network {:?} is not a provider network; a router's external gateway must be one",
                n.name
            )));
        }
        if n.spec.subnets.is_empty() {
            return Err(invalid_router(format!(
                "provider network {:?} has no subnet",
                n.name
            )));
        }
        cidrs.extend(n.spec.subnets.iter().map(|s| (s.cidr, n.name.as_str())));
    }
    for (i, (a, an)) in cidrs.iter().enumerate() {
        if let Some((b, bn)) = cidrs[..i].iter().find(|(b, _)| a.overlaps(b)) {
            return Err(invalid_router(format!(
                "subnet {a} of network {an:?} overlaps subnet {b} of network {bn:?} on the same router"
            )));
        }
    }
    for r in &spec.routes {
        let hop = r.nexthop.to_canonical();
        if !cidrs.iter().any(|(c, _)| c.contains(hop)) {
            return Err(invalid_router(format!(
                "route {}: the nexthop {hop} is not in a subnet attached to the router",
                r.destination
            )));
        }
    }
    // 정책의 다음 홉도 정적 경로와 같다(계획 139-3).
    for p in &spec.policies {
        if let PolicyAction::Reroute { nexthop } = p.action {
            let hop = nexthop.to_canonical();
            if !cidrs.iter().any(|(c, _)| c.contains(hop)) {
                return Err(invalid_router(format!(
                    "policy {}: the nexthop {hop} is not in a subnet attached to the router",
                    p.priority
                )));
            }
        }
    }
    // BGP 이웃(계획 184)은 외부 서브넷 안의 다른 장비다: 한 홉(TTL 1)이고 라우터가 그 체계의 외부 주소로 이야기한다.
    if let (Some(b), Some(e)) = (&spec.bgp, &spec.external)
        && let Some(n) = world.network(&e.network)
    {
        for p in &b.neighbors {
            let ip = p.address.to_canonical();
            let ours = |i: &IpAddr| i.to_canonical();
            if ipam::nic_subnet(&n.spec, ip).is_none() {
                return Err(invalid_router(format!(
                    "BGP neighbor {ip} is not in a subnet of the external network {:?}",
                    n.name
                )));
            }
            if e.ips.iter().any(|i| ours(i) == ip) {
                return Err(invalid_router(format!(
                    "BGP neighbor {ip} is the router's own address"
                )));
            }
            if !e.ips.is_empty() && !e.ips.iter().any(|i| ours(i).is_ipv4() == ip.is_ipv4()) {
                return Err(invalid_router(format!(
                    "BGP neighbor {ip}: the router has no external address of that address family"
                )));
            }
        }
    }
    Ok(())
}

/// 라우터 `key`(이름이나 id)에 네트워크 `network`를 인터페이스로 붙인다(계획 67 §9.7 — 옮기기 끝내기가 다리를 걷은 뒤).
/// 검사는 라우터 `PATCH`와 같다(권한은 부른 쪽이 본다). 이미 붙었으면 아무것도 하지 않는다.
pub(crate) async fn attach_interface(
    cluster: &orbivisor_cluster::Cluster,
    key: &str,
    network: &str,
) -> Result<(), ApiError> {
    for _ in 0..RETRIES * 2 {
        let router = lookup::<RouterSpec>(cluster, key)?;
        if router.spec.interfaces.iter().any(|i| i.network == network) {
            return Ok(());
        }
        let world = World::load_from(cluster)?;
        let mut spec = router.spec.clone();
        spec.interfaces.push(RouterInterface {
            network: network.to_string(),
        });
        check_router(&world, &spec, Some(router.id), &|_| true)?;
        match cluster
            .update_spec(
                router.id,
                Some(router.revision),
                router.labels.clone(),
                &spec,
            )
            .await
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the router kept changing while being updated; try again",
    ))
}

/// 라우터 외부 주소를 채운다(체계마다 하나): 준 주소는 서브넷 안의 예약이 아닌 빈 주소이고 루트 `cluster.admin`이
/// 아니면 유동 IP 풀(없으면 풀) 안이어야 하며, 없으면 유동 IP 풀(없으면 풀)에서 고른다. `old`는 지금 저장된 외부(같은 네트워크면 주소를 주지 않은 체계는 그
/// 주소를 그대로 쓴다).
fn fill_external(
    world: &World,
    external: &mut RouterExternal,
    old: Option<&RouterExternal>,
    me: Option<Uuid>,
    admin: bool,
) -> Result<(), ApiError> {
    let network = world
        .network(&external.network)
        .ok_or_else(|| invalid_router(format!("network {:?} not found", external.network)))?;
    let old = old.filter(|o| o.network == external.network);
    let kept: Vec<IpAddr> = old.map(|o| o.ips.clone()).unwrap_or_default();
    let given = external.ips.clone();
    let mut ips = Vec::new();
    for v4 in [true, false] {
        if !network.spec.subnets.iter().any(|s| s.is_ipv4() == v4) {
            if let Some(w) = given.iter().find(|ip| ip.to_canonical().is_ipv4() == v4) {
                return Err(invalid_router(format!(
                    "address {w} is not in a subnet of network {:?}",
                    network.name
                )));
            }
            continue;
        }
        let keep = kept.iter().copied().find(|ip| ip.is_ipv4() == v4);
        let want = given
            .iter()
            .copied()
            .find(|ip| ip.to_canonical().is_ipv4() == v4)
            .or(keep);
        if let Some(ip) = pick_address(world, network, v4, want, keep, me, admin)? {
            ips.push(ip);
        }
    }
    external.ips = ips;
    Ok(())
}

/// 라우터 `spec`을 지나 라우팅되는 유동 IP(대상 NIC의 네트워크가 인터페이스이고 유동 IP의 네트워크가 외부)
fn routed_fips<'a>(world: &'a World, spec: &RouterSpec) -> Vec<&'a FloatingIp> {
    let Some(e) = &spec.external else {
        return Vec::new();
    };
    world
        .fips
        .iter()
        .filter(|f| f.spec.network == e.network)
        .filter(|f| {
            target_nic(world, f)
                .is_some_and(|(_, nic)| spec.interfaces.iter().any(|i| i.network == nic.network))
        })
        .collect()
}

/// 유동 IP가 붙은 VM과 NIC
fn target_nic<'a>(
    world: &'a World,
    f: &FloatingIp,
) -> Option<(&'a Vm, &'a orbivisor_types::vm::NicSpec)> {
    let t = f.spec.target?;
    let vm = world.vms.iter().find(|v| v.id == t.vm)?;
    let nic = vm.spec.nics.iter().find(|n| n.mac == Some(t.mac))?;
    Some((vm, nic))
}

/// 오류 문구의 이름들: 부른 사용자가 읽을 수 있는(`system.read`) 것만 이름으로, 나머지는 "N you cannot see"로 센다
/// (리뷰 2 m-5 — 다른 폴더의 라우터·유동 IP 이름을 드러내지 않게, 계획 65 m-1의 VM 이름과 같다).
pub(crate) fn visible_names<'a, S: 'a, T: 'a>(
    state: &AppState,
    principal: &Principal,
    what: &str,
    items: impl IntoIterator<Item = &'a Resource<S, T>>,
) -> String
where
    Resource<S, T>: AuthzObject,
{
    let mut shown = Vec::new();
    let mut hidden = 0;
    for item in items {
        if state
            .authz
            .allows(principal, Privilege::SystemRead, item.authz_target())
        {
            shown.push(format!("{what} {:?}", item.name));
        } else {
            hidden += 1;
        }
    }
    if hidden > 0 {
        shown.push(format!("{hidden} {what}(s) you cannot see"));
    }
    shown.join(", ")
}

/// 유동 IP가 유동 IP 범위(없으면 풀) 밖의 주소를 쓰는지(감사의 "admin override" — 리뷰 2 m-8)
fn outside_floating(world: &World, network: &str, ips: &[IpAddr]) -> bool {
    world.network(network).is_some_and(|n| {
        ips.iter().any(|ip| {
            ipam::nic_subnet(&n.spec, ip.to_canonical())
                .is_some_and(|s| !ipam::in_floating_range(s, *ip))
        })
    })
}

/// 감사의 외부 설명: `ext (203.0.113.5, 2001:db8::5)`, 범위 밖이면 ` admin override`
fn external_note(world: &World, e: &RouterExternal) -> String {
    let ips: Vec<String> = e.ips.iter().map(ToString::to_string).collect();
    let mut out = format!("{} ({})", e.network, ips.join(", "));
    if e.snat == Some(false) {
        out.push_str(" no-snat");
    }
    if outside_floating(world, &e.network, &e.ips) {
        out.push_str(" admin override");
    }
    out
}

/// 감사의 BGP 설명(비밀번호는 바뀜도 적지 않는다): `AS65010, neighbors 172.24.4.1 AS65000`
fn bgp_note(b: &RouterBgp) -> String {
    let neighbors: Vec<String> = b
        .neighbors
        .iter()
        .map(|n| format!("{} AS{}", n.address, n.asn))
        .collect();
    format!("AS{}, neighbors {}", b.asn, neighbors.join(", "))
}

/// 게이트웨이 노드 하나(Raft의 순위 — `HA_Chassis`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RouterGateway {
    /// 노드 이름(루트 `cluster.read`가 없으면 빈 글)
    pub node: String,
    /// `HA_Chassis.priority`(32767부터 내림 — 가장 높은 살아 있는 chassis가 주인)
    pub priority: u16,
    /// 노드의 게이트웨이 우선순위(`NodeSpec.sdn.gateway`)
    pub node_priority: u16,
    /// NB의 분산 게이트웨이 포트를 지금 이 노드가 가졌다(`status:hosting-chassis`). NB를 읽지 않았으면 거짓
    pub active: bool,
    /// 노드가 살아 있다(`NodeStatus.online` — 리뷰 2 웹 I2). 거짓이면 OVN이 다음 살아 있는 후보로 넘긴다.
    pub online: bool,
}

/// `GET /routers/{key}`: 라우터와 게이트웨이(Raft의 순위와 NB의 지금 주인)
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RouterView {
    #[serde(flatten)]
    pub router: Resource<RouterSpec, orbivisor_types::router::RouterStatus>,
    /// 게이트웨이 후보의 순위(외부가 있을 때 — 우선순위가 있고 유지보수가 아니며 외부 physnet이 준비된 노드, 앞 5개)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(default)]
    pub gateways: Vec<RouterGateway>,
    /// 외부가 있는데 게이트웨이 후보가 없다(그동안 외부 게이트웨이 포트는 꺼져 있고 SNAT·유동 IP가 없다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub gateway_error: Option<String>,
    /// 분산 게이트웨이 포트를 지금 가진 노드(NB `status:hosting-chassis`). 없거나 NB를 읽지 않았으면 없다. 루트
    /// `cluster.read`가 없으면 빈 글이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub hosting: Option<String>,
    /// NB를 읽지 못한 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub live_error: Option<String>,
    /// 물리 라우터에 있어야 할 경로(NAT 없이 라우팅되는 안쪽 접두사 → 라우터 외부 주소): IPv6 서브넷은 늘(NAT66 없음),
    /// SNAT를 끈 라우터는 IPv4 서브넷도. 예 `fd00:20::/64 via 2001:db8::5`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(default)]
    pub upstream_routes: Vec<String>,
    /// BGP로 알리는 접두사(계획 184). BGP가 없거나 부른 사용자에게 루트 `cluster.read`가 없으면 없다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<String>, default)]
    pub advertised: Vec<orbivisor_types::security_group::Cidr>,
    /// BGP의 지금 상태(계획 184). BGP를 켰는데 없으면 게이트웨이인 노드가 아직 알리지 않았다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub bgp_state: Option<RouterBgpState>,
}

/// 지금 게이트웨이인 노드가 알린 BGP
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RouterBgpState {
    /// 노드 이름. 루트 `cluster.read`가 없으면 빈 글이다.
    pub node: String,
    pub sessions: Vec<BgpSession>,
    /// 노드가 BGP를 돌리지 못하는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub error: Option<String>,
}

/// 보기의 질의
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct LiveQuery {
    /// 거짓이면 OVN NB를 읽지 않는다(`hosting`·`active`가 비고 `live_error`도 없다). 기본 참
    #[serde(default = "yes")]
    pub live: bool,
}

fn yes() -> bool {
    true
}

/// `GET /routers`
#[derive(Debug, Serialize, ToSchema)]
pub struct RouterList {
    pub revision: u64,
    pub items: Vec<RouterView>,
    /// 라우터 인터페이스인 네트워크 가운데 부른 사용자가 읽을 수 있는 것(그 라우터를 읽을 수 없어도 — 리뷰 2 웹 I1).
    /// 유동 IP를 붙일 수 있는 NIC와 라우터를 이을 수 있는 네트워크를 웹이 서버와 같게 고르게 한다. 라우터 이름은 없다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(default)]
    pub routed: Vec<RoutedNetwork>,
}

/// 라우터 인터페이스인 네트워크 하나(`RouterList.routed`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RoutedNetwork {
    /// 오버레이 네트워크 이름
    pub network: String,
    /// 그 라우터의 외부(공급자) 네트워크. 외부가 없으면 없고, 부른 사용자가 그 네트워크를 읽을 수 없으면 빈 글이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub external: Option<String>,
}

/// 모든 라우터의 인터페이스 가운데 부른 사용자가 읽을 수 있는 네트워크(`RouterList.routed`)
fn routed_networks(state: &AppState, principal: &Principal, world: &World) -> Vec<RoutedNetwork> {
    let reads = |name: &str| {
        world.network(name).is_some_and(|n| {
            state
                .authz
                .allows(principal, Privilege::SystemRead, n.authz_target())
        })
    };
    let mut out: Vec<RoutedNetwork> = world
        .routers
        .iter()
        .flat_map(|r| {
            r.spec
                .interfaces
                .iter()
                .map(move |i| (i, r.spec.external.as_ref()))
        })
        .filter(|(i, _)| reads(&i.network))
        .map(|(i, e)| RoutedNetwork {
            network: i.network.clone(),
            external: e.map(|e| {
                if reads(&e.network) {
                    e.network.clone()
                } else {
                    String::new()
                }
            }),
        })
        .collect();
    out.sort_by(|a, b| a.network.cmp(&b.network));
    out
}

/// NB에서 읽은 라우터 id → 게이트웨이 포트를 가진 chassis 이름(노드 UUID)
type Hosting = BTreeMap<Uuid, String>;

/// 게이트웨이 포트의 지금 주인(`router`가 있으면 그 라우터 하나). `Logical_Router_Port`의 세 칸만 읽는다(리뷰 1 웹 I1).
async fn read_hosting(state: &AppState, router: Option<Uuid>) -> Result<Hosting, String> {
    let (config, centrals, _) = crate::sdn::ovn_reader(state)?;
    Box::pin(crate::ovn_sync::read_hosting(config, &centrals, router))
        .await
        .map_err(|e| e.to_string())
}

/// 노드 이름을 볼 수 있는지(루트 `cluster.read` — `/nodes`와 같다). 아니면 보기의 노드 이름을 비운다(리뷰 1 M-4).
pub(crate) fn sees_nodes(state: &AppState, principal: &Principal) -> bool {
    state
        .authz
        .allows(principal, Privilege::ClusterRead, AuthzTarget::Root)
}

/// 보기의 노드 이름: 볼 수 없으면 빈 글
fn node_label(world: &World, id: Uuid, sees_nodes: bool) -> String {
    if sees_nodes {
        world.node_name(id)
    } else {
        String::new()
    }
}

/// 온라인 노드가 알린 이 라우터의 BGP. 넘기는 동안 둘이 알리면 세션이 맺힌 쪽이다. 뺀 이웃의 남은 보고는 버린다.
fn bgp_state(world: &World, router: &Router, sees_nodes: bool) -> Option<RouterBgpState> {
    let bgp = router.spec.bgp.as_ref()?;
    let up = |b: &NodeBgp| b.sessions.iter().filter(|s| s.established).count();
    let (node, row) = world
        .nodes
        .iter()
        .filter(|n| n.status.online)
        .flat_map(|n| n.status.bgp.iter().map(move |b| (n.id, b)))
        .filter(|(_, b)| b.router == router.id)
        .max_by_key(|(_, b)| up(b))?;
    let known = |s: &&BgpSession| {
        let mut all = bgp.neighbors.iter();
        all.any(|n| n.address.to_canonical() == s.neighbor)
    };
    Some(RouterBgpState {
        node: node_label(world, node, sees_nodes),
        sessions: row.sessions.iter().filter(known).cloned().collect(),
        error: match &row.error {
            Some(_) if !sees_nodes => Some("the gateway node cannot run BGP".into()),
            e => e.clone(),
        },
    })
}

fn router_view(
    world: &World,
    router: Router,
    hosting: Option<&Hosting>,
    sees_nodes: bool,
) -> RouterView {
    let mut view = RouterView {
        gateways: Vec::new(),
        gateway_error: None,
        hosting: None,
        live_error: None,
        upstream_routes: Vec::new(),
        // 읽을 수 없는 폴더의 유동 IP·부하 분산 주소가 들 수 있다.
        advertised: match sees_nodes {
            true => advertised(
                &router.spec,
                &world.networks,
                &world.vms,
                &world.fips,
                &world.lbs,
            ),
            false => Vec::new(),
        },
        bgp_state: bgp_state(world, &router, sees_nodes),
        router: shown(router),
    };
    let host = hosting.and_then(|h| h.get(&view.router.id));
    view.hosting = host.map(|c| match c.parse::<Uuid>() {
        Ok(id) => node_label(world, id, sees_nodes),
        Err(_) if sees_nodes => c.clone(),
        Err(_) => String::new(),
    });
    let Some(e) = &view.router.spec.external else {
        return view;
    };
    let Some(ext) = world.network(&e.network) else {
        return view;
    };
    let physnet = ext.spec.physnet().unwrap_or_default();
    let candidates = nb::gateway_candidates(&world.nodes, physnet);
    view.gateway_error = no_gateway(world, ext);
    view.gateways = gateway_ranking(view.router.id, &candidates)
        .into_iter()
        .map(|(node, priority)| RouterGateway {
            node: node_label(world, node, sees_nodes),
            priority,
            node_priority: candidates
                .iter()
                .find(|(n, _)| *n == node)
                .map_or(0, |(_, p)| *p),
            active: host.is_some_and(|c| *c == node.to_string()),
            online: world
                .nodes
                .iter()
                .find(|n| n.id == node)
                .is_some_and(|n| n.status.online),
        })
        .collect();
    for i in &view.router.spec.interfaces {
        let Some(n) = world.network(&i.network) else {
            continue;
        };
        for s in &n.spec.subnets {
            if s.is_ipv4() && e.snat() {
                continue;
            }
            if let Some(via) = e.ips.iter().find(|ip| ip.is_ipv4() == s.is_ipv4()) {
                view.upstream_routes.push(format!("{} via {via}", s.cidr));
            }
        }
    }
    view
}

/// 볼 수 있는 라우터(`network.config`가 아닌 읽기)와 게이트웨이. `live=false`면 NB를 읽지 않는다.
#[utoipa::path(get, path = "/routers", tag = "routers", params(LiveQuery),
    responses((status = 200, body = RouterList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_routers(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(query): Query<LiveQuery>,
) -> Result<Json<RouterList>, ApiError> {
    let (revision, routers) = state.cluster.list::<RouterSpec>()?;
    let mut routers = state.authz.filter(&principal, routers)?;
    routers.sort_by(|a, b| a.name.cmp(&b.name));
    let world = World::load(&state)?;
    let (hosting, error) = if query.live && !routers.is_empty() {
        match Box::pin(read_hosting(&state, None)).await {
            Ok(h) => (Some(h), None),
            Err(e) => (None, Some(e)),
        }
    } else {
        (None, None)
    };
    let nodes = sees_nodes(&state, &principal);
    let routed = routed_networks(&state, &principal, &world);
    let items = routers
        .into_iter()
        .map(|r| {
            let mut v = router_view(&world, r, hosting.as_ref(), nodes);
            v.live_error.clone_from(&error);
            v
        })
        .collect();
    Ok(Json(RouterList {
        revision,
        items,
        routed,
    }))
}

/// 라우터 하나와 게이트웨이 순위·지금 주인. `live=false`면 NB를 읽지 않는다.
#[utoipa::path(get, path = "/routers/{key}", tag = "routers",
    params(("key" = String, Path, description = "id or name"), LiveQuery),
    responses((status = 200, body = RouterView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_router(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Query(query): Query<LiveQuery>,
) -> Result<Json<RouterView>, ApiError> {
    // 경로표가 이 라우터를 읽을 수 있는지 봤다.
    let router = lookup::<RouterSpec>(&state.cluster, &key)?;
    let world = World::load(&state)?;
    let (hosting, error) = if query.live {
        match Box::pin(read_hosting(&state, Some(router.id))).await {
            Ok(h) => (Some(h), None),
            Err(e) => (None, Some(e)),
        }
    } else {
        (None, None)
    };
    let mut view = router_view(
        &world,
        router,
        hosting.as_ref(),
        sees_nodes(&state, &principal),
    );
    view.live_error = error;
    Ok(Json(view))
}

/// `POST /routers`
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateRouter {
    pub name: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    pub spec: RouterSpec,
}

/// 라우터를 만든다(계획 66 §9): 폴더의 `network.config`, 인터페이스 네트워크마다 `network.config`, 외부 네트워크의
/// `network.assign`. 외부 주소는 API가 외부 네트워크의 체계마다 고른다(유동 IP 풀이 있으면 거기서만, 없으면 풀 — 준
/// 주소는 서브넷 안의 빈 주소이고 루트 `cluster.admin`이 아니면 그 범위 안). 옛 노드가
/// 남았으면 409 `cluster_upgrading`, SDN이 없으면 409 `sdn_not_ready`, 스펙·네트워크 검사는 400 `invalid_router`, 이미 다른
/// 라우터의 인터페이스인 네트워크는 409 `network_in_use`, 주소는 409 `ip_in_use`·`ip_exhausted`, 폴더 할당량
/// `routers`는 409 `quota_exceeded`. 게이트웨이 후보가 없으면 만들고 `orbivisor-warning`으로 알린다.
#[utoipa::path(post, path = "/routers", tag = "routers",
    request_body = CreateRouter,
    responses((status = 201, body = Resource<RouterSpec, orbivisor_types::router::RouterStatus>,
        headers(("orbivisor-warning" = String, description = "no gateway node for the external network (only then)"))),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_router(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateRouter>,
) -> Result<(StatusCode, HeaderMap, Json<Router>), ApiError> {
    require_policies(&state, Some(&req.spec.policies))?;
    require_routing(&state)?;
    check_name(&req.name)?;
    state.authz.require_new(
        &principal,
        Privilege::NetworkConfig,
        Kind::Router,
        req.spec.folder,
    )?;
    // 인터페이스는 그 네트워크의 모든 VM 기본 경로(DHCP `router`)를 바꾸므로 NIC 붙이기(`network.assign`)가 아니라
    // `network.config`다(리뷰 1 #1). 외부(공급자) 네트워크는 `network.assign`.
    state.authz.require_networks_with(
        &principal,
        Privilege::NetworkConfig,
        req.spec.interfaces.iter().map(|i| i.network.as_str()),
    )?;
    state.authz.require_networks(
        &principal,
        req.spec.external.iter().map(|e| e.network.as_str()),
    )?;
    let mut given = req.spec.clone();
    change_bgp(&state, &principal, None, &mut given)?;
    let admin = is_admin(&state, &principal);
    for _ in 0..RETRIES {
        let world = World::load(&state)?;
        let mut spec = given.clone();
        check_router(&world, &spec, None, &reads(&state, &principal))?;
        if let Some(e) = &mut spec.external {
            fill_external(&world, e, None, None, admin)?;
        }
        let retry = match (&spec.external, &req.spec.external) {
            (Some(filled), Some(given)) => auto_picked(filled, &given.ips, None),
            _ => false,
        };
        let mut router = Resource::new(req.name.clone(), spec);
        router.labels = req.labels.clone();
        match state.cluster.create(&router).await {
            Ok(revision) => router.revision = revision,
            Err(e) if is_ip_taken(&e) && retry => continue,
            Err(e) => return Err(e.into()),
        }
        // 감사: 인터페이스(그 네트워크들의 기본 경로가 바뀐다)와 외부 주소(범위 밖이면 admin override — 리뷰 2 m-8)
        let mut detail = format!("router create {}", router.name);
        for i in &router.spec.interfaces {
            detail.push_str(&format!(" --interface {}", i.network));
        }
        if !router.spec.policies.is_empty() {
            detail.push_str(&format!(" --policies {}", router.spec.policies.len()));
        }
        if let Some(b) = &router.spec.bgp {
            detail.push_str(&format!(" --bgp {}", bgp_note(b)));
        }
        let mut warnings = Vec::new();
        if let Some(e) = &router.spec.external {
            detail.push_str(&format!(" --external {}", external_note(&world, e)));
            if let Some(w) = world
                .network(&e.network)
                .and_then(|n| no_gateway(&world, n))
            {
                warnings.push(format!(
                    "{w}; the router's external gateway stays off until one has it \
                     (`orbivisorctl node sdn NODE --physnet NAME=BRIDGE --gateway`)"
                ));
            }
        }
        audit.detail(detail);
        return Ok((
            StatusCode::CREATED,
            warning_header(&warnings),
            Json(shown(router)),
        ));
    }
    Err(ApiError::conflict(
        "ip_in_use",
        "other requests kept taking the chosen addresses; try again",
    ))
}

/// 적은 값은 `null`이어도 `Some`이다(적지 않으면 `serde(default)`의 `None`).
pub(crate) fn present<'de, D, T>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(de).map(Some)
}

/// `PATCH /routers/{key}`: 준 칸만 바꾼다(목록은 통째로).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RouterPatch {
    /// 빈 글이면 설명을 지운다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub description: Option<String>,
    /// 외부 게이트웨이, `null`은 지우기. 같은 네트워크에 `ips`를 주지 않으면 지금 주소를 그대로 쓴다.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<RouterExternal>)]
    pub external: Option<Option<RouterExternal>>,
    /// 인터페이스 전체
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub interfaces: Option<Vec<RouterInterface>>,
    /// 정적 경로 전체
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub routes: Option<Vec<StaticRoute>>,
    /// 정책 전체(계획 139-3, 기능 `router-policies`)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub policies: Option<Vec<RouterPolicy>>,
    /// BGP 전체, `null`은 끄기(계획 184, 루트 `cluster.admin`, 기능 `router-bgp`). 비밀번호 `********`는 저장한 값을 둔다.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<RouterBgp>)]
    pub bgp: Option<Option<RouterBgp>>,
}

/// 라우터의 설명·외부·인터페이스·경로·정책을 바꾼다(`If-Match`로 리비전 확인, 없으면 읽은 리비전에 쓰고 그새 바뀌었으면 다시
/// 읽는다). 라우터의 `network.config`(경로표), 새로 잇는 인터페이스 네트워크의 `network.config`, 새 외부 네트워크의
/// `network.assign`. 유동 IP가 이
/// 라우터로 라우팅되는 인터페이스를 빼거나 외부를 바꾸면 409 `fip_in_use`(먼저 떼라), 부하 분산기의 VIP 네트워크
/// 인터페이스를 빼거나 바깥 VIP가 쓰는 외부를 바꾸면 409 `lb_in_use`(계획 67). 검사는 만들기와 같다.
#[utoipa::path(patch, path = "/routers/{key}", tag = "routers",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = RouterPatch,
    responses((status = 200, body = Resource<RouterSpec, orbivisor_types::router::RouterStatus>,
        headers(("orbivisor-warning" = String, description = "no gateway node for the external network (only then)"))),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_router(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<RouterPatch>,
) -> Result<(HeaderMap, Json<Router>), ApiError> {
    require_policies(&state, req.policies.as_deref())?;
    require_routing(&state)?;
    let expected = if_match(&headers)?;
    for _ in 0..RETRIES * 2 {
        let router = lookup::<RouterSpec>(&state.cluster, &key)?;
        let world = World::load(&state)?;
        let old = &router.spec;
        let mut spec = old.clone();
        if let Some(d) = &req.description {
            spec.description = (!d.is_empty()).then(|| d.clone());
        }
        if let Some(e) = &req.external {
            spec.external.clone_from(e);
        }
        if let Some(i) = &req.interfaces {
            spec.interfaces.clone_from(i);
        }
        if let Some(r) = &req.routes {
            spec.routes.clone_from(r);
        }
        if let Some(p) = &req.policies {
            spec.policies.clone_from(p);
        }
        if let Some(b) = &req.bgp {
            spec.bgp.clone_from(b);
            change_bgp(&state, &principal, old.bgp.as_ref(), &mut spec)?;
        }
        check_bgp_moves(&state, &principal, old, &spec)?;
        let external = external_changes(req.external.as_ref(), old.external.as_ref());
        require_router_change(&state, &principal, old, &spec, external)?;
        check_lost_fips(&state, &principal, &world, &router, &spec)?;
        check_lost_lbs(&state, &principal, &world, &router, &spec)?;
        check_router(&world, &spec, Some(router.id), &reads(&state, &principal))?;
        // 외부 주소는 `external`을 준 요청만 채운다: 다른 칸만 바꾸는 `PATCH`가 외부 네트워크에 새로 생긴 체계의 주소를
        // 몰래 받거나 그 풀이 다 쓰여 실패하지 않게(리뷰 2 m-6).
        if req.external.is_some()
            && let Some(e) = &mut spec.external
        {
            fill_external(
                &world,
                e,
                old.external.as_ref(),
                Some(router.id),
                is_admin(&state, &principal),
            )?;
        }
        let given: Vec<IpAddr> = match &req.external {
            Some(Some(e)) => e.ips.clone(),
            _ => Vec::new(),
        };
        let retry = spec
            .external
            .as_ref()
            .is_some_and(|e| auto_picked(e, &given, old.external.as_ref()));
        let revision = expected.unwrap_or(router.revision);
        match state
            .cluster
            .update_spec(router.id, Some(revision), router.labels.clone(), &spec)
            .await
        {
            Ok(written) => {
                let mut warnings = Vec::new();
                if let Some(e) = &spec.external
                    && let Some(w) = world
                        .network(&e.network)
                        .and_then(|n| no_gateway(&world, n))
                {
                    warnings.push(w);
                }
                audit.detail(router_change(&world, &router.name, old, &spec));
                let mut out = router;
                out.spec = spec;
                out.revision = written;
                return Ok((warning_header(&warnings), Json(shown(out))));
            }
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. }))
                if expected.is_none() => {}
            Err(e) if is_ip_taken(&e) && retry => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the router kept changing while being updated; try again",
    ))
}

/// 라우터 스펙을 `old`에서 `spec`으로 바꾸는 데 드는 네트워크 권한(`external`은 외부가 바뀌는지). 저장과 변경 예행(계획 180)이
/// 함께 쓴다.
fn require_router_change(
    state: &AppState,
    principal: &Principal,
    old: &RouterSpec,
    spec: &RouterSpec,
    external: bool,
) -> Result<(), ApiError> {
    // 새 인터페이스 네트워크는 `network.config`(리뷰 1 #1), 새 외부 네트워크는 `network.assign`.
    state.authz.require_networks_with(
        principal,
        Privilege::NetworkConfig,
        spec.interfaces
            .iter()
            .filter(|i| !old.interfaces.contains(i))
            .map(|i| i.network.as_str()),
    )?;
    state.authz.require_networks(
        principal,
        spec.external
            .iter()
            .filter(|e| old.external.as_ref().map(|o| &o.network) != Some(&e.network))
            .map(|e| e.network.as_str()),
    )?;
    // 라우터의 경로·정책과 외부는 그 라우터의 모든 인터페이스 네트워크의 길을 바꾼다: 바꾸면 그 네트워크들 모두의
    // `network.config`(리뷰 2 I-2 — 권한을 거둔 뒤나 네트워크를 다른 폴더로 옮긴 뒤에도 남의 네트워크 기본 경로를
    // 돌리지 못하게).
    if spec.routes != old.routes || spec.policies != old.policies || external {
        state.authz.require_networks_with(
            principal,
            Privilege::NetworkConfig,
            spec.interfaces.iter().map(|i| i.network.as_str()),
        )?;
    }
    Ok(())
}

/// `PATCH`의 `external`(`req`)이 지금 외부 `old`를 바꾸는지: 지우기·다른 네트워크·SNAT·준 주소가 다르면. 같은 네트워크에
/// 주소를 주지 않으면 지금 주소를 그대로 쓰므로 바꾸지 않는다.
fn external_changes(req: Option<&Option<RouterExternal>>, old: Option<&RouterExternal>) -> bool {
    match (req, old) {
        (None, _) | (Some(None), None) => false,
        (Some(Some(e)), Some(o)) => {
            e.network != o.network
                || e.snat() != o.snat()
                || (!e.ips.is_empty()
                    && e.ips
                        .iter()
                        .map(|ip| ip.to_canonical())
                        .collect::<BTreeSet<_>>()
                        != o.ips.iter().copied().collect())
        }
        _ => true,
    }
}

/// 유동 IP가 지금 이 라우터로 라우팅되는데 `new`에서 그 길이 사라지면 409 `fip_in_use`(§9.5 — 먼저 떼라).
fn check_lost_fips(
    state: &AppState,
    principal: &Principal,
    world: &World,
    router: &Router,
    new: &RouterSpec,
) -> Result<(), ApiError> {
    let lost: Vec<&FloatingIp> = routed_fips(world, &router.spec)
        .into_iter()
        .filter(|f| !routed_fips(world, new).iter().any(|g| g.id == f.id))
        .collect();
    if lost.is_empty() {
        return Ok(());
    }
    Err(ApiError::conflict(
        "fip_in_use",
        format!(
            "{} routed through this router this way; detach them first",
            visible_names(state, principal, "floating IP", lost)
        ),
    ))
}

/// 라우터 `spec`에 기대는 부하 분산기(계획 67 §7.1): VIP 네트워크가 인터페이스이거나, 바깥 VIP가 그 라우터의 바깥을 쓴다
fn routed_lbs<'a>(world: &'a World, spec: &RouterSpec) -> Vec<(&'a LoadBalancer, bool)> {
    world
        .lbs
        .iter()
        .filter(|l| spec.interfaces.iter().any(|i| i.network == l.spec.network))
        .map(|l| {
            let external = l.spec.external.as_ref().is_some_and(|e| {
                spec.external
                    .as_ref()
                    .is_some_and(|x| x.network == e.network)
            });
            (l, external)
        })
        .collect()
}

/// 부하 분산기가 지금 이 라우터에 기대는데 `new`에서 그 길(VIP 네트워크 인터페이스, 바깥 VIP의 바깥)이 사라지면 409
/// `lb_in_use`(계획 67 §7.1 — 유동 IP의 `fip_in_use`와 같은 꼴, 먼저 부하 분산기를 지우거나 바깥 VIP를 떼라).
fn check_lost_lbs(
    state: &AppState,
    principal: &Principal,
    world: &World,
    router: &Router,
    new: &RouterSpec,
) -> Result<(), ApiError> {
    let after = routed_lbs(world, new);
    let lost: Vec<&LoadBalancer> = routed_lbs(world, &router.spec)
        .into_iter()
        .filter(|(l, ext)| match after.iter().find(|(m, _)| m.id == l.id) {
            None => true,
            Some((_, still)) => *ext && !*still,
        })
        .map(|(l, _)| l)
        .collect();
    if lost.is_empty() {
        return Ok(());
    }
    Err(ApiError::conflict(
        "lb_in_use",
        format!(
            "{} use this router this way (VIP network or external VIP); delete them or remove their external VIP first",
            visible_names(state, principal, "load balancer", lost)
        ),
    ))
}

/// 네트워크를 그 네트워크가 인터페이스인 라우터에서 뗀다(리뷰 2 I-2): 그 네트워크의 `network.config`(경로표)면 라우터를
/// 읽을 수 없어도 된다 — 다른 폴더의 라우터가 권한을 거둔 뒤에도 내 네트워크의 기본 경로를 쥐고 있을 때 주인이 되찾는
/// 길이다. 라우터가 없으면 404, 이 길로 라우팅되는 유동 IP가 있으면 409 `fip_in_use`, 이 네트워크에 VIP가 있는 부하
/// 분산기가 있으면 409 `lb_in_use`(계획 67 §7.1). 이 네트워크에서 들어온 것을 고르던 라우터 정책은 함께 빠진다(계획 139-3).
#[utoipa::path(delete, path = "/networks/{key}/router", tag = "routers",
    params(("key" = String, Path, description = "network id or name")),
    responses((status = 204, description = "Detached"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn detach_network_router(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<StatusCode, ApiError> {
    // 경로표가 이 네트워크의 `network.config`를 봤다.
    let network = lookup::<NetworkSpec>(&state.cluster, &key)?;
    for _ in 0..RETRIES * 2 {
        let world = World::load(&state)?;
        let Some(router) = world.router_of(&network.name, None).cloned() else {
            return Err(ApiError::not_found(format!(
                "network {:?} is not an interface of a router",
                network.name
            )));
        };
        let mut spec = router.spec.clone();
        spec.interfaces.retain(|i| i.network != network.name);
        // 이 네트워크에서 들어온 것을 고르던 정책은 뜻이 없어진다(계획 139-3 — 남기면 라우터 스펙이 검사를 넘지 못한다).
        let policies = spec.policies.len();
        spec.policies
            .retain(|p| p.from_network.as_deref() != Some(network.name.as_str()));
        let dropped = policies - spec.policies.len();
        check_lost_fips(&state, &principal, &world, &router, &spec)?;
        check_lost_lbs(&state, &principal, &world, &router, &spec)?;
        match state
            .cluster
            .update_spec(
                router.id,
                Some(router.revision),
                router.labels.clone(),
                &spec,
            )
            .await
        {
            Ok(_) => {
                let mut detail = format!(
                    "router interface remove {} {} (by the network)",
                    router.name, network.name
                );
                if dropped > 0 {
                    detail.push_str(&format!(", {dropped} policies from it removed"));
                }
                audit.detail(detail);
                return Ok(StatusCode::NO_CONTENT);
            }
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the router kept changing while being updated; try again",
    ))
}

/// 감사 설명: 바뀐 것(인터페이스 더하기·빼기, 외부, 경로)
fn router_change(world: &World, name: &str, old: &RouterSpec, new: &RouterSpec) -> String {
    let mut parts = Vec::new();
    for i in new
        .interfaces
        .iter()
        .filter(|i| !old.interfaces.contains(i))
    {
        parts.push(format!("router interface add {name} {}", i.network));
    }
    for i in old
        .interfaces
        .iter()
        .filter(|i| !new.interfaces.contains(i))
    {
        parts.push(format!("router interface remove {name} {}", i.network));
    }
    if old.external != new.external {
        parts.push(match &new.external {
            Some(e) => format!("router external set {name} {}", external_note(world, e)),
            None => format!("router external clear {name}"),
        });
    }
    if old.routes != new.routes {
        parts.push(format!("router routes {name} ({})", new.routes.len()));
    }
    if old.policies != new.policies {
        parts.push(format!("router policies {name} ({})", new.policies.len()));
    }
    if old.bgp != new.bgp {
        parts.push(match &new.bgp {
            Some(b) => format!("router bgp set {name} {}", bgp_note(b)),
            None => format!("router bgp clear {name}"),
        });
    }
    if parts.is_empty() {
        parts.push(format!("router update {name}"));
    }
    parts.join(", ")
}

/// 라우터를 지운다. 인터페이스가 남았으면 409 `router_in_use`(먼저 빼라).
#[utoipa::path(delete, path = "/routers/{key}", tag = "routers",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_router(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let router = lookup::<RouterSpec>(&state.cluster, &key)?;
    if !router.spec.interfaces.is_empty() {
        let list: Vec<&str> = router
            .spec
            .interfaces
            .iter()
            .map(|i| i.network.as_str())
            .collect();
        return Err(ApiError::conflict(
            "router_in_use",
            format!(
                "router {:?} still has interfaces {}; remove them first",
                router.name,
                list.join(", ")
            ),
        ));
    }
    // `If-Match`가 없어도 읽은 리비전으로 지운다: 그새 인터페이스가 더해졌으면 함께 지우지 않고 409(리뷰 1 M-5).
    let revision = if_match(&headers)?.unwrap_or(router.revision);
    state
        .cluster
        .delete::<RouterSpec>(router.id, Some(revision))
        .await?;
    crate::permissions::drop_orphans(&state.cluster).await;
    audit.detail(format!("router delete {}", router.name));
    Ok(StatusCode::NO_CONTENT)
}

// ---- 유동 IP ----

/// 유동 IP의 지금 모양(Raft에서 셈 — OvnSync가 쓰는 NAT 행과 같은 규칙, §9.5)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum FipState {
    /// 붙지 않았다.
    Unattached,
    /// VM이 도는 노드에서 바로 나간다(그 노드들이 외부 physnet을 가졌다).
    Distributed {
        /// VM이 도는 노드(마이그레이션 중이면 둘, 쉼표로). 루트 `cluster.read`가 없으면 빈 글
        node: String,
    },
    /// 게이트웨이 노드가 NAT를 한다.
    Centralized { reason: String },
    /// NAT가 없다(닿지 않는다).
    Unrouted { reason: String },
}

/// `GET /floating-ips/{key}`
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FloatingIpView {
    #[serde(flatten)]
    pub fip: Resource<FloatingIpSpec, FloatingIpStatus>,
    pub state: FipState,
    /// 붙은 VM의 이름(부른 사용자가 읽을 수 있을 때만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub vm_name: Option<String>,
}

/// `GET /floating-ips`
#[derive(Debug, Serialize, ToSchema)]
pub struct FloatingIpList {
    pub revision: u64,
    pub items: Vec<FloatingIpView>,
}

/// 유동 IP를 붙일 수 있는 NIC인지(§9.5): 그 NIC의 네트워크가 라우터 인터페이스이고 그 라우터의 외부가 유동 IP의
/// 네트워크이며 NIC에 그 네트워크의 IPv4 주소가 있다. 아니면 까닭.
/// `label`은 문구에 쓰는 VM 이름(읽을 수 없는 사용자에게는 "the target VM" — 리뷰 1 M-4).
fn routable<'a>(
    world: &'a World,
    network: &str,
    vm: &Vm,
    mac: orbivisor_types::vm::MacAddr,
    label: &str,
) -> Result<(&'a Router, IpAddr), String> {
    if vm.spec.template {
        return Err(format!("{label} is a template"));
    }
    let Some(nic) = vm.spec.nics.iter().find(|n| n.mac == Some(mac)) else {
        return Err(format!("{label} has no NIC with MAC {mac}"));
    };
    let Some(router) = world.routers.iter().find(|r| {
        r.spec.interfaces.iter().any(|i| i.network == nic.network)
            && r.spec
                .external
                .as_ref()
                .is_some_and(|e| e.network == network)
    }) else {
        return Err(format!(
            "network {:?} of the NIC is not an interface of a router whose external network is {network:?}",
            nic.network
        ));
    };
    let Some(ip) = world.network(&nic.network).and_then(|n| {
        nic.ips
            .iter()
            .copied()
            .find(|ip| ip.is_ipv4() && ipam::nic_subnet(&n.spec, *ip).is_some())
    }) else {
        return Err(format!(
            "the NIC has no IPv4 address on network {:?}",
            nic.network
        ));
    };
    Ok((router, ip))
}

/// 이 NIC의 유동 IP가 지나는 라우터가 BGP를 쓰는지
fn routed_by_bgp(world: &World, vm: &Vm, mac: orbivisor_types::vm::MacAddr, network: &str) -> bool {
    routable(world, network, vm, mac, "").is_ok_and(|(r, _)| r.spec.bgp.is_some())
}

/// VM을 읽을 수 없으면(`sees_vm` 거짓) 까닭에 VM 이름을, 루트 `cluster.read`가 없으면(`sees_nodes` 거짓) 노드 이름을
/// 넣지 않는다(리뷰 1 M-4).
fn fip_state(world: &World, f: &FloatingIp, sees_vm: bool, sees_nodes: bool) -> FipState {
    let Some(t) = f.spec.target else {
        return FipState::Unattached;
    };
    let unrouted = |reason: String| FipState::Unrouted { reason };
    let Some(vm) = world.vms.iter().find(|v| v.id == t.vm) else {
        return unrouted("the VM no longer exists".into());
    };
    let label = if sees_vm {
        format!("VM {:?}", vm.name)
    } else {
        "the target VM".to_string()
    };
    if let Err(reason) = routable(world, &f.spec.network, vm, t.mac, &label) {
        return unrouted(reason);
    }
    let Some(ext) = world.network(&f.spec.network) else {
        return unrouted(format!("network {:?} not found", f.spec.network));
    };
    if let Some(reason) = no_gateway(world, ext) {
        return unrouted(reason);
    }
    // BGP로 배운 경로는 게이트웨이 노드에만 있다(계획 184).
    if routed_by_bgp(world, vm, t.mac, &f.spec.network) {
        return FipState::Centralized {
            reason: "the router uses BGP".into(),
        };
    }
    let physnet = ext.spec.physnet().unwrap_or_default();
    let ids: BTreeSet<Uuid> = world.nodes.iter().map(|n| n.id).collect();
    let on = nb::chassis_nodes(vm, &ids);
    if on.is_empty() {
        return FipState::Centralized {
            reason: "the VM is not running".into(),
        };
    }
    let missing: Vec<String> = on
        .iter()
        .filter(|id| {
            !world
                .nodes
                .iter()
                .find(|n| n.id == **id)
                .and_then(|n| n.status.sdn.as_ref())
                .is_some_and(|s| s.physnet_ready(physnet))
        })
        .map(|id| world.node_name(*id))
        .collect();
    if missing.is_empty() {
        FipState::Distributed {
            node: if sees_nodes {
                on.iter()
                    .map(|id| world.node_name(*id))
                    .collect::<Vec<_>>()
                    .join(",")
            } else {
                String::new()
            },
        }
    } else if sees_nodes {
        FipState::Centralized {
            reason: format!(
                "node {} does not have physnet {physnet} ready",
                missing.join(", ")
            ),
        }
    } else {
        FipState::Centralized {
            reason: format!("a node of the VM does not have physnet {physnet} ready"),
        }
    }
}

fn fip_view(
    state: &AppState,
    principal: &Principal,
    world: &World,
    sees_nodes: bool,
    f: FloatingIp,
) -> FloatingIpView {
    let vm_name = f
        .spec
        .target
        .and_then(|t| world.vms.iter().find(|v| v.id == t.vm))
        .filter(|vm| {
            state
                .authz
                .allows(principal, Privilege::SystemRead, vm.authz_target())
        })
        .map(|vm| vm.name.clone());
    FloatingIpView {
        state: fip_state(world, &f, vm_name.is_some(), sees_nodes),
        vm_name,
        fip: f,
    }
}

/// 유동 IP마다 지금 모양의 이름(`unattached`·`distributed`·`centralized`·`unrouted` — 토폴로지 보기, 계획 67 §12.3)
pub(crate) fn fip_state_names(
    state: &AppState,
    principal: &Principal,
    fips: &[FloatingIp],
) -> Result<BTreeMap<Uuid, &'static str>, ApiError> {
    let world = World::load_for_fips(state, fips)?;
    let nodes = sees_nodes(state, principal);
    Ok(fips
        .iter()
        .map(|f| {
            let name = match fip_state(&world, f, false, nodes) {
                FipState::Unattached => "unattached",
                FipState::Distributed { .. } => "distributed",
                FipState::Centralized { .. } => "centralized",
                FipState::Unrouted { .. } => "unrouted",
            };
            (f.id, name)
        })
        .collect())
}

/// 라우터마다 게이트웨이 후보가 있는지(외부가 있는 라우터만 — 토폴로지 보기의 `no-candidate`)
pub(crate) fn routers_without_gateway(
    state: &AppState,
    routers: &[Router],
) -> Result<BTreeSet<Uuid>, ApiError> {
    let world = World::load(state)?;
    Ok(routers
        .iter()
        .filter(|r| {
            r.spec
                .external
                .as_ref()
                .and_then(|e| world.network(&e.network))
                .is_some_and(|n| no_gateway(&world, n).is_some())
        })
        .map(|r| r.id)
        .collect())
}

/// 게이트웨이 포트의 지금 주인(라우터 id → chassis 이름 — 토폴로지 보기)
pub(crate) async fn hosting_all(state: &AppState) -> Result<BTreeMap<Uuid, String>, String> {
    Box::pin(read_hosting(state, None)).await
}

/// 볼 수 있는 유동 IP와 지금 모양(분산·중앙·라우팅 안 됨)
#[utoipa::path(get, path = "/floating-ips", tag = "floating-ips",
    responses((status = 200, body = FloatingIpList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_floating_ips(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<FloatingIpList>, ApiError> {
    let (revision, fips) = state.cluster.list::<FloatingIpSpec>()?;
    let mut fips = state.authz.filter(&principal, fips)?;
    if fips.is_empty() {
        // 유동 IP가 없는 클러스터의 VM 화면 읽기(리뷰 1 웹 I1)는 다른 목록을 읽지 않는다.
        return Ok(Json(FloatingIpList {
            revision,
            items: Vec::new(),
        }));
    }
    fips.sort_by(|a, b| a.name.cmp(&b.name));
    let world = World::load_for_fips(&state, &fips)?;
    let nodes = sees_nodes(&state, &principal);
    let items = fips
        .into_iter()
        .map(|f| fip_view(&state, &principal, &world, nodes, f))
        .collect();
    Ok(Json(FloatingIpList { revision, items }))
}

#[utoipa::path(get, path = "/floating-ips/{key}", tag = "floating-ips",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = FloatingIpView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_floating_ip(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<FloatingIpView>, ApiError> {
    let f = lookup::<FloatingIpSpec>(&state.cluster, &key)?;
    let world = World::load_for_fips(&state, std::slice::from_ref(&f))?;
    let nodes = sees_nodes(&state, &principal);
    Ok(Json(fip_view(&state, &principal, &world, nodes, f)))
}

/// `POST /floating-ips`
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateFloatingIp {
    /// 없으면 주소의 점을 `-`로 바꾼 것(`203-0-113-120`)
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub name: Option<String>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    pub spec: FloatingIpSpec,
}

/// 대상 VM NIC를 본다: VM이 있고(400) 부른 사용자가 그 VM의 `vm.config`를 가졌고 NIC가 라우팅되며(409
/// `fip_not_routable`) 다른 유동 IP가 붙지 않았다(409 `fip_in_use`).
fn check_target(
    state: &AppState,
    principal: &Principal,
    world: &World,
    network: &str,
    target: FipTarget,
    me: Option<Uuid>,
) -> Result<(), ApiError> {
    let Some(vm) = world.vms.iter().find(|v| v.id == target.vm) else {
        return Err(ApiError::bad_request(format!("VM {} not found", target.vm)));
    };
    state.authz.require_keyed(
        principal,
        Privilege::VmConfig,
        vm,
        Kind::Vm,
        &target.vm.to_string(),
    )?;
    crate::lb_proxy::refuse_managed(vm)?;
    routable(world, network, vm, target.mac, &format!("VM {:?}", vm.name))
        .map_err(|reason| ApiError::conflict("fip_not_routable", reason))?;
    if let Some(other) = world.fips.iter().find(|f| {
        Some(f.id) != me
            && f.spec
                .target
                .is_some_and(|t| t.vm == target.vm && t.mac == target.mac)
    }) {
        return Err(ApiError::conflict(
            "fip_in_use",
            format!(
                "the NIC {} of VM {:?} already has {}",
                target.mac,
                vm.name,
                visible_names(state, principal, "floating IP", [other])
            ),
        ));
    }
    Ok(())
}

/// 유동 IP를 만든다(계획 66 §9.5): 폴더의 `network.config`와 공급자 네트워크의 `network.assign`, 붙이면 그 VM의
/// `vm.config`. 주소는 API가 유동 IP 풀(없으면 풀)의 IPv4에서 고른다(준 주소는 서브넷 안의 빈 IPv4이고, 루트
/// `cluster.admin`이 아니면 그 범위 안 — 아니면 400). 공급자 네트워크가
/// 아니면 400, 주소는 409 `ip_in_use`·`ip_exhausted`, 붙일 NIC가 라우팅되지 않으면 409 `fip_not_routable`, 이미 유동 IP가
/// 붙은 NIC는 409 `fip_in_use`, 폴더 할당량 `floating_ips`는 409 `quota_exceeded`.
#[utoipa::path(post, path = "/floating-ips", tag = "floating-ips",
    request_body = CreateFloatingIp,
    responses((status = 201, body = Resource<FloatingIpSpec, FloatingIpStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_floating_ip(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateFloatingIp>,
) -> Result<(StatusCode, Json<FloatingIp>), ApiError> {
    require_routing(&state)?;
    if let Some(name) = &req.name {
        check_name(name)?;
    }
    state.authz.require_new(
        &principal,
        Privilege::NetworkConfig,
        Kind::FloatingIp,
        req.spec.folder,
    )?;
    state
        .authz
        .require_networks(&principal, [req.spec.network.as_str()])?;
    req.spec
        .validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    for _ in 0..RETRIES {
        let world = World::load(&state)?;
        let Some(network) = world.network(&req.spec.network) else {
            return Err(ApiError::bad_request(format!(
                "network {:?} not found",
                req.spec.network
            )));
        };
        if !network.spec.is_provider() {
            return Err(ApiError::bad_request(format!(
                "network {:?} is not a provider network; floating IPs come from provider networks",
                network.name
            )));
        }
        let mut spec = req.spec.clone();
        spec.address = pick_address(
            &world,
            network,
            true,
            spec.address,
            None,
            None,
            is_admin(&state, &principal),
        )?;
        let Some(address) = spec.address else {
            return Err(ApiError::bad_request(format!(
                "provider network {:?} has no IPv4 subnet",
                network.name
            )));
        };
        if let Some(t) = spec.target {
            check_target(&state, &principal, &world, &network.name, t, None)?;
        }
        let name = req
            .name
            .clone()
            .unwrap_or_else(|| address.to_string().replace('.', "-"));
        let mut fip = Resource::new(name, spec);
        fip.labels = req.labels.clone();
        match state.cluster.create(&fip).await {
            Ok(revision) => fip.revision = revision,
            Err(e) if is_ip_taken(&e) && req.spec.address.is_none() => continue,
            Err(e) => return Err(e.into()),
        }
        // 감사: 이름·주소(범위 밖이면 admin override)와 붙인 VM NIC(밖에 내놓는 일 — 리뷰 2 m-8)
        let mut detail = format!(
            "fip create {} --network {} --ip {address}",
            fip.name, fip.spec.network
        );
        if outside_floating(&world, &fip.spec.network, &[address]) {
            detail.push_str(" admin override");
        }
        if let Some(t) = fip.spec.target {
            let vm = world
                .vms
                .iter()
                .find(|v| v.id == t.vm)
                .map_or_else(|| t.vm.to_string(), |v| v.name.clone());
            detail.push_str(&format!(" --attach {vm}/{}", t.mac));
        }
        audit.detail(detail);
        return Ok((StatusCode::CREATED, Json(fip)));
    }
    Err(ApiError::conflict(
        "ip_in_use",
        "other requests kept taking the chosen addresses; try again",
    ))
}

/// `PATCH /floating-ips/{key}`
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FloatingIpPatch {
    /// 붙일 VM NIC, `null`은 떼기
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<FipTarget>)]
    pub target: Option<Option<FipTarget>>,
    /// 빈 글이면 설명을 지운다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub description: Option<String>,
}

/// 유동 IP를 붙이거나 뗀다(유동 IP의 `network.config`, 붙이면 대상 VM의 `vm.config`). **떼기만**(`{"target": null}`)은
/// 지금 붙은 VM의 `vm.config`로도 된다(계획 67 §13 — 권한을 거둔 뒤 남은 유동 IP를 VM 주인이 떼는 길, 유동 IP를 읽을 수
/// 없어도). 붙일 NIC의 검사는 만들기와 같다. `If-Match`가 없으면 읽은 리비전에 쓰고 그새 바뀌었으면 다시 읽는다.
#[utoipa::path(patch, path = "/floating-ips/{key}", tag = "floating-ips",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = FloatingIpPatch,
    responses((status = 200, body = Resource<FloatingIpSpec, FloatingIpStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_floating_ip(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<FloatingIpPatch>,
) -> Result<Json<FloatingIp>, ApiError> {
    require_routing(&state)?;
    let expected = if_match(&headers)?;
    for _ in 0..RETRIES * 2 {
        let f = lookup::<FloatingIpSpec>(&state.cluster, &key)?;
        check_fip_patch(&state, &principal, &f, &req)?;
        let world = World::load(&state)?;
        let mut spec = f.spec.clone();
        if let Some(d) = &req.description {
            spec.description = (!d.is_empty()).then(|| d.clone());
        }
        if let Some(t) = req.target {
            spec.target = t;
        }
        spec.validate()
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        if let Some(t) = spec.target.filter(|t| Some(*t) != f.spec.target) {
            check_target(&state, &principal, &world, &spec.network, t, Some(f.id))?;
        }
        let revision = expected.unwrap_or(f.revision);
        match state
            .cluster
            .update_spec(f.id, Some(revision), f.labels.clone(), &spec)
            .await
        {
            Ok(written) => {
                let address = f.spec.address.map(|a| a.to_string()).unwrap_or_default();
                audit.detail(match (&f.spec.target, &spec.target) {
                    (_, Some(t)) if f.spec.target != spec.target => {
                        let vm = world
                            .vms
                            .iter()
                            .find(|v| v.id == t.vm)
                            .map_or_else(|| t.vm.to_string(), |v| v.name.clone());
                        format!("fip attach {} {vm}/{}", f.name, t.mac)
                    }
                    (Some(_), None) => format!("fip detach {} ({address})", f.name),
                    _ => format!("fip update {}", f.name),
                });
                let mut out = f;
                out.spec = spec;
                out.revision = written;
                return Ok(Json(out));
            }
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. }))
                if expected.is_none() => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the floating IP kept changing while being updated; try again",
    ))
}

/// `PATCH /floating-ips/{key}`의 권한(경로표는 핸들러에 맡긴다): 유동 IP의 `network.config`, 또는 떼기만이고 지금 붙은
/// VM의 `vm.config`. 아니면 유동 IP의 권한 오류(읽을 수 없으면 404, 아니면 403)다.
fn check_fip_patch(
    state: &AppState,
    principal: &Principal,
    f: &FloatingIp,
    req: &FloatingIpPatch,
) -> Result<(), ApiError> {
    if state
        .authz
        .allows(principal, Privilege::NetworkConfig, f.authz_target())
    {
        return Ok(());
    }
    let detach_only = matches!(req.target, Some(None)) && req.description.is_none();
    let vm_owner = f
        .spec
        .target
        .and_then(|t| state.cluster.get::<VmSpec>(t.vm).ok().flatten())
        .is_some_and(|vm| {
            state
                .authz
                .allows(principal, Privilege::VmConfig, vm.authz_target())
        });
    if detach_only && vm_owner {
        return Ok(());
    }
    state.authz.require(principal, Privilege::NetworkConfig, f)
}

/// 유동 IP를 지운다(붙어 있어도 — NAT가 사라진다).
#[utoipa::path(delete, path = "/floating-ips/{key}", tag = "floating-ips",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_floating_ip(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let f = lookup::<FloatingIpSpec>(&state.cluster, &key)?;
    state
        .cluster
        .delete::<FloatingIpSpec>(f.id, if_match(&headers)?)
        .await?;
    crate::permissions::drop_orphans(&state.cluster).await;
    audit.detail(format!(
        "fip delete {} ({})",
        f.name,
        f.spec.address.map(|a| a.to_string()).unwrap_or_default()
    ));
    Ok(StatusCode::NO_CONTENT)
}

// ---- 변경 예행(계획 180) ----

/// 저장하면 거절될 까닭(409)만 모으고 나머지 오류는 그대로 낸다.
pub(crate) fn refusal(
    out: &mut Vec<(String, String)>,
    r: Result<(), ApiError>,
) -> Result<(), ApiError> {
    match r {
        Err(e) if e.status == StatusCode::CONFLICT => {
            out.push((e.code.to_string(), e.message));
            Ok(())
        }
        r => r,
    }
}

/// 볼 수 없는 것과 이름이 겹치는 만들기의 거절(저장도 권한을 본 뒤에야 겹침을 알린다)
pub(crate) fn name_taken(kind: Kind, name: &str) -> (String, String) {
    (
        "already_exists".into(),
        format!("{} name {name:?} is already taken", kind.as_str()),
    )
}

/// 라우터를 저장(`spec`)하거나 지운(None) 것처럼 `world`를 바꾼다. 권한과 스펙 검사는 저장과 같고, 저장이 거절될 까닭은
/// 돌려준다.
pub(crate) fn rehearse_router(
    state: &AppState,
    principal: &Principal,
    world: &mut World,
    name: &str,
    spec: Option<RouterSpec>,
) -> Result<Vec<(String, String)>, ApiError> {
    let mut refused = Vec::new();
    refusal(
        &mut refused,
        require_policies(state, spec.as_ref().map(|s| s.policies.as_slice())),
    )?;
    refusal(&mut refused, require_routing(state))?;
    let at = world.routers.iter().position(|r| r.name == name);
    // 볼 수 없는 것을 고치려는 요청은 만들기로 다룬다(답이 달라 이름을 알아내지 못하게).
    let hidden =
        at.filter(|at| spec.is_some() && state.authz.hides(principal, &world.routers[*at]));
    let at = at.filter(|_| hidden.is_none());
    if let Some(at) = at {
        let router = world.routers[at].clone();
        state
            .authz
            .require(principal, Privilege::NetworkConfig, &router)?;
        let new = spec.clone().unwrap_or_default();
        check_lost_fips_into(state, principal, world, &router, &new, &mut refused)?;
    }
    let Some(mut spec) = spec else {
        let at = at.ok_or_else(|| ApiError::not_found(format!("router {name:?} not found")))?;
        if !world.routers[at].spec.interfaces.is_empty() {
            refused.push((
                "router_in_use".into(),
                format!("router {name:?} still has interfaces; remove them first"),
            ));
        }
        world.routers.remove(at);
        return Ok(refused);
    };
    let old = at.map(|at| world.routers[at].clone());
    let empty = RouterSpec::default();
    let before = old.as_ref().map_or(&empty, |r| &r.spec);
    match &old {
        Some(o) if o.spec.folder != spec.folder => {
            return Err(invalid_router("a router's folder cannot be rehearsed"));
        }
        Some(_) => {}
        None => {
            check_name(name)?;
            state.authz.require_new(
                principal,
                Privilege::NetworkConfig,
                Kind::Router,
                spec.folder,
            )?;
        }
    }
    change_bgp(state, principal, before.bgp.as_ref(), &mut spec)?;
    check_bgp_moves(state, principal, before, &spec)?;
    let external = external_changes(Some(&spec.external), before.external.as_ref());
    require_router_change(state, principal, before, &spec, external)?;
    let me = old.as_ref().map(|r| r.id);
    check_router(world, &spec, me, &reads(state, principal))?;
    if let Some(e) = &mut spec.external {
        let admin = is_admin(state, principal);
        fill_external(world, e, before.external.as_ref(), me, admin)?;
    }
    match at {
        Some(at) => world.routers[at].spec = spec,
        None if hidden.is_some() => refused.push(name_taken(Kind::Router, name)),
        None => world.routers.push(Resource::new(name, spec)),
    }
    Ok(refused)
}

/// 라우터를 `new`로 바꾸면(지우면 빈 스펙) 저장이 거절될 까닭
fn check_lost_fips_into(
    state: &AppState,
    principal: &Principal,
    world: &World,
    router: &Router,
    new: &RouterSpec,
    out: &mut Vec<(String, String)>,
) -> Result<(), ApiError> {
    refusal(out, check_lost_fips(state, principal, world, router, new))?;
    refusal(out, check_lost_lbs(state, principal, world, router, new))
}

/// 유동 IP를 저장하거나 지운(None) 것처럼 `world`를 바꾼다. 네트워크와 주소는 저장에서도 바꿀 수 없다.
pub(crate) fn rehearse_floating_ip(
    state: &AppState,
    principal: &Principal,
    world: &mut World,
    name: &str,
    spec: Option<FloatingIpSpec>,
) -> Result<Vec<(String, String)>, ApiError> {
    let mut refused = Vec::new();
    refusal(&mut refused, require_routing(state))?;
    let at = world.fips.iter().position(|f| f.name == name);
    let hidden = at.filter(|at| spec.is_some() && state.authz.hides(principal, &world.fips[*at]));
    let at = at.filter(|_| hidden.is_none());
    let Some(mut spec) = spec else {
        let at =
            at.ok_or_else(|| ApiError::not_found(format!("floating-ip {name:?} not found")))?;
        state
            .authz
            .require(principal, Privilege::NetworkConfig, &world.fips[at])?;
        world.fips.remove(at);
        return Ok(refused);
    };
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let Some(at) = at else {
        check_name(name)?;
        state.authz.require_new(
            principal,
            Privilege::NetworkConfig,
            Kind::FloatingIp,
            spec.folder,
        )?;
        state
            .authz
            .require_networks(principal, [spec.network.as_str()])?;
        let network = world
            .network(&spec.network)
            .filter(|n| n.spec.is_provider())
            .ok_or_else(|| {
                ApiError::bad_request(format!("{:?} is not a provider network", spec.network))
            })?;
        let admin = is_admin(state, principal);
        spec.address = pick_address(world, network, true, spec.address, None, None, admin)?;
        if let Some(t) = spec.target {
            check_target(state, principal, world, &spec.network, t, None)?;
        }
        match hidden {
            Some(_) => refused.push(name_taken(Kind::FloatingIp, name)),
            None => world.fips.push(Resource::new(name, spec)),
        }
        return Ok(refused);
    };
    let f = world.fips[at].clone();
    let patch = FloatingIpPatch {
        target: (spec.target != f.spec.target).then_some(spec.target),
        description: (spec.description != f.spec.description)
            .then(|| spec.description.clone().unwrap_or_default()),
    };
    check_fip_patch(state, principal, &f, &patch)?;
    if spec.network != f.spec.network
        || spec.folder != f.spec.folder
        || spec.address.is_some_and(|a| Some(a) != f.spec.address)
    {
        return Err(ApiError::bad_request(
            "the network, address and folder of a floating IP cannot be changed",
        ));
    }
    if let Some(t) = spec.target.filter(|t| Some(*t) != f.spec.target) {
        check_target(state, principal, world, &spec.network, t, Some(f.id))?;
    }
    spec.address = f.spec.address;
    world.fips[at].spec = spec;
    Ok(refused)
}

/// 라우터마다 첫 게이트웨이 후보(OvnSync의 순위와 같다). 후보가 없으면 빠진다. OVN은 죽은 노드를 건너뛰므로(BFD) 켜진 노드만
/// 본다.
pub(crate) fn first_gateways(world: &World) -> BTreeMap<Uuid, Uuid> {
    world
        .routers
        .iter()
        .filter_map(|r| {
            let physnet = world
                .network(&r.spec.external.as_ref()?.network)?
                .spec
                .physnet()?;
            let mut candidates = nb::gateway_candidates(&world.nodes, physnet);
            candidates.retain(|(id, _)| {
                let mut nodes = world.nodes.iter();
                nodes.any(|n| n.id == *id && n.status.online)
            });
            let ranked = orbivisor_types::sdn::gateway_ranking(r.id, &candidates);
            Some((r.id, ranked.first()?.0))
        })
        .collect()
}

/// 게이트웨이 노드가 NAT를 하는 유동 IP
pub(crate) fn central_fips(world: &World) -> BTreeSet<Uuid> {
    world
        .fips
        .iter()
        .filter(|f| {
            matches!(
                fip_state(world, f, false, false),
                FipState::Centralized { .. }
            )
        })
        .map(|f| f.id)
        .collect()
}

// ---- 다른 자리에서 쓰는 검사 ----

/// 이름이 `network`인 네트워크를 쓰는 라우터(인터페이스·외부)·유동 IP·부하 분산기·끝나지 않은 네트워크 옮기기의 문구. 읽을 수 없는 것은 센다(리뷰 2 m-5).
fn network_users(
    state: &AppState,
    principal: &Principal,
    network: &str,
) -> Result<Option<String>, ApiError> {
    let (_, routers) = state.cluster.list::<RouterSpec>()?;
    let (_, fips) = state.cluster.list::<FloatingIpSpec>()?;
    let routers: Vec<&Router> = routers
        .iter()
        .filter(|r| {
            r.spec.interfaces.iter().any(|i| i.network == network)
                || r.spec
                    .external
                    .as_ref()
                    .is_some_and(|e| e.network == network)
        })
        .collect();
    let fips: Vec<&FloatingIp> = fips.iter().filter(|f| f.spec.network == network).collect();
    // 부하 분산기(VIP·바깥 VIP·건강 검사 주소의 네트워크)와 끝나지 않은 옮기기(원본·대상 — 계획 67)
    let (_, lbs) = state.cluster.list::<LoadBalancerSpec>()?;
    let lbs: Vec<&LoadBalancer> = lbs
        .iter()
        .filter(|l| {
            l.spec.addresses().iter().any(|(n, _)| *n == network) || l.spec.network == network
        })
        .collect();
    let (_, migrations) = state.cluster.list::<NetworkMigrationSpec>()?;
    let migrations: Vec<&NetworkMigration> = migrations
        .iter()
        .filter(|m| !m.status.is_done() && (m.spec.source == network || m.spec.target == network))
        .collect();
    let mut users = Vec::new();
    if !routers.is_empty() {
        users.push(visible_names(state, principal, "router", routers));
    }
    if !fips.is_empty() {
        users.push(visible_names(state, principal, "floating IP", fips));
    }
    if !lbs.is_empty() {
        users.push(visible_names(state, principal, "load balancer", lbs));
    }
    if !migrations.is_empty() {
        users.push(visible_names(
            state,
            principal,
            "network migration",
            migrations,
        ));
    }
    Ok((!users.is_empty()).then(|| users.join(", ")))
}

/// 네트워크를 지우기 전에(§8): 라우터의 인터페이스·외부이거나 유동 IP가 있으면 409 `network_in_use`(읽을 수 있는 이름들).
pub(crate) fn check_network_unused(
    state: &AppState,
    principal: &Principal,
    network: &Network,
) -> Result<(), ApiError> {
    match network_users(state, principal, &network.name)? {
        None => Ok(()),
        Some(users) => Err(ApiError::conflict(
            "network_in_use",
            format!("network {:?} is used by {users}", network.name),
        )),
    }
}

/// 네트워크를 만들기 전에: 지운 같은 이름의 네트워크를 라우터·유동 IP가 아직 가리키면 409 `network_in_use`(리뷰 2 m-4 —
/// 라우터 만들기와 네트워크 지우기가 겹쳐 남은 이름을 새 네트워크가 물려받으면, 남의 라우터가 그 네트워크의 기본 경로가
/// 된다). 라우터·유동 IP는 네트워크를 이름으로 가리키므로(옛 JSON 그대로) 물려받기를 막는다.
pub(crate) fn check_name_unreferenced(
    state: &AppState,
    principal: &Principal,
    name: &str,
) -> Result<(), ApiError> {
    match network_users(state, principal, name)? {
        None => Ok(()),
        Some(users) => Err(ApiError::conflict(
            "network_in_use",
            format!(
                "{users} still refer to a deleted network named {name:?}; remove those references \
                 (or use another name) first"
            ),
        )),
    }
}

/// 서브넷을 빼기 전에(§8): 라우터 외부 주소·유동 IP가 그 서브넷 주소를 쓰면 409 `subnet_in_use`
pub(crate) fn check_subnet_unused(
    state: &AppState,
    network: &str,
    cidr: &orbivisor_types::security_group::Cidr,
) -> Result<(), ApiError> {
    let (_, routers) = state.cluster.list::<RouterSpec>()?;
    let (_, fips) = state.cluster.list::<FloatingIpSpec>()?;
    let (_, lbs) = state.cluster.list::<LoadBalancerSpec>()?;
    let held = held_ips(&routers, &fips, &lbs, None);
    if !held
        .get(network)
        .is_some_and(|h| h.iter().any(|ip| cidr.contains(*ip)))
    {
        return Ok(());
    }
    Err(ApiError::conflict(
        "subnet_in_use",
        format!(
            "subnet {cidr} of network {network:?} has addresses of routers, floating IPs or load balancers; remove those first"
        ),
    ))
}

/// 라우터 인터페이스인 네트워크에 서브넷을 더하면 그 라우터의 다른 서브넷과 겹치지 않아야 한다(400 `invalid_subnet`).
pub(crate) fn check_router_overlap(
    state: &AppState,
    network: &Network,
    subnets: &[orbivisor_types::network::Subnet],
) -> Result<(), ApiError> {
    let (_, routers) = state.cluster.list::<RouterSpec>()?;
    let Some(router) = routers
        .iter()
        .find(|r| r.spec.interfaces.iter().any(|i| i.network == network.name))
    else {
        return Ok(());
    };
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    let others = router
        .spec
        .interfaces
        .iter()
        .map(|i| i.network.as_str())
        .chain(router.spec.external.iter().map(|e| e.network.as_str()))
        .filter(|n| *n != network.name)
        .filter_map(|n| networks.iter().find(|x| x.name == n));
    for other in others {
        for s in subnets {
            if let Some(o) = other.spec.subnets.iter().find(|o| o.cidr.overlaps(&s.cidr)) {
                return Err(ApiError::bad_request(format!(
                    "subnet {} overlaps subnet {} of network {:?} on router {:?}",
                    s.cidr, o.cidr, other.name, router.name
                ))
                .with_code("invalid_subnet"));
            }
        }
    }
    Ok(())
}

/// VM을 지운 뒤 그 VM에 붙은 유동 IP를 뗀다(§9.5 — 리비전 확인 쓰기, 실패하면 남겨 두고 보기가 "VM 없음"으로 보인다).
pub(crate) async fn detach_vm(state: &AppState, vm: Uuid) {
    let Ok((_, fips)) = state.cluster.list::<FloatingIpSpec>() else {
        return;
    };
    for f in fips
        .iter()
        .filter(|f| f.spec.target.is_some_and(|t| t.vm == vm))
    {
        let mut spec = f.spec.clone();
        spec.target = None;
        if let Err(e) = state
            .cluster
            .update_spec(f.id, Some(f.revision), f.labels.clone(), &spec)
            .await
        {
            tracing::warn!(fip = %f.name, error = %e, "cannot detach the floating IP of a deleted VM");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_changes_read_like_the_cli() {
        let old: RouterSpec = serde_json::from_value(serde_json::json!({
            "interfaces": [{ "network": "a" }]
        }))
        .unwrap();
        let new: RouterSpec = serde_json::from_value(serde_json::json!({
            "interfaces": [{ "network": "b" }],
            "external": { "network": "ext" }
        }))
        .unwrap();
        let w = world(Vec::new(), Vec::new());
        assert_eq!(
            router_change(&w, "r1", &old, &new),
            "router interface add r1 b, router interface remove r1 a, router external set r1 ext ()"
        );
        assert_eq!(router_change(&w, "r1", &old, &old), "router update r1");
        // 리뷰 2 m-8: 같은 외부 네트워크에서 주소만 바꿔도 새 주소가 남는다.
        let mut moved = new.clone();
        moved.external.as_mut().unwrap().ips = vec!["203.0.113.7".parse().unwrap()];
        assert_eq!(
            router_change(&w, "r1", &new, &moved),
            "router external set r1 ext (203.0.113.7)"
        );
    }

    fn world(vms: Vec<Vm>, routers: Vec<Router>) -> World {
        World {
            bridged: BTreeSet::new(),
            migrating: HeldIps::new(),
            routers,
            fips: Vec::new(),
            lbs: Vec::new(),
            networks: Vec::new(),
            vms,
            nodes: Vec::new(),
        }
    }

    /// 리뷰 1 M-4: VM을 읽을 수 없는 사용자에게는 유동 IP 상태의 까닭에 VM 이름이 없다.
    #[test]
    fn fip_reasons_hide_unreadable_vm_names() {
        let vm: Vm = Resource::new(
            "secret-db",
            serde_json::from_value(serde_json::json!({
                "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt", "nics": []
            }))
            .unwrap(),
        );
        let f: FloatingIp = Resource::new(
            "f1",
            serde_json::from_value(serde_json::json!({
                "network": "ext", "address": "203.0.113.100",
                "target": { "vm": vm.id, "mac": "52:54:00:00:00:01" }
            }))
            .unwrap(),
        );
        let w = world(vec![vm], Vec::new());
        let FipState::Unrouted { reason } = fip_state(&w, &f, false, false) else {
            panic!("not unrouted");
        };
        assert!(!reason.contains("secret-db"), "{reason}");
        assert!(reason.starts_with("the target VM"), "{reason}");
        let FipState::Unrouted { reason } = fip_state(&w, &f, true, true) else {
            panic!("not unrouted");
        };
        assert!(reason.contains("\"secret-db\""), "{reason}");
    }

    /// 리뷰 2 I-2: 외부를 바꾸는 `PATCH`(지우기·네트워크·SNAT·다른 주소)만 모든 인터페이스 네트워크의 권한을 본다.
    #[test]
    fn only_real_external_changes_count() {
        let ext = |network: &str, ips: &[&str], snat: Option<bool>| RouterExternal {
            network: network.into(),
            ips: ips.iter().map(|i| i.parse().unwrap()).collect(),
            snat,
        };
        let old = ext("ext", &["203.0.113.5"], None);
        assert!(!external_changes(None, Some(&old)));
        assert!(!external_changes(Some(&None), None));
        assert!(!external_changes(
            Some(&Some(ext("ext", &[], None))),
            Some(&old)
        ));
        assert!(!external_changes(
            Some(&Some(ext("ext", &["203.0.113.5"], Some(true)))),
            Some(&old)
        ));
        assert!(external_changes(Some(&None), Some(&old)));
        assert!(external_changes(
            Some(&Some(ext("ext2", &[], None))),
            Some(&old)
        ));
        assert!(external_changes(
            Some(&Some(ext("ext", &[], Some(false)))),
            Some(&old)
        ));
        assert!(external_changes(
            Some(&Some(ext("ext", &["203.0.113.6"], None))),
            Some(&old)
        ));
        assert!(external_changes(Some(&Some(ext("ext", &[], None))), None));
    }

    /// 리뷰 1 M-6: 준 주소나 지금 주소만 쓴 외부는 Raft의 주소 겹침을 다시 고르기로 받지 않는다(곧바로 409).
    #[test]
    fn only_auto_picked_external_addresses_retry() {
        let ext = |ips: &[&str]| RouterExternal {
            network: "ext".into(),
            ips: ips.iter().map(|i| i.parse().unwrap()).collect(),
            snat: None,
        };
        let given: Vec<IpAddr> = vec!["203.0.113.5".parse().unwrap()];
        assert!(!auto_picked(&ext(&["203.0.113.5"]), &given, None));
        assert!(auto_picked(
            &ext(&["203.0.113.5", "2001:db8::2"]),
            &given,
            None
        ));
        let old = ext(&["2001:db8::2"]);
        assert!(!auto_picked(
            &ext(&["203.0.113.5", "2001:db8::2"]),
            &given,
            Some(&old)
        ));
    }
}
