//! 노드 비우기 Task(설계 §3.2): 비울 노드의 실행 중인 VM을 줄 순서(HA 우선순위 높은 VM, 메모리 작은 VM, 이름 — 계획 118)로
//! 보내기 칸 수(설정 `migration.send`, 기본 2)만큼 함께 다른 노드로 라이브 마이그레이션한다(입장 제어가 몫을 나눈다). 꺼서 옮기기도
//! 같은 칸 수 안에서 함께 간다(계획 149). 묶음은 혼자 간다. 클러스터 업그레이드가 "잠깐 멈춤"으로 고른 VM은 남기고 "꺼서 옮기기"는 꺼서 옮긴다. 옮기지 못한 VM은 건너뛰고 끝에 이유와 함께 실패로 알린다. 이 노드로 들어오던
//! 마이그레이션은 끝나기를 기다려 그 VM도 옮기므로, 성공하면 노드가 비어 있다. hard `affinity`로 묶인 VM은
//! 묶음 전체를 받을 수 있는 노드로 차례로 옮긴다(첫 VM이 간 뒤 나머지는 규칙 때문에 그 노드로만 간다). 그 노드의
//! 파일 복원 세션(계획 69)은 먼저 닫는다. GPU VM(계획 94-5)·기밀 VM(계획 106)은 라이브로 옮기지 않고 VM의 `gpu_policy`대로
//! 한다: `block`이면 남기고 끝에 "N GPU VM(s) block the drain: …"·"N confidential VM(s) block the drain: …"으로 실패,
//! `restart`면 꺼서 옮기기(`vm-move-cold`), `stop`이면 끈다.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;

use orbivisor_types::ft::{FtReason, FtState};
use orbivisor_types::hotplug;
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::upgrade::{ClusterUpgradeSpec, VmAction};
use orbivisor_types::vm::{DiskMove, MigrationStatus, PowerState, Vm, VmPhase, VmSpec};
use tokio::time::Instant;
use uuid::Uuid;

use super::{Ctx, TaskRunnerConfig};
use crate::cluster::missing_feature;
use crate::error::ApiError;
use crate::ft::{failed_starts, started_at};
use crate::placement::{self, Assign, affinity_partners, hard_violations};
use crate::scheduler::{
    Inventory, disk_moves, migration_fits_with, migration_moves, pick_ft_secondary, replica_moves,
};
use crate::score::{self, Scorer};
use crate::snapshots::count_snapshots;
use crate::state::AppState;
use crate::trust_placement::restart_refusal;
use crate::vms::{RuleCheck, local_cdrom, start_migration};

/// VM 하나를 옮겨 본 결과
enum Outcome {
    Moved,
    /// 옮길 것이 없어졌다(꺼졌거나 지워졌거나 다른 노드로 갔다).
    Gone,
    /// 옮기지 못했다(이유)
    NotMoved(String),
    /// 정책 `block`인 GPU VM·기밀 VM이라 옮기지 않았다(계획 94-5·106)
    GpuBlocked,
    /// 묶음의 한 구성원 때문에 묶음 전체를 옮기지 못했다(상대들 id·이름·이유, 이 VM의 이유). 막은 구성원이
    /// 아닌 구성원의 이유는 `affinity partner <막은 구성원>: <이유>`다.
    BundleNotMoved(Vec<(Uuid, String, String)>, String),
}

/// 옮길 것이 없어졌다가 이 노드에 다시 나타난 VM을 다시 보는 횟수. 그 뒤에도 다시 나타나면 `busy`로
/// 남긴다(비우기가 끝나게).
const MAX_GONE: u32 = 3;

/// HVF(macOS) 노드의 hypervisor 이름. HVF는 VM을 마이그레이션하지 못한다.
const HVF: &str = "qemu-hvf";

/// 노드 `node`의 이중화한 VM `vm`이 아직 보호되지 않았지만 다시 시작하는 중인지. 시작하지 못한 까닭이 있거나 사용자가 풀었으면 아니다. 둘
/// 노드가 없다고 적혔어도 지금 있으면 관리자가 곧 시작한다(업그레이드가 앞 노드의 유지보수를 막 풀었을 때).
fn being_protected(vm: &Vm, inv: &Inventory, tasks: &[Task], node: Uuid) -> bool {
    vm.spec.ft.is_some()
        && vm.status.ft.as_ref().is_some_and(|ft| match &ft.state {
            FtState::Seeding => true,
            FtState::Unprotected { reason } | FtState::Solo { reason, .. } => {
                !matches!(reason, FtReason::Failed { .. })
                    || (failed_starts(tasks, vm.id, started_at(vm)).0 == 0
                        && pick_ft_secondary(vm, inv, node).is_ok())
            }
            FtState::Protected | FtState::Paused { .. } => false,
        })
}

