//! 허브 쪽 fleet 수집(계획 90-2 — 설계 §5.2·§5.3·§5.6): 리더의 [`FleetCollector`](`RemotePoller`가 돌린다)가 원격마다 요약을
//! `summary_interval`(기본 15초)마다 읽고, 요약의 `inventory_etag`가 바뀌었거나 5분이 지났으면 인벤토리를 조건부로(`If-None-Match`,
//! gzip) 읽어 리더 메모리 [`FleetCache`]에 둔다. 동시 8, 원격마다 10초, 실패하면 지수 물러섬(최대 2분). 원격의 `RemoteStatus`는
//! 요약에서 셈해 바뀔 때만 적는다(기존 `/remotes` 화면·CLI가 그대로 돈다).
//!
//! 원격이 `GET /cluster/features`(처음과 1시간마다)에 `fleet-view`를 알리지 않으면(그 끝점이 없는 계획 88 전 원격도) `limited`:
//! 지금처럼 `/cluster`·`/nodes`·`/vms`로 요약 숫자와 VM·노드 줄만(`[remotes] interval` 30초, VM 2,000대 상한). 원격이 토큰을
//! 거절하면(401·403) `unauthorized`.
//!
//! 캐시는 Raft에 넣지 않는다. 상한(`[fleet] cache_mib`, 기본 128 MiB)을 넘으면 큰 원격부터 인벤토리를 버리고(요약만) 리더는
//! 1분마다 `{data_dir}/fleet-cache.json`(0600, 판 1 — 모르는 판은 버림)에 써 두며, 새 리더는 시작할 때 그것을 읽는다(나이는
//! 받은 시각으로 재므로 옛 값은 `stale`). 리더가 아닌 API 노드는 피어 RPC `ReadFleet`([`FleetCacheSource`])으로 묻는다.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use orbivisor_cluster::Cluster;
use orbivisor_peer::{ReadFleetReply, ReadFleetRequest};
use orbivisor_types::fleet::{
    FleetAlertCounts, FleetCapacity, FleetCluster, FleetClusterInfo, FleetClusterPage,
    FleetFreshness, FleetHa, FleetHaState, FleetHitCluster, FleetIncomplete, FleetIncompleteReason,
    FleetInventory, FleetNodeAlerts, FleetNodeRole, FleetNodeTile, FleetSearchResult, FleetSummary,
    FleetVmCounts, InventoryKind, InventoryRow,
};
use orbivisor_types::node::FLEET_VIEW;
use orbivisor_types::remote::{NodeCounts, Remote, RemoteSpec, RemoteStatus, VmCounts};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::time::Instant;
use uuid::Uuid;

use crate::fleet_search::{self, Indexed, Query};
use crate::remote_client::{Conditional, RemoteClient, RemoteError};
use crate::state::AppState;

/// 원격 하나를 읽는 시간 제한(요약과 인벤토리 함께)
pub(crate) const COLLECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 옛 원격(`limited`)에서 읽는 VM 수 상한
pub(crate) const LIMITED_MAX_VMS: usize = 2000;
/// 캐시 파일의 판. 모르는 판이면 버린다.
pub(crate) const CACHE_FILE_VERSION: u32 = 1;
/// 리더가 아닌 API 노드가 `ReadFleet` 답을 다시 묻지 않는 시간
const READ_CACHE: Duration = Duration::from_secs(5);
/// API 노드가 들고 있는 `ReadFleet` 답 수 상한
const READ_CACHE_ENTRIES: usize = 256;

/// 원격 수집 설정(`RemotePoller`가 받는다 — opld `[remotes]`·`[fleet]`)
#[derive(Debug, Clone)]
pub struct RemotePollerConfig {
    /// 모을 때가 됐는지 확인하는 간격
    pub tick: Duration,
    /// 옛 원격(`limited`)을 통째로 읽는 간격(`[remotes] interval`)
    pub interval: Duration,
    /// `fleet-view` 원격의 요약 간격(`[fleet] summary_interval`)
    pub summary_interval: Duration,
    /// 요약의 판이 그대로여도 인벤토리를 다시(조건부로) 읽는 간격
    pub inventory_max_age: Duration,
    /// 원격의 기능을 다시 읽는 간격
    pub features_max_age: Duration,
    /// 동시에 읽는 원격 수
    pub concurrency: usize,
    /// 실패한 원격을 다시 읽기까지의 물러섬 상한
    pub backoff_max: Duration,
    /// 캐시 상한(바이트, `[fleet] cache_mib`)
    pub cache_bytes: usize,
    /// 캐시 파일(`{data_dir}/fleet-cache.json`). 없으면 쓰지도 읽지도 않는다.
    pub cache_file: Option<PathBuf>,
    /// 캐시 파일을 쓰는 간격
    pub cache_write_every: Duration,
}

impl Default for RemotePollerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(5),
            interval: Duration::from_secs(30),
            summary_interval: Duration::from_secs(15),
            inventory_max_age: Duration::from_secs(300),
            features_max_age: Duration::from_secs(3600),
            concurrency: 8,
            backoff_max: Duration::from_secs(120),
            cache_bytes: 128 << 20,
            cache_file: None,
            cache_write_every: Duration::from_secs(60),
        }
    }
}

/// 마지막으로 읽은 길
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    /// `GET /fleet/summary`·`/fleet/inventory`
    Full,
    /// 옛 원격 — `/cluster`·`/nodes`·`/vms`
    Limited,
}

/// 마지막 시도의 실패
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Failure {
    Unreachable,
    /// 401·403
    Unauthorized,
}

/// 원격 하나의 캐시 칸
#[derive(Debug, Default, Clone)]
pub(crate) struct Entry {
    pub remote: String,
    pub summary: Option<FleetSummary>,
    /// 마지막으로 성공한 길(한 번도 못 읽었으면 없음)
    pub mode: Option<Mode>,
    /// 요약을 받은 때(유닉스 ms, 허브의 시계)
    pub fetched_at: Option<i64>,
    pub inventory: Option<Arc<Indexed>>,
    pub inventory_etag: Option<String>,
    pub inventory_at: Option<i64>,
    /// 원격이 상한으로 잘랐다
    pub inventory_truncated: bool,
    /// 캐시 상한으로 버렸다
    pub inventory_dropped: bool,
    pub failure: Option<Failure>,
    pub error: Option<String>,
    // 아래는 메모리에만(파일에 없음)
    /// 잇단 실패 수(물러섬)
    failures: u32,
    /// 다음에 읽을 때
    next_at: Option<Instant>,
    /// `fleet-view`를 아는지(없으면 아직 모름)와 그것을 읽은 때
    fleet_view: Option<bool>,
    features_at: Option<Instant>,
    /// 인벤토리를 마지막으로 확인한 때(304 포함)
    inventory_checked: Option<Instant>,
}

/// 신선함: 마지막 시도가 실패했으면 `unauthorized`·`unreachable`, 아니면 받은 지 `2 × 간격` 안이면 `fresh`(옛 원격은
/// `limited`), 그보다 오래됐거나 아직 못 읽었으면 `stale`.
pub(crate) fn freshness(
    e: &Entry,
    now_ms: i64,
    summary_interval: Duration,
    interval: Duration,
) -> FleetFreshness {
    match e.failure {
        Some(Failure::Unauthorized) => return FleetFreshness::Unauthorized,
        Some(Failure::Unreachable) => return FleetFreshness::Unreachable,
        None => {}
    }
    let age = |every: Duration| {
        e.fetched_at
            .is_some_and(|at| now_ms.saturating_sub(at) <= 2 * every.as_millis() as i64)
    };
    match e.mode {
        Some(Mode::Full) if age(summary_interval) => FleetFreshness::Fresh,
        Some(Mode::Limited) if age(interval) => FleetFreshness::Limited,
        _ => FleetFreshness::Stale,
    }
}

