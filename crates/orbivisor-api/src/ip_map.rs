//! 네트워크 IP 지도(계획 124 §6.1): `GET /networks/{key}/ip-map?cidr=…` — 한 IPv4 범위에서 클러스터가 아는 쓰는 주소(VM NIC
//! 주소, cloud-init 고정 주소, 서브넷의 망·브로드캐스트·게이트웨이). 고정 IP를 고르는 화면이 빈 주소를 보이는 데 쓴다.
//! 권한은 네트워크 읽기(경로표)이고 VM 이름은 부른 사용자가 읽을 수 있는 VM만 보인다.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use orbivisor_types::authz::Privilege;
use orbivisor_types::cloud_init::IpConfig;
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::security_group::Cidr;
use orbivisor_types::vm::VmSpec;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::auth::Principal;
use crate::authz::AuthzObject;
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;

/// 지도로 보일 수 있는 가장 넓은 범위(`/16` — 65,536칸; 화면은 `/22`보다 넓으면 `/24` 묶음부터 고른다)
const WIDEST: u8 = 16;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct IpMapQuery {
    /// 볼 IPv4 범위(`/16`~`/30`). 서브넷이 있는 네트워크는 없으면 첫 IPv4 서브넷, 서브넷 없는 LAN은 꼭 줘야 한다.
    pub cidr: Option<String>,
}

/// 쓰는 주소의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum IpUse {
    /// VM NIC 주소(IPAM)나 cloud-init 고정 주소
    Vm,
    /// 서브넷 망 주소·브로드캐스트·게이트웨이
    Reserved,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct IpMapEntry {
    #[schema(value_type = String)]
    pub ip: IpAddr,
    pub kind: IpUse,
    /// 쓰는 VM(부른 사용자가 읽을 수 있을 때만)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vm: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct IpMap {
    /// 본 범위(망 주소/접두사)
    pub cidr: String,
    /// 서브넷의 게이트웨이(서브넷이 있는 네트워크)
    #[schema(value_type = Option<String>)]
    pub gateway: Option<IpAddr>,
    /// 서브넷이 주소를 나눠 주는지(IPAM). 거짓이면 클러스터 밖 장비가 쓰는 주소는 모른다.
    pub managed: bool,
    /// 범위 안의 쓰는 주소(주소 순)
    pub used: Vec<IpMapEntry>,
}

fn cloud_init_ipv4(spec: &VmSpec, nic: usize) -> Option<IpAddr> {
    let net = spec.cloud_init.as_ref()?.networks.get(nic)?;
    match net.ipv4.as_ref()? {
        IpConfig::Static { address, .. } => address.split('/').next()?.parse().ok(),
        _ => None,
    }
}

/// 한 IPv4 범위에서 클러스터가 아는 쓰는 주소(빈 주소를 고르는 화면 — 계획 124). 서브넷이 있는 네트워크는 `cidr`가 없으면
/// 첫 IPv4 서브넷을 본다. 범위가 IPv4 `/16`~`/30`이 아니면 400, 서브넷 없는 네트워크에 `cidr`가 없으면 400.
#[utoipa::path(get, path = "/networks/{key}/ip-map", tag = "networks",
    params(("key" = String, Path, description = "id or name"), IpMapQuery),
    responses((status = 200, body = IpMap), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn network_ip_map(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Query(query): Query<IpMapQuery>,
) -> Result<Json<IpMap>, ApiError> {
    let network = lookup::<NetworkSpec>(&state.cluster, &key)?;
    let managed = crate::ipam::managed(&network.spec);
    let subnets: Vec<_> = network
        .spec
        .subnets
        .iter()
        .filter(|s| s.is_ipv4())
        .collect();
    let cidr: Cidr = match &query.cidr {
        Some(c) => c
            .parse()
            .map_err(|e| ApiError::bad_request(format!("cidr: {e}")))?,
        None => match subnets.first() {
            Some(s) if managed => s.cidr,
            _ => {
                return Err(ApiError::bad_request(
                    "cidr: give the IPv4 range to show (the network has no IPv4 subnet)",
                ));
            }
        },
    };
    if !cidr.addr.is_ipv4() || !(WIDEST..=30).contains(&cidr.prefix) {
        return Err(ApiError::bad_request(format!(
            "cidr: give an IPv4 range from /{WIDEST} to /30"
        )));
    }
    let mut used: BTreeMap<IpAddr, IpMapEntry> = BTreeMap::new();
    let subnet = subnets
        .iter()
        .find(|s| managed && s.cidr.overlaps(&cidr))
        .copied();
    if let Some(s) = subnet {
        for ip in orbivisor_types::ipam::reserved(s) {
            if cidr.contains(ip) {
                used.insert(
                    ip,
                    IpMapEntry {
                        ip,
                        kind: IpUse::Reserved,
                        vm: None,
                    },
                );
            }
        }
    }
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    for vm in vms.iter().filter(|v| !v.spec.template) {
        let mut ips = Vec::new();
        for (i, nic) in vm.spec.nics.iter().enumerate() {
            if nic.network != network.name {
                continue;
            }
            ips.extend(nic.ips.iter().map(|ip| ip.to_canonical()));
            ips.extend(cloud_init_ipv4(&vm.spec, i).map(|ip| ip.to_canonical()));
        }
        ips.retain(|ip| cidr.contains(*ip));
        if ips.is_empty() {
            continue;
        }
        let sees = state.authz.allows(
            &principal,
            Privilege::SystemRead,
            AuthzObject::authz_target(vm),
        );
        for ip in ips {
            used.entry(ip).or_insert(IpMapEntry {
                ip,
                kind: IpUse::Vm,
                vm: sees.then(|| vm.name.clone()),
            });
        }
    }
    Ok(Json(IpMap {
        cidr: Cidr::network(cidr.addr, cidr.prefix)
            .unwrap_or(cidr)
            .to_string(),
        gateway: subnet.map(|s| s.gateway()),
        managed,
        used: used.into_values().collect(),
    }))
}