/// 노드 `node`를 비운다. 노드의 유지보수가 끝나면 멈춘다.
pub(super) async fn drain(ctx: &Ctx, node: Uuid) -> Result<(), String> {
    let state = ctx
        .config
        .api
        .clone()
        .ok_or("this node cannot create migration tasks")?;
    // 이 노드의 파일 복원 세션을 닫는다(계획 69 §13 — 세션은 VM이 아니라 옮기지 않는다). 유지보수 노드에는 새 세션을 열지
    // 않는다.
    let closed = crate::file_restore::close_node_sessions(
        &state,
        node,
        "closed because its node is being drained",
    )
    .await;
    if closed > 0 {
        tracing::info!(%node, sessions = closed, "closed file restore sessions on the draining node");
    }
    // 옮긴 VM. 다시 들어오면 한 번 더 옮기지 않고 옮기지 못한 VM으로 남긴다.
    let mut moved = HashSet::new();
    // VM마다 옮길 것이 없어졌던 횟수. 다시 나타나면(예: 껐다 다시 켬) 다시 본다.
    let mut gone: HashMap<Uuid, u32> = HashMap::new();
    // 옮기지 못한 VM(id → 이름, 이유). 다시 보지 않는다.
    let mut not_moved: HashMap<Uuid, (String, String)> = HashMap::new();
    // 정책 `block`으로 남긴 GPU VM·기밀 VM(계획 94-5·106 — `not_moved`에도 있다) → 라이브로 못 옮기는 까닭
    // ([`crate::scheduler::cold_only`])
    let mut gpu_blocked: HashMap<Uuid, &'static str> = HashMap::new();
    // 계획 118: 보내기 칸 수만큼 함께 옮긴다(입장 제어가 몫을 나눈다). 도는 옮기기(VM → 대상)와 그 기다림
    let send = crate::admission::migration_settings(&ctx.cluster)
        .map(|m| m.limits(1).send as usize)
        .unwrap_or(1)
        .max(1);
    let mut planned: HashMap<Uuid, Uuid> = HashMap::new();
    let mut inflight: FuturesUnordered<Moving<'_>> = FuturesUnordered::new();
    // FT 보조가 풀리기를 기다리는 끝
    let mut seconds_until = None;
    // 다시 이중화하는 중인 VM이 보호되기를 기다리는 끝
    let mut protected_until = None;
    loop {
        if let Err(e) = in_maintenance(ctx, node) {
            // 이미 낸 마이그레이션은 멈추지 않으므로 끝나기를 기다린 뒤 멈춘다(Task가 끝났는데 VM이 아직 옮겨 가는
            // 중이지 않게).
            while inflight.next().await.is_some() {}
            return Err(e);
        }
        // 끝난 옮기기를 거둔다.
        while let Some(Some(done)) = inflight.next().now_or_never() {
            settle_outcome(done, &mut planned, &mut moved, &mut gone, &mut not_moved);
        }
        // 계획 118: 클러스터 업그레이드가 고른 VM 처리(잠깐 멈춤은 남기고, 꺼서 옮기기는 꺼서 옮긴다)
        let actions = upgrade_vm_actions(ctx, node);
        let (_, mut vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
        // 템플릿(계획 58)은 켜지지 않으므로 옮길 것이 없다(방어로 뺀다).
        vms.retain(|v| {
            v.spec.node == Some(node)
                && v.spec.power == PowerState::Running
                && !v.spec.template
                // 신뢰되지 않은 이 노드가 켜지 않아 꺼져 있는 VM(계획 205)은 옮길 것이 없다.
                && !(v.status.phase == VmPhase::Stopped
                    && restart_refusal(&ctx.cluster, v).is_ok_and(|why| why.is_some()))
                // 계획 90: 다른 클러스터에서 옮겨 오는 중인 VM은 아직 이 클러스터 것이 아니다.
                && !v.status.fleet_held()
                && !not_moved.contains_key(&v.id)
                && !planned.contains_key(&v.id)
                && actions.get(&v.id) != Some(&VmAction::Stay)
        });
        // 아직 넘길 수 없는 이중화한 VM
        let mut starting = HashSet::new();
        if vms.iter().any(|v| v.spec.ft.is_some()) {
            let inv = Inventory::load(&ctx.cluster).map_err(|e| e.to_string())?;
            let tasks = ctx.cluster.list::<TaskSpec>().map_err(|e| e.to_string())?.1;
            let waits = |v: &&Vm| being_protected(v, &inv, &tasks, node);
            starting.extend(vms.iter().filter(waits).map(|v| v.id));
        }
        // 계획 118 줄 순서: HA 우선순위 높은 VM, 메모리 작은 VM, 이름
        vms.sort_by(|a, b| {
            // 아직 넘길 수 없는 이중화한 VM은 나머지를 옮긴 뒤에 본다.
            (starting.contains(&a.id).cmp(&starting.contains(&b.id)))
                .then(priority(b).cmp(&priority(a)))
                .then(a.spec.memory_mib.cmp(&b.spec.memory_mib))
                .then(a.name.cmp(&b.name))
        });
        let Some(vm) = vms.into_iter().next() else {
            if let Some(done) = inflight.next().await {
                settle_outcome(done, &mut planned, &mut moved, &mut gone, &mut not_moved);
                continue;
            }
            // 이 노드로 들어오는 마이그레이션이 끝나기를 기다려 다시 본다(들어온 VM도 옮긴다).
            if !incoming(ctx, node, &not_moved)?.is_empty() {
                wait_for_incoming(ctx, node, &mut not_moved).await?;
                continue;
            }
            // 이 노드의 FT 보조(계획 177)는 주의 노드가 유지보수를 보고 푼다. 시작하던 것은 끝난 뒤에 풀린다.
            let seconds = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?.1;
            let left = seconds
                .into_iter()
                .filter(|v| v.status.ft_pairs_on(node) && !not_moved.contains_key(&v.id));
            let left: Vec<Vm> = left.collect();
            if left.is_empty() {
                break;
            }
            if Instant::now()
                >= *seconds_until.get_or_insert(Instant::now() + ctx.config.migration_timeout)
            {
                let why = "the standby of a fault tolerant VM is still here";
                not_moved.extend(left.into_iter().map(|v| (v.id, (v.name, why.into()))));
                continue;
            }
            tokio::time::sleep(ctx.config.poll_interval).await;
            continue;
        };
        if inflight.len() >= send {
            if let Some(done) = inflight.next().await {
                settle_outcome(done, &mut planned, &mut moved, &mut gone, &mut not_moved);
            }
            continue;
        }
        // 이중화한 VM(계획 177)은 옮기지 않고 상대에게 넘긴다.
        if vm.spec.ft.is_some() {
            // 보조의 노드가 막 돌아왔으면(업그레이드가 앞 노드를 올린 직후) 곧 다시 보호된다.
            if starting.contains(&vm.id)
                && Instant::now()
                    < *protected_until.get_or_insert(Instant::now() + ctx.config.migration_timeout)
            {
                tokio::time::sleep(ctx.config.poll_interval).await;
                continue;
            }
            let handed = match &ctx.config.ft {
                Some(ft) => ft.yield_to_partner(vm.id).await.map_err(|e| e.to_string()),
                None => Err("this node cannot run fault tolerant VMs".into()),
            };
            if let Err(why) = handed {
                let reason = format!("fault tolerant VM not handed over: {why}");
                tracing::warn!(vm = %vm.name, reason, "cannot move a VM off the node being drained");
                not_moved.insert(vm.id, (vm.name, reason));
            }
            continue;
        }
        let cold = crate::scheduler::cold_only(&vm).is_some()
            || actions.get(&vm.id) == Some(&VmAction::Cold);
        let reason = if moved.contains(&vm.id) {
            Some("moved back during the drain".to_string())
        } else if gone.get(&vm.id).is_some_and(|n| *n >= MAX_GONE) {
            Some("busy".to_string())
        } else {
            // 회차마다 리더가 아는 부하를 다시 읽는다. 옮기는 VM 자신의 부하는 모름으로 둔다.
            let mut scoring = score::scorer(&state, true).await;
            scoring.loads = scoring.loads.without_vms();
            let scorer = scoring.scorer();
            // 계획 149: 꺼서 옮기기도 Task를 낸 뒤 함께 도는 옮기기로 기다린다.
            let begun = if cold {
                let why = crate::scheduler::cold_only(&vm);
                let begun =
                    match move_gpu_vm(ctx, &state, node, &vm, &scorer, &planned, why.is_none())
                        .await
                    {
                        Ok(begun) => begun,
                        // 이미 낸 옮기기가 끝나기를 기다린 뒤 멈춘다(맨 위와 같다).
                        Err(e) => {
                            while inflight.next().await.is_some() {}
                            return Err(e);
                        }
                    };
                if let (Some(why), Begin::Done(Outcome::GpuBlocked)) = (why, &begun) {
                    gpu_blocked.insert(vm.id, why);
                }
                Ok(begun)
            } else {
                begin_move(
                    ctx,
                    &state,
                    node,
                    &vm,
                    &not_moved,
                    &scorer,
                    &planned,
                    inflight.is_empty(),
                )
                .await
            };
            let outcome = match begun {
                // 유지보수가 끝났다(그 오류뿐이다) — 맨 위에서 도는 옮기기를 기다린 뒤 멈춘다.
                Err(_) => continue,
                Ok(Begin::Done(outcome)) => outcome,
                Ok(Begin::Deferred) => {
                    if let Some(done) = inflight.next().await {
                        settle_outcome(done, &mut planned, &mut moved, &mut gone, &mut not_moved);
                    }
                    continue;
                }
                Ok(Begin::Started { task, target, wait }) => {
                    planned.insert(vm.id, target);
                    let (id, name) = (vm.id, vm.name.clone());
                    inflight.push(Box::pin(async move {
                        (id, name, wait_migration(ctx, task, wait).await)
                    }));
                    continue;
                }
            };
            outcome_reason(vm.id, outcome, &mut moved, &mut gone, &mut not_moved)
        };
        if let Some(reason) = reason {
            tracing::warn!(vm = %vm.name, reason, "cannot move a VM off the node being drained");
            not_moved.insert(vm.id, (vm.name, reason));
        }
    }
    if not_moved.is_empty() {
        return Ok(());
    }
    // 계획 94-5·106: 정책 `block`인 GPU VM·기밀 VM은 따로 앞에 적는다(지금 옮길 수 없는 VM과 같은 모양).
    let (blocked, not_moved): (Vec<_>, Vec<_>) = not_moved
        .into_iter()
        .partition(|(id, _)| gpu_blocked.contains_key(id));
    let (gpus, blocked): (Vec<_>, Vec<_>) = blocked
        .into_iter()
        .partition(|(id, _)| gpu_blocked[id] == "has GPUs");
    let (containers, confidential): (Vec<_>, Vec<_>) = blocked
        .into_iter()
        .partition(|(id, _)| gpu_blocked[id] == "container");
    let mut parts = Vec::new();
    for (list, what) in [
        (gpus, "GPU VM(s) block the drain"),
        (confidential, "confidential VM(s) block the drain"),
        (containers, "container(s) block the drain"),
        (not_moved, "VM(s) were not moved"),
    ] {
        if list.is_empty() {
            continue;
        }
        let mut list: Vec<(String, String)> = list.into_iter().map(|(_, v)| v).collect();
        list.sort();
        let names: Vec<String> = list
            .iter()
            .map(|(name, reason)| format!("{name} ({reason})"))
            .collect();
        parts.push(format!("{} {what}: {}", list.len(), names.join(", ")));
    }
    Err(parts.join("; "))
}

/// VM의 HA 우선순위(없으면 기본 50)
fn priority(vm: &Vm) -> u8 {
    vm.spec.ha.as_ref().map_or(50, |h| h.priority)
}

/// 옮기기 결과를 적고 남길 이유를 돌려준다.
fn outcome_reason(
    id: Uuid,
    outcome: Outcome,
    moved: &mut HashSet<Uuid>,
    gone: &mut HashMap<Uuid, u32>,
    not_moved: &mut HashMap<Uuid, (String, String)>,
) -> Option<String> {
    match outcome {
        Outcome::GpuBlocked => Some(GPU_BLOCK.to_string()),
        Outcome::Moved => {
            moved.insert(id);
            None
        }
        Outcome::Gone => {
            *gone.entry(id).or_default() += 1;
            None
        }
        Outcome::NotMoved(reason) => Some(reason),
        Outcome::BundleNotMoved(partners, reason) => {
            for (id, name, why) in partners {
                not_moved.insert(id, (name, why));
            }
            Some(reason)
        }
    }
}

/// 함께 돈 옮기기 하나가 끝났다.
fn settle_outcome(
    (id, name, outcome): (Uuid, String, Outcome),
    planned: &mut HashMap<Uuid, Uuid>,
    moved: &mut HashSet<Uuid>,
    gone: &mut HashMap<Uuid, u32>,
    not_moved: &mut HashMap<Uuid, (String, String)>,
) {
    planned.remove(&id);
    if let Some(reason) = outcome_reason(id, outcome, moved, gone, not_moved) {
        tracing::warn!(vm = %name, reason, "cannot move a VM off the node being drained");
        not_moved.insert(id, (name, reason));
    }
}

/// 이 노드를 업그레이드하는 끝나지 않은 클러스터 업그레이드(계획 118)가 고른 VM별 처리
fn upgrade_vm_actions(ctx: &Ctx, node: Uuid) -> BTreeMap<Uuid, VmAction> {
    let Ok((_, upgrades)) = ctx.cluster.list::<ClusterUpgradeSpec>() else {
        return BTreeMap::new();
    };
    upgrades
        .into_iter()
        .filter(|u| u.status.state.is_active())
        .filter(|u| u.spec.nodes.iter().any(|n| n.node == node))
        .flat_map(|u| u.spec.vm_actions)
        .collect()
}

/// 정책 `block`인 GPU VM·기밀 VM이 비우기를 막는 까닭
const GPU_BLOCK: &str =
    "gpu_policy block: stop it, move it with `vm move --cold` or set gpu_policy restart or stop";

/// GPU VM·기밀 VM 하나를 그 정책대로 다룬다(계획 94-5·106): `block`은 남기고, `restart`는 받을 노드를 켤 때의 조건(GPU 자리)으로 골라 꺼서
/// 옮기는 Task를 내며(기다리는 것은 부르는 쪽 — 계획 149), `stop`은 끄고 꺼지기를 기다린다. `planned`(함께 도는 옮기기)는
/// 대상의 자리(메모리·GPU)를 잡은 것으로 센다.
async fn move_gpu_vm(
    ctx: &Ctx,
    state: &AppState,
    node: Uuid,
    vm: &Vm,
    scorer: &Scorer<'_>,
    planned: &HashMap<Uuid, Uuid>,
    force_cold: bool,
) -> Result<Begin, String> {
    use orbivisor_types::gpu::GpuMovePolicy;
    let done = |o| Ok(Begin::Done(o));
    match settle(ctx, node, vm.id).await {
        Ok(true) => {}
        Ok(false) => return done(Outcome::Gone),
        Err(e) => return done(Outcome::NotMoved(e)),
    }
    in_maintenance(ctx, node)?;
    // 계획 118: 업그레이드에서 "꺼서 옮기기"를 고른 VM
    let policy = if force_cold {
        GpuMovePolicy::Restart
    } else {
        crate::scheduler::gpu_policy(vm, crate::scheduler::cluster_gpu_policy(&ctx.cluster))
    };
    match policy {
        GpuMovePolicy::Block => done(Outcome::GpuBlocked),
        GpuMovePolicy::Stop => {
            if let Err(e) = crate::vms::modify_spec(state, vm.id, |spec| {
                spec.power = PowerState::Stopped;
                Ok(())
            })
            .await
            {
                return done(Outcome::NotMoved(e.message));
            }
            let deadline = Instant::now() + ctx.config.migration_timeout;
            loop {
                let Some(now) = ctx
                    .cluster
                    .get::<VmSpec>(vm.id)
                    .map_err(|e| e.to_string())?
                else {
                    return done(Outcome::Gone);
                };
                if now.spec.power == PowerState::Running {
                    return done(Outcome::NotMoved("started again during the drain".into()));
                }
                if matches!(now.status.phase, VmPhase::Stopped | VmPhase::Failed) {
                    return done(Outcome::Moved);
                }
                if Instant::now() >= deadline {
                    return done(Outcome::NotMoved("did not stop in time".into()));
                }
                tokio::time::sleep(ctx.config.poll_interval).await;
            }
        }
        GpuMovePolicy::Restart => {
            let mut inv = match Inventory::load(&ctx.cluster) {
                Ok(inv) => inv,
                Err(e) => return done(Outcome::NotMoved(e.to_string())),
            };
            mark_planned(&mut inv, planned);
            // 이 노드는 유지보수라 고르지 않는다. 받을 노드가 없으면 그 까닭(GPU 자리면 무엇이 모자란지)이다.
            let target = match crate::scheduler::schedule_with(vm, &inv, scorer) {
                Ok(target) => target,
                Err(e) => return done(Outcome::NotMoved(e.to_string())),
            };
            match crate::vms::start_cold_move(state, vm.id, target, node).await {
                Ok(task) => Ok(Begin::Started {
                    task: task.id,
                    target,
                    wait: migration_wait(&ctx.config, false),
                }),
                Err(e) => done(rejected(e)),
            }
        }
    }
}

/// 노드를 다시 읽는다. 유지보수가 끝났거나 노드가 지워졌으면 비우기를 멈추는 오류다.
fn in_maintenance(ctx: &Ctx, node: Uuid) -> Result<Node, String> {
    let me = ctx
        .cluster
        .get::<NodeSpec>(node)
        .map_err(|e| e.to_string())?
        .ok_or("node was deleted")?;
    if !me.spec.maintenance {
        return Err("drain stopped: maintenance ended".into());
    }
    Ok(me)
}

/// 이 노드로 들어오는 마이그레이션의 VM(id, 이름): 마이그레이션 대상이 이 노드인 VM과, 끝나지 않은
/// 이 노드로의 마이그레이션 Task의 VM. 옮기지 못한 VM은 뺀다.
fn incoming(
    ctx: &Ctx,
    node: Uuid,
    not_moved: &HashMap<Uuid, (String, String)>,
) -> Result<Vec<(Uuid, String)>, String> {
    let (_, vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
    let (_, tasks) = ctx.cluster.list::<TaskSpec>().map_err(|e| e.to_string())?;
    let mut ids: Vec<Uuid> = vms
        .iter()
        .filter(|v| v.status.migration.as_ref().is_some_and(|m| m.node == node))
        .map(|v| v.id)
        .chain(
            tasks
                .iter()
                .filter(|t| {
                    matches!(t.spec.op, TaskOp::VmMigrate { node: n, .. } if n == node)
                        && !t.status.state.is_finished()
                })
                .map(|t| t.spec.target),
        )
        .filter(|id| !not_moved.contains_key(id))
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids
        .into_iter()
        .map(|id| {
            let name = vms.iter().find(|v| v.id == id).map(|v| v.name.clone());
            (id, name.unwrap_or_else(|| id.to_string()))
        })
        .collect())
}

/// 이 노드로 들어오는 마이그레이션이 끝나기를 최대 `migration_timeout` 기다린다. 넘기면 아직 들어오는
/// VM은 `busy`로 남긴다.
async fn wait_for_incoming(
    ctx: &Ctx,
    node: Uuid,
    not_moved: &mut HashMap<Uuid, (String, String)>,
) -> Result<(), String> {
    let deadline = Instant::now() + ctx.config.migration_timeout;
    loop {
        tokio::time::sleep(ctx.config.poll_interval).await;
        in_maintenance(ctx, node)?;
        let incoming = incoming(ctx, node, not_moved)?;
        if incoming.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            for (id, name) in incoming {
                tracing::warn!(vm = %name, "a migration to the node being drained did not finish");
                not_moved.insert(id, (name, "busy".into()));
            }
            return Ok(());
        }
    }
}

