//! 인벤토리 조회(계획 83-2 설계 §8): 폴더별 개수(`GET /folders/counts`), 폴더 내용 — 종류 섞어 서버 페이지
//! (`GET /folders/{id}/contents`), 자원 찾기와 옮길 수 있나(`GET /inventory/search`).
//!
//! 셋 다 이 노드의 로컬 상태를 **변경 구독으로 고친 메모리 표**([`Inventory`])에서 읽고 주체 색인(`EffectiveIndex`)으로
//! 거른다(리더에 묻지 않는다). 볼 수 없는 자원·폴더는 개수·내용·찾기에 들지 않는다: 볼 수 없는 폴더에 든 자원(객체 grant만
//! 받은 것)은 목록 API처럼 그 트리의 루트(`root-<종류>`)에 있는 것으로 보이고, 부모를 볼 수 없는 폴더는 맨 위 폴더다.
//! 네트워크 옮기기는 화면에서 옮기지 않는 기록이라 세지 않는다.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use futures_util::FutureExt;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::RawResource;
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::{AuthzTarget, object_target};
use orbivisor_types::bucket::{BucketSpec, BucketStatus};
use orbivisor_types::fleet::{
    FleetInventory, INVENTORY_MAX_BYTES, INVENTORY_MAX_ROWS, InventoryKind, InventoryRow,
};
use orbivisor_types::floating_ip::FloatingIpSpec;
use orbivisor_types::folder::{Folder, FolderKind, FolderSpec, FolderStatus, MAX_FOLDER_DEPTH};
use orbivisor_types::gpu::{NodeGroupSpec, NodeGroupStatus};
use orbivisor_types::load_balancer::LoadBalancerSpec;
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::node::{NodeSpec, NodeStatus};
use orbivisor_types::resource::{Kind, Resource, ResourceSpec};
use orbivisor_types::router::RouterSpec;
use orbivisor_types::security_group::SecurityGroupSpec;
use orbivisor_types::share::{ShareSpec, ShareStatus};
use orbivisor_types::storage::{StoragePoolSpec, StoragePoolStatus};
use orbivisor_types::vm::{MacAddr, VmPhase, VmSpec, VmStatus};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::Principal;
use crate::authz::{EffectiveIndex, Subject};
use crate::error::{ApiError, Json, Query};
use crate::state::AppState;

/// 인벤토리에 드는 종류(폴더에 들고 화면이 옮기는 것)
pub(crate) const MEMBER_KINDS: [Kind; 11] = [
    Kind::Vm,
    Kind::Network,
    Kind::Router,
    Kind::FloatingIp,
    Kind::LoadBalancer,
    Kind::StoragePool,
    Kind::Node,
    Kind::NodeGroup,
    // 계획 102-4: 공간의 자원 탭
    Kind::SecurityGroup,
    // 계획 194 2부
    Kind::SharedFolder,
    // 계획 195 2부
    Kind::S3Bucket,
];

/// 공용 자리(계획 102-4): 어느 폴더에도 들지 않은(보는 사람에게 — 볼 수 없는 폴더에 든 것 포함) 모든 종류의 자원
pub(crate) const SHARED_KEY: &str = "root-shared";

/// 개수 캐시의 수명(설계 §8): 같은 리비전에서 위임 색인 세대만 바뀌었을 때 앞 답을 주는 시간
const COUNTS_TTL: Duration = Duration::from_secs(5);
/// 개수 캐시에 두는 주체 수(넘으면 비운다)
const COUNTS_CACHE: usize = 1024;

/// 표에 쓰는 몇 칸(종류마다 다름, 없는 칸은 빠진다)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventorySummary {
    /// VM 상태
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub phase: Option<VmPhase>,
    /// VM이 도는 노드(없으면 정한 노드)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub node: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub vcpus: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub memory_mib: Option<u32>,
    /// 템플릿 VM
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schema(default)]
    pub template: bool,
    /// 네트워크 종류(`bridge`·`vlan`·`vxlan`·`sdn`·`provider`)나 풀 백엔드(`dir`·`nfs`·…)
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub kind: Option<String>,
    /// 네트워크의 첫 서브넷
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub cidr: Option<String>,
    /// 풀 사용 바이트(전체 − 남은 것)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub used_bytes: Option<u64>,
    /// 풀 전체 바이트
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub capacity_bytes: Option<u64>,
    /// 라우터의 바깥 네트워크, 유동 IP·부하 분산기의 네트워크
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub network: Option<String>,
    /// 유동 IP 주소, 부하 분산기 VIP
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub address: Option<String>,
    /// 노드 상태(`online`·`offline`·`maintenance`·`witness`, 계획 101)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub state: Option<String>,
    /// 노드 그룹 멤버 수(계획 101)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub members: Option<u32>,
}

/// 인벤토리 표의 한 줄(이 노드의 지금 상태)
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub kind: Kind,
    pub id: Uuid,
    pub name: String,
    pub folder: Option<Uuid>,
    pub summary: InventorySummary,
    /// fleet 인벤토리(계획 90)만 쓰는 칸
    pub fleet: FleetBits,
}

/// fleet 인벤토리 줄(계획 90-1)에 더 드는 칸: 레이블, VM NIC의 MAC·주소
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FleetBits {
    pub labels: BTreeMap<String, String>,
    pub macs: Vec<MacAddr>,
    pub ips: Vec<IpAddr>,
    /// VM GPU 청구 글([`vm_gpu_text`])
    pub gpu: Option<String>,
}

/// fleet 인벤토리(계획 90-1)의 노드 줄
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeEntry {
    pub id: Uuid,
    pub name: String,
    pub labels: BTreeMap<String, String>,
    pub online: bool,
    pub maintenance: bool,
    /// API 주소의 호스트
    pub host: Option<String>,
    pub cpus: u32,
    pub memory_mib: u64,
    /// GPU 글([`node_gpu_text`])
    pub gpu: Option<String>,
}

