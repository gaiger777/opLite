//! 네트워크 영역(계획 107 §2): `GET/POST /network-zones`, `GET/PUT/DELETE /network-zones/{key}`. 영역은 이름·설명·기본
//! MTU·태그 범위만 든 표시·기본값 리소스이고(네트워크 스펙에는 영역 칸이 없다 — [`NetworkSpec::zone_key`]), 응답은 노드
//! 상태에서 셈한 쓰임(`networks`·노드 준비·`usable`)을 붙인 [`NetworkZoneView`]다. 읽기는 루트 `system.read` 또는 공간
//! 구성원(네트워크 만들기에서 누구나 고른다), 쓰기는 기능 `network-zones`(409 `cluster_upgrading`) → 루트 `cluster.admin`
//! (403) → 검증(400) 차례다. 이미 있는 네트워크의 영역은 리더의 [`crate::zone_keeper`]가 만든다.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::Cluster;
use orbivisor_types::authz::Privilege;
use orbivisor_types::network::{Network, NetworkSpec};
use orbivisor_types::network_zone::{
    MAX_VNI, NetworkZone, NetworkZoneSpec, NetworkZoneStatus, ZoneBacking,
};
use orbivisor_types::node::{EVPN_ZONE, NETWORK_ZONES, Node, NodeSpec};
use orbivisor_types::port_mirror::{PortMirror, PortMirrorSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::sdn::ChassisState;
use serde::Serialize;
use utoipa::ToSchema;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{CreateRequest, List, UpdateRequest, check_name, if_match, lookup};
use crate::state::AppState;

/// 영역을 지금 쓸 수 없는 까닭(설계 §2.4)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ZoneUnusable {
    /// OVN 영역(overlay·physnet)인데 SDN(OVN)이 세워지지 않았다(`/sdn`).
    SdnNotReady,
    /// bridge 영역의 브리지가 어느 노드에도 없다.
    BridgeMissing,
    /// physnet 영역의 physnet이 준비된 노드가 없다(`orbivisorctl node sdn NODE --physnet`).
    PhysnetMissing,
}

impl ZoneUnusable {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SdnNotReady => "sdn_not_ready",
            Self::BridgeMissing => "bridge_missing",
            Self::PhysnetMissing => "physnet_missing",
        }
    }
}

/// 영역과 셈한 쓰임(저장하지 않는다)
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NetworkZoneView {
    #[serde(flatten)]
    #[schema(inline)]
    pub zone: Resource<NetworkZoneSpec, NetworkZoneStatus>,
    /// 이 영역의 네트워크 수(뒷받침이 같은 네트워크 — 읽을 수 없는 것도 센다)
    pub networks: u32,
    /// 이 영역을 쓸 수 있는 노드 수: bridge는 그 브리지가 있는 노드, vxlan·evpn은 underlay가 있는 노드, overlay는 chassis가
    /// 준비된 노드, physnet은 그 physnet이 준비된 노드(위트니스 빼고)
    pub nodes_ready: u32,
    /// 위트니스가 아닌 노드 수
    pub nodes_total: u32,
    /// bridge 영역만: 브리지가 있는 모든 노드에서 VLAN-aware(`vlan_filtering 1`)인지 — 태그 네트워크를 만들 수 있는지
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub vlan_aware: Option<bool>,
    /// 이 영역에 네트워크를 만들 수 있는지
    pub usable: bool,
    /// 쓸 수 없는 까닭(`usable`이 거짓일 때만)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub reason: Option<ZoneUnusable>,
}