/// 한 번 읽은 결과
#[derive(Debug)]
pub(crate) enum Outcome {
    Full {
        summary: FleetSummary,
        inventory: InventoryRead,
        /// 이번에 기능을 읽었으면 `fleet-view`를 아는지
        fleet_view: Option<bool>,
    },
    Limited {
        summary: FleetSummary,
        rows: Vec<InventoryRow>,
        truncated: bool,
        fleet_view: Option<bool>,
    },
    Failed {
        failure: Failure,
        error: String,
    },
}

/// 인벤토리를 읽은 결과
#[derive(Debug)]
pub(crate) enum InventoryRead {
    /// 읽지 않았다(판 그대로, 5분 안)
    Skipped,
    /// 304
    NotModified,
    Changed(FleetInventory),
}

/// 읽기 전에 캐시에서 보는 것
#[derive(Debug, Clone, Default)]
pub(crate) struct Prev {
    pub fleet_view: Option<bool>,
    pub features_due: bool,
    pub inventory_etag: Option<String>,
    pub inventory_due: bool,
}

fn failed(e: &RemoteError) -> Outcome {
    let failure = match e {
        RemoteError::Status(401 | 403, _) => Failure::Unauthorized,
        _ => Failure::Unreachable,
    };
    Outcome::Failed {
        failure,
        error: e.to_string(),
    }
}

#[derive(Deserialize)]
struct Features {
    #[serde(default)]
    features: Vec<String>,
}

/// 원격 하나를 읽는다(시간 제한은 부르는 쪽).
pub(crate) async fn poll(client: &RemoteClient, prev: &Prev) -> Outcome {
    let checked = if prev.features_due || prev.fleet_view.is_none() {
        match client.get_json::<Features>("/cluster/features").await {
            Ok(f) => Some(f.features.iter().any(|f| f == FLEET_VIEW)),
            // 계획 88 전 원격은 기능 끝점이 없다.
            Err(RemoteError::Status(404, _)) => Some(false),
            Err(e) => return failed(&e),
        }
    } else {
        None
    };
    if !checked.or(prev.fleet_view).unwrap_or(false) {
        return match limited(client).await {
            Ok((summary, rows, truncated)) => Outcome::Limited {
                summary,
                rows,
                truncated,
                fleet_view: checked,
            },
            Err(e) => failed(&e),
        };
    }
    let summary: FleetSummary = match client.get_json("/fleet/summary").await {
        Ok(s) => s,
        Err(e) => return failed(&e),
    };
    let stale = prev.inventory_etag.as_deref() != Some(summary.inventory_etag.as_str());
    let inventory = if stale || prev.inventory_due {
        match client
            .get_conditional::<FleetInventory>("/fleet/inventory", prev.inventory_etag.as_deref())
            .await
        {
            Ok(Conditional::NotModified) => InventoryRead::NotModified,
            Ok(Conditional::Changed { value, .. }) => InventoryRead::Changed(value),
            Err(e) => return failed(&e),
        }
    } else {
        InventoryRead::Skipped
    };
    Outcome::Full {
        summary,
        inventory,
        fleet_view: checked,
    }
}

// ---- 옛 원격(limited): `/cluster`·`/nodes`·`/vms`에서 필요한 칸만 읽는다(원격의 판이 달라도 읽히게) ----

#[derive(Deserialize)]
struct Items<T> {
    items: Vec<T>,
}

