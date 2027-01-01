//! 신뢰 기반 배치(계획 205): 신뢰를 잃은 노드에서 신뢰를 요구하는 VM을 옮기고([`move_off`]), VM의 요구와 상태를 보인다
//! (`GET /vms/{key}/trust`). 요구는 [`TrustFolders`]가, 배치를 막는 일은 [`Inventory::not_trusted`]와 노드의 켜기가, 위반은 리더의
//! [`crate::host_trust`]가 정한다. 옮길 곳이 없으면 VM을 멈추지 않고 그대로 둔다.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::folder::FolderSpec;
use orbivisor_types::host_trust::{
    HostTrustMode, NodeTrustSpec, NodeTrustStatus, TrustFolders, TrustRequirement, TrustVerdict,
};
use orbivisor_types::node::{Node, NodeSpec, TRUST_PLACEMENT, all_have};
use orbivisor_types::task::{TaskSpec, TaskState};
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::Principal;
use crate::error::{ApiError, Json};
use crate::host_trust::{now_ms, runs_on};
use crate::resources::lookup;
use crate::state::AppState;
use crate::vms::{RuleCheck, migration_refusal, pick_migration_target, start_migration};

/// 옮길 곳을 찾지 못한 VM을 다시 보지 않는 시간
const HOLD_MS: i64 = 60_000;
/// 옮기기가 실패한 VM을 다시 옮기지 않는 시간. 그동안 다음 VM을 옮긴다.
const FAILED_HOLD_MS: i64 = 10 * 60_000;

/// 리더 메모리: 앞서 본 VM
pub(crate) type Holds = BTreeMap<Uuid, Hold>;

/// 앞서 본 VM을 다시 볼 때
pub(crate) enum Hold {
    /// 이 Task가 옮기는 중
    Moving(Uuid),
    /// 이때(유닉스 ms)까지 쉰다.
    Until(i64),
}

/// 끝난 옮기기를 거두고, 다 쉰 VM을 뺀다.
fn refresh(c: &Cluster, holds: &mut Holds, now: i64) {
    for hold in holds.values_mut() {
        let Hold::Moving(task) = hold else { continue };
        *hold = match c.get::<TaskSpec>(*task) {
            Ok(Some(t)) if t.status.state == TaskState::Failed => Hold::Until(now + FAILED_HOLD_MS),
            Ok(Some(t)) if !t.status.state.is_finished() => continue,
            Err(_) => continue,
            Ok(_) => Hold::Until(now),
        };
    }
    holds.retain(|_, hold| !matches!(hold, Hold::Until(at) if *at <= now));
}

/// 위반인 VM을 노드마다 한 번에 하나씩 이름 순으로 신뢰된 노드에 라이브 마이그레이션한다. 옮길 수 없는 VM은 건너뛰고 다음 VM을 본다.
pub(crate) async fn move_off(state: &AppState, holds: &mut Holds, now: i64) {
    let c = &state.cluster;
    refresh(c, holds, now);
    let (Ok((_, trusts)), Ok((_, nodes)), Ok((_, vms))) = (
        c.list::<NodeTrustSpec>(),
        c.list::<NodeSpec>(),
        c.list::<VmSpec>(),
    ) else {
        return;
    };
    if !all_have(&nodes, TRUST_PLACEMENT) {
        return;
    }
    for t in trusts.iter().filter(|t| !t.status.violating.is_empty()) {
        let mut here: Vec<&Vm> = vms
            .iter()
            .filter(|v| t.status.violating.contains(&v.id) && runs_on(v, t.id))
            .collect();
        let moving = |v: &&Vm| {
            v.status.migration.is_some() || matches!(holds.get(&v.id), Some(Hold::Moving(_)))
        };
        if here.iter().any(moving) {
            continue;
        }
        here.retain(|v| !holds.contains_key(&v.id));
        here.sort_by(|a, b| a.name.cmp(&b.name));
        for vm in here {
            if let Some(task) = move_one(state, vm, t.id, &t.name, &t.status).await {
                holds.insert(vm.id, Hold::Moving(task));
                break;
            }
            holds.insert(vm.id, Hold::Until(now + HOLD_MS));
        }
    }
}