/// 함께 도는 옮기기(`planned`: VM → 대상)가 아직 `Migrating`이 아니어도(입장 제어 줄, 꺼서 옮기기는 노드를 바꾸기 전까지)
/// 대상의 자리(메모리·CPU·GPU)를 잡은 것으로 센다(계획 118·149).
fn mark_planned(inv: &mut Inventory, planned: &HashMap<Uuid, Uuid>) {
    for v in inv.vms.iter_mut() {
        if let Some(target) = planned.get(&v.id)
            && v.status.migration.is_none()
        {
            v.status.migration = Some(MigrationStatus {
                node: *target,
                task: Uuid::nil(),
                disks: Vec::new(),
            });
        }
    }
}

/// 함께 도는 이동 하나(VM, 이름, 결과)
type Moving<'a> = Pin<Box<dyn Future<Output = (Uuid, String, Outcome)> + Send + 'a>>;

/// [`begin_move`]의 결과
enum Begin {
    /// 옮기지 않았다(결과).
    Done(Outcome),
    /// 묶음이라 혼자 가야 한다 — 도는 옮기기가 끝난 뒤 다시 본다.
    Deferred,
    /// 마이그레이션 Task를 냈다. 끝나기를 `wait`까지 기다린다.
    Started {
        task: Uuid,
        target: Uuid,
        wait: Duration,
    },
}