#[derive(Deserialize)]
struct ClusterName {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct RemoteNode {
    #[serde(default)]
    id: Uuid,
    #[serde(default)]
    name: String,
    #[serde(default)]
    labels: BTreeMap<String, String>,
    #[serde(default)]
    spec: RemoteNodeSpec,
    #[serde(default)]
    status: RemoteNodeStatus,
}

#[derive(Default, Deserialize)]
struct RemoteNodeSpec {
    #[serde(default)]
    witness: bool,
    #[serde(default)]
    maintenance: bool,
}

#[derive(Default, Deserialize)]
struct RemoteNodeStatus {
    #[serde(default)]
    online: bool,
    #[serde(default)]
    cpus: u64,
    #[serde(default)]
    memory_mib: u64,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    features: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct RemoteVm {
    #[serde(default)]
    id: Uuid,
    #[serde(default)]
    name: String,
    #[serde(default)]
    labels: BTreeMap<String, String>,
    #[serde(default)]
    spec: RemoteVmSpec,
    #[serde(default)]
    status: RemoteVmStatus,
}

#[derive(Default, Deserialize)]
struct RemoteVmSpec {
    #[serde(default)]
    cpu: RemoteCpu,
    #[serde(default)]
    memory_mib: u64,
    #[serde(default)]
    node: Option<Uuid>,
    #[serde(default)]
    template: bool,
    #[serde(default)]
    nics: Vec<RemoteNic>,
}

#[derive(Default, Deserialize)]
struct RemoteCpu {
    #[serde(default)]
    sockets: u32,
    #[serde(default)]
    cores: u32,
}

#[derive(Default, Deserialize)]
struct RemoteNic {
    #[serde(default)]
    mac: Option<String>,
}

#[derive(Default, Deserialize)]
struct RemoteVmStatus {
    #[serde(default)]
    phase: String,
    #[serde(default)]
    node: Option<Uuid>,
}

async fn limited(
    client: &RemoteClient,
) -> Result<(FleetSummary, Vec<InventoryRow>, bool), RemoteError> {
    let cluster: ClusterName = client.get_json("/cluster").await?;
    let nodes: Items<RemoteNode> = client.get_json("/nodes").await?;
    // VM 목록은 클 수 있어 gzip·16 MiB 길로 읽는다.
    let vms: Items<RemoteVm> = match client.get_conditional("/vms", None).await? {
        Conditional::Changed { value, .. } => value,
        Conditional::NotModified => Items { items: vec![] },
    };
    let (summary, rows, truncated) = limited_summary(cluster.name, nodes.items, vms.items);
    Ok((summary, rows, truncated))
}

/// 옛 원격의 목록에서 요약(아는 칸만 — 클러스터 id는 nil, 경보·HA는 모름)과 VM·노드 줄. VM은 2,000대까지(넘으면 잘렸다).
pub(crate) fn limited_summary(
    cluster_name: String,
    nodes: Vec<RemoteNode>,
    mut vms: Vec<RemoteVm>,
) -> (FleetSummary, Vec<InventoryRow>, bool) {
    vms.sort_by(|a, b| a.name.cmp(&b.name));
    let truncated = vms.len() > LIMITED_MAX_VMS;
    vms.truncate(LIMITED_MAX_VMS);
    let versions: Vec<&str> = nodes
        .iter()
        .filter_map(|n| n.status.version.as_deref())
        .collect();
    let min_version = versions
        .iter()
        .copied()
        .min_by(|a, b| orbivisor_types::version::compare(a, b))
        .map(str::to_string);
    let upgrading = versions.len() < nodes.len()
        || versions
            .iter()
            .any(|v| orbivisor_types::version::compare(v, versions[0]).is_ne());
    let mut features: Vec<String> = nodes
        .first()
        .map(|n| n.status.features.clone())
        .unwrap_or_default();
    features.retain(|f| nodes.iter().all(|n| n.status.features.contains(f)));
    features.sort();
    features.dedup();
    let node_name = |id: Option<Uuid>| {
        id.and_then(|id| nodes.iter().find(|n| n.id == id))
            .map(|n| n.name.clone())
    };
    let vcpus = |v: &RemoteVm| v.spec.cpu.sockets.max(1) * v.spec.cpu.cores.max(1);
    let running = |v: &&RemoteVm| matches!(v.status.phase.as_str(), "running" | "migrating");
    let mut counts = FleetVmCounts::default();
    let mut capacity = FleetCapacity::default();
    for v in vms.iter().filter(|v| !v.spec.template) {
        counts.total += 1;
        match v.status.phase.as_str() {
            "running" => counts.running += 1,
            "migrating" => counts.migrating += 1,
            _ => {}
        }
        capacity.vcpus_alloc += u64::from(vcpus(v));
        capacity.mem_alloc_mib += v.spec.memory_mib;
    }
    let mut tiles: Vec<FleetNodeTile> = nodes
        .iter()
        .map(|n| FleetNodeTile {
            id: n.id,
            name: n.name.clone(),
            online: n.status.online,
            maintenance: n.spec.maintenance,
            role: if n.spec.witness {
                FleetNodeRole::Witness
            } else {
                FleetNodeRole::Voter
            },
            cpu_pct: None,
            mem_used_mib: None,
            mem_total_mib: n.status.memory_mib,
            vms_running: vms
                .iter()
                .filter(running)
                .filter(|v| v.status.node.or(v.spec.node) == Some(n.id))
                .count() as u32,
            alerts: FleetNodeAlerts::default(),
        })
        .collect();
    tiles.sort_by(|a, b| a.name.cmp(&b.name));
    for n in nodes.iter().filter(|n| !n.spec.witness) {
        capacity.vcpus_total += n.status.cpus;
        capacity.mem_total_mib += n.status.memory_mib;
    }
    let mut rows: Vec<InventoryRow> = nodes
        .iter()
        .map(|n| InventoryRow {
            k: InventoryKind::Node,
            id: n.id,
            name: n.name.clone(),
            folder_path: None,
            labels: n.labels.clone(),
            state: if n.spec.maintenance {
                "maintenance"
            } else if n.status.online {
                "online"
            } else {
                "offline"
            }
            .into(),
            node: None,
            ips: vec![],
            macs: vec![],
            vcpus: u32::try_from(n.status.cpus).ok(),
            mem_mib: Some(n.status.memory_mib),
            pool_kind: None,
            network_kind: None,
            template: false,
            gpu: None,
            moving: None,
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows.extend(vms.iter().map(|v| InventoryRow {
        k: InventoryKind::Vm,
        id: v.id,
        name: v.name.clone(),
        folder_path: None,
        labels: v.labels.clone(),
        state: v.status.phase.clone(),
        node: node_name(v.status.node.or(v.spec.node)),
        ips: vec![],
        macs: v.spec.nics.iter().filter_map(|n| n.mac.clone()).collect(),
        vcpus: Some(vcpus(v)),
        mem_mib: Some(v.spec.memory_mib),
        pool_kind: None,
        network_kind: None,
        template: v.spec.template,
        gpu: None,
        moving: None,
    }));
    let summary = FleetSummary {
        cluster: FleetClusterInfo {
            name: cluster_name,
            id: Uuid::nil(),
            version: min_version.clone().unwrap_or_default(),
            min_version,
            features,
            fleet_protocol: 0,
        },
        revision: 0,
        inventory_etag: crate::inventory::rows_etag(&rows),
        nodes: tiles,
        vms: counts,
        alerts: FleetAlertCounts::default(),
        capacity,
        ha: FleetHa {
            state: FleetHaState::Other,
            protected_vms: 0,
        },
        upgrading,
        generated_at: now_ms(),
    };
    (summary, rows, truncated)
}

/// 요약에서 `RemoteStatus`: 노드 수·메모리는 위트니스를 빼고, 버전은 가장 낮은 것, CPU는 용량의 스레드 합(`fleet-view`
/// 원격은 온라인 노드만 — `GET /capacity`와 같은 셈)
pub(crate) fn status_of(summary: &FleetSummary) -> RemoteStatus {
    let hosts: Vec<&FleetNodeTile> = summary
        .nodes
        .iter()
        .filter(|n| n.role != FleetNodeRole::Witness)
        .collect();
    RemoteStatus {
        reachable: true,
        checked_at: None,
        error: None,
        cluster_name: Some(summary.cluster.name.clone()),
        version: summary
            .cluster
            .min_version
            .clone()
            .or_else(|| Some(summary.cluster.version.clone()).filter(|v| !v.is_empty())),
        nodes: Some(NodeCounts {
            total: hosts.len() as u64,
            online: hosts.iter().filter(|n| n.online).count() as u64,
        }),
        vms: Some(VmCounts {
            total: summary.vms.total,
            running: summary.vms.running,
        }),
        cpus: Some(summary.capacity.vcpus_total),
        memory_gib: Some(hosts.iter().map(|n| n.mem_total_mib).sum::<u64>() / 1024),
        token: None,
    }
}

/// 한 번 읽은 결과의 `RemoteStatus`(`checked_at`은 비운다)
pub(crate) fn outcome_status(outcome: &Outcome) -> RemoteStatus {
    match outcome {
        Outcome::Full { summary, .. } | Outcome::Limited { summary, .. } => status_of(summary),
        Outcome::Failed { error, .. } => RemoteStatus {
            reachable: false,
            error: Some(error.clone()),
            ..RemoteStatus::default()
        },
    }
}

/// 저장한 CA로 연결해 원격 하나를 읽는다(10초 제한).
pub(crate) async fn poll_remote(remote: &Remote, prev: &Prev) -> Outcome {
    let work = async {
        match RemoteClient::new(&remote.spec.url, &remote.spec.ca_pem, &remote.spec.token) {
            Ok(client) => poll(&client, prev).await,
            Err(e) => failed(&e),
        }
    };
    tokio::time::timeout(COLLECT_TIMEOUT, work)
        .await
        .unwrap_or_else(|_| Outcome::Failed {
            failure: Failure::Unreachable,
            error: "cannot reach the remote cluster: timed out collecting the status".into(),
        })
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// 리더 메모리의 fleet 캐시(원격 id → 칸)와, 리더가 아닌 API 노드의 `ReadFleet` 답 5초 캐시
pub struct FleetCache {
    entries: Mutex<BTreeMap<Uuid, Entry>>,
    /// 신선함을 셀 간격(요약, 옛 원격) — 수집기가 설정에서 넣는다
    intervals: Mutex<(Duration, Duration)>,
    reads: Mutex<HashMap<String, (Instant, ReadFleetReply)>>,
}

impl Default for FleetCache {
    fn default() -> Self {
        let c = RemotePollerConfig::default();
        Self {
            entries: Mutex::default(),
            intervals: Mutex::new((c.summary_interval, c.interval)),
            reads: Mutex::default(),
        }
    }
}

impl std::fmt::Debug for FleetCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FleetCache").finish_non_exhaustive()
    }
}

/// 캐시 파일의 칸(읽기)
#[derive(Serialize, Deserialize)]
struct FileEntry {
    id: Uuid,
    remote: String,
    #[serde(default)]
    summary: Option<FleetSummary>,
    #[serde(default)]
    mode: Option<Mode>,
    #[serde(default)]
    fetched_at: Option<i64>,
    #[serde(default)]
    inventory: Option<Vec<InventoryRow>>,
    #[serde(default)]
    inventory_etag: Option<String>,
    #[serde(default)]
    inventory_at: Option<i64>,
    #[serde(default)]
    inventory_truncated: bool,
    #[serde(default)]
    failure: Option<Failure>,
    #[serde(default)]
    error: Option<String>,
}

/// 캐시 파일의 칸(쓰기 — 줄을 베끼지 않게 빌림)
#[derive(Serialize)]
struct FileEntryRef<'a> {
    id: Uuid,
    remote: &'a str,
    summary: &'a Option<FleetSummary>,
    mode: Option<Mode>,
    fetched_at: Option<i64>,
    inventory: Option<&'a [InventoryRow]>,
    inventory_etag: &'a Option<String>,
    inventory_at: Option<i64>,
    inventory_truncated: bool,
    failure: Option<Failure>,
    error: &'a Option<String>,
}

#[derive(Deserialize)]
struct CacheFile {
    version: u32,
    #[serde(default)]
    clusters: Vec<FileEntry>,
}

#[derive(Serialize)]
struct CacheFileRef<'a> {
    version: u32,
    written_at: i64,
    clusters: Vec<FileEntryRef<'a>>,
}

impl FleetCache {
    pub(crate) fn set_intervals(&self, summary_interval: Duration, interval: Duration) {
        *self.intervals.lock().unwrap() = (summary_interval, interval);
    }

