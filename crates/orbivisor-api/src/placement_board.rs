//! 최적 배치 상태(설계 §8.3): 리더가 리스의 노드 부하와 균형 조정기의 마지막 결과(게시판)로 만든다. 다른 노드의
//! API는 노드 사이 RPC(`ReadPlacement`)로 [`PlacementStatusSource`]에 묻는다.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_cluster::types::NodeId;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::placement::{ImbalanceView, NodeLoadView, PlacementMove, PlacementStatus};
use orbivisor_types::simulate::{HaReadiness, HaReadinessReport};
use orbivisor_types::vm::PowerState;
use tokio::time::Instant;
use uuid::Uuid;

use crate::placement::{Assign, allocated_mib};
use crate::scheduler::Inventory;
use crate::score::{Loads, node_use};

/// 균형 조정기의 마지막 결과(리더 메모리). 리더 자리를 잃으면 균형 조정기가 비운다.
#[derive(Debug, Default)]
pub struct PlacementBoard(Mutex<Board>);

/// 게시판의 내용
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Board {
    /// 마지막 회차(유닉스 초)
    pub last_run: Option<u64>,
    /// 다음 회차(유닉스 초)
    pub next_run: Option<u64>,
    /// 마지막 회차의 불균형(쉬었으면 없음)
    pub imbalance: Option<ImbalanceView>,
    pub paused: Option<String>,
    /// 추천(auto면 시작한 옮기기)
    pub recommendations: Vec<PlacementMove>,
    /// 노드마다 균형 조정기가 살아 있음을 계속 본 처음 때(추천 적용이 다시 본다)
    pub alive_since: BTreeMap<Uuid, Instant>,
    /// 균형 조정기의 리스 기준점
    pub base: Option<Instant>,
    /// 균형 옮기기를 받는 노드가 살아 있어야 하는 시간(`BalancerConfig::settle`)
    pub settle: Duration,
    /// HA 관리자의 마지막 미리 고르기(리더일 때, 계획 81). HA 관리자가 틱마다 쓴다.
    pub ha: Option<HaBoard>,
    /// 전원 관리자의 마지막 판단(리더일 때, 계획 93-6). 전원 관리자가 틱마다 쓰고 리더 자리를 잃으면 비운다.
    pub dpm: Option<orbivisor_types::dpm::DpmBoard>,
    /// 스토리지 균형 조정기의 마지막 회차(계획 192). 리더 자리를 잃으면 비운다.
    pub storage: orbivisor_types::storage_balance::StorageBalanceStatus,
    /// 배치가 자리 없음으로 마지막으로 거절한 때(유닉스 초, 계획 93-6 — 이 노드나 다른 노드가 `RecordPlacementShortfall`로 알림)
    pub shortfall_at: Option<u64>,
    /// 대기 노드인데 BMC가 켜졌다고 처음 답한 때(유닉스 초, 전원 관리자가 5분마다 읽음 — 경보 `node_wake_failed`)
    pub powered_on: BTreeMap<Uuid, u64>,
}

/// HA 관리자가 게시판에 쓰는 미리 고르기 결과
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HaBoard {
    pub readiness: Option<HaReadiness>,
    /// 계산한 때(유닉스 초)
    pub computed_at: Option<u64>,
    /// 미리 고르는 간격
    pub plan_every: Duration,
}

impl HaBoard {
    /// `GET /ha/readiness`의 모양: 간격의 세 배보다 오래됐으면 `stale`(복구 중에도 판정은 새로 세므로 복구 중인 것만으로는
    /// 낡지 않는다 — 리뷰 1)
    pub(crate) fn report(&self, unix: u64) -> HaReadinessReport {
        let old = self.computed_at.is_none_or(|at| {
            unix.saturating_sub(at) > self.plan_every.as_secs().saturating_mul(3).max(1)
        });
        HaReadinessReport {
            readiness: self.readiness.clone(),
            computed_at: self.computed_at,
            stale: old,
        }
    }
}

impl PlacementBoard {
    pub(crate) fn read(&self) -> Board {
        self.0.lock().unwrap().clone()
    }

    pub(crate) fn update(&self, f: impl FnOnce(&mut Board)) {
        f(&mut self.0.lock().unwrap());
    }

    /// 전원 관리자의 마지막 판단(계획 93-6 — 시험이 본다)
    pub fn dpm(&self) -> Option<orbivisor_types::dpm::DpmBoard> {
        self.0.lock().unwrap().dpm.clone()
    }

    /// 대기 노드인데 BMC가 켜졌다고 처음 답한 때(계획 93-6 — 시험이 본다)
    pub fn powered_on(&self) -> BTreeMap<Uuid, u64> {
        self.0.lock().unwrap().powered_on.clone()
    }

    /// 배치가 자리 없음으로 마지막으로 거절한 때(계획 93-6 — 시험이 본다)
    pub fn shortfall_at(&self) -> Option<u64> {
        self.0.lock().unwrap().shortfall_at
    }

    /// 추천 `id`를 적용해 만든 마이그레이션 Task를 적는다(없는 추천이면 그대로).
    pub(crate) fn set_task(&self, id: Uuid, task: Uuid) {
        self.update(|b| {
            if let Some(m) = b.recommendations.iter_mut().find(|m| m.id == id) {
                m.task = Some(task);
            }
        });
    }
}