/// VM GPU 청구 글: 청구마다 `2× L40S-4Q`(프로필이 없으면 풀 이름), 쉼표로(웹 `vmGpuText`와 같음). 청구가 없으면 None
fn vm_gpu_text(gpus: &[orbivisor_types::gpu::GpuRequest]) -> Option<String> {
    let text = gpus
        .iter()
        .map(|g| {
            let name = g.profile.as_deref().unwrap_or(&g.pool);
            if g.count > 1 {
                format!("{}× {name}", g.count)
            } else {
                name.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    (!text.is_empty()).then_some(text)
}

/// 노드 GPU 글 `2× A100 80GB · MIG`(웹 `nodeGpuChip`과 같음 — VF는 세지 않고, 모델은 회사 이름을 뗀 앞 두 낱말).
/// GPU가 없으면 None
fn node_gpu_text(gpus: Option<&orbivisor_types::gpu::NodeGpus>) -> Option<String> {
    let gpus = gpus?;
    let devices: Vec<_> = gpus.devices.iter().filter(|d| d.vf_of.is_none()).collect();
    if devices.is_empty() {
        return None;
    }
    let mut count: Vec<(String, usize)> = Vec::new();
    for d in &devices {
        let mut model = d.model.as_str();
        for vendor in ["NVIDIA ", "AMD ", "Intel(R) ", "Intel "] {
            if model.len() >= vendor.len() && model[..vendor.len()].eq_ignore_ascii_case(vendor) {
                model = model[vendor.len()..].trim_start();
                break;
            }
        }
        // Intel `Data Center GPU Flex 170` → `Flex 170`(웹 `shortModel`과 같음)
        let model = model.strip_prefix("Data Center GPU ").unwrap_or(model);
        let short = model
            .split_whitespace()
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        let name = if short.is_empty() {
            d.device_id.clone()
        } else {
            short
        };
        match count.iter_mut().find(|(n, _)| *n == name) {
            Some((_, c)) => *c += 1,
            None => count.push((name, 1)),
        }
    }
    let mut parts: Vec<String> = count
        .into_iter()
        .map(|(n, c)| format!("{c}× {n}"))
        .collect();
    if devices
        .iter()
        .any(|d| d.mig.as_ref().is_some_and(|m| m.enabled))
    {
        parts.push("MIG".into());
    } else if gpus.nvidia.as_ref().is_some_and(|n| n.vgpu_manager)
        || devices.iter().any(|d| {
            d.vendor != orbivisor_types::gpu::GpuVendor::Nvidia && !d.vgpu_types.is_empty()
        })
    {
        parts.push("vGPU".into());
    }
    Some(parts.join(" · "))
}

fn node_of(raw: &RawResource) -> Option<NodeEntry> {
    let (spec, status): (NodeSpec, NodeStatus) = typed(raw)?;
    Some(NodeEntry {
        id: raw.id,
        name: raw.name.clone(),
        labels: raw.labels.clone(),
        online: status.online,
        maintenance: spec.maintenance,
        host: crate::cluster::host_of(&spec.address).map(str::to_string),
        cpus: status.cpus,
        memory_mib: status.memory_mib,
        gpu: node_gpu_text(status.gpus.as_ref()),
    })
}

impl Entry {
    /// 권한 대상(루트의 네트워크·풀·템플릿·보안 그룹은 공용 — 공간 구성원에게도 보인다, 계획 102)
    fn target(&self) -> AuthzTarget {
        object_target(self.kind, self.id, self.folder, self.summary.template)
    }

    /// 이 자원의 트리
    fn tree(&self) -> FolderKind {
        FolderKind::of(self.kind).unwrap_or(FolderKind::Vm)
    }
}

fn typed<S: ResourceSpec>(raw: &RawResource) -> Option<(S, S::Status)> {
    let spec = serde_json::from_value(raw.spec.clone()).ok()?;
    let status = serde_json::from_value(raw.status.clone()).unwrap_or_default();
    Some((spec, status))
}

/// 저장된 리소스 하나의 줄. 인벤토리에 들지 않는 종류나 풀 수 없는 스펙은 None이다.
fn entry_of(kind: Kind, raw: &RawResource) -> Option<Entry> {
    let mut fleet = FleetBits {
        labels: raw.labels.clone(),
        ..FleetBits::default()
    };
    let (folder, summary) = match kind {
        Kind::Vm => {
            let (spec, status): (VmSpec, VmStatus) = typed(raw)?;
            fleet.macs = spec.nics.iter().filter_map(|n| n.mac).collect();
            fleet.ips = spec
                .nics
                .iter()
                .flat_map(|n| n.ips.iter().copied())
                .collect();
            fleet.gpu = vm_gpu_text(&spec.gpus);
            let summary = InventorySummary {
                phase: Some(status.phase),
                node: status.node.or(spec.node),
                vcpus: Some(spec.cpu.vcpus()),
                memory_mib: Some(spec.memory_mib),
                template: spec.template,
                ..InventorySummary::default()
            };
            (spec.folder, summary)
        }
        Kind::Network => {
            let (spec, _): (NetworkSpec, _) = typed(raw)?;
            let kind = match &spec.sdn {
                Some(sdn) if sdn.provider.is_some() => "provider",
                Some(_) => "sdn",
                None if spec.vxlan.is_some() => "vxlan",
                None if spec.vlan.is_some() => "vlan",
                None => "bridge",
            };
            let summary = InventorySummary {
                kind: Some(kind.into()),
                cidr: spec.subnets.first().map(|s| s.cidr.to_string()),
                ..InventorySummary::default()
            };
            (spec.folder, summary)
        }
        Kind::StoragePool => {
            let (spec, status): (StoragePoolSpec, StoragePoolStatus) = typed(raw)?;
            let backend = serde_json::to_value(&spec.backend).ok();
            let summary = InventorySummary {
                kind: backend
                    .as_ref()
                    .and_then(|b| b["kind"].as_str())
                    .map(str::to_string),
                used_bytes: status
                    .total_bytes
                    .zip(status.available_bytes)
                    .map(|(t, a)| t.saturating_sub(a)),
                capacity_bytes: status.total_bytes,
                ..InventorySummary::default()
            };
            (spec.folder, summary)
        }
        // 종류 칸에는 풀 이름을 적는다.
        Kind::SharedFolder => {
            let (spec, status): (ShareSpec, ShareStatus) = typed(raw)?;
            let summary = InventorySummary {
                kind: Some(spec.pool),
                used_bytes: status.used_bytes,
                capacity_bytes: spec.quota_bytes,
                ..InventorySummary::default()
            };
            (spec.folder, summary)
        }
        Kind::S3Bucket => {
            let (spec, status): (BucketSpec, BucketStatus) = typed(raw)?;
            let summary = InventorySummary {
                used_bytes: status.used_bytes,
                capacity_bytes: spec.quota_bytes,
                ..InventorySummary::default()
            };
            (spec.folder, summary)
        }
        Kind::Router => {
            let (spec, _): (RouterSpec, _) = typed(raw)?;
            let summary = InventorySummary {
                network: spec.external.map(|e| e.network),
                ..InventorySummary::default()
            };
            (spec.folder, summary)
        }
        Kind::FloatingIp => {
            let (spec, _): (FloatingIpSpec, _) = typed(raw)?;
            let summary = InventorySummary {
                network: Some(spec.network),
                address: spec.address.map(|a| a.to_string()),
                ..InventorySummary::default()
            };
            (spec.folder, summary)
        }
        Kind::LoadBalancer => {
            let (spec, _): (LoadBalancerSpec, _) = typed(raw)?;
            let summary = InventorySummary {
                network: Some(spec.network),
                address: spec.vip.map(|a| a.to_string()),
                ..InventorySummary::default()
            };
            (spec.folder, summary)
        }
        Kind::Node => {
            let (spec, status): (NodeSpec, NodeStatus) = typed(raw)?;
            let state = if spec.witness {
                "witness"
            } else if !status.online {
                "offline"
            } else if spec.maintenance {
                "maintenance"
            } else {
                "online"
            };
            let summary = InventorySummary {
                state: Some(state.into()),
                vcpus: Some(status.cpus),
                memory_mib: u32::try_from(status.memory_mib).ok(),
                ..InventorySummary::default()
            };
            (spec.folder, summary)
        }
        Kind::NodeGroup => {
            let (spec, status): (NodeGroupSpec, NodeGroupStatus) = typed(raw)?;
            let summary = InventorySummary {
                members: u32::try_from(status.members.len()).ok(),
                ..InventorySummary::default()
            };
            (spec.folder, summary)
        }
        Kind::SecurityGroup => {
            let (spec, _): (SecurityGroupSpec, _) = typed(raw)?;
            (spec.folder, InventorySummary::default())
        }
        _ => return None,
    };
    Some(Entry {
        kind,
        id: raw.id,
        name: raw.name.clone(),
        folder,
        summary,
        fleet,
    })
}

/// 어느 리비전의 인벤토리 표. 줄은 `Arc`라 변경을 적용하려고 표를 복제해도(읽는 쪽이 앞 표를 쥐고 있을 때) 줄 자체는
/// 복제하지 않는다(리뷰 1 S-M6).
#[derive(Debug, Clone, Default)]
pub(crate) struct Snapshot {
    pub revision: u64,
    pub items: HashMap<(Kind, Uuid), Arc<Entry>>,
    pub folders: HashMap<Uuid, Arc<Folder>>,
    /// 노드(fleet 인벤토리만 쓴다 — 폴더에 들지 않아 개수·내용·찾기에는 없다)
    pub nodes: HashMap<Uuid, Arc<NodeEntry>>,
}

impl Snapshot {
    fn apply(&mut self, event: WatchEvent) {
        self.revision = self.revision.max(event.revision());
        match event {
            WatchEvent::Put { kind, resource } => {
                if kind == Kind::Folder {
                    if let Some((spec, status)) = typed::<FolderSpec>(&resource) {
                        self.folders
                            .insert(resource.id, Arc::new(folder_of(&resource, spec, status)));
                    } else {
                        self.folders.remove(&resource.id);
                    }
                } else {
                    if kind == Kind::Node {
                        match node_of(&resource) {
                            Some(n) => self.nodes.insert(resource.id, Arc::new(n)),
                            None => self.nodes.remove(&resource.id),
                        };
                    }
                    if MEMBER_KINDS.contains(&kind) {
                        match entry_of(kind, &resource) {
                            Some(e) => self.items.insert((kind, resource.id), Arc::new(e)),
                            None => self.items.remove(&(kind, resource.id)),
                        };
                    }
                }
            }
            WatchEvent::Deleted { kind, resource, .. } => {
                if kind == Kind::Folder {
                    self.folders.remove(&resource.id);
                } else {
                    if kind == Kind::Node {
                        self.nodes.remove(&resource.id);
                    }
                    self.items.remove(&(kind, resource.id));
                }
            }
            WatchEvent::Reset { .. } => {}
        }
    }
}

fn folder_of(raw: &RawResource, spec: FolderSpec, status: FolderStatus) -> Folder {
    Resource {
        id: raw.id,
        name: raw.name.clone(),
        revision: raw.revision,
        labels: raw.labels.clone(),
        spec,
        status,
    }
}

#[derive(Default)]
struct Inner {
    feed: Option<Watch>,
    snap: Option<Arc<Snapshot>>,
    /// 표를 새로 뜰 때마다 오른다: 잠금 밖에서 뜬 표는 그 사이 다른 쪽이 먼저 넣지 않았을 때만 넣는다.
    epoch: u64,
}

/// 주체 하나의 개수 캐시
struct CachedCounts {
    generation: u64,
    revision: u64,
    at: Instant,
    counts: Arc<FolderCountsResponse>,
}

/// 이 노드의 인벤토리 표. 처음 읽을 때 저장소에서 뜨고, 그 뒤로는 읽을 때마다 변경 구독에 쌓인 것을 기다리지 않고
/// 꺼내 고친다(권한 색인의 세대와 같은 방식). 구독이 끊기면(밀림·스냅샷 설치) 다시 뜬다. 뜨기는 잠금 밖
/// `spawn_blocking`에서 해(리뷰 1 S-M6) 다른 요청과 비동기 실행기를 막지 않는다. 동시에 표가 없음을 본 요청들은
/// `loading`을 차례로 잡아 한 번만 뜬다(리뷰 2).
pub struct Inventory {
    cluster: Arc<Cluster>,
    inner: Mutex<Inner>,
    loading: tokio::sync::Mutex<()>,
    counts: Mutex<HashMap<Subject, CachedCounts>>,
}

/// 저장소에서 표를 뜬다(막는 읽기).
fn load(c: &Cluster) -> Result<Snapshot, ApiError> {
    let mut snap = Snapshot {
        revision: c.revision(),
        ..Snapshot::default()
    };
    for f in c.list::<FolderSpec>()?.1 {
        snap.folders.insert(f.id, Arc::new(f));
    }
    for raw in c.list_raw(Kind::Node)?.1 {
        if let Some(n) = node_of(&raw) {
            snap.nodes.insert(raw.id, Arc::new(n));
        }
    }
    for kind in MEMBER_KINDS {
        for raw in c.list_raw(kind)?.1 {
            if let Some(e) = entry_of(kind, &raw) {
                snap.items.insert((kind, raw.id), Arc::new(e));
            }
        }
    }
    Ok(snap)
}

impl Inventory {
    pub fn new(cluster: Arc<Cluster>) -> Self {
        Inventory {
            cluster,
            inner: Mutex::default(),
            loading: tokio::sync::Mutex::new(()),
            counts: Mutex::default(),
        }
    }

    /// 쌓인 변경을 적용한 지금 표. 표가 없거나 구독이 끊겼으면 None(그때 `epoch`를 준다).
    fn current(&self) -> Result<Arc<Snapshot>, u64> {
        let mut inner = self.inner.lock().unwrap();
        let Inner { feed, snap, epoch } = &mut *inner;
        let (Some(watch), Some(snap)) = (feed.as_mut(), snap.as_mut()) else {
            return Err(*epoch);
        };
        // 쌓인 것을 모아 한 번에 적용한다(표 복제는 많아야 한 번 — 줄은 `Arc`).
        let mut events = Vec::new();
        loop {
            match watch.next().now_or_never() {
                None => break,
                Some(Ok(WatchEvent::Reset { .. }) | Err(_)) => {
                    inner.feed = None;
                    inner.snap = None;
                    return Err(inner.epoch);
                }
                Some(Ok(event)) => events.push(event),
            }
        }
        if !events.is_empty() {
            let table = Arc::make_mut(snap);
            for event in events {
                table.apply(event);
            }
        }
        Ok(snap.clone())
    }

    /// 이 노드에 적용된 지금 표
    pub(crate) async fn snapshot(&self) -> Result<Arc<Snapshot>, ApiError> {
        loop {
            if let Ok(snap) = self.current() {
                return Ok(snap);
            }
            // 뜨기는 한 번에 하나: 기다리는 사이 앞 요청이 넣었으면 그것을 쓴다.
            let _loading = self.loading.lock().await;
            let epoch = match self.current() {
                Ok(snap) => return Ok(snap),
                Err(epoch) => epoch,
            };
            // 구독을 먼저 열고 뜬다: 그 사이의 변경은 다시 적용해도 같다(넣기·지우기를 차례대로).
            let watch = self
                .cluster
                .watch(self.cluster.revision())
                .map_err(|e| ApiError::internal(e.to_string()))?;
            let cluster = self.cluster.clone();
            let snap = tokio::task::spawn_blocking(move || load(&cluster))
                .await
                .map_err(|e| ApiError::internal(e.to_string()))??;
            let mut inner = self.inner.lock().unwrap();
            // 그 사이 다른 요청이 먼저 넣었으면 그것을 쓴다.
            if inner.epoch == epoch && inner.snap.is_none() {
                inner.epoch += 1;
                inner.feed = Some(watch);
                inner.snap = Some(Arc::new(snap));
            }
        }
    }
}

// ---- 볼 수 있는 것 ----

/// 주체 하나에게 보이는 폴더 트리
struct View<'a> {
    index: &'a EffectiveIndex,
    /// 볼 수 있는 폴더
    folders: HashMap<Uuid, &'a Folder>,
}

impl<'a> View<'a> {
    fn new(snap: &'a Snapshot, index: &'a EffectiveIndex) -> Self {
        let folders = snap
            .folders
            .iter()
            .filter(|(id, _)| {
                index.is_all()
                    || index
                        .get(&AuthzTarget::Folder(**id))
                        .contains(Privilege::SystemRead)
            })
            .map(|(id, f)| (*id, f.as_ref()))
            .collect();
        View { index, folders }
    }

    fn sees(&self, e: &Entry) -> bool {
        self.index.is_all() || self.index.get(&e.target()).contains(Privilege::SystemRead)
    }

    /// 보이는 부모(없거나 볼 수 없으면 None — 맨 위)
    fn parent(&self, f: &Folder) -> Option<Uuid> {
        f.spec.parent.filter(|p| self.folders.contains_key(p))
    }

    /// 자원이 보이는 자리(볼 수 없는 폴더면 루트)
    fn location(&self, e: &Entry) -> Option<Uuid> {
        e.folder.filter(|f| self.folders.contains_key(f))
    }

    /// 보이는 폴더 경로(`/team-a/prod`, 루트는 `/`)
    fn path(&self, id: Option<Uuid>) -> String {
        let mut parts = Vec::new();
        let mut at = id.and_then(|i| self.folders.get(&i));
        while let Some(f) = at {
            if parts.len() > MAX_FOLDER_DEPTH {
                break;
            }
            parts.push(f.spec.name.as_str());
            at = self.parent(f).and_then(|p| self.folders.get(&p));
        }
        parts.reverse();
        format!("/{}", parts.join("/"))
    }

    /// 보이는 자식 폴더 표(부모 → 자식, 맨 위는 None)
    fn children(&self) -> HashMap<Option<Uuid>, Vec<Uuid>> {
        let mut out: HashMap<Option<Uuid>, Vec<Uuid>> = HashMap::new();
        for (id, f) in &self.folders {
            out.entry(self.parent(f)).or_default().push(*id);
        }
        out
    }

    /// `roots`와 그 아래 보이는 폴더 전부
    fn below(&self, roots: impl IntoIterator<Item = Uuid>) -> HashSet<Uuid> {
        let children = self.children();
        let mut out = HashSet::new();
        let mut stack: Vec<Uuid> = roots.into_iter().collect();
        while let Some(f) = stack.pop() {
            if out.insert(f) {
                stack.extend(children.get(&Some(f)).into_iter().flatten().copied());
            }
        }
        out
    }

    /// 맨 위의 종류 `kind` 폴더
    fn tops(&self, kind: FolderKind) -> impl Iterator<Item = Uuid> + '_ {
        self.folders
            .iter()
            .filter(move |(_, f)| f.spec.kind == kind && self.parent(f).is_none())
            .map(|(id, _)| *id)
    }
}

// ---- 개수 ----

/// 종류별 개수(0은 빠진다)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryCounts {
    /// 템플릿 아닌 VM
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub vm: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub template: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub network: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub router: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub floating_ip: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub load_balancer: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub storage_pool: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub node: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub node_group: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub security_group: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub shared_folder: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub s3_bucket: u64,
    /// 하위 폴더(`direct`는 자식, `subtree`는 자손 전부)
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub folder: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl InventoryCounts {
    fn add_entry(&mut self, e: &Entry) {
        let slot = match e.kind {
            Kind::Vm if e.summary.template => &mut self.template,
            Kind::Vm => &mut self.vm,
            Kind::Network => &mut self.network,
            Kind::Router => &mut self.router,
            Kind::FloatingIp => &mut self.floating_ip,
            Kind::LoadBalancer => &mut self.load_balancer,
            Kind::Node => &mut self.node,
            Kind::NodeGroup => &mut self.node_group,
            Kind::SecurityGroup => &mut self.security_group,
            Kind::SharedFolder => &mut self.shared_folder,
            Kind::S3Bucket => &mut self.s3_bucket,
            _ => &mut self.storage_pool,
        };
        *slot += 1;
    }

    fn add(&mut self, o: &InventoryCounts) {
        self.vm += o.vm;
        self.template += o.template;
        self.network += o.network;
        self.router += o.router;
        self.floating_ip += o.floating_ip;
        self.load_balancer += o.load_balancer;
        self.storage_pool += o.storage_pool;
        self.node += o.node;
        self.node_group += o.node_group;
        self.security_group += o.security_group;
        self.shared_folder += o.shared_folder;
        self.s3_bucket += o.s3_bucket;
        self.folder += o.folder;
    }

    fn is_empty(&self) -> bool {
        *self == InventoryCounts::default()
    }
}

/// 폴더 하나(또는 트리의 루트)의 개수
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FolderCounts {
    /// 바로 든 것
    pub direct: InventoryCounts,
    /// 하위 폴더까지 든 것
    pub subtree: InventoryCounts,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FolderCountsResponse {
    /// 센 인벤토리 표의 리비전
    pub revision: u64,
    /// 폴더 id 또는 `root-vm`·`root-network`·`root-storage`·`root-workspace`·`root-shared`(공용) → 개수. 볼 수 있는 폴더와 루트 가운데
    /// 하나라도 0이 아닌 것만 있다(없으면 모두 0).
    pub items: BTreeMap<String, FolderCounts>,
}

fn root_key(kind: FolderKind) -> String {
    format!("root-{}", kind.as_str())
}

/// 주체에게 보이는 개수(설계 §8 `counts`)
pub(crate) fn count(snap: &Snapshot, index: &EffectiveIndex) -> FolderCountsResponse {
    let view = View::new(snap, index);
    let mut direct: HashMap<Uuid, InventoryCounts> = HashMap::new();
    let mut roots: BTreeMap<FolderKind, FolderCounts> = BTreeMap::new();
    let mut shared = FolderCounts::default();
    for e in snap.items.values().filter(|e| view.sees(e)) {
        match view.location(e) {
            Some(f) => direct.entry(f).or_default().add_entry(e),
            None => {
                roots.entry(e.tree()).or_default().direct.add_entry(e);
                shared.direct.add_entry(e);
                shared.subtree.add_entry(e);
            }
        }
        // 종류 트리의 루트 아래 전부(공간에 든 것도 그 트리의 것이다)
        roots.entry(e.tree()).or_default().subtree.add_entry(e);
    }
    for (id, f) in &view.folders {
        match view.parent(f) {
            Some(p) => direct.entry(p).or_default().folder += 1,
            None => roots.entry(f.spec.kind).or_default().direct.folder += 1,
        }
        if f.spec.kind != FolderKind::Workspace {
            roots.entry(f.spec.kind).or_default().subtree.folder += 1;
        }
        direct.entry(*id).or_default();
    }
    // 하위 합: 폴더마다 자기 바로 든 것을 보이는 조상 모두에 더한다(폴더 수 × 깊이).
    let mut subtree: HashMap<Uuid, InventoryCounts> = HashMap::new();
    for (id, d) in &direct {
        let mut at = Some(*id);
        let mut steps = 0;
        while let Some(f) = at {
            subtree.entry(f).or_default().add(d);
            steps += 1;
            if steps > MAX_FOLDER_DEPTH {
                break;
            }
            at = view.folders.get(&f).and_then(|f| view.parent(f));
        }
    }
    // 공간 트리의 루트: 맨 위 공간들의 하위 합 + 그 공간 수
    let mut ws = roots.remove(&FolderKind::Workspace).unwrap_or_default();
    for top in view.tops(FolderKind::Workspace) {
        if let Some(s) = subtree.get(&top) {
            ws.subtree.add(s);
        }
        ws.subtree.folder += 1;
    }
    roots.insert(FolderKind::Workspace, ws);
    let mut items = BTreeMap::new();
    for (id, d) in direct {
        let s = subtree.remove(&id).unwrap_or_default();
        if !d.is_empty() || !s.is_empty() {
            items.insert(
                id.to_string(),
                FolderCounts {
                    direct: d,
                    subtree: s,
                },
            );
        }
    }
    for (kind, c) in roots {
        if !c.direct.is_empty() || !c.subtree.is_empty() {
            items.insert(root_key(kind), c);
        }
    }
    if !shared.direct.is_empty() {
        items.insert(SHARED_KEY.into(), shared);
    }
    FolderCountsResponse {
        revision: snap.revision,
        items,
    }
}

/// 볼 수 있는 폴더(와 트리의 루트)마다 바로 든 것과 하위까지 든 것의 종류별 수. 볼 수 없는 자원은 세지 않는다(볼 수 없는
/// 폴더의 자원은 그 트리의 루트에, 부모를 볼 수 없는 폴더는 맨 위에). 같은 주체가 같은 리비전에서 다시 물으면 앞 답을
/// 준다(권한 색인 세대만 바뀐 것은 5초까지).
#[utoipa::path(get, path = "/folders/counts", tag = "folders",
    responses((status = 200, body = FolderCountsResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn folder_counts(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<FolderCountsResponse>, ApiError> {
    let subject = Subject::from(&principal);
    let index = state.authz.index(subject)?;
    let snap = state.inventory.snapshot().await?;
    {
        let cache = state.inventory.counts.lock().unwrap();
        // 리비전이 바뀌면(자원·폴더가 바뀜) 버린다. 같은 리비전에서 위임 색인 세대만 바뀐 것(스냅샷 설치·구독 끊김)은
        // 5초 동안 앞 답을 준다(리뷰 1 — 만든 VM이 5초 동안 개수에 빠지던 것).
        if let Some(hit) = cache.get(&subject)
            && hit.revision == snap.revision
            && (hit.generation == index.generation || hit.at.elapsed() < COUNTS_TTL)
        {
            return Ok(Json(hit.counts.as_ref().clone()));
        }
    }
    let counts = Arc::new(count(&snap, &index));
    let mut cache = state.inventory.counts.lock().unwrap();
    if cache.len() >= COUNTS_CACHE {
        cache.clear();
    }
    cache.insert(
        subject,
        CachedCounts {
            generation: index.generation,
            revision: snap.revision,
            at: Instant::now(),
            counts: counts.clone(),
        },
    );
    Ok(Json(counts.as_ref().clone()))
}

// ---- 내용 ----

/// 내용·찾기의 종류 거르기 한 칸
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KindSel {
    Vm,
    Template,
    Of(Kind),
}

impl KindSel {
    fn parse_list(s: Option<&str>) -> Result<Option<Vec<KindSel>>, ApiError> {
        let Some(s) = s.filter(|s| !s.trim().is_empty()) else {
            return Ok(None);
        };
        s.split(',')
            .map(|k| match k.trim() {
                "vm" => Ok(KindSel::Vm),
                "template" => Ok(KindSel::Template),
                other => Kind::parse(other)
                    .filter(|k| MEMBER_KINDS.contains(k) && *k != Kind::Vm)
                    .map(KindSel::Of)
                    .ok_or_else(|| {
                        ApiError::bad_request(format!(
                            "unknown kind {other:?}; use vm, template, network, router, floating-ip, load-balancer, storage-pool, node, node-group or security-group"
                        ))
                    }),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    fn matches(self, e: &Entry) -> bool {
        match self {
            KindSel::Vm => e.kind == Kind::Vm && !e.summary.template,
            KindSel::Template => e.kind == Kind::Vm && e.summary.template,
            KindSel::Of(k) => e.kind == k,
        }
    }
}

/// 자원 한 줄
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryItem {
    /// `vm`(템플릿 포함 — `summary.template`), `network`, `router`, `floating-ip`, `load-balancer`, `storage-pool`
    #[schema(value_type = String)]
    pub kind: Kind,
    pub id: Uuid,
    pub name: String,
    /// 든 폴더(없으면 루트)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub folder: Option<Uuid>,
    pub summary: InventorySummary,
}

impl From<&Entry> for InventoryItem {
    fn from(e: &Entry) -> Self {
        InventoryItem {
            kind: e.kind,
            id: e.id,
            name: e.name.clone(),
            folder: e.folder,
            summary: e.summary.clone(),
        }
    }
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ContentsQuery {
    /// 이 종류만(쉼표로): `vm`, `template`, `network`, `router`, `floating-ip`, `load-balancer`, `storage-pool`, `node`,
    /// `node-group`, `security-group`
    pub kinds: Option<String>,
    /// 하위 폴더에 든 것도(기본 거짓)
    #[serde(default)]
    pub deep: bool,
    /// 이름에 이 글자가 든 것만(대소문자 무시)
    pub q: Option<String>,
    /// 정렬(`name`만 — 이름, 같으면 id)
    pub sort: Option<String>,
    /// 한 페이지 줄 수(1~500, 기본 100)
    pub limit: Option<usize>,
    /// 앞 페이지의 `next`
    pub after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ContentsResponse {
    pub revision: u64,
    /// 바로 아래 하위 폴더(볼 수 있는 것, 이름순). 첫 페이지(`after` 없음)에만 있다.
    pub folders: Vec<Resource<FolderSpec, FolderStatus>>,
    /// 자원(이름순)
    pub items: Vec<InventoryItem>,
    /// 다음 페이지의 `after`(없으면 끝)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub next: Option<String>,
}

/// `contents`·`search`가 받는 폴더 자리
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// 트리의 루트(`root-<종류>`)
    Root(FolderKind),
    /// 공용([`SHARED_KEY`] — 모든 트리의 루트에 바로 든 자원, 하위 폴더 없음)
    Shared,
    Folder(Uuid),
}

/// `root-<종류>`나 폴더 id. 볼 수 없는 폴더는 없는 폴더와 같은 404다.
fn place(view: &View, id: &str) -> Result<Place, ApiError> {
    if id == SHARED_KEY {
        return Ok(Place::Shared);
    }
    if let Some(kind) = id.strip_prefix("root-") {
        return FolderKind::ALL
            .into_iter()
            .find(|k| k.as_str() == kind)
            .map(Place::Root)
            .ok_or_else(|| ApiError::not_found(format!("folder {id} not found")));
    }
    match id.parse::<Uuid>() {
        Ok(f) if view.folders.contains_key(&f) => Ok(Place::Folder(f)),
        _ => Err(ApiError::not_found(format!("folder {id} not found"))),
    }
}

fn name_matches(name: &str, q: Option<&str>) -> bool {
    q.is_none_or(|q| name.to_lowercase().contains(q))
}

/// 페이지 열쇠 `이름:id`
fn cursor(e: &Entry) -> String {
    format!("{}:{}", e.name, e.id)
}

fn parse_cursor(s: &str) -> Result<(String, Uuid), ApiError> {
    s.rsplit_once(':')
        .and_then(|(name, id)| Some((name.to_string(), id.parse().ok()?)))
        .ok_or_else(|| ApiError::bad_request(format!("bad cursor {s:?}")))
}

pub(crate) fn contents(
    snap: &Snapshot,
    index: &EffectiveIndex,
    id: &str,
    q: &ContentsQuery,
) -> Result<ContentsResponse, ApiError> {
    let view = View::new(snap, index);
    let at = place(&view, id)?;
    if q.sort.as_deref().is_some_and(|s| s != "name") {
        return Err(ApiError::bad_request("sort: only name is supported"));
    }
    let limit = q.limit.unwrap_or(100);
    if !(1..=500).contains(&limit) {
        return Err(ApiError::bad_request("limit must be 1-500"));
    }
    let kinds = KindSel::parse_list(q.kinds.as_deref())?;
    let text =
        q.q.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);
    let after = q.after.as_deref().map(parse_cursor).transpose()?;
    // 이 자리(와 하위)에 든 것인지
    let inside: Option<HashSet<Uuid>> = match (at, q.deep) {
        (Place::Folder(f), true) => Some(view.below([f])),
        (Place::Root(FolderKind::Workspace), true) => {
            Some(view.below(view.tops(FolderKind::Workspace).collect::<Vec<_>>()))
        }
        _ => None,
    };
    let here = |e: &Entry| -> bool {
        let loc = view.location(e);
        match (at, q.deep) {
            (Place::Folder(f), false) => loc == Some(f),
            (Place::Root(FolderKind::Workspace), false) => false,
            (Place::Root(k), false) => loc.is_none() && e.tree() == k,
            (Place::Root(FolderKind::Workspace), true) | (Place::Folder(_), true) => {
                loc.is_some_and(|l| inside.as_ref().is_some_and(|s| s.contains(&l)))
            }
            (Place::Root(k), true) => e.tree() == k,
            (Place::Shared, _) => loc.is_none(),
        }
    };
    let mut items: Vec<&Entry> = snap
        .items
        .values()
        .filter(|e| {
            kinds
                .as_ref()
                .is_none_or(|ks| ks.iter().any(|k| k.matches(e)))
                && name_matches(&e.name, text.as_deref())
                && here(e)
                && view.sees(e)
        })
        .filter(|e| {
            after
                .as_ref()
                .is_none_or(|(n, i)| (e.name.as_str(), e.id) > (n.as_str(), *i))
        })
        .map(Arc::as_ref)
        .collect();
    items.sort_by(|a, b| (a.name.as_str(), a.id).cmp(&(b.name.as_str(), b.id)));
    let next = (items.len() > limit).then(|| cursor(items[limit - 1]));
    items.truncate(limit);
    let mut folders: Vec<Folder> = if after.is_none() {
        view.folders
            .values()
            .filter(|f| match at {
                Place::Folder(p) => view.parent(f) == Some(p),
                Place::Root(k) => f.spec.kind == k && view.parent(f).is_none(),
                Place::Shared => false,
            })
            .filter(|f| name_matches(&f.spec.name, text.as_deref()))
            .map(|f| (*f).clone())
            .collect()
    } else {
        Vec::new()
    };
    folders.sort_by(|a, b| {
        (a.spec.name.to_lowercase(), a.id).cmp(&(b.spec.name.to_lowercase(), b.id))
    });
    Ok(ContentsResponse {
        revision: snap.revision,
        folders,
        items: items.into_iter().map(InventoryItem::from).collect(),
        next,
    })
}

/// 폴더(`root-vm`·`root-network`·`root-storage`·`root-workspace`면 그 트리의 맨 위, `root-shared`면 공용 — 어느 폴더에도
/// 들지 않은 모든 종류)의 하위 폴더와 자원(종류 섞어, 이름순 서버 페이지). 볼 수 없는 것은 빠진다. `deep`이면 하위 폴더에 든 것도(트리의 루트는 그 트리의 자원 전부, 공간 트리의
/// 루트는 공간에 든 것). 볼 수 없는 폴더는 404.
#[utoipa::path(get, path = "/folders/{id}/contents", tag = "folders",
    params(("id" = String, Path, description = "folder id, or root-vm, root-network, root-storage, root-workspace, root-shared"), ContentsQuery),
    responses((status = 200, body = ContentsResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn folder_contents(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(id): Path<String>,
    Query(q): Query<ContentsQuery>,
) -> Result<Json<ContentsResponse>, ApiError> {
    let index = state.authz.index(Subject::from(&principal))?;
    let snap = state.inventory.snapshot().await?;
    Ok(Json(contents(&snap, &index, &id, &q)?))
}

// ---- 찾기 ----

/// 옮길 수 없는 까닭
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NotMovable {
    /// `already_here`(이미 그 폴더), `wrong_kind`(그 폴더가 이 종류를 받지 않음), `forbidden`(원본이나 대상의
    /// `inventory.move`가 없음)
    pub code: String,
    pub message: String,
}

/// 옮길 수 있으면 `true`, 아니면 까닭
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum Movable {
    Yes(bool),
    No(NotMovable),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SearchItem {
    #[serde(flatten)]
    pub item: InventoryItem,
    /// 보이는 폴더 경로(`/team-a/prod`, 루트는 `/`)
    pub folder_path: String,
    /// `movable_to`를 줬을 때만
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub movable: Option<Movable>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SearchResponse {
    pub revision: u64,
    pub items: Vec<SearchItem>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct SearchQuery {
    /// 이름에 이 글자가 든 것(대소문자 무시). 없으면 이름순 앞에서부터
    pub q: Option<String>,
    /// 이 종류만(쉼표로, `contents`와 같다)
    pub kinds: Option<String>,
    /// 이 폴더(`root`면 그 자원 트리의 맨 위)로 옮길 수 있는지 줄마다 판정한다.
    pub movable_to: Option<String>,
    /// `root`면 그 트리의 맨 위(보는 사람에게 — 볼 수 없는 폴더에 든 것 포함)에 있는 것만(리뷰 1 — 화면의 "루트만")
    pub folder: Option<String>,
    /// 최대 줄 수(1~200, 기본 50)
    pub limit: Option<usize>,
}

pub(crate) fn search(
    snap: &Snapshot,
    index: &EffectiveIndex,
    q: &SearchQuery,
) -> Result<SearchResponse, ApiError> {
    let view = View::new(snap, index);
    let limit = q.limit.unwrap_or(50);
    let root_only = match q.folder.as_deref() {
        None => false,
        Some("root") => true,
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "folder must be root, not {other:?}"
            )));
        }
    };

    if !(1..=200).contains(&limit) {
        return Err(ApiError::bad_request("limit must be 1-200"));
    }
    let kinds = KindSel::parse_list(q.kinds.as_deref())?;
    let text =
        q.q.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);
    // 대상: 볼 수 없는 폴더는 404, 대상의 `inventory.move`가 없으면 줄마다 `forbidden`
    let dest: Option<(Option<Uuid>, Option<FolderKind>, String, bool)> =
        match q.movable_to.as_deref() {
            None => None,
            Some("root") => Some((
                None,
                None,
                "/".into(),
                index
                    .get(&AuthzTarget::Root)
                    .contains(Privilege::InventoryMove),
            )),
            Some(s) => {
                let id = s
                    .parse::<Uuid>()
                    .ok()
                    .filter(|f| view.folders.contains_key(f))
                    .ok_or_else(|| ApiError::not_found(format!("folder {s} not found")))?;
                let ok = index
                    .get(&AuthzTarget::Folder(id))
                    .contains(Privilege::InventoryMove);
                Some((
                    Some(id),
                    Some(view.folders[&id].spec.kind),
                    view.path(Some(id)),
                    ok,
                ))
            }
        };
    let mut found: Vec<&Entry> = snap
        .items
        .values()
        .filter(|e| {
            kinds
                .as_ref()
                .is_none_or(|ks| ks.iter().any(|k| k.matches(e)))
                && name_matches(&e.name, text.as_deref())
                && view.sees(e)
                && (!root_only || view.location(e).is_none())
        })
        .map(Arc::as_ref)
        .collect();
    found.sort_by(|a, b| (a.name.as_str(), a.id).cmp(&(b.name.as_str(), b.id)));
    found.truncate(limit);
    let not = |code: &str, message: String| {
        Some(Movable::No(NotMovable {
            code: code.into(),
            message,
        }))
    };
    let items = found
        .into_iter()
        .map(|e| {
            let movable = dest.as_ref().and_then(|(to, kind, path, dest_ok)| {
                if kind.is_some_and(|k| !k.accepts(e.tree())) {
                    return not(
                        "wrong_kind",
                        format!(
                            "{} cannot go in a {} folder",
                            e.kind.as_str(),
                            kind.map_or("", |k| k.as_str())
                        ),
                    );
                }
                if e.folder == *to {
                    return not("already_here", format!("already in {path}"));
                }
                if !dest_ok {
                    return not("forbidden", format!("no inventory.move on {path}"));
                }
                if !index.get(&e.target()).contains(Privilege::InventoryMove) {
                    return not(
                        "forbidden",
                        format!("no inventory.move on {} {}", e.kind.as_str(), e.name),
                    );
                }
                Some(Movable::Yes(true))
            });
            SearchItem {
                folder_path: view.path(view.location(e)),
                item: InventoryItem::from(e),
                movable,
            }
        })
        .collect();
    Ok(SearchResponse {
        revision: snap.revision,
        items,
    })
}

/// 볼 수 있는 자원을 이름으로 찾는다(종류 섞어, 이름순). `movable_to`를 주면 줄마다 그 폴더로 옮길 수 있는지(`true` 또는
/// 까닭 — 대상·원본의 `inventory.move`, 종류, 이미 거기)를 붙인다. 할당량·전용 CPU는 옮기기(또는 `dry_run`)가 본다.
#[utoipa::path(get, path = "/inventory/search", tag = "folders",
    params(SearchQuery),
    responses((status = 200, body = SearchResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn inventory_search(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(q): Query<SearchQuery>,
) -> Result<Json<SearchResponse>, ApiError> {
    let index = state.authz.index(Subject::from(&principal))?;
    let snap = state.inventory.snapshot().await?;
    Ok(Json(search(&snap, &index, &q)?))
}

// ---- fleet 인벤토리(계획 90-1) ----

/// VM 단계의 이름(`running`·…)
fn phase_name(phase: VmPhase) -> String {
    match serde_json::to_value(phase) {
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}

/// 줄 차례: 노드·네트워크·풀(적다) 다음 VM — 상한에 걸려도 적은 종류가 빠지지 않게
fn kind_rank(k: InventoryKind) -> u8 {
    match k {
        InventoryKind::Node => 0,
        InventoryKind::Network => 1,
        InventoryKind::Pool => 2,
        _ => 3,
    }
}

/// 이 주체에게 보이는 fleet 인벤토리 줄 전부(노드·네트워크·풀·VM 차례, 종류 안에서는 이름 순). 노드는 루트
/// `cluster.read`(경로표)로 보이고, VM·네트워크·풀은 목록 API처럼 볼 수 있는 것만 든다.
pub(crate) fn fleet_rows(snap: &Snapshot, index: &EffectiveIndex) -> Vec<InventoryRow> {
    let view = View::new(snap, index);
    let mut rows: Vec<InventoryRow> = Vec::with_capacity(snap.nodes.len() + snap.items.len());
    rows.extend(snap.nodes.values().map(|n| {
        InventoryRow {
            k: InventoryKind::Node,
            id: n.id,
            name: n.name.clone(),
            folder_path: None,
            labels: n.labels.clone(),
            state: if n.maintenance {
                "maintenance"
            } else if n.online {
                "online"
            } else {
                "offline"
            }
            .into(),
            node: None,
            ips: n.host.iter().cloned().collect(),
            macs: Vec::new(),
            vcpus: Some(n.cpus),
            mem_mib: Some(n.memory_mib),
            pool_kind: None,
            network_kind: None,
            template: false,
            gpu: n.gpu.clone(),
            moving: None,
        }
    }));
    let mut paths: HashMap<Uuid, String> = HashMap::new();
    for e in snap.items.values() {
        let k = match e.kind {
            Kind::Vm => InventoryKind::Vm,
            Kind::Network => InventoryKind::Network,
            Kind::StoragePool => InventoryKind::Pool,
            _ => continue,
        };
        if !view.sees(e) {
            continue;
        }
        let folder_path = view
            .location(e)
            .map(|f| paths.entry(f).or_insert_with(|| view.path(Some(f))).clone());
        let s = &e.summary;
        let state = match k {
            InventoryKind::Vm => phase_name(s.phase.unwrap_or_default()),
            InventoryKind::Pool if s.capacity_bytes.is_none() => "unknown".into(),
            _ => "ok".into(),
        };
        rows.push(InventoryRow {
            k,
            id: e.id,
            name: e.name.clone(),
            folder_path,
            labels: e.fleet.labels.clone(),
            state,
            node: s
                .node
                .and_then(|n| snap.nodes.get(&n))
                .map(|n| n.name.clone()),
            ips: e.fleet.ips.iter().map(ToString::to_string).collect(),
            macs: e.fleet.macs.iter().map(ToString::to_string).collect(),
            vcpus: s.vcpus,
            mem_mib: s.memory_mib.map(u64::from),
            pool_kind: s.kind.clone().filter(|_| k == InventoryKind::Pool),
            network_kind: s.kind.clone().filter(|_| k == InventoryKind::Network),
            template: s.template,
            gpu: e.fleet.gpu.clone(),
            moving: None,
        });
    }
    rows.sort_by(|a, b| {
        (kind_rank(a.k), a.name.as_str(), a.id).cmp(&(kind_rank(b.k), b.name.as_str(), b.id))
    });
    rows
}

/// 줄들의 판: 보이는 줄 전부(상한으로 자르기 전)의 내용 해시. 줄에 드는 칸이 바뀔 때만 바뀌어, 줄에 들지 않는 종류
/// (사용자·Task·백업 등)나 칸(VM 상태의 오류 글 등)이 바뀌어도 그대로다. 주체마다 보이는 줄이 다르므로 grant가 바뀌어도
/// 바뀐다. 같은 빌드면 노드가 달라도 같은 값이다(`DefaultHasher::new`는 고정 열쇠).
pub(crate) fn rows_etag(rows: &[InventoryRow]) -> String {
    let mut h = DefaultHasher::new();
    rows.hash(&mut h);
    format!("v1-{:016x}", h.finish())
}

/// JSON 바이트 수만 세는 쓰개
struct ByteCount(usize);

impl std::io::Write for ByteCount {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// 앞에서부터 `max_rows`줄·`max_bytes`(줄 JSON과 쉼표) 안에 드는 줄만 남긴다. 잘랐으면 참.
fn cap_rows(rows: &mut Vec<InventoryRow>, max_rows: usize, max_bytes: usize) -> bool {
    let mut bytes = 0usize;
    let mut keep = 0usize;
    for row in rows.iter().take(max_rows) {
        let mut n = ByteCount(1);
        if serde_json::to_writer(&mut n, row).is_err() || bytes + n.0 > max_bytes {
            break;
        }
        bytes += n.0;
        keep += 1;
    }
    let truncated = keep < rows.len();
    rows.truncate(keep);
    truncated
}

/// `GET /fleet/inventory`의 답(상한 [`INVENTORY_MAX_ROWS`]줄·[`INVENTORY_MAX_BYTES`])
pub(crate) fn fleet_inventory(snap: &Snapshot, index: &EffectiveIndex) -> FleetInventory {
    let mut rows = fleet_rows(snap, index);
    let etag = rows_etag(&rows);
    let truncated = cap_rows(&mut rows, INVENTORY_MAX_ROWS, INVENTORY_MAX_BYTES);
    FleetInventory {
        etag,
        rows,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use orbivisor_types::auth::Role;
    use orbivisor_types::authz::{GrantSpec, GrantTarget, GroupSpec, PrincipalRef, RoleRef};
    use orbivisor_types::authz_eval::{AuthzSnapshot, FolderNode, UserEntry};
    use serde_json::{Value, json};

    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    /// 결정적인 의사 난수(규모 시험의 자료가 매번 같게)
    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) as usize) % n
        }
    }

    fn folder(fid: Uuid, name: String, kind: FolderKind, parent: Option<Uuid>) -> Folder {
        let mut f: Folder = Resource::new(
            fid.to_string(),
            FolderSpec {
                name,
                kind,
                parent,
                quota: None,
                trusted_hosts: false,
            },
        );
        f.id = fid;
        f
    }

    fn vm_entry(n: u128, folder: Option<Uuid>) -> Entry {
        Entry {
            kind: Kind::Vm,
            id: id(1_000_000 + n),
            name: format!("vm-{n:05}"),
            folder,
            summary: InventorySummary {
                phase: Some(VmPhase::Running),
                vcpus: Some(2),
                memory_mib: Some(2048),
                ..InventorySummary::default()
            },
            fleet: FleetBits::default(),
        }
    }

    /// 폴더 `levels`(맨 위 공간, 그 아래 공간, 그 아래 VM 폴더 — 깊이 6), VM `vms`, grant `grants`(위임 사용자 그룹의
    /// grant 20개 + 다른 사용자들의 것), 사용자 1000·그룹 100. 돌려주는 것: (표, 권한 스냅샷, 위임 사용자, 위임 폴더 하나)
    fn world(
        levels: [usize; 6],
        vms: usize,
        grants: usize,
    ) -> (Snapshot, AuthzSnapshot, Uuid, Uuid) {
        let mut rng = Lcg(83);
        let mut snap = Snapshot {
            revision: 1,
            ..Snapshot::default()
        };
        let mut auth = AuthzSnapshot::default();
        let mut by_level: Vec<Vec<Uuid>> = Vec::new();
        let mut n = 0u128;
        for (depth, count) in levels.iter().enumerate() {
            let mut level = Vec::new();
            for i in 0..*count {
                n += 1;
                let fid = id(n);
                let parent = depth
                    .checked_sub(1)
                    .map(|d| by_level[d][rng.below(by_level[d].len())]);
                let kind = if depth < 2 {
                    FolderKind::Workspace
                } else {
                    FolderKind::Vm
                };
                snap.folders.insert(
                    fid,
                    Arc::new(folder(fid, format!("f{depth}-{i}"), kind, parent)),
                );
                auth.folders.insert(fid, FolderNode { parent, kind });
                level.push(fid);
            }
            by_level.push(level);
        }
        let all: Vec<Uuid> = by_level.iter().flatten().copied().collect();
        for v in 0..vms {
            let f = (rng.below(10) > 0).then(|| all[rng.below(all.len())]);
            let e = vm_entry(v as u128, f);
            snap.items.insert((Kind::Vm, e.id), Arc::new(e));
        }
        for u in 0..1000u128 {
            auth.users.insert(
                id(5_000_000 + u),
                UserEntry {
                    role: Role::None,
                    realm: None,
                    external_groups: vec![],
                },
            );
        }
        for g in 0..100u128 {
            auth.groups.insert(
                id(6_000_000 + g),
                GroupSpec {
                    members: (0..10).map(|m| id(5_000_000 + g * 10 + m)).collect(),
                    ..GroupSpec::default()
                },
            );
        }
        let delegate = id(5_000_000);
        let operator = RoleRef::Builtin {
            role: Role::Operator,
        };
        // 위임 사용자: 그룹 0의 grant 20개(둘째 단계 공간)
        let mut target = None;
        for _ in 0..20 {
            let f = by_level[1][rng.below(by_level[1].len())];
            target.get_or_insert(f);
            auth.grants.push(GrantSpec {
                principal: PrincipalRef::Group { id: id(6_000_000) },
                role: operator,
                target: GrantTarget::Folder { id: f },
                propagate: true,
            });
        }
        for _ in 20..grants {
            auth.grants.push(GrantSpec {
                principal: PrincipalRef::User {
                    id: id(5_000_010 + rng.below(990) as u128),
                },
                role: operator,
                target: GrantTarget::Folder {
                    id: all[rng.below(all.len())],
                },
                propagate: true,
            });
        }
        (snap, auth, delegate, target.unwrap())
    }

    /// 작은 세계에서 개수의 합이 맞다: 루트 VM 트리의 하위 합 = 볼 수 있는 VM 수, 폴더마다 하위 합 ≥ 바로 든 것.
    #[test]
    fn counts_add_up() {
        let (snap, auth, delegate, _) = world([3, 6, 12, 20, 20, 20], 500, 60);
        for user in [delegate, id(5_000_500)] {
            let index = EffectiveIndex::build(&auth, user, None, 1);
            let view = View::new(&snap, &index);
            let seen = snap.items.values().filter(|e| view.sees(e)).count() as u64;
            let counts = count(&snap, &index);
            let root = counts.items.get("root-vm").map_or(0, |c| c.subtree.vm);
            assert_eq!(root, seen);
            for c in counts.items.values() {
                assert!(c.subtree.vm >= c.direct.vm);
                assert!(c.subtree.folder >= c.direct.folder);
            }
            // 볼 수 없는 폴더는 열쇠가 없다.
            for key in counts.items.keys().filter(|k| !k.starts_with("root-")) {
                assert!(view.folders.contains_key(&key.parse().unwrap()), "{key}");
            }
        }
    }

    fn best(runs: usize, mut f: impl FnMut()) -> Duration {
        (0..runs)
            .map(|_| {
                let t = Instant::now();
                f();
                t.elapsed()
            })
            .min()
            .unwrap()
    }

    /// 설계 §8 규모(목표 6): 폴더 1만(깊이 6)·VM 5만·grant 1만에서 위임 사용자의 `counts` < 50 ms, `contents` 100줄
    /// < 30 ms, `search` < 50 ms(릴리스). 폴더 목록 JSON 크기(웹이 받는 것)도 적는다.
    /// `cargo test --release -p orbivisor-api --features scale-it --lib inventory::tests::scale -- --nocapture`
    #[test]
    #[cfg_attr(not(feature = "scale-it"), ignore = "규모 시험(--features scale-it)")]
    fn scale_counts_contents_search() {
        let (snap, auth, delegate, target) = world([10, 40, 200, 1000, 3750, 5000], 50_000, 10_000);
        assert_eq!(snap.folders.len(), 10_000);
        let t = Instant::now();
        let index = EffectiveIndex::build(&auth, delegate, None, 1);
        let build = t.elapsed();
        let admin = EffectiveIndex::build(
            &AuthzSnapshot {
                users: [(
                    id(1),
                    UserEntry {
                        role: Role::Admin,
                        realm: None,
                        external_groups: vec![],
                    },
                )]
                .into(),
                ..auth.clone()
            },
            id(1),
            None,
            1,
        );
        let counts = best(5, || {
            count(&snap, &index);
        });
        let counts_admin = best(5, || {
            count(&snap, &admin);
        });
        let q = |deep: bool| ContentsQuery {
            kinds: None,
            deep,
            q: None,
            sort: None,
            limit: Some(100),
            after: None,
        };
        let folder_page = best(5, || {
            contents(&snap, &index, &target.to_string(), &q(false)).unwrap();
        });
        let deep_page = best(5, || {
            contents(&snap, &index, &target.to_string(), &q(true)).unwrap();
        });
        let root_deep = best(5, || {
            contents(&snap, &index, "root-vm", &q(true)).unwrap();
        });
        let sq = SearchQuery {
            q: Some("vm-1".into()),
            kinds: None,
            movable_to: Some(target.to_string()),
            folder: None,
            limit: Some(50),
        };
        let search_time = best(5, || {
            search(&snap, &index, &sq).unwrap();
        });
        let seen = count(&snap, &index).items["root-vm"].subtree.vm;
        let list = crate::resources::List {
            revision: 1,
            items: snap
                .folders
                .values()
                .map(|f| f.as_ref().clone())
                .collect::<Vec<_>>(),
        };
        let json = serde_json::to_vec(&list).unwrap().len();
        let counts_json = serde_json::to_vec(&count(&snap, &admin)).unwrap().len();
        println!(
            "folders 10000, vms 50000, grants 10000 (delegate sees {seen} VMs)\n\
             index build {build:?}\n\
             counts {counts:?} (admin {counts_admin:?}, admin JSON {counts_json} bytes)\n\
             contents page {folder_page:?}, deep {deep_page:?}, root-vm deep {root_deep:?}\n\
             search {search_time:?}\n\
             GET /folders JSON {json} bytes"
        );
        assert!(counts < Duration::from_millis(50), "counts {counts:?}");
        assert!(
            folder_page < Duration::from_millis(30),
            "contents {folder_page:?}"
        );
        assert!(
            search_time < Duration::from_millis(50),
            "search {search_time:?}"
        );
    }

    // ---- fleet 인벤토리(계획 90-1) ----

    fn raw(kind_id: u128, name: &str, revision: u64, spec: Value, status: Value) -> RawResource {
        Resource {
            id: id(kind_id),
            name: name.into(),
            revision,
            labels: [("env".to_string(), "prod".to_string())].into(),
            spec,
            status,
        }
    }

    fn put(snap: &mut Snapshot, kind: Kind, resource: RawResource) {
        snap.apply(WatchEvent::Put { kind, resource });
    }

    /// 종류 넷(노드·네트워크·풀·VM)이 저장된 리소스에서 줄로: 노드 이름·IP·MAC·상태, 차례(노드·네트워크·풀·VM)
    fn fleet_world() -> Snapshot {
        let mut snap = Snapshot::default();
        put(
            &mut snap,
            Kind::Node,
            raw(
                1,
                "n1",
                1,
                json!({ "address": "10.0.0.1:8006", "maintenance": false, "witness": false }),
                json!({ "online": true, "cpus": 8, "memory_mib": 16384 }),
            ),
        );
        put(
            &mut snap,
            Kind::Network,
            raw(2, "lan", 2, json!({ "bridge": "vmbr0" }), json!({})),
        );
        put(
            &mut snap,
            Kind::StoragePool,
            raw(
                3,
                "local",
                3,
                json!({ "backend": { "kind": "dir", "path": "/var/lib/x" } }),
                json!({ "total_bytes": 100, "available_bytes": 40 }),
            ),
        );
        put(
            &mut snap,
            Kind::Vm,
            raw(
                4,
                "web",
                4,
                json!({ "cpu": { "cores": 2 }, "memory_mib": 1024, "machine": "virt", "disks": [],
                        "nics": [{ "network": "lan", "model": "virtio", "mac": "52:54:00:00:00:01",
                                   "ips": ["10.1.0.5"] }] }),
                json!({ "phase": "running", "node": id(1) }),
            ),
        );
        snap
    }

    fn admin_index() -> EffectiveIndex {
        let auth = AuthzSnapshot {
            users: [(
                id(9),
                UserEntry {
                    role: Role::Admin,
                    realm: None,
                    external_groups: vec![],
                },
            )]
            .into(),
            ..AuthzSnapshot::default()
        };
        EffectiveIndex::build(&auth, id(9), None, 1)
    }

    #[test]
    fn fleet_rows_from_the_table() {
        let snap = fleet_world();
        let rows = fleet_rows(&snap, &admin_index());
        let kinds: Vec<InventoryKind> = rows.iter().map(|r| r.k).collect();
        assert_eq!(
            kinds,
            [
                InventoryKind::Node,
                InventoryKind::Network,
                InventoryKind::Pool,
                InventoryKind::Vm
            ]
        );
        let node = &rows[0];
        assert_eq!(
            (
                node.state.as_str(),
                node.ips.clone(),
                node.vcpus,
                node.mem_mib
            ),
            ("online", vec!["10.0.0.1".to_string()], Some(8), Some(16384))
        );
        assert_eq!(rows[1].network_kind.as_deref(), Some("bridge"));
        assert_eq!(
            (rows[2].pool_kind.as_deref(), rows[2].state.as_str()),
            (Some("dir"), "ok")
        );
        let vm = &rows[3];
        assert_eq!(vm.state, "running");
        assert_eq!(vm.node.as_deref(), Some("n1"));
        assert_eq!(vm.ips, ["10.1.0.5"]);
        assert_eq!(vm.macs, ["52:54:00:00:00:01"]);
        assert_eq!((vm.vcpus, vm.mem_mib), (Some(2), Some(1024)));
        assert_eq!(vm.labels["env"], "prod");
        assert_eq!(vm.folder_path, None);
        assert_eq!(vm.moving, None);
        assert_eq!((node.gpu.as_deref(), vm.gpu.as_deref()), (None, None));
        // 볼 수 없으면 VM·네트워크·풀은 빠지고 노드만 남는다(노드는 경로표의 루트 `cluster.read`로 본다).
        let nobody = EffectiveIndex::build(&AuthzSnapshot::default(), id(10), None, 1);
        let seen: Vec<InventoryKind> = fleet_rows(&snap, &nobody).iter().map(|r| r.k).collect();
        assert_eq!(seen, [InventoryKind::Node]);
    }

    /// GPU 글(계획 94 — 웹 VM 목록 GPU 열·노드 GPU 칩과 같은 글): VM은 청구마다(개수 1은 숫자 없이, 프로필이 없으면 풀),
    /// 노드는 모델마다 장치 수(회사 이름을 뗀 앞 두 낱말, VF는 세지 않음)와 MIG.
    #[test]
    fn fleet_rows_carry_gpu_text() {
        let mut snap = fleet_world();
        let dev = |address: &str, model: &str, extra: serde_json::Value| {
            let mut d = json!({ "address": address, "vendor_id": "10de", "device_id": "20b5", "vendor": "nvidia",
                                "model": model, "isolation": { "state": "isolated" } });
            d.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            d
        };
        put(
            &mut snap,
            Kind::Node,
            raw(
                1,
                "n1",
                5,
                json!({ "address": "10.0.0.1:8006", "maintenance": false, "witness": false }),
                json!({ "online": true, "cpus": 8, "memory_mib": 16384, "gpus": { "devices": [
                    dev("0000:41:00.0", "NVIDIA A100 80GB PCIe", json!({ "mig": { "enabled": true } })),
                    dev("0000:42:00.0", "NVIDIA A100 80GB PCIe", json!({})),
                    dev("0000:43:00.0", "", json!({})),
                    dev("0000:42:00.4", "NVIDIA A100 80GB PCIe", json!({ "vf_of": "0000:42:00.0" })),
                ] } }),
            ),
        );
        put(
            &mut snap,
            Kind::Vm,
            raw(
                4,
                "web",
                6,
                json!({ "cpu": { "cores": 2 }, "memory_mib": 1024, "machine": "virt", "disks": [], "nics": [],
                        "gpus": [{ "pool": "a100", "profile": "1g.10gb", "count": 2 }, { "pool": "l40" }] }),
                json!({ "phase": "stopped" }),
            ),
        );
        let rows = fleet_rows(&snap, &admin_index());
        assert_eq!(rows[0].gpu.as_deref(), Some("2× A100 80GB · 1× 20b5 · MIG"));
        assert_eq!(rows[3].gpu.as_deref(), Some("2× 1g.10gb, l40"));
    }

    /// 판은 줄에 드는 것이 바뀔 때만 바뀐다: 관계없는 종류(Task)·줄에 들지 않는 칸(VM 오류 글)은 그대로, VM 단계·노드
    /// 온라인은 바뀜.
    #[test]
    fn fleet_etag_follows_rows_only() {
        let admin = admin_index();
        let mut snap = fleet_world();
        let etag = |s: &Snapshot| rows_etag(&fleet_rows(s, &admin));
        let first = etag(&snap);
        assert_eq!(first, etag(&fleet_world()), "same rows, same etag");
        put(
            &mut snap,
            Kind::Task,
            raw(50, "t", 10, json!({ "op": "x" }), json!({})),
        );
        let vm_spec = json!({ "cpu": { "cores": 2 }, "memory_mib": 1024, "machine": "virt", "disks": [],
                              "nics": [{ "network": "lan", "model": "virtio", "mac": "52:54:00:00:00:01",
                                         "ips": ["10.1.0.5"] }] });
        put(
            &mut snap,
            Kind::Vm,
            raw(
                4,
                "web",
                11,
                vm_spec.clone(),
                json!({ "phase": "running", "node": id(1), "last_error": "old" }),
            ),
        );
        assert_eq!(etag(&snap), first);
        put(
            &mut snap,
            Kind::Vm,
            raw(
                4,
                "web",
                12,
                vm_spec,
                json!({ "phase": "stopped", "node": id(1) }),
            ),
        );
        let stopped = etag(&snap);
        assert_ne!(stopped, first);
        put(
            &mut snap,
            Kind::Node,
            raw(
                1,
                "n1",
                13,
                json!({ "address": "10.0.0.1:8006", "maintenance": false, "witness": false }),
                json!({ "online": false, "cpus": 8, "memory_mib": 16384 }),
            ),
        );
        assert_ne!(etag(&snap), stopped);
    }

    /// 상한: 줄 수나 바이트를 넘으면 앞쪽만 남고 `truncated`
    #[test]
    fn fleet_rows_are_capped() {
        let (snap, ..) = world([1, 1, 1, 1, 1, 1], 50, 0);
        let rows = fleet_rows(&snap, &admin_index());
        assert_eq!(rows.len(), 50);
        let mut by_rows = rows.clone();
        assert!(cap_rows(&mut by_rows, 10, usize::MAX));
        assert_eq!(by_rows, rows[..10]);
        let one = serde_json::to_vec(&rows[0]).unwrap().len() + 1;
        let mut by_bytes = rows.clone();
        assert!(cap_rows(&mut by_bytes, usize::MAX, one * 3 + one / 2));
        assert_eq!(by_bytes.len(), 3);
        let mut all = rows.clone();
        assert!(!cap_rows(&mut all, INVENTORY_MAX_ROWS, INVENTORY_MAX_BYTES));
        assert_eq!(all.len(), 50);
    }

    /// 설계 §5.5: VM 5,000대(+ 노드 64)에서 인벤토리 답(줄 + 판 + 상한)과 요약의 판 셈이 요청당 20 ms 안(릴리스·디버그
    /// 모두 — 디버그는 넉넉히 다섯 배).
    #[test]
    fn fleet_inventory_is_cheap_at_5000_vms() {
        let (mut snap, ..) = world([10, 20, 40, 40, 40, 40], 5_000, 0);
        for n in 0..64u128 {
            snap.nodes.insert(
                id(9_000_000 + n),
                Arc::new(NodeEntry {
                    id: id(9_000_000 + n),
                    name: format!("node-{n:02}"),
                    labels: BTreeMap::new(),
                    online: true,
                    maintenance: false,
                    host: Some(format!("10.0.0.{n}")),
                    cpus: 64,
                    memory_mib: 512 * 1024,
                    gpu: None,
                }),
            );
        }
        let admin = admin_index();
        let inventory = best(5, || {
            let inv = fleet_inventory(&snap, &admin);
            assert_eq!(inv.rows.len(), 5_064);
            assert!(!inv.truncated);
        });
        let summary_etag = best(5, || {
            rows_etag(&fleet_rows(&snap, &admin));
        });
        // 디버그 빌드는 느린 CI 러너(macOS)에서 100 ms를 넘은 적이 있다(110.8 ms) — 디버그 한도만 넉넉히
        let limit = if cfg!(debug_assertions) { 200 } else { 20 };
        println!("fleet inventory {inventory:?}, summary etag {summary_etag:?}");
        assert!(
            inventory < Duration::from_millis(limit),
            "inventory {inventory:?}"
        );
        assert!(
            summary_etag < Duration::from_millis(limit),
            "etag {summary_etag:?}"
        );
    }
}