    fn intervals(&self) -> (Duration, Duration) {
        *self.intervals.lock().unwrap()
    }

    /// 칸을 비운다(리더가 아니게 됨).
    pub(crate) fn clear(&self) {
        self.entries.lock().unwrap().clear();
    }

    /// 들고 있는 값의 메모리 꼴 어림(바이트 — 상한과 같은 셈)
    pub fn approx_bytes(&self) -> usize {
        self.entries.lock().unwrap().values().map(entry_bytes).sum()
    }

    /// 칸 하나(시험)
    #[cfg(test)]
    pub(crate) fn entry(&self, id: Uuid) -> Option<Entry> {
        self.entries.lock().unwrap().get(&id).cloned()
    }

    /// 지금 원격들만 남기고 이름을 맞춘다.
    fn retain(&self, remotes: &[Remote]) {
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|id, _| remotes.iter().any(|r| r.id == *id));
        for r in remotes {
            entries.entry(r.id).or_default().remote = r.name.clone();
        }
    }

    /// 지금 읽을 원격과 그 [`Prev`]
    fn due(
        &self,
        remotes: Vec<Remote>,
        now: Instant,
        cfg: &RemotePollerConfig,
    ) -> Vec<(Remote, Prev)> {
        let entries = self.entries.lock().unwrap();
        remotes
            .into_iter()
            .filter_map(|r| {
                let e = entries.get(&r.id);
                if e.and_then(|e| e.next_at).is_some_and(|at| now < at) {
                    return None;
                }
                let prev = e.map_or_else(
                    || Prev {
                        features_due: true,
                        inventory_due: true,
                        ..Prev::default()
                    },
                    |e| Prev {
                        fleet_view: e.fleet_view,
                        features_due: e
                            .features_at
                            .is_none_or(|at| now.duration_since(at) >= cfg.features_max_age),
                        inventory_etag: e.inventory_etag.clone(),
                        inventory_due: (e.inventory.is_none() && !e.inventory_dropped)
                            || e.inventory_checked
                                .is_none_or(|at| now.duration_since(at) >= cfg.inventory_max_age),
                    },
                );
                Some((r, prev))
            })
            .collect()
    }

    /// 읽은 결과를 칸에 넣고 다음에 읽을 때를 정한다.
    pub(crate) fn apply(
        &self,
        id: Uuid,
        name: &str,
        outcome: Outcome,
        now: Instant,
        cfg: &RemotePollerConfig,
    ) {
        let at = now_ms();
        let mut entries = self.entries.lock().unwrap();
        let e = entries.entry(id).or_default();
        e.remote = name.to_string();
        let fleet_view = match &outcome {
            Outcome::Full { fleet_view, .. } | Outcome::Limited { fleet_view, .. } => *fleet_view,
            Outcome::Failed { .. } => None,
        };
        if let Some(v) = fleet_view {
            e.fleet_view = Some(v);
            e.features_at = Some(now);
        }
        match outcome {
            Outcome::Full {
                summary, inventory, ..
            } => {
                e.summary = Some(summary);
                e.mode = Some(Mode::Full);
                e.fetched_at = Some(at);
                match inventory {
                    InventoryRead::Skipped => {}
                    InventoryRead::NotModified => e.inventory_checked = Some(now),
                    InventoryRead::Changed(inv) => {
                        e.inventory_etag = Some(inv.etag);
                        e.inventory_truncated = inv.truncated;
                        e.inventory = Some(Arc::new(Indexed::new(inv.rows)));
                        e.inventory_dropped = false;
                        e.inventory_at = Some(at);
                        e.inventory_checked = Some(now);
                    }
                }
                e.failure = None;
                e.error = None;
                e.failures = 0;
                e.next_at = Some(now + cfg.summary_interval);
            }
            Outcome::Limited {
                summary,
                rows,
                truncated,
                ..
            } => {
                if e.inventory_etag.as_deref() != Some(summary.inventory_etag.as_str()) {
                    e.inventory_etag = Some(summary.inventory_etag.clone());
                    e.inventory = Some(Arc::new(Indexed::new(rows)));
                    e.inventory_dropped = false;
                    e.inventory_at = Some(at);
                }
                e.inventory_truncated = truncated;
                e.inventory_checked = Some(now);
                e.summary = Some(summary);
                e.mode = Some(Mode::Limited);
                e.fetched_at = Some(at);
                e.failure = None;
                e.error = None;
                e.failures = 0;
                e.next_at = Some(now + cfg.interval);
            }
            Outcome::Failed { failure, error } => {
                e.failure = Some(failure);
                e.error = Some(error);
                e.failures = e.failures.saturating_add(1);
                let backoff = cfg
                    .summary_interval
                    .saturating_mul(1 << (e.failures - 1).min(16))
                    .min(cfg.backoff_max);
                e.next_at = Some(now + backoff);
            }
        }
    }

    /// 상한을 넘으면 큰 원격부터 인벤토리를 버린다(요약은 둔다). 버린 원격 수.
    pub(crate) fn enforce_cap(&self, max_bytes: usize) -> usize {
        let mut entries = self.entries.lock().unwrap();
        let mut total: usize = entries.values().map(entry_bytes).sum();
        let mut dropped = 0;
        while total > max_bytes {
            let Some(biggest) = entries
                .values_mut()
                .filter(|e| e.inventory.is_some())
                .max_by_key(|e| e.inventory.as_ref().map_or(0, |i| i.bytes))
            else {
                break;
            };
            total -= biggest.inventory.as_ref().map_or(0, |i| i.bytes);
            biggest.inventory = None;
            biggest.inventory_dropped = true;
            dropped += 1;
        }
        dropped
    }

    /// 캐시를 파일에 쓴다(임시 파일 → 이름 바꾸기, 0600).
    pub(crate) fn write_file(&self, path: &Path) -> std::io::Result<()> {
        // 잠금 안에서는 Arc만 베끼고 직렬화는 밖에서
        let snapshot: Vec<(Uuid, Entry)> = self
            .entries
            .lock()
            .unwrap()
            .iter()
            .map(|(id, e)| (*id, e.clone()))
            .collect();
        let file = CacheFileRef {
            version: CACHE_FILE_VERSION,
            written_at: now_ms(),
            clusters: snapshot
                .iter()
                .map(|(id, e)| FileEntryRef {
                    id: *id,
                    remote: &e.remote,
                    summary: &e.summary,
                    mode: e.mode,
                    fetched_at: e.fetched_at,
                    inventory: e.inventory.as_ref().map(|i| i.rows.as_slice()),
                    inventory_etag: &e.inventory_etag,
                    inventory_at: e.inventory_at,
                    inventory_truncated: e.inventory_truncated,
                    failure: e.failure,
                    error: &e.error,
                })
                .collect(),
        };
        let tmp = path.with_extension("json.tmp");
        {
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut f = std::io::BufWriter::new(options.open(&tmp)?);
            serde_json::to_writer(&mut f, &file)?;
            f.flush()?;
            f.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        }
        std::fs::rename(&tmp, path)
    }