/// VM 하나를 다른 노드로 옮기는 마이그레이션 Task를 낸다(기다리는 것은 부르는 쪽). 유지보수가 끝났으면 비우기를 멈추는
/// 오류다. 이미 옮기지 못한 VM(`not_moved`)이 묶음에 있으면 옮기지 않는다(묶음이 갈라지지 않게). `planned`는 함께 도는
/// 옮기기(VM → 대상)로, 아직 `Migrating`이 아니어도(입장 제어 줄) 대상의 자리를 잡은 것으로 센다(계획 118). 묶음은
/// `alone`일 때만 낸다.
#[allow(clippy::too_many_arguments)]
async fn begin_move(
    ctx: &Ctx,
    state: &AppState,
    node: Uuid,
    vm: &Vm,
    not_moved: &HashMap<Uuid, (String, String)>,
    scorer: &Scorer<'_>,
    planned: &HashMap<Uuid, Uuid>,
    alone: bool,
) -> Result<Begin, String> {
    let done = |o| Ok(Begin::Done(o));
    match settle(ctx, node, vm.id).await {
        Ok(true) => {}
        Ok(false) => return done(Outcome::Gone),
        Err(e) => return done(Outcome::NotMoved(e)),
    }
    let me = in_maintenance(ctx, node)?;
    let mut inv = match Inventory::load(&ctx.cluster) {
        Ok(inv) => inv,
        Err(e) => return done(Outcome::NotMoved(e.to_string())),
    };
    mark_planned(&mut inv, planned);
    // 함께 옮길 묶음(첫째가 이 VM)과 구성원마다 옮길 디스크. 노드 로컬 풀의 디스크는 대상 노드의 같은 이름
    // 풀로 복사한다(`pool`은 주지 않는다).
    let bundle = bundle(vm, node, &inv);
    if bundle.len() > 1 && !alone {
        return Ok(Begin::Deferred);
    }
    if let Some(partner) = bundle[1..].iter().find(|v| not_moved.contains_key(&v.id)) {
        return done(Outcome::NotMoved(format!(
            "affinity partner {} could not move",
            partner.name
        )));
    }
    // 노드 로컬 풀의 ISO가 CD에 든 VM은 옮기지 않는다(마이그레이션의 409 `cdrom_local`과 같은 문구).
    if let Some(reason) = bundle.iter().find_map(|v| local_cdrom(v, &inv)) {
        return done(Outcome::NotMoved(reason));
    }
    let all_moves: Vec<Vec<DiskMove>> = bundle
        .iter()
        .map(|v| disk_moves(&v.spec, &inv, None))
        .collect();
    let moves = all_moves[0].clone();
    // 디스크를 옮길 수 없는 구성원이 하나라도 있으면 묶음 전체를 옮기지 않는다.
    if let Some((blocker, reason)) = disks_blocked(ctx, state, &bundle, &all_moves) {
        let why = |i: usize| {
            if i == blocker {
                reason.clone()
            } else {
                format!("affinity partner {}: {reason}", bundle[blocker].name)
            }
        };
        let partners = bundle
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, v)| (v.id, v.name.clone(), why(i)))
            .collect();
        return done(Outcome::BundleNotMoved(partners, why(0)));
    }
    let target = match target(
        &bundle,
        &inv,
        &all_moves,
        scorer,
        node,
        &me.status.hypervisor,
    ) {
        Ok(target) => target,
        Err(blocked) => return done(Outcome::NotMoved(blocked.message)),
    };
    // 묶음의 나머지는 아직 이 노드에 있지만 대상 노드로 함께 간다고 보고 규칙을 본다.
    let rules = RuleCheck::Group(bundle[1..].iter().map(|v| v.id).collect());
    let task = match start_migration(state, vm.id, target, None, Some(node), rules.clone()).await {
        // 확인과 만들기 사이에 다른 Task가 들어왔다. 한 번 더 자리 잡기를 기다려 다시 한다.
        Err(e) if e.code == "vm_busy" => {
            match settle(ctx, node, vm.id).await {
                Ok(true) => {}
                Ok(false) => return done(Outcome::Gone),
                Err(e) => return done(Outcome::NotMoved(e)),
            }
            in_maintenance(ctx, node)?;
            start_migration(state, vm.id, target, None, Some(node), rules).await
        }
        r => r,
    };
    match task {
        Ok((task, _)) => Ok(Begin::Started {
            task: task.id,
            target,
            wait: migration_wait(&ctx.config, !moves.is_empty()),
        }),
        Err(e) => done(rejected(e)),
    }
}

