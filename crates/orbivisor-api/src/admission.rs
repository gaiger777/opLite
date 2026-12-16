//! 라이브 마이그레이션 입장 제어의 클러스터 쪽(계획 118): Raft에서 도는·기다리는 이동을 읽어 [`admission::grant`]에 넘기고,
//! 노드의 이동망 링크 속도와 주소를 정한다. 이동 Task(`vm-migrate`)는 원본 노드에서 스스로 이것으로 시작할지 정하고, 화면·
//! 업그레이드 계획은 `GET /migrations`로 같은 것을 본다.

use std::collections::BTreeMap;

use std::sync::Arc;

use axum::extract::State;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::admission::{
    self, ASSUMED_LINK_MBPS, Active, Decision, Limits, MigrationSettings, Slots, WaitReason,
    Waiting,
};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::vm::VmSpec;
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::Principal;
use crate::error::{ApiError, Json};
use crate::state::AppState;

/// 지금 클러스터의 이동 상태
pub(crate) struct Snapshot {
    pub settings: MigrationSettings,
    pub limits: Limits,
    pub active: Vec<Active>,
    pub waiting: Vec<Waiting>,
    /// 노드마다 이동망 링크 속도(Mbps)와 어림인지
    pub links: BTreeMap<Uuid, (u32, bool)>,
    pub tasks: Vec<Task>,
}

impl Snapshot {
    pub fn link_bps(&self, node: Uuid) -> u64 {
        admission::link_bytes(self.links.get(&node).map_or(ASSUMED_LINK_MBPS, |l| l.0))
    }

    pub fn grant(&self) -> BTreeMap<Uuid, Decision> {
        admission::grant(
            &self.active,
            &self.waiting,
            |n| self.link_bps(n),
            &self.limits,
        )
    }
}

pub(crate) fn migration_settings(cluster: &Cluster) -> Result<MigrationSettings, ClusterError> {
    Ok(cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)?
        .map(|s| s.spec.migration())
        .unwrap_or_default())
}

/// 도는 `vm-migrate` Task 가운데 진행에 `waiting`이 있는 것이 줄이고 나머지는 도는 이동이다(옛 노드의 이동은 칸 하나씩).
pub(crate) fn snapshot(cluster: &Cluster) -> Result<Snapshot, ClusterError> {
    let settings = migration_settings(cluster)?;
    let nodes = cluster.list::<NodeSpec>()?.1;
    let hosts = nodes.iter().filter(|n| !n.spec.witness).count();
    let limits = settings.limits(hosts);
    let links = nodes
        .iter()
        .map(|n| (n.id, link_mbps(n, &settings)))
        .collect();
    let tasks: Vec<Task> = cluster
        .list::<TaskSpec>()?
        .1
        .into_iter()
        .filter(|t| {
            matches!(t.spec.op, TaskOp::VmMigrate { .. })
                && matches!(t.status.state, TaskState::Running | TaskState::Pending)
        })
        .collect();
    let mut active = Vec::new();
    let mut waiting = Vec::new();
    for t in &tasks {
        let TaskOp::VmMigrate { node: target, .. } = t.spec.op else {
            continue;
        };
        let progress = t.status.progress.as_ref();
        // 아직 실행기가 집지 않은 Task는 자리를 잡지 않는다(집으면 먼저 `waiting`을 쓴다).
        if t.status.state == TaskState::Pending {
            continue;
        }
        match progress.and_then(|p| p.waiting) {
            Some(_) => {
                let vm = cluster.get::<VmSpec>(t.spec.target)?;
                waiting.push(Waiting {
                    task: t.id,
                    vm: t.spec.target,
                    source: t.spec.node,
                    target,
                    dirty_bps: progress.and_then(|p| p.dirty_bps),
                    ha_priority: vm
                        .as_ref()
                        .and_then(|v| v.spec.ha.as_ref())
                        .map_or(50, |h| h.priority),
                    memory_mib: vm.map_or(0, |v| u64::from(v.spec.memory_mib)),
                });
            }
            None => active.push(Active {
                task: t.id,
                source: t.spec.node,
                target,
                slots: progress.and_then(|p| p.slots),
            }),
        }
    }
    Ok(Snapshot {
        settings,
        limits,
        active,
        waiting,
        links,
        tasks,
    })
}

/// 노드의 이동망 링크 속도(Mbps)와 어림인지: 설정 `link_mbps`, 없으면 이동 주소를 가진 인터페이스의 속도, 모르면 1 Gb/s.
pub(crate) fn link_mbps(node: &Node, settings: &MigrationSettings) -> (u32, bool) {
    if let Some(mbps) = settings.link_mbps.filter(|m| *m > 0) {
        return (mbps, false);
    }
    let host = migration_host(node, settings);
    let speed = node
        .status
        .interfaces
        .iter()
        .filter(|i| {
            i.addresses.iter().any(|a| {
                let ip = a.split('/').next().unwrap_or(a);
                host.as_deref() == Some(ip)
            })
        })
        .filter_map(|i| i.speed_mbps)
        .find(|s| *s > 0);
    match speed {
        Some(s) => (s, false),
        None => (ASSUMED_LINK_MBPS, true),
    }
}

