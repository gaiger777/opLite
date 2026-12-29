//! 스토리지 균형의 회차(계획 192 설계 §4)와 `GET /storage-balance`: 리더가 `interval`마다 [`crate::storage_balance`]로 셈해
//! 게시판([`crate::placement_board`])에 두고, `auto`면 보통의 디스크 이동 Task로 옮기고 감사 `storage.balance-move`를 남긴다.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::forecast::{DEFAULT_WINDOW, PoolForecast};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::settings::PlacementMode;
use orbivisor_types::storage::{Volume, VolumeContent, VolumeSpec};
use orbivisor_types::storage_balance::{
    StorageBalanceGroupView, StorageBalancePause, StorageBalancePauseCode, StorageBalanceSettings,
    StorageBalanceStatus, StorageMove, StorageMoveDisk, StoragePlace,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use orbivisor_types::upgrade::ClusterUpgradeSpec;
use orbivisor_types::vm::VmSpec;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::audit::system_entry;
use crate::auth::{Action, Principal, unix_now};
use crate::authz::{Owned, Owners};
use crate::disk_move::{begin_move, plan_move};
use crate::error::{ApiError, Json};
use crate::state::AppState;
use crate::storage_balance::{MAX_MOVES, Model, Plan, knows_lvm_qcow2};

/// 리더가 된 뒤 첫 회차까지 기다리는 가장 긴 시간
const FIRST_RUN: Duration = Duration::from_secs(60);
/// `auto`가 클러스터에서 한꺼번에 디스크를 옮기는 VM(붙지 않은 디스크는 하나하나)
const MAX_RUNNING: usize = 2;
/// 시작이 거절된 디스크를 다시 고르지 않는 시간
const REFUSED_FOR: Duration = Duration::from_secs(3600);
/// 한 회차에 이동 검사가 막아 다시 셈하는 횟수
const MAX_RETRIES: usize = 50;

#[derive(Debug, Clone)]
pub struct StorageBalancerConfig {
    /// 리더인지·회차 때인지 보는 간격
    pub tick: Duration,
    /// 회차 간격. 리더가 된 뒤 첫 회차는 이것과 60초 가운데 짧은 것 뒤다.
    pub interval: Duration,
    /// 디스크 이동이 끝난 뒤 이만큼은 셈하지 않는다. 노드가 풀 사용량을 15초마다 알리므로 그 전에는 옮긴 디스크가 원본에
    /// 남은 것으로 보인다.
    pub settle: Duration,
}

impl Default for StorageBalancerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(10),
            interval: Duration::from_secs(15 * 60),
            settle: Duration::from_secs(60),
        }
    }
}