/// 비우기가 VM을 옮기지 못하는 까닭: 영어 문구(Task 이유·`last_error`·API)와, 화면이 번역할 code·값(비우기 미리 보기 —
/// 계획 84-9). code가 없으면 문구만 있다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Blocked {
    pub code: Option<&'static str>,
    pub params: BTreeMap<String, String>,
    pub message: String,
}

impl Blocked {
    pub(crate) fn coded(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code: Some(code),
            params: BTreeMap::new(),
            message: message.into(),
        }
    }

    pub(crate) fn with(mut self, key: &str, value: impl Into<String>) -> Self {
        self.params.insert(key.into(), value.into());
        self
    }
}

impl From<String> for Blocked {
    fn from(message: String) -> Self {
        Self {
            code: None,
            params: BTreeMap::new(),
            message,
        }
    }
}

/// 노드 `node`를 비울 때 묶음(`bundle`, 첫째가 옮길 VM — [`bundle`])을 옮길 노드. 없으면 비우기가 남길 이유다: HVF 노드,
/// 막은 배치 규칙, 모든 후보가 CPU·NUMA 때문에 받지 못함, 로컬 디스크를 받을 노드 없음, 자리 없음. 비우기 Task와 비우기
/// 미리 보기(시뮬레이션 `drain`, 계획 81)가 함께 쓴다. `hypervisor`는 비울 노드의 것이다.
pub(crate) fn target(
    bundle: &[Vm],
    inv: &Inventory,
    all_moves: &[Vec<DiskMove>],
    scorer: &Scorer,
    node: Uuid,
    hypervisor: &str,
) -> Result<Uuid, Blocked> {
    // HVF는 이 노드의 hypervisor 이름으로만 알 수 있다(macOS 노드).
    if hypervisor == HVF {
        return Err(Blocked::coded("hvf_node", "hvf node"));
    }
    // 계획 94-5·106: GPU VM·기밀 VM은 라이브로 옮기지 않는다(비우기는 정책대로 한다).
    if bundle.iter().any(|v| v.spec.ft.is_some()) {
        return Err(Blocked::coded(
            "ft_live_migration_unsupported",
            "fault tolerant VM (handed over to its standby, not migrated live)",
        ));
    }
    match bundle.iter().find_map(crate::scheduler::cold_only) {
        Some("has GPUs") => {
            return Err(Blocked::coded(
                "gpu_live_migration_unsupported",
                "GPU VM (not migrated live)",
            ));
        }
        Some("container") => {
            return Err(Blocked::coded(
                "container_live_migration_unsupported",
                "container (not migrated live)",
            ));
        }
        Some(_) => {
            return Err(Blocked::coded(
                "confidential_live_migration_unsupported",
                "confidential VM (not migrated live)",
            ));
        }
        None => {}
    }
    match pick_target(bundle, inv, all_moves, scorer) {
        Ok(target) => Ok(target),
        Err(rules) if !rules.is_empty() => {
            let rules = rules.join(", ");
            Err(
                Blocked::coded("placement_rule", format!("placement rule {rules}"))
                    .with("rules", rules),
            )
        }
        Err(_) => {
            // 모든 후보가 CPU·NUMA 때문에 받지 못하면 그 까닭이다(리뷰 2 #5 — 메모리를 찾게 하지 않는다).
            if let Some(b) = bundle
                .iter()
                .find_map(|v| crate::scheduler::blocks_every_move(v, inv, node))
            {
                return Err(Blocked {
                    code: Some(b.code),
                    params: b.params,
                    message: b.message,
                });
            }
            // 계획 86: 받을 노드가 오버커밋 한도에만 막혔으면 그 까닭(가장 여유 있는 노드)
            if let Some(s) = crate::scheduler::overcommit_bundle_hint(bundle, inv, Some(node)) {
                return Err(Blocked {
                    code: Some("overcommit"),
                    params: s.params,
                    message: s.message,
                });
            }
            // 옮길 디스크가 없었다면(공유 디스크처럼) 받을 노드가 있었으면 풀 때문이다.
            let stripped: Vec<Vm> = bundle
                .iter()
                .zip(all_moves)
                .map(|(v, m)| without_disks(v, inv, m))
                .collect();
            Err(
                if all_moves.iter().any(|m| !m.is_empty())
                    && pick_target(&stripped, inv, &vec![Vec::new(); stripped.len()], scorer)
                        .is_ok()
                {
                    Blocked::coded("local_disks", "no node can take its local disks")
                } else {
                    Blocked::coded("no_capacity", "no node with capacity")
                },
            )
        }
    }
}