/// 리더의 최적 배치 상태: 위트니스가 아닌 노드마다 리스의 부하 요약(신선한 것만)과 점수가 보는 사용률, 그리고
/// 게시판. 리더인지는 부르는 쪽이 본다.
pub fn placement_status(
    cluster: &Cluster,
    board: &PlacementBoard,
) -> Result<PlacementStatus, ClusterError> {
    let settings = crate::settings::current(cluster)?.spec;
    let inv = Inventory::load(cluster)?;
    let leases = cluster.leases();
    let now = Instant::now();
    let loads = Loads::from_leases(&leases, &inv.nodes, now);
    let none = Assign::default();
    let mut nodes: Vec<NodeLoadView> = inv
        .nodes
        .iter()
        .filter(|n| !n.spec.witness)
        .map(|n| {
            // 점수가 쓰는(신선한) 요약만 보인다.
            let report = leases
                .loads
                .get(&NodeId(n.id))
                .filter(|_| loads.nodes.contains_key(&n.id));
            let used = node_use(n, &inv, &none, &loads, None, None);
            let placed = inv
                .vms
                .iter()
                .filter(|v| v.spec.node == Some(n.id) && v.spec.power == PowerState::Running)
                .count();
            NodeLoadView {
                node: n.id,
                name: n.name.clone(),
                cpu1_pct: report.and_then(|r| r.load.cpu1),
                cpu5_pct: report.and_then(|r| r.load.cpu5),
                mem_used_mib: report.and_then(|r| r.load.mem),
                // 오버커밋 한도가 있으면(계획 86) 보통 메모리끼리(hugepages 풀·VM 빼고) — 점수와 같은 분모
                mem_allocated_mib: match inv.limits {
                    Some(_) => (crate::scheduler::small_memory_mib(n) as i64
                        - crate::placement::small_free(n, &inv, &none, &[]))
                    .max(0) as u64,
                    None => allocated_mib(n, &inv, &none, &[]),
                },
                mem_total_mib: match inv.limits {
                    Some(_) => crate::scheduler::small_memory_mib(n),
                    None => crate::scheduler::memory_less_reserve_mib(n),
                },
                cpu_use_pct: permille(used.cpu),
                mem_use_pct: permille(used.mem),
                vms: u32::try_from(placed).unwrap_or(u32::MAX),
                age_secs: report.map(|r| {
                    let age = now.saturating_duration_since(r.at).as_secs();
                    u32::try_from(age).unwrap_or(u32::MAX)
                }),
            }
        })
        .collect();
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    let board = board.read();
    // HA 관리자가 아직 쓰지 않았어도 칸을 둔다(칸이 없으면 옛 리더).
    let ha_readiness = Some(board.ha.as_ref().map_or(
        HaReadinessReport {
            readiness: None,
            computed_at: None,
            stale: true,
        },
        |h| h.report(crate::auth::unix_now()),
    ));
    Ok(PlacementStatus {
        leader: cluster.id().0,
        settings: settings.placement(),
        last_run: board.last_run,
        next_run: board.next_run,
        imbalance: board.imbalance,
        paused: board.paused,
        nodes,
        recommendations: board.recommendations,
        ha_readiness,
        dpm: board.dpm,
        storage: Some(crate::storage_balancer::board_status(
            board.storage,
            settings.storage_balance(),
        )),
        hidden_recommendations: 0,
    })
}

/// 사용률(0~1)을 0.1% 단위로
pub(crate) fn permille(v: f64) -> u16 {
    (v * 1000.0).round().clamp(0.0, f64::from(u16::MAX)) as u16
}

/// 같은 임기에서 만든 상태를 다시 쓰는 시간. 리더가 아닌 노드가 VM을 놓을 때마다 묻는다.
const STATUS_CACHE: std::time::Duration = std::time::Duration::from_secs(1);

/// 다른 노드가 노드 사이 RPC(`ReadPlacement`)로 묻는 최적 배치 상태. 리더가 아니면 거절한다. 같은 임기에서 만든 지
/// [`STATUS_CACHE`]가 지나지 않은 상태는 다시 만들지 않는다.
pub struct PlacementStatusSource {
    cluster: Arc<Cluster>,
    board: Arc<PlacementBoard>,
    /// 마지막으로 만든 상태(만든 때, 임기)
    cache: std::sync::Mutex<Option<(Instant, u64, PlacementStatus)>>,
}

impl PlacementStatusSource {
    /// `board`는 이 노드 API의 게시판(`AppState::placement`)과 같은 것이다.
    pub fn new(cluster: Arc<Cluster>, board: Arc<PlacementBoard>) -> Self {
        Self {
            cluster,
            board,
            cache: Default::default(),
        }
    }
}

#[async_trait]
impl orbivisor_peer::PlacementSource for PlacementStatusSource {
    async fn status(&self) -> Result<PlacementStatus, String> {
        if self.cluster.members().leader != Some(self.cluster.id()) {
            return Err("not the leader".into());
        }
        let term = self
            .cluster
            .raft()
            .map_or(0, |raft| raft.metrics().borrow().current_term);
        let now = Instant::now();
        if let Some((at, t, status)) = self.cache.lock().unwrap().as_ref()
            && *t == term
            && now.saturating_duration_since(*at) < STATUS_CACHE
        {
            return Ok(status.clone());
        }
        let status = placement_status(&self.cluster, &self.board).map_err(|e| e.to_string())?;
        *self.cache.lock().unwrap() = Some((now, term, status.clone()));
        Ok(status)
    }

    /// 다른 노드의 배치가 자리 없음으로 거절했다(계획 93-6 `RecordPlacementShortfall`) — 리더 메모리에 적는다.
    async fn shortfall(&self, reason: String) -> Result<(), String> {
        if self.cluster.members().leader != Some(self.cluster.id()) {
            return Err("not the leader".into());
        }
        tracing::debug!(%reason, "placement shortfall reported");
        self.board
            .update(|b| b.shortfall_at = Some(crate::auth::unix_now()));
        Ok(())
    }
}