    /// 캐시 파일을 읽어 지금 원격들의 칸을 채운다(새 리더). 없거나 판을 모르거나 풀리지 않으면 아무것도 하지 않는다.
    /// 읽은 칸 수.
    pub(crate) fn load_file(&self, path: &Path, remotes: &[Remote]) -> usize {
        let Ok(bytes) = std::fs::read(path) else {
            return 0;
        };
        let file: CacheFile = match serde_json::from_slice(&bytes) {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "ignoring an unreadable fleet cache file");
                return 0;
            }
        };
        if file.version != CACHE_FILE_VERSION {
            tracing::warn!(path = %path.display(), version = file.version, "ignoring a fleet cache file of an unknown version");
            return 0;
        }
        let mut entries = self.entries.lock().unwrap();
        let mut loaded = 0;
        for f in file.clusters {
            if !remotes.iter().any(|r| r.id == f.id) {
                continue;
            }
            entries.insert(
                f.id,
                Entry {
                    remote: f.remote,
                    summary: f.summary,
                    mode: f.mode,
                    fetched_at: f.fetched_at,
                    inventory: f.inventory.map(|rows| Arc::new(Indexed::new(rows))),
                    inventory_etag: f.inventory_etag,
                    inventory_at: f.inventory_at,
                    inventory_truncated: f.inventory_truncated,
                    failure: f.failure,
                    error: f.error,
                    ..Entry::default()
                },
            );
            loaded += 1;
        }
        loaded
    }

    // ---- 읽기(리더) ----

    fn view(&self, remote: &Remote, e: Option<&Entry>, now_ms: i64) -> FleetCluster {
        let (summary_interval, interval) = self.intervals();
        let Some(e) = e else {
            return FleetCluster {
                name: remote.name.clone(),
                remote: Some(remote.name.clone()),
                state: FleetFreshness::Stale,
                summary: None,
                fetched_at: None,
                inventory_at: None,
                inventory_rows: 0,
                inventory_truncated: false,
                error: None,
            };
        };
        FleetCluster {
            name: e
                .summary
                .as_ref()
                .map_or_else(|| remote.name.clone(), |s| s.cluster.name.clone()),
            remote: Some(remote.name.clone()),
            state: freshness(e, now_ms, summary_interval, interval),
            summary: e.summary.clone(),
            fetched_at: e.fetched_at,
            inventory_at: e.inventory_at,
            inventory_rows: e.inventory.as_ref().map_or(0, |i| i.rows.len() as u64),
            inventory_truncated: e.inventory_truncated || e.inventory_dropped,
            error: e.error.clone(),
        }
    }

    /// 원격 클러스터들(이름 순)
    pub(crate) fn overview(&self, remotes: &[Remote]) -> Vec<FleetCluster> {
        let now = now_ms();
        let entries = self.entries.lock().unwrap();
        let mut out: Vec<FleetCluster> = remotes
            .iter()
            .map(|r| self.view(r, entries.get(&r.id), now))
            .collect();
        out.sort_by(|a, b| a.remote.cmp(&b.remote));
        out
    }

    /// 원격 하나와 그 인벤토리 쪽(그런 원격이 없으면 없음)
    pub(crate) fn page(
        &self,
        remotes: &[Remote],
        name: &str,
        kind: Option<InventoryKind>,
        offset: usize,
        limit: usize,
    ) -> Option<FleetClusterPage> {
        let remote = remotes.iter().find(|r| r.name == name)?;
        let (cluster, inv) = {
            let entries = self.entries.lock().unwrap();
            let e = entries.get(&remote.id);
            (
                self.view(remote, e, now_ms()),
                e.and_then(|e| e.inventory.clone()),
            )
        };
        let rows = inv.as_ref().map_or(&[][..], |i| i.rows.as_slice());
        Some(page_of(cluster, rows, kind, offset, limit))
    }

    /// 원격들의 인벤토리에서 찾기(맞는 줄을 순서대로 `limit`까지 — 합치기는 [`fleet_search::finish`]가)
    pub(crate) fn search(&self, remotes: &[Remote], q: &Query) -> FleetSearchResult {
        let now = now_ms();
        let picked: Vec<(FleetHitCluster, Option<Arc<Indexed>>, FleetCluster)> = {
            let entries = self.entries.lock().unwrap();
            remotes
                .iter()
                .filter(|r| q.wants_cluster(&r.name))
                .map(|r| {
                    let e = entries.get(&r.id);
                    let view = self.view(r, e, now);
                    (
                        FleetHitCluster {
                            name: view.name.clone(),
                            remote: Some(r.name.clone()),
                            state: view.state,
                        },
                        e.and_then(|e| e.inventory.clone()),
                        view,
                    )
                })
                .collect()
        };
        let mut hits = Vec::new();
        let mut incomplete = Vec::new();
        for (cluster, inv, view) in &picked {
            if let Some(reason) = incomplete_reason(view) {
                incomplete.push(FleetIncomplete {
                    cluster: cluster.remote.clone().unwrap_or_default(),
                    reason,
                });
            }
            if let Some(inv) = inv {
                fleet_search::collect(q, cluster, inv, &mut hits);
            }
        }
        let (ranked, truncated) = fleet_search::rank(hits, q.limit);
        FleetSearchResult {
            items: ranked.into_iter().map(|(_, h)| h).collect(),
            incomplete,
            truncated,
        }
    }

    /// 리더의 `ReadFleet` 처리
    pub(crate) fn read(
        &self,
        remotes: &[Remote],
        req: &ReadFleetRequest,
    ) -> Result<ReadFleetReply, String> {
        Ok(match req {
            ReadFleetRequest::Overview => ReadFleetReply::Overview(self.overview(remotes)),
            ReadFleetRequest::Cluster {
                remote,
                kind,
                offset,
                limit,
            } => {
                let kind = kind.as_deref().map(fleet_search::parse_kind).transpose()?;
                ReadFleetReply::Cluster(
                    self.page(remotes, remote, kind, *offset, *limit)
                        .map(Box::new),
                )
            }
            ReadFleetRequest::Search(p) => {
                ReadFleetReply::Search(self.search(remotes, &fleet_search::parse(p)?))
            }
        })
    }

    /// 리더가 아닌 API 노드: 5초 안에 같은 것을 물었으면 그 답
    pub(crate) fn cached_read(&self, key: &str) -> Option<ReadFleetReply> {
        let reads = self.reads.lock().unwrap();
        reads
            .get(key)
            .filter(|(at, _)| at.elapsed() < READ_CACHE)
            .map(|(_, r)| r.clone())
    }

    pub(crate) fn remember_read(&self, key: String, reply: ReadFleetReply) {
        let mut reads = self.reads.lock().unwrap();
        reads.retain(|_, (at, _)| at.elapsed() < READ_CACHE);
        if reads.len() < READ_CACHE_ENTRIES {
            reads.insert(key, (Instant::now(), reply));
        }
    }
}

/// 칸 하나의 메모리 꼴 어림
fn entry_bytes(e: &Entry) -> usize {
    e.inventory.as_ref().map_or(0, |i| i.bytes)
        + e.summary.as_ref().map_or(0, |s| 1024 + s.nodes.len() * 256)
}