/// 묶음의 어느 구성원이라도 노드 로컬 풀의 디스크(`all_moves[i]`)를 옮길 수 없으면 그 구성원의 순번과 이유:
/// 옮길 디스크가 있는데 저장소 마이그레이션을 모르는 노드가 있거나(옮길 디스크가 있는 첫 구성원) 그 구성원에
/// 스냅샷이 있다.
fn disks_blocked(
    ctx: &Ctx,
    state: &AppState,
    bundle: &[Vm],
    all_moves: &[Vec<DiskMove>],
) -> Option<(usize, String)> {
    let first = all_moves.iter().position(|m| !m.is_empty())?;
    match missing_feature(&ctx.cluster, "storage-migration") {
        Ok(old) if old.is_empty() => {}
        Ok(_) => {
            return Some((
                first,
                "disks on a local pool (some nodes do not support storage migration yet)".into(),
            ));
        }
        Err(e) => return Some((first, e.to_string())),
    }
    for (i, (member, moves)) in bundle.iter().zip(all_moves).enumerate() {
        if moves.is_empty() {
            continue;
        }
        match count_snapshots(state, member.id) {
            Ok(0) => {}
            Ok(_) => return Some((i, "disks on a local pool and snapshots".into())),
            Err(e) => return Some((i, e.message)),
        }
    }
    None
}

