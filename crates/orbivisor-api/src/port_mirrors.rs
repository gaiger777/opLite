//! 포트 미러링(계획 183, 기능 `port-mirror`): `/port-mirrors` 만들기·목록·읽기·바꾸기·지우기. 복사본에는 통신 내용이 그대로 있으므로
//! 루트 `cluster.admin`만 쓴다. VM을 읽을 수 있는 사용자는 `/vms/{key}/port-mirrors`로 자기 VM이 미러링되는지 안다.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::flow_watch::{ScopeRef, World};
use orbivisor_types::folder::FolderKind;
use orbivisor_types::network::{NetworkSpec, USER_NETWORK};
use orbivisor_types::node::{Node, NodeSpec, PORT_MIRROR};
use orbivisor_types::port_mirror::{
    MAX_PORT_MIRRORS, MirrorDestination, MirrorDirection, MirrorProblem, MirrorProtocol,
    MirrorSkip, MirrorSources, PortMirror, PortMirrorSpec, free_vni, mirror_sources,
};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::vm::{MacAddr, VmSpec};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal, unix_now};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::flow_watches::Snapshot;
use crate::resources::{CreateRequest, List, UpdateRequest, check_name, if_match, lookup};
use crate::state::AppState;

/// 이 노드가 보낸 복사본(미러 이름, 바이트, 한도를 넘어 버린 패킷). 노드 에이전트가 1분마다 채우고 Prometheus가 읽는다.
#[derive(Debug, Default)]
pub struct MirrorTotals(std::sync::Mutex<Vec<(String, u64, u64)>>);

impl MirrorTotals {
    pub fn set(&self, totals: Vec<(String, u64, u64)>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = totals;
    }