/// 찾기에서 온전하지 않은 까닭(없으면 온전함)
pub(crate) fn incomplete_reason(c: &FleetCluster) -> Option<FleetIncompleteReason> {
    match c.state {
        FleetFreshness::Fresh if c.inventory_truncated => Some(FleetIncompleteReason::Truncated),
        FleetFreshness::Fresh => None,
        FleetFreshness::Stale => Some(FleetIncompleteReason::Stale),
        FleetFreshness::Unreachable => Some(FleetIncompleteReason::Unreachable),
        FleetFreshness::Limited => Some(FleetIncompleteReason::Limited),
        FleetFreshness::Unauthorized => Some(FleetIncompleteReason::Unauthorized),
        FleetFreshness::Other => Some(FleetIncompleteReason::Other),
    }
}

/// 클러스터 하나의 인벤토리 쪽(종류로 거른 뒤 `offset`부터 `limit`줄)
pub(crate) fn page_of(
    cluster: FleetCluster,
    rows: &[InventoryRow],
    kind: Option<InventoryKind>,
    offset: usize,
    limit: usize,
) -> FleetClusterPage {
    let filtered: Vec<&InventoryRow> = rows
        .iter()
        .filter(|r| kind.is_none_or(|k| r.k == k))
        .collect();
    FleetClusterPage {
        cluster,
        total: filtered.len() as u64,
        offset: offset as u64,
        rows: filtered
            .into_iter()
            .skip(offset)
            .take(limit)
            .cloned()
            .collect(),
    }
}

/// 피어 RPC `ReadFleet`의 답을 리더의 캐시로 만드는 처리(opld가 노드 사이 서버에 넣는다)
pub struct FleetCacheSource {
    cluster: Arc<Cluster>,
    cache: Arc<FleetCache>,
}

impl FleetCacheSource {
    /// `cache`는 이 노드 API의 캐시(`AppState::fleet`)와 같은 것이다.
    pub fn new(cluster: Arc<Cluster>, cache: Arc<FleetCache>) -> Self {
        Self { cluster, cache }
    }
}

impl orbivisor_peer::FleetSource for FleetCacheSource {
    fn read(&self, req: &ReadFleetRequest) -> Result<ReadFleetReply, String> {
        if self.cluster.members().leader != Some(self.cluster.id()) {
            return Err("not the leader".into());
        }
        let remotes = self
            .cluster
            .list::<RemoteSpec>()
            .map_err(|e| e.to_string())?
            .1;
        self.cache.read(&remotes, req)
    }
}

/// 원격 상태 수집 반복 작업(`RemotePoller`의 몸). 모든 노드에서 띄우고 리더인 노드에서만 모은다.
pub(crate) async fn run(
    state: Arc<AppState>,
    config: RemotePollerConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    state
        .fleet
        .set_intervals(config.summary_interval, config.interval);
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut leading = false;
    let mut written: Option<Instant> = None;
    let mut tokens = crate::remote_tokens::TokenKeeper::default();
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = interval.tick() => {}
        }
        tokio::select! {
            _ = &mut shutdown => break,
            _ = tick(&state, &config, &mut leading, &mut written, &mut tokens) => {}
        }
    }
    // 멈출 때 리더였으면 마지막 값을 남긴다(다시 뜬 리더가 읽음).
    if leading {
        write_cache(&state, &config).await;
    }
}

async fn write_cache(state: &Arc<AppState>, config: &RemotePollerConfig) {
    let Some(path) = config.cache_file.clone() else {
        return;
    };
    let cache = state.fleet.clone();
    let result = tokio::task::spawn_blocking(move || cache.write_file(&path)).await;
    if let Ok(Err(e)) = result {
        tracing::warn!(error = %e, "cannot write the fleet cache file");
    }
}