/// 영역 뷰의 셈(순수): 뒷받침 `backing`, 클러스터의 네트워크·노드, SDN(OVN)이 세워졌는지. EVPN 이웃의 비밀번호는 가린다.
pub(crate) fn view(
    mut zone: NetworkZone,
    networks: &[Network],
    nodes: &[Node],
    sdn_ready: bool,
) -> NetworkZoneView {
    if let Some(e) = &mut zone.spec.evpn {
        e.redact();
    }
    let key = zone.spec.backing.key();
    let count = networks.iter().filter(|n| n.spec.zone_key() == key).count();
    let nodes: Vec<&Node> = nodes.iter().filter(|n| !n.spec.witness).collect();
    let ready = |f: &dyn Fn(&Node) -> bool| nodes.iter().filter(|n| f(n)).count();
    let (nodes_ready, vlan_aware, reason) = match &zone.spec.backing {
        ZoneBacking::Bridge { bridge } => {
            let with: Vec<bool> = nodes
                .iter()
                .filter_map(|n| {
                    n.status
                        .bridges
                        .iter()
                        .find(|b| &b.name == bridge)
                        .map(|b| b.vlan_filtering)
                })
                .collect();
            let reason = with.is_empty().then_some(ZoneUnusable::BridgeMissing);
            (
                with.len(),
                Some(!with.is_empty() && with.iter().all(|v| *v)),
                reason,
            )
        }
        ZoneBacking::Vxlan {} | ZoneBacking::Evpn {} => {
            (ready(&|n| n.status.underlay.is_some()), None, None)
        }
        ZoneBacking::Overlay {} => (
            ready(&|n| {
                n.status
                    .sdn
                    .as_ref()
                    .is_some_and(|s| s.chassis == ChassisState::Ready)
            }),
            None,
            (!sdn_ready).then_some(ZoneUnusable::SdnNotReady),
        ),
        ZoneBacking::Physnet { physnet } => {
            let n = ready(&|n| {
                n.status
                    .sdn
                    .as_ref()
                    .is_some_and(|s| s.physnet_ready(physnet))
            });
            let reason = if !sdn_ready {
                Some(ZoneUnusable::SdnNotReady)
            } else {
                (n == 0).then_some(ZoneUnusable::PhysnetMissing)
            };
            (n, None, reason)
        }
    };
    NetworkZoneView {
        zone,
        networks: count as u32,
        nodes_ready: nodes_ready as u32,
        nodes_total: nodes.len() as u32,
        vlan_aware,
        usable: reason.is_none(),
        reason,
    }
}

/// SDN(OVN)이 세워졌는지(`sdn_not_ready`가 아닌지)
fn sdn_ready(cluster: &Cluster) -> bool {
    crate::sdn::require_ready(cluster).is_ok()
}

/// 저장소의 네트워크·노드로 영역 하나의 뷰
pub(crate) fn load_view(state: &AppState, zone: NetworkZone) -> Result<NetworkZoneView, ApiError> {
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    Ok(view(zone, &networks, &nodes, sdn_ready(&state.cluster)))
}

/// 영역 `tags` 범위(없으면 1~16777215)에서 어느 네트워크도, 포트 미러링도 쓰지 않는 가장 작은 VNI(설계 §3).
/// 범위가 다 쓰였으면 None.
pub(crate) fn next_free_vni(
    zone: &NetworkZoneSpec,
    networks: &[Network],
    mirrors: &[PortMirror],
) -> Option<u32> {
    let (start, end) = zone.tags.map_or((1, MAX_VNI), |t| (t.start, t.end));
    let used: std::collections::BTreeSet<u32> = networks
        .iter()
        .filter_map(|n| n.spec.vni())
        .chain(mirrors.iter().map(|m| m.spec.vni))
        .collect();
    (start..=end).find(|v| !used.contains(v))
}

/// 쓰기 차례의 앞 둘: 기능 `network-zones`(409) → 루트 `cluster.admin`(403)
fn require_writer(state: &AppState, principal: &Principal) -> Result<(), ApiError> {
    require_feature(&state.cluster, NETWORK_ZONES)?;
    state.authz.require_root(principal, Privilege::ClusterAdmin)
}

fn validate(spec: &NetworkZoneSpec) -> Result<(), ApiError> {
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))
}