    pub(crate) fn get(&self) -> Vec<(String, u64, u64)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// 포트 미러링과 지금의 모습
#[derive(Debug, Serialize, ToSchema)]
pub struct PortMirrorView {
    pub id: Uuid,
    pub name: String,
    pub labels: BTreeMap<String, String>,
    pub revision: u64,
    pub spec: PortMirrorSpec,
    /// `until`이 지났다(복사하지 않는다).
    pub expired: bool,
    /// 출발 NIC 수(꺼진 VM 포함)
    pub nics: u32,
    /// 범위에 들지만 복사하지 않는 NIC
    pub skipped: Vec<SkippedNic>,
    /// 이 미러를 맡은 노드
    pub nodes: Vec<MirrorNode>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SkippedNic {
    pub vm: Uuid,
    /// NIC 순번
    pub nic: u32,
    pub reason: MirrorSkip,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MirrorNode {
    pub node: Uuid,
    /// 이 노드에서 복사하는 NIC 수
    pub nics: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub error: Option<MirrorProblem>,
}

/// VM의 NIC 하나가 미러링된다.
#[derive(Debug, Serialize, ToSchema)]
pub struct VmMirror {
    /// 포트 미러링 이름
    pub mirror: String,
    /// NIC 순번
    pub nic: u32,
    pub direction: MirrorDirection,
}

/// 한 번 떠 둔 클러스터
struct Loaded {
    revision: u64,
    mirrors: Vec<PortMirror>,
    nodes: Vec<Node>,
    sources: BTreeMap<Uuid, MirrorSources>,
    now: u64,
}

impl Loaded {
    fn new(cluster: &Cluster) -> Result<Self, ClusterError> {
        let (revision, mirrors) = cluster.list::<PortMirrorSpec>()?;
        let now = unix_now();
        let sources = if mirrors.is_empty() {
            BTreeMap::new()
        } else {
            mirror_sources(&mirrors, &Snapshot::load(cluster)?.world(), now)
        };
        Ok(Self {
            revision,
            mirrors,
            nodes: cluster.list::<NodeSpec>()?.1,
            sources,
            now,
        })
    }

    fn view(&self, m: &PortMirror) -> PortMirrorView {
        let empty = MirrorSources::default();
        let src = self.sources.get(&m.id).unwrap_or(&empty);
        let nodes = self.nodes.iter().flat_map(|n| {
            let mine = n.status.mirrors.iter().filter(|r| r.id == m.id);
            mine.map(|r| MirrorNode {
                node: n.id,
                nics: r.nics,
                error: r.error.clone(),
            })
        });
        PortMirrorView {
            id: m.id,
            name: m.name.clone(),
            labels: m.labels.clone(),
            revision: m.revision,
            spec: m.spec.clone(),
            expired: m.spec.expired(self.now),
            nics: src.nics.len() as u32,
            skipped: src
                .skipped
                .iter()
                .map(|(r, reason)| SkippedNic {
                    vm: r.vm,
                    nic: r.index,
                    reason: *reason,
                })
                .collect(),
            nodes: nodes.collect(),
        }
    }
}

fn view_of(cluster: &Cluster, id: Uuid) -> Result<PortMirrorView, ApiError> {
    let loaded = Loaded::new(cluster)?;
    let found = loaded.mirrors.iter().find(|m| m.id == id);
    let m = found.ok_or_else(|| ApiError::not_found(format!("port-mirror {id} not found")))?;
    Ok(loaded.view(m))
}

fn bad(e: impl std::fmt::Display) -> ApiError {
    ApiError::bad_request(e.to_string())
}

/// 스펙이 가리키는 것이 있는지(400)
fn check(
    spec: &PortMirrorSpec,
    world: &World<'_>,
    nodes: &[Node],
    now: u64,
) -> Result<(), ApiError> {
    spec.validate().map_err(bad)?;
    if spec.expired(now) {
        return Err(bad(
            orbivisor_types::port_mirror::PortMirrorError::UntilPast,
        ));
    }
    let gone = |what: &str, id: Uuid| Err(bad(format!("source: {what} {id} not found")));
    let vm = |id: Uuid| world.vms.iter().find(|v| v.id == id);
    let has_nic = |id: Uuid, mac: MacAddr| {
        let nics = vm(id).into_iter().flat_map(|v| &v.spec.nics);
        nics.into_iter()
            .any(|n| n.mac == Some(mac) && n.network != USER_NETWORK)
    };
    match spec.source.kind().map_err(bad)? {
        ScopeRef::Vms(ids) => {
            if let Some(id) = ids.iter().find(|id| vm(**id).is_none()) {
                return gone("VM", *id);
            }
            if let Some(mac) = spec.source_mac
                && !has_nic(ids[0], mac)
            {
                return Err(bad(format!("source: the VM has no bridged NIC {mac}")));
            }
        }
        ScopeRef::Folder { id, .. } => {
            let found = world.folders.iter().find(|f| f.id == id);
            if !found.is_some_and(|f| matches!(f.spec.kind, FolderKind::Vm | FolderKind::Workspace))
            {
                return gone("VM folder", id);
            }
        }
        ScopeRef::Network(id) => {
            if !world.networks.iter().any(|n| n.id == id) {
                return gone("network", id);
            }
        }
        ScopeRef::SecurityGroup(id) => {
            if !world.groups.iter().any(|g| g.id == id) {
                return gone("security group", id);
            }
        }
        ScopeRef::Labels(_) => {}
    }
    // 노드 자신에게 보내면 복사본이 노드의 네트워크로 들어간다.
    if let MirrorDestination::Collector { address, .. } = spec.destination
        && let Some(n) = nodes.iter().find(|n| node_addresses(n).contains(&address))
    {
        return Err(bad(format!(
            "destination: {address} is an address of node {:?}",
            n.name
        )));
    }
    if let MirrorDestination::Vm { vm: id, mac } = spec.destination {
        match vm(id) {
            None => return Err(bad(format!("destination: VM {id} not found"))),
            Some(v) if v.spec.template || v.spec.appliance.is_some() => {
                return Err(bad(format!(
                    "destination: VM {:?} cannot receive mirrored traffic",
                    v.name
                )));
            }
            Some(v) if !has_nic(id, mac) => {
                return Err(bad(format!(
                    "destination: VM {:?} has no bridged NIC {mac}",
                    v.name
                )));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// 노드가 알린 주소(API·클러스터 링크·터널)
fn node_addresses(n: &Node) -> Vec<IpAddr> {
    let listed = n.status.cluster_addresses.iter().chain([&n.spec.address]);
    listed
        .filter_map(|a| {
            let host = a.rsplit_once("://").map_or(a.as_str(), |(_, rest)| rest);
            Some(host.parse::<SocketAddr>().ok()?.ip())
        })
        .chain(n.status.underlay)
        .collect()
}

/// 같은 수집기에 같은 번호를 쓰는 미러가 있으면 409 `mirror_session_in_use`(커널이 둘째 터널을 만들지 못하고, 수집기도 가르지 못한다).
fn check_session(
    spec: &PortMirrorSpec,
    mirrors: &[PortMirror],
    me: Option<Uuid>,
) -> Result<(), ApiError> {
    let session = |d: &MirrorDestination| match d {
        MirrorDestination::Collector {
            address,
            protocol,
            id,
        } => Some((*address, *protocol == MirrorProtocol::Gre, *id)),
        MirrorDestination::Vm { .. } => None,
    };
    let Some(mine) = session(&spec.destination) else {
        return Ok(());
    };
    let taken = |m: &&PortMirror| Some(m.id) != me && session(&m.spec.destination) == Some(mine);
    match mirrors.iter().find(taken) {
        None => Ok(()),
        Some(m) => Err(ApiError::conflict(
            "mirror_session_in_use",
            format!(
                "port mirror {:?} already uses ID {} on collector {}",
                m.name, mine.2, mine.0
            ),
        )),
    }
}

/// 감사 기록에 남길 한 줄: 무엇을 어디로
fn summary(spec: &PortMirrorSpec) -> String {
    let source = serde_json::to_string(&spec.source).unwrap_or_default();
    let to = match &spec.destination {
        MirrorDestination::Vm { vm, mac } => format!("VM {vm} NIC {mac}"),
        MirrorDestination::Collector { address, .. } => format!("collector {address}"),
    };
    format!("{source} to {to}")
}

/// 포트 미러링 목록
#[utoipa::path(get, path = "/port-mirrors", tag = "port-mirrors",
    responses((status = 200, body = List<PortMirrorView>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_port_mirrors(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<List<PortMirrorView>>, ApiError> {
    state.authorize(&principal, Action::Read, Kind::PortMirror)?;
    let loaded = Loaded::new(&state.cluster)?;
    let items = loaded.mirrors.iter().map(|m| loaded.view(m)).collect();
    Ok(Json(List {
        revision: loaded.revision,
        items,
    }))
}

#[utoipa::path(get, path = "/port-mirrors/{key}", tag = "port-mirrors",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = PortMirrorView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_port_mirror(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<PortMirrorView>, ApiError> {
    state.authorize(&principal, Action::Read, Kind::PortMirror)?;
    let m = lookup::<PortMirrorSpec>(&state.cluster, &key)?;
    Ok(Json(view_of(&state.cluster, m.id)?))
}

/// VM NIC의 패킷을 다른 VM의 NIC나 외부 수집기(ERSPAN·GRE, 평문)로 복사한다. 출발은 VM·폴더·네트워크·보안 그룹·레이블 중 하나이고 늘
/// 다시 셈한다. 도착 NIC와 관리용 VM은 출발에서 빠진다(`skipped`). 32개가 넘으면 409 `port_mirror_limit`, 다른 미러가
/// 같은 수집기에 같은 `id`를 쓰면 409 `mirror_session_in_use`, 옛 버전 노드가 있으면 409
/// `cluster_upgrading`.
#[utoipa::path(post, path = "/port-mirrors", tag = "port-mirrors",
    request_body = CreateRequest<PortMirrorSpec>,
    responses((status = 201, body = PortMirrorView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_port_mirror(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateRequest<PortMirrorSpec>>,
) -> Result<(StatusCode, Json<PortMirrorView>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::PortMirror)?;
    require_feature(&state.cluster, PORT_MIRROR)?;
    check_name(&req.name)?;
    let mut spec = req.spec;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let snapshot = Snapshot::load(&state.cluster)?;
    check(&spec, &snapshot.world(), &nodes, unix_now())?;
    audit.detail(format!("port mirror {:?}: {}", req.name, summary(&spec)));
    // 개수와 VNI를 함께 고르는 동안 줄을 세운다. 다른 노드에서 동시에 고른 같은 VNI는 Raft의 겹침 키(`vni`)가 막는다.
    let _lock = state.vm_lock.lock().await;
    let (_, mirrors) = state.cluster.list::<PortMirrorSpec>()?;
    if mirrors.len() >= MAX_PORT_MIRRORS {
        return Err(ApiError::conflict(
            "port_mirror_limit",
            format!("there are already {MAX_PORT_MIRRORS} port mirrors; delete one first"),
        ));
    }
    check_session(&spec, &mirrors, None)?;
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    spec.vni = free_vni(&networks, &mirrors);
    let mut mirror: PortMirror = Resource::new(req.name, spec);
    mirror.labels = req.labels;
    state.cluster.create(&mirror).await?;
    Ok((
        StatusCode::CREATED,
        Json(view_of(&state.cluster, mirror.id)?),
    ))
}

/// 포트 미러링을 바꾼다(스펙 전체). `vni`는 바꾸지 않는다. `If-Match`로 revision을 볼 수 있다.
#[utoipa::path(put, path = "/port-mirrors/{key}", tag = "port-mirrors",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = UpdateRequest<PortMirrorSpec>,
    responses((status = 200, body = PortMirrorView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn put_port_mirror(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateRequest<PortMirrorSpec>>,
) -> Result<Json<PortMirrorView>, ApiError> {
    state.authorize(&principal, Action::Write, Kind::PortMirror)?;
    require_feature(&state.cluster, PORT_MIRROR)?;
    let mirror = lookup::<PortMirrorSpec>(&state.cluster, &key)?;
    let expected = if_match(&headers)?.unwrap_or(mirror.revision);
    let mut spec = req.spec;
    spec.vni = mirror.spec.vni;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let snapshot = Snapshot::load(&state.cluster)?;
    check(&spec, &snapshot.world(), &nodes, unix_now())?;
    let (_, mirrors) = state.cluster.list::<PortMirrorSpec>()?;
    check_session(&spec, &mirrors, Some(mirror.id))?;
    audit.detail(format!("port mirror {:?}: {}", mirror.name, summary(&spec)));
    state
        .cluster
        .update_spec::<PortMirrorSpec>(mirror.id, Some(expected), req.labels, &spec)
        .await?;
    Ok(Json(view_of(&state.cluster, mirror.id)?))
}

/// 포트 미러링을 지운다(204).
#[utoipa::path(delete, path = "/port-mirrors/{key}", tag = "port-mirrors",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_port_mirror(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, Kind::PortMirror)?;
    let mirror = lookup::<PortMirrorSpec>(&state.cluster, &key)?;
    audit.detail(format!("port mirror {:?}", mirror.name));
    state
        .cluster
        .delete::<PortMirrorSpec>(mirror.id, if_match(&headers)?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 이 VM의 NIC를 복사하는 포트 미러링. 도착은 알리지 않는다.
#[utoipa::path(get, path = "/vms/{key}/port-mirrors", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Vec<VmMirror>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_vm_mirrors(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<Vec<VmMirror>>, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let loaded = Loaded::new(&state.cluster)?;
    let mut out = Vec::new();
    for m in &loaded.mirrors {
        let nics = loaded.sources.get(&m.id).into_iter().flat_map(|s| &s.nics);
        out.extend(nics.filter(|(r, _)| r.vm == vm.id).map(|(r, _)| VmMirror {
            mirror: m.name.clone(),
            nic: r.index,
            direction: m.spec.direction,
        }));
    }
    Ok(Json(out))
}