async fn tick(
    state: &Arc<AppState>,
    config: &RemotePollerConfig,
    leading: &mut bool,
    written: &mut Option<Instant>,
    tokens: &mut crate::remote_tokens::TokenKeeper,
) {
    let cluster = &state.cluster;
    if cluster.members().leader != Some(cluster.id()) {
        if *leading {
            // 리더가 아니게 됨: 메모리를 비운다(다시 리더가 되면 파일에서 읽고 곧 모은다).
            state.fleet.clear();
            *leading = false;
        }
        return;
    }
    // 옛 노드는 원격 종류를 풀지 못한다.
    if crate::cluster::require_current(cluster).is_err() {
        return;
    }
    // 새 리더는 이전 커밋을 아직 적용하지 않았을 수 있으므로 장벽 뒤에 읽는다.
    if cluster.read_barrier().await.is_err() {
        return;
    }
    let Ok((_, remotes)) = cluster.list::<RemoteSpec>() else {
        return;
    };
    if !*leading {
        *leading = true;
        if let Some(path) = &config.cache_file {
            let n = state.fleet.load_file(path, &remotes);
            if n > 0 {
                tracing::info!(clusters = n, "read the fleet cache file");
            }
        }
    }
    state.fleet.retain(&remotes);
    let now = Instant::now();
    let due = state.fleet.due(remotes.clone(), now, config);
    // 원격들을 동시에 `concurrency`개까지 모은다(각각 10초 제한).
    futures_util::stream::iter(due)
        .for_each_concurrent(config.concurrency.max(1), |(remote, prev)| async move {
            let outcome = poll_remote(&remote, &prev).await;
            let mut status = outcome_status(&outcome);
            // 토큰 기한은 토큰 관리(계획 122 `remote_tokens`)가 적는다 — 그대로 옮긴다.
            status.token = remote.status.token.clone();
            state
                .fleet
                .apply(remote.id, &remote.name, outcome, Instant::now(), config);
            if let Err(e) = crate::remotes::record(cluster, &remote, status).await {
                tracing::warn!(remote = %remote.name, error = %e, "cannot record the remote status");
            }
        })
        .await;
    // 토큰 기한·자동 교체(계획 122): 원격이 모두 계획 122를 아는지와 관계없이 본다(옛 원격은 `error`에 까닭).
    crate::remote_tokens::tick(state, tokens, &remotes).await;
    let dropped = state.fleet.enforce_cap(config.cache_bytes);
    if dropped > 0 {
        tracing::warn!(
            clusters = dropped,
            "the fleet cache is over its limit; dropped the largest inventories"
        );
    }
    if written.is_none_or(|at| at.elapsed() >= config.cache_write_every) {
        *written = Some(Instant::now());
        write_cache(state, config).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(name: &str, etag: &str) -> FleetSummary {
        let (s, _, _) = limited_summary(name.into(), vec![], vec![]);
        FleetSummary {
            inventory_etag: etag.into(),
            ..s
        }
    }

    fn row(name: &str) -> InventoryRow {
        InventoryRow {
            k: InventoryKind::Vm,
            id: Uuid::now_v7(),
            name: name.into(),
            folder_path: None,
            labels: BTreeMap::new(),
            state: "running".into(),
            node: None,
            ips: vec![],
            macs: vec![],
            vcpus: None,
            mem_mib: None,
            pool_kind: None,
            network_kind: None,
            template: false,
            gpu: None,
            moving: None,
        }
    }

    fn full(name: &str, etag: &str, rows: Option<Vec<InventoryRow>>) -> Outcome {
        Outcome::Full {
            summary: summary(name, etag),
            inventory: match rows {
                Some(rows) => InventoryRead::Changed(FleetInventory {
                    etag: etag.into(),
                    rows,
                    truncated: false,
                }),
                None => InventoryRead::NotModified,
            },
            fleet_view: Some(true),
        }
    }

    fn remote(name: &str) -> Remote {
        orbivisor_types::resource::Resource::new(
            name,
            RemoteSpec {
                url: format!("https://{name}"),
                ca_fingerprint: format!("sha256:{}", "ab".repeat(32)),
                token: "opl_0192f0c15d2e70008000000000000000_secret".into(),
                ca_pem: "pem".into(),
                cluster_identity: None,
                next_ca_fingerprint: None,
            },
        )
    }

    /// 신선함 전이: 읽음 → fresh, 시간이 지남 → stale, 실패 → unreachable(마지막 값은 남음), 401·403 → unauthorized,
    /// 되살아남 → fresh, 옛 원격 → limited(오래되면 stale), 못 읽음 → stale.
    #[test]
    fn freshness_follows_the_last_attempt_and_age() {
        let cfg = RemotePollerConfig::default();
        let (si, li) = (cfg.summary_interval, cfg.interval);
        let cache = FleetCache::default();
        let id = Uuid::now_v7();
        let now = Instant::now();
        let at = now_ms();
        assert_eq!(
            freshness(&Entry::default(), at, si, li),
            FleetFreshness::Stale
        );

        cache.apply(id, "dr", full("b", "e1", Some(vec![row("web")])), now, &cfg);
        let e = cache.entry(id).unwrap();
        assert_eq!(freshness(&e, at, si, li), FleetFreshness::Fresh);
        assert_eq!(freshness(&e, at + 31_000, si, li), FleetFreshness::Stale);

        let fail = |failure| Outcome::Failed {
            failure,
            error: "down".into(),
        };
        cache.apply(id, "dr", fail(Failure::Unreachable), now, &cfg);
        let e = cache.entry(id).unwrap();
        assert_eq!(freshness(&e, at, si, li), FleetFreshness::Unreachable);
        assert!(
            e.summary.is_some() && e.inventory.is_some(),
            "the last values stay"
        );
        // 물러섬: 15초 → 30초 → … → 2분
        assert_eq!(e.next_at, Some(now + si));
        cache.apply(id, "dr", fail(Failure::Unauthorized), now, &cfg);
        let e = cache.entry(id).unwrap();
        assert_eq!(freshness(&e, at, si, li), FleetFreshness::Unauthorized);
        assert_eq!(e.next_at, Some(now + si * 2));
        for _ in 0..10 {
            cache.apply(id, "dr", fail(Failure::Unreachable), now, &cfg);
        }
        assert_eq!(
            cache.entry(id).unwrap().next_at,
            Some(now + cfg.backoff_max)
        );

        // 되살아남(304 — 인벤토리 그대로)
        cache.apply(id, "dr", full("b", "e1", None), now, &cfg);
        let e = cache.entry(id).unwrap();
        assert_eq!(freshness(&e, at, si, li), FleetFreshness::Fresh);
        assert_eq!(e.inventory.as_ref().unwrap().rows.len(), 1);
        assert_eq!(e.next_at, Some(now + si));

        let (s, rows, truncated) = limited_summary("old".into(), vec![], vec![]);
        cache.apply(
            id,
            "dr",
            Outcome::Limited {
                summary: s,
                rows,
                truncated,
                fleet_view: Some(false),
            },
            now,
            &cfg,
        );
        let e = cache.entry(id).unwrap();
        assert_eq!(freshness(&e, at, si, li), FleetFreshness::Limited);
        assert_eq!(freshness(&e, at + 61_000, si, li), FleetFreshness::Stale);
        assert_eq!(e.next_at, Some(now + li));
        assert_eq!(e.fleet_view, Some(false));
    }

    /// 인벤토리는 요약의 판이 바뀌었거나 5분이 지났을 때만 읽고, 기능은 처음과 1시간마다 읽는다.
    #[test]
    fn inventories_and_features_are_read_only_when_due() {
        let cfg = RemotePollerConfig::default();
        let cache = FleetCache::default();
        let r = remote("dr");
        let now = Instant::now();
        let first = cache.due(vec![r.clone()], now, &cfg);
        assert!(first[0].1.features_due && first[0].1.inventory_due);
        cache.apply(r.id, "dr", full("b", "e1", Some(vec![row("a")])), now, &cfg);
        assert!(
            cache.due(vec![r.clone()], now, &cfg).is_empty(),
            "not before the interval"
        );
        let later = now + cfg.summary_interval;
        let prev = &cache.due(vec![r.clone()], later, &cfg)[0].1;
        assert_eq!(prev.inventory_etag.as_deref(), Some("e1"));
        assert!(!prev.inventory_due && !prev.features_due);
        assert_eq!(prev.fleet_view, Some(true));
        let much_later = now + cfg.inventory_max_age;
        assert!(
            cache.due(vec![r.clone()], much_later, &cfg)[0]
                .1
                .inventory_due
        );
        assert!(
            cache.due(vec![r], now + cfg.features_max_age, &cfg)[0]
                .1
                .features_due
        );
    }

    /// 상한을 넘으면 큰 원격부터 인벤토리를 버리고(요약은 둠) 버린 표시를 남긴다.
    #[test]
    fn the_cap_drops_the_largest_inventories_first() {
        let cfg = RemotePollerConfig::default();
        let cache = FleetCache::default();
        let now = Instant::now();
        let (small, big) = (Uuid::now_v7(), Uuid::now_v7());
        cache.apply(small, "s", full("s", "e", Some(vec![row("a")])), now, &cfg);
        let rows: Vec<InventoryRow> = (0..100).map(|i| row(&format!("vm-{i}"))).collect();
        cache.apply(big, "b", full("b", "e", Some(rows)), now, &cfg);
        let small_bytes = cache.entry(small).unwrap().inventory.unwrap().bytes;
        assert_eq!(cache.enforce_cap(usize::MAX), 0);
        assert_eq!(cache.enforce_cap(small_bytes + 10_000), 1);
        let b = cache.entry(big).unwrap();
        assert!(b.inventory.is_none() && b.inventory_dropped && b.summary.is_some());
        assert!(cache.entry(small).unwrap().inventory.is_some());
        let view = cache.view(&remote("b"), Some(&b), now_ms());
        assert!(view.inventory_truncated);
        assert_eq!(
            incomplete_reason(&view),
            Some(FleetIncompleteReason::Truncated)
        );
        // 버린 원격은 판이 그대로면 다시 받지 않는다(304만).
        let mut r = remote("b");
        r.id = big;
        let prev = &cache.due(vec![r], now + cfg.summary_interval, &cfg)[0].1;
        assert!(!prev.inventory_due);
        assert_eq!(cache.enforce_cap(0), 1);
    }

    /// 캐시 파일 왕복(0600): 지금 원격의 칸만 읽고, 모르는 판·깨진 파일은 버린다.
    #[test]
    fn the_cache_file_round_trips_and_unknown_versions_are_ignored() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("fleet-cache.json");
        let cfg = RemotePollerConfig::default();
        let cache = FleetCache::default();
        let (kept, gone) = (remote("kept"), remote("gone"));
        let now = Instant::now();
        cache.apply(
            kept.id,
            "kept",
            full("k", "e1", Some(vec![row("web")])),
            now,
            &cfg,
        );
        cache.apply(gone.id, "gone", full("g", "e2", Some(vec![])), now, &cfg);
        cache.write_file(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let fresh = FleetCache::default();
        assert_eq!(fresh.load_file(&path, std::slice::from_ref(&kept)), 1);
        let e = fresh.entry(kept.id).unwrap();
        assert_eq!(e.inventory.unwrap().rows[0].name, "web");
        assert_eq!(e.inventory_etag.as_deref(), Some("e1"));
        assert_eq!(e.summary.unwrap().cluster.name, "k");
        assert!(fresh.entry(gone.id).is_none());
        // 메모리에만 있는 것(다음 읽을 때)은 비어 곧 다시 읽는다.
        assert!(e.next_at.is_none());

        std::fs::write(&path, br#"{"version": 2, "clusters": []}"#).unwrap();
        assert_eq!(
            FleetCache::default().load_file(&path, std::slice::from_ref(&kept)),
            0
        );
        std::fs::write(&path, b"{").unwrap();
        assert_eq!(
            FleetCache::default().load_file(&path, std::slice::from_ref(&kept)),
            0
        );
        assert_eq!(
            FleetCache::default().load_file(&dir.path().join("none"), &[kept]),
            0
        );
    }

    /// 옛 원격의 목록: 노드 수·메모리는 위트니스를 빼고, 버전은 가장 낮은 것, VM은 2,000대에서 자른다. 모르는 칸은 버린다.
    #[test]
    fn limited_remotes_are_summarized_from_their_lists() {
        let nodes: Items<RemoteNode> = serde_json::from_value(serde_json::json!({
            "revision": 9,
            "items": [
                { "id": Uuid::from_u128(1), "name": "a", "spec": { "witness": false, "new": 1 },
                  "status": { "online": true, "cpus": 8, "memory_mib": 16896, "version": "0.37.0", "later": [] } },
                { "id": Uuid::from_u128(2), "name": "b", "spec": {}, "status": { "cpus": 8, "memory_mib": 16896 } },
                { "id": Uuid::from_u128(3), "name": "w", "spec": { "witness": true },
                  "status": { "online": true, "version": "0.36.1" } }
            ]
        }))
        .unwrap();
        let vm = |i: u128, phase: &str| {
            serde_json::json!({ "id": Uuid::from_u128(100 + i), "name": format!("vm-{i:04}"),
                "spec": { "cpu": { "sockets": 1, "cores": 2 }, "memory_mib": 512, "node": Uuid::from_u128(1),
                          "nics": [{ "mac": "52:54:00:00:00:01" }] },
                "status": { "phase": phase } })
        };
        let vms: Items<RemoteVm> = serde_json::from_value(serde_json::json!({
            "items": [vm(1, "running"), vm(2, "stopped"), vm(3, "running")]
        }))
        .unwrap();
        let (s, rows, truncated) = limited_summary("dr".into(), nodes.items, vms.items);
        assert!(!truncated && s.upgrading);
        let status = status_of(&s);
        assert_eq!(
            status,
            RemoteStatus {
                reachable: true,
                checked_at: None,
                error: None,
                cluster_name: Some("dr".into()),
                version: Some("0.36.1".into()),
                nodes: Some(NodeCounts {
                    total: 2,
                    online: 1
                }),
                vms: Some(VmCounts {
                    total: 3,
                    running: 2
                }),
                cpus: Some(16),
                memory_gib: Some(33),
                token: None,
            }
        );
        assert_eq!(
            s.nodes.iter().find(|n| n.name == "a").unwrap().vms_running,
            2
        );
        let web = rows.iter().find(|r| r.name == "vm-0001").unwrap();
        assert_eq!(web.node.as_deref(), Some("a"));
        assert_eq!(web.macs, ["52:54:00:00:00:01"]);
        assert_eq!(web.vcpus, Some(2));
        assert_eq!(
            rows.iter().filter(|r| r.k == InventoryKind::Node).count(),
            3
        );
        assert_eq!(s.inventory_etag, crate::inventory::rows_etag(&rows));

        let many: Vec<RemoteVm> = (0..LIMITED_MAX_VMS as u128 + 1)
            .map(|i| serde_json::from_value(vm(i, "stopped")).unwrap())
            .collect();
        let (s, rows, truncated) = limited_summary("dr".into(), vec![], many);
        assert!(truncated);
        assert_eq!(rows.len(), LIMITED_MAX_VMS);
        assert_eq!(s.vms.total, LIMITED_MAX_VMS as u64);
    }

    /// 리더 읽기: 원격 이름 순, 아직 못 읽은 원격은 stale, 쪽은 종류로 거름, 찾기는 온전하지 않은 원격을 알림.
    #[test]
    fn leader_reads_overview_pages_and_search() {
        let cfg = RemotePollerConfig::default();
        let cache = FleetCache::default();
        let (b, a, new) = (remote("b"), remote("a"), remote("new"));
        let now = Instant::now();
        let mut node = row("web-node");
        node.k = InventoryKind::Node;
        cache.apply(
            b.id,
            "b",
            full("cluster-b", "e", Some(vec![row("web"), node])),
            now,
            &cfg,
        );
        cache.apply(
            a.id,
            "a",
            Outcome::Failed {
                failure: Failure::Unreachable,
                error: "down".into(),
            },
            now,
            &cfg,
        );
        let remotes = vec![b.clone(), a.clone(), new.clone()];
        let o = cache.overview(&remotes);
        let names: Vec<(&str, FleetFreshness)> =
            o.iter().map(|c| (c.name.as_str(), c.state)).collect();
        assert_eq!(
            names,
            [
                ("a", FleetFreshness::Unreachable),
                ("cluster-b", FleetFreshness::Fresh),
                ("new", FleetFreshness::Stale)
            ]
        );
        let page = cache
            .page(&remotes, "b", Some(InventoryKind::Vm), 0, 10)
            .unwrap();
        assert_eq!((page.total, page.rows.len()), (1, 1));
        let page = cache.page(&remotes, "b", None, 1, 10).unwrap();
        assert_eq!((page.total, page.rows.len(), page.offset), (2, 1, 1));
        assert!(cache.page(&remotes, "nope", None, 0, 10).is_none());

        let q = fleet_search::parse(&orbivisor_types::fleet::FleetSearchParams {
            q: "web".into(),
            ..Default::default()
        })
        .unwrap();
        let found = cache.search(&remotes, &q);
        assert_eq!(found.items.len(), 2);
        assert_eq!(found.items[0].row.name, "web");
        assert_eq!(found.items[0].cluster.remote.as_deref(), Some("b"));
        let reasons: Vec<(&str, FleetIncompleteReason)> = found
            .incomplete
            .iter()
            .map(|i| (i.cluster.as_str(), i.reason))
            .collect();
        assert_eq!(
            reasons,
            [
                ("a", FleetIncompleteReason::Unreachable),
                ("new", FleetIncompleteReason::Stale)
            ]
        );
        match cache.read(&remotes, &ReadFleetRequest::Overview).unwrap() {
            ReadFleetReply::Overview(v) => assert_eq!(v.len(), 3),
            other => panic!("{other:?}"),
        }
        assert!(
            cache
                .read(
                    &remotes,
                    &ReadFleetRequest::Cluster {
                        remote: "b".into(),
                        kind: Some("router".into()),
                        offset: 0,
                        limit: 1
                    }
                )
                .is_err()
        );
    }

    /// 리더가 아닌 API 노드의 답 캐시는 5초 안의 같은 질의에만 쓴다.
    #[tokio::test(start_paused = true)]
    async fn read_replies_are_cached_for_five_seconds() {
        let cache = FleetCache::default();
        cache.remember_read("k".into(), ReadFleetReply::Overview(vec![]));
        assert!(cache.cached_read("k").is_some());
        assert!(cache.cached_read("other").is_none());
        tokio::time::advance(READ_CACHE).await;
        assert!(cache.cached_read("k").is_none());
    }
}