/// 옮기기를 시작했으면 그 Task
async fn move_one(
    state: &AppState,
    vm: &Vm,
    source: Uuid,
    node: &str,
    status: &NodeTrustStatus,
) -> Option<Uuid> {
    let moved = async {
        let to = pick_migration_target(state, vm, true).await?;
        let rules = RuleCheck::Enforce;
        let (task, _) = start_migration(state, vm.id, to.id, None, Some(source), rules).await?;
        Ok::<_, ApiError>((to, task))
    };
    match moved.await {
        Ok((to, task)) => {
            let why = status.doubt(None).unwrap_or_default();
            let target = AuditTarget {
                kind: "vms".into(),
                key: vm.name.clone(),
            };
            let detail = format!("{node} ({why}) -> {} task={}", to.name, task.id);
            (state.audit).record(crate::audit::system_entry("vm.trust_move", target, detail));
            Some(task.id)
        }
        Err(e) => {
            tracing::info!(vm = %vm.name, node, error = %e.message, "cannot move the VM off the untrusted node");
            None
        }
    }
}

/// 도는 VM을 끄면 지금 노드가 다시 켜지 않을 까닭(계획 205). 노드가 켤 때 보는 것과 같다: 스스로 껐다 켜는 일(재부팅, 메모리 스냅샷
/// 되돌리기, 네트워크 옮기기)은 끄기 전에 본다. 노드의 판정은 담지 않는다(노드를 볼 수 없는 사람도 본다).
pub(crate) fn restart_refusal(cluster: &Cluster, vm: &Vm) -> Result<Option<String>, ClusterError> {
    let Some(node) = vm.status.node.or(vm.spec.node) else {
        return Ok(None);
    };
    let boot = (cluster.get::<NodeSpec>(node)?).and_then(|n| n.status.boot_id);
    let refusal = cluster.trust_refusal(node, boot.as_deref(), Some(&vm.spec))?;
    Ok(refusal.map(|_| {
        format!(
            "VM {:?} would not start again: its node is not trusted. Migrate it to a trusted node first, \
             or stop it and start it again to have one chosen",
            vm.name
        )
    }))
}

/// 신뢰를 요구하는 VM의 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum VmTrustState {
    /// 신뢰된 노드를 요구하지 않는다.
    NotRequired,
    /// 신뢰된 노드에서 돌거나 꺼져 있다.
    Met,
    /// 켜야 하는데 노드가 신뢰되지 않아 기다린다.
    Waiting,
    /// 신뢰되지 않은 노드에서 돈다.
    Violated,
}

/// VM의 신뢰 요구(계획 205)
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct VmTrustView {
    pub state: VmTrustState,
    /// 요구가 온 곳
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub requirement: Option<TrustRequirement>,
    /// VM의 노드 이름
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub node: Option<String>,
    /// 노드의 판정(`waiting`·`violated`이고 호스트 신뢰가 켜져 있을 때). `trusted`면 이번 부팅의 확인을 기다린다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub verdict: Option<TrustVerdict>,
    /// 노드를 믿지 못하는 까닭(영어, `waiting`·`violated`일 때)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub reason: Option<String>,
    /// 다른 노드로 옮기지 못하는 까닭(영어, `violated`일 때)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub blocked: Option<String>,
    /// 화면이 번역할 `blocked`의 종류(`node_untrusted`: 갈 수 있는 노드가 모두 신뢰되지 않음)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub blocked_code: Option<String>,
}

/// 신뢰된 노드를 새로 요구하려면 모든 노드가 기능을 알고(409 `cluster_upgrading`) 호스트 신뢰가 켜져 있어야 한다(409 `host_trust_off`):
/// 꺼져 있으면 아무 노드도 신뢰되지 않아 VM이 켜지지 않는다.
pub(crate) fn require_host_trust(cluster: &Cluster) -> Result<(), ApiError> {
    crate::cluster::require_feature(cluster, TRUST_PLACEMENT)?;
    if crate::settings::current(cluster)?.spec.host_trust().mode == HostTrustMode::Off {
        return Err(ApiError::conflict(
            "host_trust_off",
            "host trust is off, so no node is trusted; turn it on (audit or enforce) and approve the nodes first",
        ));
    }
    Ok(())
}