/// 옮길 VM과, 노드 `node`에서 도는 그 VM의 hard `affinity` 상대(추이적). 첫째가 `vm`이다.
pub(crate) fn bundle(vm: &Vm, node: Uuid, inv: &Inventory) -> Vec<Vm> {
    let mut found = vec![vm.clone()];
    let mut i = 0;
    while i < found.len() {
        let next: Vec<Vm> = affinity_partners(&found[i], inv)
            .into_iter()
            .filter(|v| v.spec.node == Some(node) && v.spec.power == PowerState::Running)
            .filter(|v| !found.iter().any(|f| f.id == v.id))
            .cloned()
            .collect();
        found.extend(next);
        i += 1;
    }
    found
}

/// 묶음(`bundle`, 첫째가 옮길 VM)을 함께 받을 노드: HVF가 아니고, 모든 구성원이 스케줄러의 조건(옮길 디스크
/// `moves[i]`가 있으면 그 대상 풀)과 도는 하드웨어를 받을 수 있는지([`hotplug::can_receive`])를 지나고, 남은 메모리가 묶음 메모리의 합 이상이며, 묶음을 그 노드에 둔
/// [`Assign`]으로 hard 배치 규칙을 어기지 않는 노드 가운데 [`placement::compare`] 순서(첫 VM의 HA 그룹
/// 우선순위 → 구성원 soft 벌점의 합 → 첫 VM의 부하 점수 → 남은 메모리 → id)로 가장 나은 노드. 스케줄러는
/// 유지보수 노드(이 노드)를 고르지 않는다. 노드 로컬 풀 디스크가 있는 구성원은 마이그레이션이 옮길 그대로 본다
/// ([`migration_moves`] — 그 노드가 복제 대상이면 복제본이 온전하지 않아도 그 대상의 풀), 점수까지 같으면 디스크가 있는
/// 구성원 모두의 쓸 수 있는 복제본이 있는 노드가 먼저다([`replica_moves`] — 마지막 복제 뒤 바뀐 것만 보낸다). 없으면 조건·메모리는 맞는데 막은 hard 규칙의 이름(이름 순)이다. 규칙에 맞는 노드가 메모리
/// 때문에만 막혔으면(앞 구성원이 옮겨 간 노드에 자리가 없음 등) 규칙이 아니라 자리 탓이므로 비어 있다.
pub(crate) fn pick_target(
    bundle: &[Vm],
    inv: &Inventory,
    moves: &[Vec<DiskMove>],
    scorer: &Scorer,
) -> Result<Uuid, Vec<String>> {
    let lead = &bundle[0];
    let mut blocked = BTreeSet::new();
    // 노드 조건과 hard 규칙에는 맞는데 메모리가 모자란 노드가 있다.
    let mut no_room = false;
    let mut found = Vec::new();
    // 디스크가 있는 구성원 모두의 복제본이 있는 노드
    let mut replicas = BTreeSet::new();
    for n in inv.nodes.iter().filter(|n| n.status.hypervisor != HVF) {
        let mut replica = true;
        let member_moves: Vec<Vec<DiskMove>> = bundle
            .iter()
            .zip(moves)
            .map(|(v, m)| {
                if m.is_empty() {
                    return Vec::new();
                }
                replica &= replica_moves(v, inv, n.id).is_some();
                migration_moves(v, inv, n.id, None).unwrap_or_else(|_| m.clone())
            })
            .collect();
        // 대상은 구성원이 도는 하드웨어(핫플러그 배치)로 켜야 한다. 전용 CPU·hugepages는 앞 구성원이 그 노드로 간 것으로
        // 센다(계획 64).
        let mut ahead = Assign::default();
        let fits = bundle.iter().zip(&member_moves).all(|(v, m)| {
            let ok = migration_fits_with(v, inv, n, m, &ahead).is_ok()
                && hotplug::can_receive(v.status.hardware.as_ref(), n).is_ok();
            ahead.place(v.id, n.id);
            ok
        });
        if !fits {
            continue;
        }
        let mut assign = Assign::default();
        for v in bundle {
            assign.place(v.id, n.id);
        }
        // 다른 구성원은 이 노드에 있다고 본 남은 메모리
        let mut candidate = placement::score_with(lead, n, inv, &assign, scorer);
        let broken: Vec<String> = bundle
            .iter()
            .flat_map(|v| hard_violations(v, n, inv, &assign))
            .collect();
        // hugepages VM은 풀에서 쓰므로 보통 메모리는 0이다(계획 64 §7).
        if candidate.free_mib < i64::from(crate::scheduler::vm_small_mib(lead)) {
            no_room |= broken.is_empty();
            continue;
        }
        if !broken.is_empty() {
            blocked.extend(broken);
            continue;
        }
        candidate.penalty = bundle
            .iter()
            .map(|v| placement::score(v, n, inv, &assign).penalty)
            .sum();
        if replica {
            replicas.insert(n.id);
        }
        found.push(candidate);
    }
    if no_room {
        blocked.clear();
    }
    placement::level_scores(&mut found, scorer);
    let no_replica = |c: &placement::Candidate| !replicas.contains(&c.node);
    found
        .iter()
        .min_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then(a.penalty.cmp(&b.penalty))
                .then(b.score.cmp(&a.score))
                .then(no_replica(a).cmp(&no_replica(b)))
                .then(placement::compare(a, b))
        })
        .map(|c| c.node)
        .ok_or_else(|| blocked.into_iter().collect())
}