/// EVPN 설정(계획 185)의 나머지 검사: 기능 `evpn-zone`, 가린 비밀번호를 `old`의 것으로, VTEP이 클러스터 노드가 아닌지
/// (이웃이 노드로 가는 VXLAN을 가로채지 못하게), 있는 네트워크의 VNI가 새 범위 안인지
fn check_fabric(
    state: &AppState,
    old: Option<&NetworkZoneSpec>,
    spec: &mut NetworkZoneSpec,
) -> Result<(), ApiError> {
    let Some(fabric) = &mut spec.evpn else {
        return Ok(());
    };
    require_feature(&state.cluster, EVPN_ZONE)?;
    fabric
        .keep_passwords(old.and_then(|o| o.evpn.as_ref()))
        .map_err(|ip| {
            ApiError::bad_request(format!(
                "EVPN neighbor {ip}: no password is stored for this address and AS number; give the password"
            ))
        })?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    for vtep in &fabric.vteps {
        let vtep = std::net::IpAddr::from(*vtep);
        if let Some(n) = nodes.iter().find(|n| n.status.underlay == Some(vtep)) {
            return Err(ApiError::bad_request(format!(
                "VTEP {vtep} is node {:?} of this cluster; give only VTEPs outside the cluster",
                n.name
            )));
        }
    }
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    let outside = |n: &&Network| {
        let evpn = n.spec.vxlan.filter(|v| v.evpn);
        evpn.is_some_and(|v| !spec.tags.is_some_and(|t| t.contains(v.vni)))
    };
    match networks.iter().find(outside) {
        Some(n) => Err(ApiError::conflict(
            "zone_in_use",
            format!("network {:?} is outside the new tag range", n.name),
        )),
        None => Ok(()),
    }
}

/// evpn 영역의 네트워크(계획 185)는 관리자가 정한 VNI 범위 안에서만 만든다(물리망과 이어진다).
pub(crate) fn check_evpn_network(cluster: &Cluster, spec: &NetworkSpec) -> Result<(), ApiError> {
    let Some(vxlan) = spec.vxlan.filter(|v| v.evpn) else {
        return Ok(());
    };
    require_feature(cluster, EVPN_ZONE)?;
    let (_, zones) = cluster.list::<NetworkZoneSpec>()?;
    let zone = zones
        .iter()
        .find(|z| z.spec.backing == ZoneBacking::Evpn {});
    match zone.and_then(|z| z.spec.tags) {
        Some(t) if t.contains(vxlan.vni) => Ok(()),
        Some(t) => Err(ApiError::bad_request(format!(
            "VNI {} is outside the evpn zone's tag range {}-{}",
            vxlan.vni, t.start, t.end
        ))
        .with_code("vni_not_allowed")),
        None => Err(ApiError::not_found("there is no evpn zone").with_code("zone_not_found")),
    }
}