/// 노드의 이동 주소(호스트): 설정 `network`(CIDR) 안의 클러스터 링크, 없으면 첫 클러스터 링크. 클러스터 링크의 이름은 모두
/// 노드 인증서에 있으므로 TLS 이름으로 쓸 수 있다.
pub(crate) fn migration_host(node: &Node, settings: &MigrationSettings) -> Option<String> {
    let hosts: Vec<&str> = node
        .status
        .cluster_addresses
        .iter()
        .filter_map(|a| crate::tasks::addr_host(a))
        .collect();
    if let Some(net) = settings.network.as_deref().and_then(admission::parse_cidr)
        && let Some(h) = hosts
            .iter()
            .find(|h| h.parse().is_ok_and(|ip| admission::in_cidr(ip, net)))
    {
        return Some((*h).to_string());
    }
    hosts.first().map(|h| (*h).to_string())
}

/// `GET /migrations`의 이동 하나
#[derive(Debug, Serialize, ToSchema)]
pub struct MigrationEntry {
    pub task: Uuid,
    pub vm: Uuid,
    pub vm_name: String,
    pub source: Uuid,
    pub target: Uuid,
    /// `running`(보내는 중) 또는 `waiting`(줄)
    pub state: String,
    /// 기다리는 까닭(`measuring`·`source_busy`·`target_busy`·`cluster_busy`·`reserved`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting: Option<WaitReason>,
    /// 줄에서의 차례(1부터)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dirty_bps: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slots: Option<Slots>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_bps: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eta_secs: Option<u64>,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub memory_mib: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
}

/// 노드 하나의 이동망
#[derive(Debug, Serialize, ToSchema)]
pub struct MigrationLink {
    pub node: Uuid,
    pub name: String,
    pub link_mbps: u32,
    /// 속도를 몰라 1 Gb/s로 어림했다.
    pub assumed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// 칸 하나의 몫(바이트/초)
    pub slot_bps: u64,
    pub sending: u32,
    pub receiving: u32,
}

/// `GET /migrations`
#[derive(Debug, Serialize, ToSchema)]
pub struct MigrationsView {
    pub settings: MigrationSettings,
    pub limits: Limits,
    pub links: Vec<MigrationLink>,
    pub migrations: Vec<MigrationEntry>,
}

/// 도는·기다리는 라이브 마이그레이션과 노드마다의 이동망(계획 118 입장 제어)
#[utoipa::path(get, path = "/migrations", tag = "vms",
    responses((status = 200, body = MigrationsView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_migrations(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<MigrationsView>, ApiError> {
    state.authz.require_root_or_member(&principal)?;
    let snap = snapshot(&state.cluster)?;
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let vms: BTreeMap<Uuid, (String, u64)> = state
        .cluster
        .list::<VmSpec>()?
        .1
        .into_iter()
        .map(|v| (v.id, (v.name, u64::from(v.spec.memory_mib))))
        .collect();
    let mut order: Vec<&Waiting> = snap.waiting.iter().collect();
    order.sort_by(|a, b| admission::queue_order(a, b));
    let position: BTreeMap<Uuid, usize> = order
        .iter()
        .enumerate()
        .map(|(i, w)| (w.task, i + 1))
        .collect();
    let decisions = snap.grant();
    let mut sending: BTreeMap<Uuid, u32> = BTreeMap::new();
    let mut receiving: BTreeMap<Uuid, u32> = BTreeMap::new();
    for a in &snap.active {
        let (s, r) = a.slots.map_or((1, 1), |s| (s.send, s.receive));
        *sending.entry(a.source).or_default() += s;
        *receiving.entry(a.target).or_default() += r;
    }
    let links = nodes
        .iter()
        .filter(|n| !n.spec.witness)
        .map(|n| {
            let (mbps, assumed) = snap
                .links
                .get(&n.id)
                .copied()
                .unwrap_or((ASSUMED_LINK_MBPS, true));
            MigrationLink {
                node: n.id,
                name: n.name.clone(),
                link_mbps: mbps,
                assumed,
                host: migration_host(n, &snap.settings),
                slot_bps: admission::slot_bps(
                    admission::link_bytes(mbps),
                    snap.limits.pct,
                    snap.limits.send,
                ),
                sending: sending.get(&n.id).copied().unwrap_or(0),
                receiving: receiving.get(&n.id).copied().unwrap_or(0),
            }
        })
        .collect();
    let mut migrations: Vec<MigrationEntry> = snap
        .tasks
        .iter()
        .filter(|t| t.status.state == TaskState::Running)
        .filter_map(|t| {
            let TaskOp::VmMigrate { node: target, .. } = t.spec.op else {
                return None;
            };
            let p = t.status.progress.clone().unwrap_or_default();
            let (vm_name, memory_mib) = vms.get(&t.spec.target).cloned().unwrap_or_default();
            let waiting = p.waiting.map(|w| match decisions.get(&t.id) {
                // 곧 시작할 Task도 아직은 줄에 있다.
                Some(Decision::Wait(r)) => *r,
                _ => w,
            });
            Some(MigrationEntry {
                task: t.id,
                vm: t.spec.target,
                vm_name,
                source: t.spec.node,
                target,
                state: if waiting.is_some() {
                    "waiting"
                } else {
                    "running"
                }
                .into(),
                waiting,
                position: position.get(&t.id).copied(),
                dirty_bps: p.dirty_bps,
                slots: p.slots,
                rate_bps: p.rate_bps,
                eta_secs: p.eta_secs,
                done_bytes: p.done_bytes,
                total_bytes: p.total_bytes,
                memory_mib,
                started_at: t.status.started_at,
            })
        })
        .collect();
    migrations.sort_by_key(|m| (m.position.unwrap_or(0), m.started_at, m.task));
    let limits = snap.limits;
    Ok(Json(MigrationsView {
        settings: snap.settings,
        limits,
        links,
        migrations,
    }))
}