/// 옮길 디스크(`moves`)를 뺀 VM: 그 디스크의 풀을 보지 않고(공유 디스크처럼) 받을 노드를 찾는다.
fn without_disks(vm: &Vm, inv: &Inventory, moves: &[DiskMove]) -> Vm {
    let mut vm = vm.clone();
    vm.spec.disks.retain(|d| {
        let id = inv
            .volumes
            .iter()
            .find(|v| v.name == d.volume)
            .map(|v| v.id);
        !moves.iter().any(|m| Some(m.volume) == id)
    });
    vm
}

/// 마이그레이션 API가 거절한 결과. VM이 꺼졌거나 지워졌거나 이미 다른 노드로 갔으면 옮길 것이 없다.
fn rejected(e: ApiError) -> Outcome {
    match e.code {
        "vm_not_running" | "not_found" | "vm_moved" => Outcome::Gone,
        "vm_busy" => Outcome::NotMoved("busy".into()),
        _ => Outcome::NotMoved(e.message),
    }
}

/// 마이그레이션 Task를 기다리는 한도: `migration_timeout`의 두 배와 1분. 디스크를 복사하면
/// (`copies_disks`) `migration_disk_timeout`을 더한다.
fn migration_wait(config: &TaskRunnerConfig, copies_disks: bool) -> Duration {
    let wait = config.migration_timeout * 2 + Duration::from_secs(60);
    if copies_disks {
        wait + config.migration_disk_timeout
    } else {
        wait
    }
}

/// 마이그레이션 Task가 끝나기를 기다린다. Task는 단계마다 시간 제한이 있지만, 읽기가 계속 실패하거나
/// 끝나지 않으면 `wait`([`migration_wait`]) 뒤에 그만 기다린다.
async fn wait_migration(ctx: &Ctx, task: Uuid, wait: Duration) -> Outcome {
    let deadline = Instant::now() + wait;
    loop {
        match ctx.cluster.get::<TaskSpec>(task) {
            Ok(Some(t)) if t.status.state == TaskState::Succeeded => return Outcome::Moved,
            Ok(Some(t)) if t.status.state == TaskState::Failed => {
                return Outcome::NotMoved(
                    t.status.error.unwrap_or_else(|| "migration failed".into()),
                );
            }
            Ok(Some(_)) => {}
            Ok(None) => return Outcome::NotMoved("the migration task was deleted".into()),
            Err(e) => tracing::warn!(task = %task, error = %e, "cannot read task; will retry"),
        }
        if Instant::now() >= deadline {
            return Outcome::NotMoved("migration task did not finish".into());
        }
        tokio::time::sleep(ctx.config.poll_interval).await;
    }
}

/// VM이 이 노드에서 자리 잡을 때까지(실행 중이고 끝나지 않은 Task가 없을 때까지) 기다린다. 옮길 것이
/// 없어졌으면 `Ok(false)`, `migration_timeout`을 넘기면 `busy`다.
async fn settle(ctx: &Ctx, node: Uuid, id: Uuid) -> Result<bool, String> {
    let deadline = Instant::now() + ctx.config.migration_timeout;
    loop {
        let vm = ctx.cluster.get::<VmSpec>(id).map_err(|e| e.to_string())?;
        let Some(vm) =
            vm.filter(|v| v.spec.node == Some(node) && v.spec.power == PowerState::Running)
        else {
            return Ok(false);
        };
        let (_, tasks) = ctx.cluster.list::<TaskSpec>().map_err(|e| e.to_string())?;
        let busy = vm.status.phase != VmPhase::Running
            || vm.status.migration.is_some()
            || tasks
                .iter()
                .any(|t| t.spec.target == id && !t.status.state.is_finished());
        if !busy {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Err("busy".into());
        }
        tokio::time::sleep(ctx.config.poll_interval).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_for_a_disk_copy_adds_the_disk_timeout() {
        let mut config = TaskRunnerConfig::new(Uuid::nil());
        config.migration_timeout = Duration::from_secs(30 * 60);
        config.migration_disk_timeout = Duration::from_secs(12 * 3600);
        assert_eq!(migration_wait(&config, false), Duration::from_secs(61 * 60));
        assert_eq!(
            migration_wait(&config, true),
            Duration::from_secs(12 * 3600 + 61 * 60)
        );
    }
}