/// 영역 목록(셈한 쓰임과 함께). 루트 `system.read` 또는 공간 구성원.
#[utoipa::path(get, path = "/network-zones", tag = "networks",
    responses((status = 200, body = List<NetworkZoneView>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_network_zones(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<List<NetworkZoneView>>, ApiError> {
    state.authz.require_root_or_member(&principal)?;
    let (revision, zones) = state.cluster.list::<NetworkZoneSpec>()?;
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let ready = sdn_ready(&state.cluster);
    let items = zones
        .into_iter()
        .map(|z| view(z, &networks, &nodes, ready))
        .collect();
    Ok(Json(List { revision, items }))
}

/// 영역 하나(셈한 쓰임과 함께)
#[utoipa::path(get, path = "/network-zones/{key}", tag = "networks",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = NetworkZoneView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_network_zone(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<NetworkZoneView>, ApiError> {
    state.authz.require_root_or_member(&principal)?;
    let zone = lookup::<NetworkZoneSpec>(&state.cluster, &key)?;
    Ok(Json(load_view(&state, zone)?))
}

/// 영역을 만든다(관리자). 한 뒷받침에 영역 하나다(같은 브리지·physnet, vxlan·evpn·overlay는 클러스터에 하나): 이미 있으면 409
/// `zone_backing_in_use`.
#[utoipa::path(post, path = "/network-zones", tag = "networks",
    request_body = CreateRequest<NetworkZoneSpec>,
    responses((status = 201, body = NetworkZoneView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_network_zone(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(mut req): Json<CreateRequest<NetworkZoneSpec>>,
) -> Result<(StatusCode, Json<NetworkZoneView>), ApiError> {
    require_writer(&state, &principal)?;
    check_name(&req.name)?;
    validate(&req.spec)?;
    check_fabric(&state, None, &mut req.spec)?;
    let key = req.spec.backing.key();
    let (_, zones) = state.cluster.list::<NetworkZoneSpec>()?;
    if let Some(other) = zones.iter().find(|z| z.spec.backing.key() == key) {
        return Err(ApiError::conflict(
            "zone_backing_in_use",
            format!("zone {:?} already has backing {key}", other.name),
        ));
    }
    let mut zone = Resource::new(req.name, req.spec);
    zone.labels = req.labels;
    zone.revision = state.cluster.create(&zone).await?;
    audit.detail(format!("network_zone.create {} ({key})", zone.name));
    Ok((StatusCode::CREATED, Json(load_view(&state, zone)?)))
}

/// 영역을 바꾼다(관리자): `description`·`mtu`·`tags`·`evpn`만. 뒷받침을 바꾸면 409 `zone_immutable`. 이미 있는 네트워크는 그대로다
/// (MTU·태그 범위는 새 네트워크의 기본값이다).
#[utoipa::path(put, path = "/network-zones/{key}", tag = "networks",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = UpdateRequest<NetworkZoneSpec>,
    responses((status = 200, body = NetworkZoneView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn update_network_zone(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(mut req): Json<UpdateRequest<NetworkZoneSpec>>,
) -> Result<Json<NetworkZoneView>, ApiError> {
    require_writer(&state, &principal)?;
    let zone = lookup::<NetworkZoneSpec>(&state.cluster, &key)?;
    if req.spec.backing != zone.spec.backing {
        return Err(ApiError::conflict(
            "zone_immutable",
            format!(
                "zone {:?}: the backing ({}) cannot change; create another zone",
                zone.name,
                zone.spec.backing.key()
            ),
        ));
    }
    validate(&req.spec)?;
    check_fabric(&state, Some(&zone.spec), &mut req.spec)?;
    state
        .cluster
        .update_spec(zone.id, if_match(&headers)?, req.labels, &req.spec)
        .await?;
    audit.detail(format!("network_zone.update {}", zone.name));
    let zone = lookup::<NetworkZoneSpec>(&state.cluster, &zone.id.to_string())?;
    Ok(Json(load_view(&state, zone)?))
}

/// 영역을 지운다(관리자). 이 영역의 네트워크(뒷받침이 같은 네트워크)가 있으면 409 `zone_in_use`(`details.networks` — 수).
/// 자동으로 만든 영역도 네트워크가 남아 있으면 리더가 다시 만든다.
#[utoipa::path(delete, path = "/network-zones/{key}", tag = "networks",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_network_zone(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    require_writer(&state, &principal)?;
    let zone = lookup::<NetworkZoneSpec>(&state.cluster, &key)?;
    let backing = zone.spec.backing.key();
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    let users = networks
        .iter()
        .filter(|n| n.spec.zone_key() == backing)
        .count();
    if users > 0 {
        let mut e = ApiError::conflict(
            "zone_in_use",
            format!(
                "zone {:?} has {users} network(s); delete or migrate them first",
                zone.name
            ),
        );
        e.details = Some(serde_json::json!({ "networks": users }));
        return Err(e);
    }
    state
        .cluster
        .delete::<NetworkZoneSpec>(zone.id, if_match(&headers)?)
        .await?;
    audit.detail(format!("network_zone.delete {}", zone.name));
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /networks`의 영역 꼴(설계 §3): 영역 `zone`과 태그 `tag`를 지금 꼴의 네트워크 스펙으로 펼친다. `base`는 요청의
/// 스펙(서브넷·폴더·MTU만 — 뒷받침 칸이 있으면 400 `zone_with_backing`). 없는 영역은 404 `zone_not_found`, 쓸 수 없는
/// 영역은 409 `zone_unusable`(`details.reason`). vxlan 영역에 태그가 없으면 영역 범위에서 비어 있는 가장 작은 VNI(없으면 409
/// `vni_in_use`). MTU가 없으면 영역 `mtu`를 쓴다.
pub(crate) fn expand(
    state: &AppState,
    zone_name: &str,
    tag: Option<u32>,
    base: NetworkSpec,
) -> Result<NetworkSpec, ApiError> {
    require_feature(&state.cluster, NETWORK_ZONES)?;
    if base.bridge.is_some() || base.vlan.is_some() || base.vxlan.is_some() || base.sdn.is_some() {
        return Err(ApiError::bad_request(
            "give either zone (and tag) or the backing fields (bridge, vlan, vxlan, sdn), not both",
        )
        .with_code("zone_with_backing"));
    }
    let Some(zone) = state.cluster.get_by_name::<NetworkZoneSpec>(zone_name)? else {
        return Err(
            ApiError::not_found(format!("network zone {zone_name:?} not found"))
                .with_code("zone_not_found"),
        );
    };
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let spec = zone.spec.clone();
    let shown = view(zone, &networks, &nodes, sdn_ready(&state.cluster));
    if let Some(reason) = shown.reason {
        let mut e = ApiError::conflict(
            "zone_unusable",
            format!(
                "network zone {zone_name:?} cannot take networks now ({})",
                reason.as_str()
            ),
        );
        e.details = Some(serde_json::json!({ "reason": reason }));
        return Err(e);
    }
    let tag = match (&spec.backing, tag) {
        (ZoneBacking::Vxlan {} | ZoneBacking::Evpn {}, None) => {
            let (_, mirrors) = state.cluster.list::<PortMirrorSpec>()?;
            Some(next_free_vni(&spec, &networks, &mirrors).ok_or_else(|| {
                ApiError::conflict(
                    "vni_in_use",
                    format!("network zone {zone_name:?} has no free VNI in its tag range"),
                )
            })?)
        }
        (_, tag) => tag,
    };
    let mut out = spec
        .backing
        .expand(tag)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    out.mtu = base.mtu.or(spec.mtu);
    out.subnets = base.subnets;
    out.folder = base.folder;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbivisor_types::network_zone::TagRange;
    use orbivisor_types::node::{BridgeInfo, NodeStatus};
    use orbivisor_types::sdn::{NodeSdn, PhysnetState};
    use serde_json::json;

    fn zone(backing: serde_json::Value) -> NetworkZone {
        Resource::new(
            "z",
            serde_json::from_value(json!({ "backing": backing })).unwrap(),
        )
    }

    fn net(name: &str, spec: serde_json::Value) -> Network {
        Resource::new(name, serde_json::from_value(spec).unwrap())
    }

    fn node(name: &str, witness: bool, status: impl FnOnce(&mut NodeStatus)) -> Node {
        let mut n: Node = Resource::new(
            name,
            serde_json::from_value(json!({ "address": "127.0.0.1:0", "witness": witness }))
                .unwrap(),
        );
        status(&mut n.status);
        n
    }

    fn bridge(name: &str, vlan_filtering: bool) -> BridgeInfo {
        BridgeInfo {
            name: name.into(),
            vlan_filtering,
        }
    }

    #[test]
    fn views_count_networks_and_ready_nodes() {
        let networks = [
            net("a", json!({ "bridge": "vmbr0" })),
            net("b", json!({ "bridge": "vmbr0", "vlan": 10 })),
            net("c", json!({ "bridge": "vmbr1" })),
            net("d", json!({ "vxlan": { "vni": 5 } })),
        ];
        let nodes = [
            node("n1", false, |s| {
                s.bridges = vec![bridge("vmbr0", true)];
                s.underlay = Some("10.0.0.1".parse().unwrap());
            }),
            node("n2", false, |s| s.bridges = vec![bridge("vmbr0", false)]),
            node("n3", false, |_| {}),
            node("w", true, |s| s.bridges = vec![bridge("vmbr0", true)]),
        ];
        let v = view(
            zone(json!({"kind": "bridge", "bridge": "vmbr0"})),
            &networks,
            &nodes,
            false,
        );
        assert_eq!(
            (
                v.networks,
                v.nodes_ready,
                v.nodes_total,
                v.vlan_aware,
                v.usable,
                v.reason
            ),
            (2, 2, 3, Some(false), true, None)
        );
        let v = view(
            zone(json!({"kind": "bridge", "bridge": "vmbr9"})),
            &networks,
            &nodes,
            false,
        );
        assert_eq!(
            (v.networks, v.nodes_ready, v.vlan_aware, v.usable, v.reason),
            (0, 0, Some(false), false, Some(ZoneUnusable::BridgeMissing))
        );
        let v = view(zone(json!({"kind": "vxlan"})), &networks, &nodes, false);
        assert_eq!((v.networks, v.nodes_ready, v.usable), (1, 1, true));
        let v = view(zone(json!({"kind": "overlay"})), &networks, &nodes, false);
        assert_eq!(
            (v.usable, v.reason),
            (false, Some(ZoneUnusable::SdnNotReady))
        );
        let v = view(
            zone(json!({"kind": "physnet", "physnet": "ext"})),
            &networks,
            &nodes,
            true,
        );
        assert_eq!(
            (v.usable, v.reason),
            (false, Some(ZoneUnusable::PhysnetMissing))
        );
        let ready = [node("n1", false, |s| {
            s.sdn = Some(NodeSdn {
                chassis: ChassisState::Ready,
                physnets: vec![PhysnetState {
                    name: "ext".into(),
                    bridge: "br-ext".into(),
                    ready: true,
                    error: None,
                }],
                ..Default::default()
            })
        })];
        let v = view(
            zone(json!({"kind": "physnet", "physnet": "ext"})),
            &networks,
            &ready,
            true,
        );
        assert_eq!((v.nodes_ready, v.usable), (1, true));
        let v = view(zone(json!({"kind": "overlay"})), &networks, &ready, true);
        assert_eq!((v.nodes_ready, v.usable), (1, true));
        // 응답 꼴: 리소스 칸에 셈이 붙고, 빈 칸은 쓰지 않는다.
        let shown =
            serde_json::to_value(view(zone(json!({"kind": "vxlan"})), &[], &[], true)).unwrap();
        assert_eq!(shown["name"], "z");
        assert_eq!(shown["spec"], json!({ "backing": { "kind": "vxlan" } }));
        assert_eq!(shown["usable"], true);
        assert!(shown.get("reason").is_none() && shown.get("vlan_aware").is_none());
        let shown =
            serde_json::to_value(view(zone(json!({"kind": "overlay"})), &[], &[], false)).unwrap();
        assert_eq!(shown["reason"], "sdn_not_ready");
    }

    #[test]
    fn picks_the_lowest_free_vni_in_the_range() {
        let networks = [
            net("a", json!({ "vxlan": { "vni": 1 } })),
            net("b", json!({ "vxlan": { "vni": 2 } })),
            net("c", json!({ "vxlan": { "vni": 101 } })),
        ];
        let mut z = zone(json!({"kind": "vxlan"})).spec;
        assert_eq!(next_free_vni(&z, &networks, &[]), Some(3));
        let mirror: PortMirrorSpec = serde_json::from_value(json!({
            "source": { "labels": { "a": "b" } }, "vni": 3,
            "destination": { "kind": "collector", "address": "192.0.2.9", "id": 1 },
        }))
        .unwrap();
        let mirrors = [Resource::new("m", mirror)];
        assert_eq!(next_free_vni(&z, &networks, &mirrors), Some(4));
        z.tags = Some(TagRange {
            start: 100,
            end: 102,
        });
        assert_eq!(next_free_vni(&z, &networks, &[]), Some(100));
        z.tags = Some(TagRange {
            start: 101,
            end: 101,
        });
        assert_eq!(next_free_vni(&z, &networks, &[]), None);
    }
}