/// 스토리지 균형 조정기. 위트니스가 아닌 모든 노드에서 띄우고, 리더인 노드에서만 일한다.
pub struct StorageBalancer {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl StorageBalancer {
    pub fn spawn(state: Arc<AppState>, config: StorageBalancerConfig) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, config, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// 이 리더의 기억. 리더 자리를 잃으면 비운다.
#[derive(Debug, Default)]
struct Memory {
    due: Option<Instant>,
    settings: Option<StorageBalanceSettings>,
    /// 지난 회차에 시작한 Task. 모두 끝나면 간격을 기다리지 않고 다시 셈한다.
    started: Vec<Uuid>,
    /// 시작이 거절된 디스크와 그 때(유닉스 초)
    refused: BTreeMap<Uuid, u64>,
}

async fn run(
    state: Arc<AppState>,
    config: StorageBalancerConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut memory = Memory::default();
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        // 선거 중에는 읽기 장벽이 오래 걸릴 수 있으므로 종료 요청과 겨룬다.
        tokio::select! {
            _ = &mut shutdown => return,
            r = tick(&state, &config, &mut memory) => if let Err(e) = r {
                tracing::warn!(code = e.code, error = %e.message, "cannot compute storage moves");
            }
        }
    }
}

async fn tick(
    app: &Arc<AppState>,
    config: &StorageBalancerConfig,
    m: &mut Memory,
) -> Result<(), ApiError> {
    let cluster = &app.cluster;
    if cluster.members().leader != Some(cluster.id()) {
        if m.due.is_some() {
            *m = Memory::default();
            app.placement.update(|b| b.storage = Default::default());
        }
        return Ok(());
    }
    // 복구 보류(계획 143-3) 중에는 옮기지 않는다.
    if crate::restore_hold::active(cluster) {
        return Ok(());
    }
    let now = Instant::now();
    let settings = crate::settings::current(cluster)?.spec.storage_balance();
    let mut due = match m.due {
        None => now + config.interval.min(FIRST_RUN),
        Some(due) => due,
    };
    if m.settings.as_ref().is_some_and(|s| *s != settings) {
        // 옛 설정의 추천을 적용하지 않게 비우고 곧바로 다시 셈한다.
        app.placement.update(|b| b.storage = Default::default());
        due = now;
    }
    if !m.started.is_empty() && finished(app, &m.started)? {
        m.started.clear();
        due = due.min(now + config.settle);
    }
    m.settings = Some(settings.clone());
    if now >= due && !settings.groups.is_empty() {
        // 실패해도 다음 회차까지 기다린다.
        m.due = Some(now + config.interval);
        due = match run_once(app, m, &settings, config.settle).await? {
            Some(again) => Instant::now() + again,
            None => now + config.interval,
        };
    }
    m.due = Some(due);
    let next = unix_now() + due.saturating_duration_since(Instant::now()).as_secs();
    app.placement.update(|b| {
        b.storage.next_run = (!settings.groups.is_empty()).then_some(next);
    });
    Ok(())
}

/// Task가 모두 끝났는지(지워진 것도 끝난 것이다)
fn finished(app: &AppState, tasks: &[Uuid]) -> Result<bool, ApiError> {
    for id in tasks {
        if let Some(t) = app.cluster.get::<TaskSpec>(*id)?
            && !t.status.state.is_finished()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// 한 회차. 방금 끝난 이동 때문에 아직 셈할 수 없으면 다시 볼 때까지의 시간을 돌려준다.
async fn run_once(
    app: &Arc<AppState>,
    m: &mut Memory,
    settings: &StorageBalanceSettings,
    settle: Duration,
) -> Result<Option<Duration>, ApiError> {
    // 새 리더는 이전 커밋을 아직 적용하지 않았을 수 있으므로 장벽 뒤에 읽는다.
    app.cluster.read_barrier().await?;
    let unix = unix_now();
    let tasks = app.cluster.list::<TaskSpec>()?.1;
    if settling(app, &tasks, settle, unix)? {
        return Ok(Some(settle));
    }
    m.refused
        .retain(|_, at| at.saturating_add(REFUSED_FOR.as_secs()) > unix);
    let forecast = match settings.days {
        0 => None,
        _ => match crate::forecast::cached(app, DEFAULT_WINDOW, 1.0).await {
            Ok(f) => Some(f),
            Err(e) => {
                tracing::debug!(code = e.code, error = %e.message, "storage balance runs without the capacity forecast");
                None
            }
        },
    };
    let round = {
        let (app, settings) = (app.clone(), settings.clone());
        let pools = forecast.as_ref().map(|f| f.pools.clone());
        let refused: BTreeSet<Uuid> = m.refused.keys().copied().collect();
        // 볼륨 × 풀만큼 걸리므로 실행기 밖에서 한다.
        tokio::task::spawn_blocking(move || {
            compute(&app, &settings, &pools.unwrap_or_default(), &refused, unix)
        })
        .await
        .map_err(|e| ApiError::internal(format!("storage balance: {e}")))??
    };
    let nodes = app.cluster.list::<NodeSpec>()?.1;
    let paused = match settings.mode {
        PlacementMode::Auto => paused(&nodes, upgrading(app)?),
        _ => None,
    };
    let mut moves = round.moves();
    // 셈하는 사이 바뀐 설정으로는 시작하지 않는다(다음 틱이 새 설정으로 다시 셈한다).
    let same = crate::settings::current(&app.cluster)?
        .spec
        .storage_balance()
        == *settings;
    if settings.mode == PlacementMode::Auto && paused.is_none() && same {
        for n in round.model.startable(&round.plan, MAX_RUNNING) {
            start(app, m, &mut moves[n], unix).await;
        }
    }
    let before = app.placement.read().storage;
    // 아직 옮기고 있는 지난 추천은 끝날 때까지 보인다.
    let open = |d: &StorageMoveDisk| {
        tasks.iter().any(|t| {
            t.spec.target == d.volume
                && !t.status.state.is_finished()
                && matches!(t.spec.op, TaskOp::VolumeMove { .. })
        })
    };
    let mut all: Vec<StorageMove> = before
        .moves
        .into_iter()
        .filter(|old| old.disks.iter().any(open))
        .collect();
    all.extend(moves);
    let view = StorageBalanceStatus {
        settings: settings.clone(),
        last_run: Some(unix),
        next_run: None,
        paused,
        forecast: forecast.is_some(),
        groups: round.groups(settings, &nodes),
        moves: all,
        hidden_moves: 0,
    };
    app.placement.update(|b| b.storage = view);
    Ok(None)
}

/// 풀의 사용량이 아직 디스크 이동을 따라오지 못했는지: 끝난 지 `settle`이 안 됐거나, 볼륨은 이미 대상 풀에 있는데 원본의 사본을
/// 지우는 중이다(`wipe_on_delete`면 오래 걸린다). 노드의 시계가 앞서도 그만큼 멈추지 않고, 꺼진 노드의 Task는 기다리지 않는다.
fn settling(app: &AppState, tasks: &[Task], settle: Duration, unix: u64) -> Result<bool, ApiError> {
    for t in tasks {
        let TaskOp::VolumeMove { pool } = &t.spec.op else {
            continue;
        };
        if t.status.state.is_finished() {
            // 끝난 시각이 없으면(옛 빌드가 끝낸 Task) 기다리지 않는다.
            let since = t.status.finished_at.map(|at| (at / 1000).abs_diff(unix));
            if since.is_some_and(|s| s < settle.as_secs()) {
                return Ok(true);
            }
            continue;
        }
        let node = app.cluster.get::<NodeSpec>(t.spec.node)?;
        let volume = app.cluster.get::<VolumeSpec>(t.spec.target)?;
        if node.is_some_and(|n| n.status.online) && volume.is_some_and(|v| v.spec.pool == *pool) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn upgrading(app: &AppState) -> Result<bool, ApiError> {
    let (_, upgrades) = app.cluster.list::<ClusterUpgradeSpec>()?;
    Ok(upgrades.iter().any(|u| !u.status.state.is_finished()))
}

/// 스스로 옮기지 않을 까닭: 클러스터 업그레이드, 비우는 중이거나 꺼지는 노드. 디스크 이동이 비우기와 같은 VM의 줄에서 겨루지
/// 않게 한다. 업그레이드는 노드와 노드 사이·VM을 되돌려 옮기는 동안에는 유지보수 중인 노드가 없어 따로 본다.
fn paused(nodes: &[Node], upgrading: bool) -> Option<StorageBalancePause> {
    if upgrading {
        return Some(StorageBalancePause {
            code: StorageBalancePauseCode::Upgrading,
            node: None,
        });
    }
    let first = |code, f: &dyn Fn(&&Node) -> bool| {
        let node = nodes.iter().filter(|n| f(n)).map(|n| &n.name).min()?;
        Some(StorageBalancePause {
            code,
            node: Some(node.clone()),
        })
    };
    first(StorageBalancePauseCode::Maintenance, &|n| {
        n.spec.maintenance
    })
    .or_else(|| {
        first(StorageBalancePauseCode::ShuttingDown, &|n| {
            n.status.shutdown.is_some()
        })
    })
}

/// 추천 하나를 시작한다: 디스크마다 이동 Task(한 VM의 것은 차례로 돈다)와 감사 하나. 하나라도 막히면 아무것도 시작하지 않는다(VM의
/// 디스크가 두 풀로 나뉘지 않게).
async fn start(app: &AppState, m: &mut Memory, mv: &mut StorageMove, unix: u64) {
    let _lock = app.vm_lock.lock().await;
    let mut volumes = Vec::new();
    for d in &mv.disks {
        match movable(app, d.volume, &mv.from_pool, &mv.to_pool) {
            Ok(v) => volumes.push(v),
            Err(e) => return refused(m, d, &e, unix),
        }
    }
    for (d, volume) in mv.disks.iter_mut().zip(&volumes) {
        match begin_move(app, volume, &mv.to_pool).await.map(|(t, _)| t) {
            Ok(task) => {
                let pct = |v: u16| f64::from(v) / 10.0;
                let detail = format!(
                    "auto: {} moves from pool {} ({:.1}% -> {:.1}%) to {} ({:.1}% -> {:.1}%) on node {}",
                    d.name,
                    mv.from_pool,
                    pct(mv.from_before),
                    pct(mv.from_after),
                    mv.to_pool,
                    pct(mv.to_before),
                    pct(mv.to_after),
                    mv.node
                );
                tracing::info!(task = %task.id, "storage balance: {detail}");
                let target = AuditTarget {
                    kind: "volumes".into(),
                    key: d.name.clone(),
                };
                app.audit
                    .record(system_entry("storage.balance-move", target, detail));
                d.task = Some(task.id);
                m.started.push(task.id);
            }
            Err(e) => return refused(m, d, &e, unix),
        }
    }
}

fn refused(m: &mut Memory, d: &StorageMoveDisk, e: &ApiError, unix: u64) {
    tracing::info!(
        volume = %d.name,
        code = e.code,
        error = %e.message,
        "storage balance: cannot move the disk"
    );
    m.refused.insert(d.volume, unix);
}

/// 아직 `from`에 있고 `to`로 옮길 수 있는 볼륨 `id`
fn movable(app: &AppState, id: Uuid, from: &str, to: &str) -> Result<Volume, ApiError> {
    let volume = app
        .cluster
        .get::<VolumeSpec>(id)?
        .filter(|v| v.spec.pool == from)
        .ok_or_else(|| ApiError::not_found(format!("volume {id} is no longer in pool {from:?}")))?;
    let (_, problems) = plan_move(app, &volume, to)?;
    crate::volumes::check_not_deleting(app, &volume)?;
    match problems.into_iter().next() {
        Some(problem) => Err(problem),
        None => Ok(volume),
    }
}

/// 한 회차의 셈과 그 재료
struct Round {
    model: Model,
    plan: Plan,
    /// 볼륨 → 복사할 노드 이름
    nodes: BTreeMap<Uuid, String>,
    vms: BTreeMap<Uuid, String>,
    off: bool,
}

/// 셈한 이동마다 손으로 옮길 때와 같은 검사를 하고, 막힌 것은 빼고 다시 셈한다. 막힌 것이 [`MAX_RETRIES`]보다 많으면 그 앞까지
/// 통과한 이동만 낸다.
fn compute(
    app: &AppState,
    settings: &StorageBalanceSettings,
    forecast: &[PoolForecast],
    refused: &BTreeSet<Uuid>,
    unix: u64,
) -> Result<Round, ApiError> {
    let cluster = &app.cluster;
    let mut model = Model::load(cluster, settings, forecast, refused, unix)?;
    let qcow2 = knows_lvm_qcow2(&cluster.list::<NodeSpec>()?.1);
    let off = settings.mode == PlacementMode::Off;
    let mut nodes = BTreeMap::new();
    let mut checked: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut retries = 0;
    let mut max = if off { 0 } else { MAX_MOVES };
    let plan = loop {
        let plan = model.plan(max, qcow2);
        let mut bad = None;
        let picked = plan
            .moves
            .iter()
            .enumerate()
            .flat_map(|(n, m)| m.disks.iter().map(move |d| (n, *d, m.to)));
        for (n, disk, to) in picked {
            if !checked.insert((disk, to)) {
                continue;
            }
            let d = &model.disks[disk];
            let volume = cluster.get::<VolumeSpec>(d.id)?;
            let problem = match &volume {
                None => Some("the volume is gone".to_string()),
                Some(v) => {
                    let (planned, problems) = plan_move(app, v, &model.places[to].pool_name)?;
                    nodes.insert(d.id, planned.node_name.unwrap_or_default());
                    problems.first().map(|e| e.message.clone())
                }
            };
            if let Some(problem) = problem {
                tracing::debug!(volume = %d.name, problem, "storage balance skips a disk");
                bad = Some((n, disk, to));
                break;
            }
        }
        let Some((n, disk, to)) = bad else { break plan };
        if retries == MAX_RETRIES {
            // 셈은 차례로 고르므로 앞의 `n`개는 그대로 나온다.
            max = n;
        } else {
            model.refuse(disk, to, qcow2);
            retries += 1;
        }
    };
    let vms = cluster.list::<VmSpec>()?.1;
    Ok(Round {
        model,
        plan,
        nodes,
        vms: vms.into_iter().map(|vm| (vm.id, vm.name)).collect(),
        off,
    })
}

impl Round {
    fn moves(&self) -> Vec<StorageMove> {
        let m = &self.model;
        self.plan
            .moves
            .iter()
            .map(|p| {
                let to = &m.places[p.to];
                let first = &m.disks[p.disks[0]];
                StorageMove {
                    disks: p
                        .disks
                        .iter()
                        .map(|i| &m.disks[*i])
                        .map(|d| StorageMoveDisk {
                            volume: d.id,
                            name: d.name.clone(),
                            bytes: m.cost(d, to),
                            task: None,
                        })
                        .collect(),
                    vm_name: first.vm.and_then(|vm| self.vms.get(&vm)).cloned(),
                    from_pool: m.places[first.place].pool_name.clone(),
                    to_pool: to.pool_name.clone(),
                    node: self.nodes.get(&first.id).cloned().unwrap_or_default(),
                    live: first.live,
                    splits_vm: p.splits_vm,
                    declared: p.disks.iter().any(|i| m.disks[*i].declared),
                    from_before: p.from_before,
                    from_after: p.from_after,
                    to_before: p.to_before,
                    to_after: p.to_after,
                }
            })
            .collect()
    }

    fn groups(
        &self,
        settings: &StorageBalanceSettings,
        nodes: &[Node],
    ) -> Vec<StorageBalanceGroupView> {
        let m = &self.model;
        let place = |(i, p): (usize, &crate::storage_balance::Place)| {
            let reason = m.pressure(p, p.used);
            // 끔이면 옮길 것을 고르지 않으므로 모자란 크기도 말하지 않는다.
            let sought = reason.is_some() && !self.off;
            StoragePlace {
                pool: p.pool,
                pool_name: p.pool_name.clone(),
                node: p.node.and_then(|id| {
                    let node = nodes.iter().find(|n| n.id == id)?;
                    Some(node.name.clone())
                }),
                ready: p.ready,
                total_bytes: p.total,
                used_bytes: p.used,
                after_bytes: self.plan.after[i],
                growth_per_day: p.growth,
                full_in_days: p.full_in_days(p.used),
                reason,
                short_bytes: if sought { self.plan.short[i] } else { 0 },
                no_room: sought && self.plan.no_room[i],
                blocked: if sought { m.blocked(i) } else { Vec::new() },
            }
        };
        settings
            .groups
            .iter()
            .enumerate()
            .map(|(g, group)| {
                let mut places: Vec<StoragePlace> = m
                    .places
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.group == g)
                    .map(place)
                    .collect();
                places.sort_by(|a, b| (&a.pool_name, &a.node).cmp(&(&b.pool_name, &b.node)));
                StorageBalanceGroupView {
                    name: group.name.clone(),
                    places,
                }
            })
            .collect()
    }
}

/// 스토리지 균형: 설정, 묶음마다 풀의 사용률과 가득 차기까지의 날 수, 리더의 마지막 회차가 추천한 디스크 이동. 추천은 디스크마다
/// `POST /volumes/{key}/move`로 적용한다. 이미 옮긴 디스크는 빼고, 옮기는 중이면 그 Task를 단다. 볼 수 없는 풀의 자리는 빼고,
/// 볼 수 없는 볼륨이나 풀의 추천은 수(`hidden_moves`)로만 준다. 루트 `cluster.read`. 리더가 아닌 노드는 리더에 묻고, 묻지
/// 못하면 503 `placement_unavailable`, 리더가 옛 버전이면 409 `cluster_upgrading`이다.
#[utoipa::path(get, path = "/storage-balance", tag = "storage",
    responses((status = 200, body = StorageBalanceStatus), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn get_storage_balance(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<StorageBalanceStatus>, ApiError> {
    state.authorize(&principal, Action::Read, NodeSpec::KIND)?;
    let status = crate::score::status(&state).await?.storage;
    let mut status = *status.ok_or_else(|| {
        ApiError::conflict(
            "cluster_upgrading",
            "the leader does not support storage balancing yet; upgrade it first",
        )
    })?;
    let volumes: BTreeMap<Uuid, Volume> = state
        .cluster
        .list::<VolumeSpec>()?
        .1
        .into_iter()
        .map(|v| (v.id, v))
        .collect();
    let tasks = state.cluster.list::<TaskSpec>()?.1;
    for m in &mut status.moves {
        m.disks.retain(|d| {
            volumes
                .get(&d.volume)
                .is_some_and(|v| v.spec.pool == m.from_pool)
        });
        for d in &mut m.disks {
            d.task = tasks
                .iter()
                .find(|t| {
                    t.spec.target == d.volume
                        && !t.status.state.is_finished()
                        && matches!(t.spec.op, TaskOp::VolumeMove { .. })
                })
                .map(|t| t.id);
        }
    }
    status.moves.retain(|m| !m.disks.is_empty());
    let owners = Owners::load(&state.cluster)?;
    let pool = |name: &str| Owned::object(owners.pool(name));
    for g in &mut status.groups {
        g.places = state
            .authz
            .filter_by(&principal, std::mem::take(&mut g.places), |p| {
                pool(&p.pool_name)
            })?;
    }
    let count = status.moves.len();
    let volume = |m: &StorageMove| {
        let v = &volumes[&m.disks[0].volume];
        let iso = v.spec.content == VolumeContent::Iso;
        Owned::object(owners.volume(&v.name, &v.spec.pool, iso))
    };
    let mut moves = std::mem::take(&mut status.moves);
    moves = state.authz.filter_by(&principal, moves, volume)?;
    moves = state
        .authz
        .filter_by(&principal, moves, |m| pool(&m.from_pool))?;
    moves = state
        .authz
        .filter_by(&principal, moves, |m| pool(&m.to_pool))?;
    status.hidden_moves = u32::try_from(count - moves.len()).unwrap_or(u32::MAX);
    status.moves = moves;
    Ok(Json(status))
}

/// 게시판의 상태(리더가 [`crate::placement_board::placement_status`]에 싣는다): 회차 전이면 설정만 있다.
pub(crate) fn board_status(
    board: StorageBalanceStatus,
    settings: StorageBalanceSettings,
) -> Box<StorageBalanceStatus> {
    Box::new(StorageBalanceStatus { settings, ..board })
}