/// 신뢰된 노드를 요구하는 VM이 있으면 호스트 신뢰를 끄지 않는다(409 `trust_required`, `force`면 끈다).
pub(crate) fn refuse_off(cluster: &Cluster, force: bool) -> Result<(), ApiError> {
    if force {
        return Ok(());
    }
    let folders = TrustFolders::new(&cluster.list::<FolderSpec>()?.1);
    let vms = cluster.list::<VmSpec>()?.1;
    let count = (vms.iter())
        .filter(|v| !v.spec.template && folders.requirement(&v.spec).is_some())
        .count();
    if count == 0 {
        return Ok(());
    }
    let mut e = ApiError::conflict(
        "trust_required",
        format!(
            "{count} VMs require a trusted host and would not start again while host trust is off; \
             remove the requirement first or use force"
        ),
    );
    e.details = Some(serde_json::json!({ "vms": count }));
    Err(e)
}

/// 노드를 지금 믿지 못하는 까닭. 모드가 off면 아무 노드도 믿지 못한다.
pub(crate) fn doubt_of(
    mode: HostTrustMode,
    node: &Node,
    status: Option<&NodeTrustStatus>,
) -> Option<String> {
    if mode == HostTrustMode::Off {
        return Some("host trust is off".into());
    }
    let boot = node.status.boot_id.as_deref();
    match status {
        Some(s) => s.doubt(boot),
        None => NodeTrustStatus::default().doubt(boot),
    }
}

/// VM이 신뢰된 노드를 요구하는지, 지금 지켜지는지와 그 까닭
#[utoipa::path(get, path = "/vms/{key}/trust", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = VmTrustView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_vm_trust(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<VmTrustView>, ApiError> {
    let c = &state.cluster;
    // 노드 이름과 판정의 까닭(바뀐 PCR 등)은 노드를 볼 수 있는 사람에게만 보인다.
    let sees = crate::cpu::sees_node_names(&state, &principal);
    let vm = lookup::<VmSpec>(c, &key)?;
    let folders = c.list::<FolderSpec>()?.1;
    let mut requirement = TrustFolders::new(&folders).requirement(&vm.spec);
    // 볼 수 없는 상위 폴더의 이름은 보이지 않는다.
    if let Some(TrustRequirement::Folder { id, .. }) = requirement {
        let folder = folders.into_iter().filter(|f| f.id == id);
        if state.authz.filter(&principal, folder)?.is_empty() {
            requirement = Some(TrustRequirement::ParentFolder);
        }
    }
    let mut view = VmTrustView {
        state: VmTrustState::NotRequired,
        requirement,
        node: None,
        verdict: None,
        reason: None,
        blocked: None,
        blocked_code: None,
    };
    if view.requirement.is_none() {
        return Ok(Json(view));
    }
    view.state = VmTrustState::Met;
    let running = matches!(vm.status.phase, VmPhase::Running | VmPhase::Migrating);
    let at = if running {
        vm.status.node
    } else {
        vm.spec.node
    };
    if !running && vm.spec.power != PowerState::Running {
        return Ok(Json(view));
    }
    let Some(node) = at.map(|n| c.get::<NodeSpec>(n)).transpose()?.flatten() else {
        return Ok(Json(view));
    };
    let mode = crate::settings::current(c)?.spec.host_trust().mode;
    let trust = c.get::<NodeTrustSpec>(node.id)?;
    view.reason = doubt_of(mode, &node, trust.as_ref().map(|t| &t.status));
    view.node = Some(node.name);
    if view.reason.is_some() {
        view.state = VmTrustState::Waiting;
        if mode != HostTrustMode::Off {
            view.verdict = Some(trust.as_ref().map(|t| t.status.verdict).unwrap_or_default());
        }
        // 답을 기다리는 동안(10분)은 아직 위반이 아니다.
        let now = now_ms();
        if running {
            let broken = trust.is_none_or(|t| mode == HostTrustMode::Off || t.status.violates(now));
            if broken {
                view.state = VmTrustState::Violated;
                if sees && let Some(e) = migration_refusal(&state, &vm).await {
                    let code = e.details.as_ref().and_then(|d| d["blocked"].as_str());
                    view.blocked_code = code.map(Into::into);
                    view.blocked = Some(e.message);
                }
            } else {
                (view.state, view.verdict, view.reason) = (VmTrustState::Met, None, None);
            }
        }
    }
    if !sees {
        (view.node, view.verdict, view.reason) = (None, None, None);
    }
    Ok(Json(view))
}
