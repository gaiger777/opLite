//! 배치 규칙 미리보기(계획 120 §2): 저장하지 않은 규칙 하나를 넣으면 지금 VM 가운데 무엇이 그 규칙을 어기고, 균형 조정기가
//! 어디로 옮기나. 판단은 저장 검사([`crate::placement_rules::with_rule`] — 형식·노드·모순), 위반([`placement::hard_violations`]·
//! [`placement::soft_violations`]), 균형 조정기의 한 회차([`balance::plan`] — 규칙 바로잡기 → 균형)를 그대로 부른다.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::State;
use orbivisor_types::node::PLACEMENT;
use orbivisor_types::placement::{MoveReason, PlacementRuleSpec};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::settings::{PlacementMode, PlacementSettings};
use orbivisor_types::task::{Task, TaskSpec};
use orbivisor_types::vm::PowerState;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{Action, Principal, unix_now};
use crate::balance::{self, Model};
use crate::error::{ApiError, Json};
use crate::ha_health::Health;
use crate::placement::{self, Assign};
use crate::scheduler::Inventory;
use crate::score::Loads;
use crate::state::AppState;

/// 이름이 없는 새 규칙의 자리 이름(리소스 이름이 될 수 없는 꼴이라 있는 규칙과 겹치지 않는다)
const NEW_RULE: &str = "-new";

/// 미리 볼 규칙: 고칠 때는 그 규칙의 이름(같은 이름을 바꿈), 만들 때는 새 이름(비면 이름 없는 새 규칙)
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PlacementRulePreviewRequest {
    #[serde(default)]
    pub name: String,
    pub spec: PlacementRuleSpec,
}

/// 규칙을 어기는 VM 하나와 그 VM에 일어날 일
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RuleViolation {
    pub vm: Uuid,
    pub vm_name: String,
    /// 지금 노드
    pub node: String,
    /// hard 규칙 위반(아니면 soft — 벌점만)
    pub hard: bool,
    /// 켜져 있음(꺼진 VM은 다음에 켤 때 맞는 노드로 놓인다)
    pub running: bool,
    /// 균형 조정기가 옮길 노드
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub move_to: Option<String>,
    /// 켜진 hard 위반인데 옮기지 않는 까닭(`template`·`pinned`·`busy` 같은 균형 조정기의 말, 또는 `no_target`·`no_loads`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub stays: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PlacementRulePreview {
    /// 지금 최적 배치 모드(`off`면 저절로 옮기지 않고, `recommend`면 추천, `auto`면 옮김)
    pub mode: PlacementMode,
    /// 이 규칙이 고르는 VM 수(볼 수 있는 것)
    pub matched: u32,
    /// 이 규칙을 어기는 VM(이름 순)
    pub violations: Vec<RuleViolation>,
    /// 볼 수 없는 VM(폴더 권한) 가운데 이 규칙을 어기는 수
    pub hidden_vms: u32,
    /// 리더의 부하 요약을 쓸 수 있었는지(없으면 옮길 노드를 셈하지 못한다)
    pub loads_known: bool,
}

/// 미리보기 셈(순수): `inv`는 규칙을 넣은 인벤토리다. 살아 있음은 온라인 노드 모두로 본다(리더 메모리의 "살아 있음을 본 때"는
/// 미리보기에 없다).
pub(crate) fn preview(
    inv: &Inventory,
    loads: &Loads,
    health: &Health,
    tasks: &[Task],
    settings: &PlacementSettings,
    rule: &str,
    now: u64,
) -> PlacementRulePreview {
    let live: BTreeMap<Uuid, bool> = inv
        .nodes
        .iter()
        .filter(|n| n.status.online && !n.spec.witness)
        .map(|n| (n.id, true))
        .collect();
    let model = Model::new(inv, loads, health, tasks, &BTreeMap::new(), now, &live);
    let loads_known = model.targets().len() >= 2;
    // 규칙 바로잡기가 모두 들어가게 VM 수만큼(균형 옮기기는 효과가 작아지면 멈춘다)
    let plan = balance::plan(&model, settings, inv.vms.len().max(1), false);
    let none = Assign::default();
    let spec = inv.rules.iter().find(|r| r.name == rule).map(|r| &r.spec);
    let mut matched = 0;
    let mut violations = Vec::new();
    for vm in inv.vms.iter().filter(|v| !v.spec.template) {
        if !spec.is_some_and(|s| s.has_vm(&vm.name, &vm.labels)) {
            continue;
        }
        matched += 1;
        let Some(node) = inv.nodes.iter().find(|n| Some(n.id) == vm.spec.node) else {
            continue;
        };
        let hard = placement::hard_violations(vm, node, inv, &none)
            .iter()
            .any(|r| r == rule);
        let soft = placement::soft_violations(vm, node, inv, &none)
            .iter()
            .any(|r| r == rule);
        if !hard && !soft {
            continue;
        }
        let running = vm.spec.power == PowerState::Running;
        let moved = plan
            .moves
            .iter()
            .find(|m| m.vm == vm.id && m.reason == MoveReason::Rule);
        let move_to = moved.and_then(|m| {
            inv.nodes
                .iter()
                .find(|n| n.id == m.to)
                .map(|n| n.name.clone())
        });
        let stays = (hard && running && move_to.is_none()).then(|| {
            match balance::movable(vm, inv, tasks, &BTreeMap::new(), now) {
                Err(why) => why.to_string(),
                Ok(()) if !loads_known => "no_loads".to_string(),
                Ok(()) => "no_target".to_string(),
            }
        });
        violations.push(RuleViolation {
            vm: vm.id,
            vm_name: vm.name.clone(),
            node: node.name.clone(),
            hard,
            running,
            move_to,
            stays,
        });
    }
    violations.sort_by(|a, b| a.vm_name.cmp(&b.vm_name));
    PlacementRulePreview {
        mode: settings.mode,
        matched,
        violations,
        hidden_vms: 0,
        loads_known,
    }
}

/// 저장하지 않은 배치 규칙으로: 그 규칙을 어기는 지금 VM과, 균형 조정기가 한 회차에서 그 VM을 옮길 노드(아무것도 바꾸지 않음).
/// 검사는 저장과 같다(형식 400, 없는 노드 400, 모순 422 `rule_conflict`). 부하는 리더의 요약(리더가 아니면 리더에 묻는다 — 못
/// 물으면 `loads_known: false`). 볼 수 없는 VM은 수로만. 권한은 배치 규칙 쓰기와 같다.
#[utoipa::path(post, path = "/placement-rules/-preview", tag = "ha",
    request_body = PlacementRulePreviewRequest,
    responses((status = 200, body = PlacementRulePreview), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn preview_placement_rule(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<PlacementRulePreviewRequest>,
) -> Result<Json<PlacementRulePreview>, ApiError> {
    state.authorize(&principal, Action::Write, PlacementRuleSpec::KIND)?;
    let name = if req.name.is_empty() {
        NEW_RULE.to_string()
    } else {
        req.name
    };
    let rule = Resource::new(name.clone(), req.spec);
    let inv = crate::placement_rules::with_rule(&state, &rule, false)?;
    // 옛 노드가 섞여 있으면 부하 요약은 쓰지 않는다(균형 조정기도 쉰다)
    let loads = if crate::cluster::missing_feature(&state.cluster, PLACEMENT)?.is_empty() {
        crate::score::scorer(&state, true).await.loads
    } else {
        Loads::default()
    };
    let settings = crate::settings::current(&state.cluster)?.spec.placement();
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let leases = state.cluster.leases();
    let health = Health::load(&state.cluster, &leases)?;
    let mut out = preview(&inv, &loads, &health, &tasks, &settings, &name, unix_now());
    let hidden = crate::simulate_api::hidden_vms(&state, &principal)?;
    let before = out.violations.len();
    out.violations.retain(|v| !hidden.contains(v.vm));
    out.hidden_vms = (before - out.violations.len()) as u32;
    let seen = inv
        .vms
        .iter()
        .filter(|v| !v.spec.template && !hidden.contains(v.id))
        .filter(|v| rule.spec.has_vm(&v.name, &v.labels))
        .count();
    out.matched = seen as u32;
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use orbivisor_types::node::{Node, NodeSpec, NodeStatus};
    use orbivisor_types::placement::{PlacementRule, RuleKind};
    use orbivisor_types::vm::{Vm, VmPhase};
    use serde_json::json;

    use super::*;
    use crate::score::NodeLoad;

    fn node(name: &str) -> Node {
        let mut n: Node = Resource::new(
            name,
            serde_json::from_value::<NodeSpec>(json!({ "address": "a" })).unwrap(),
        );
        n.status = NodeStatus {
            online: true,
            cpus: 4,
            memory_mib: 8192,
            arch: Some(orbivisor_types::vm::Arch::Aarch64),
            ..Default::default()
        };
        n
    }

    fn vm(name: &str, on: &Node, power: &str) -> Vm {
        let spec = json!({ "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 1024, "machine": "virt",
                           "disks": [], "nics": [], "power": power, "node": on.id });
        let mut v: Vm = Resource::new(name, serde_json::from_value(spec).unwrap());
        if power == "running" {
            v.status.phase = VmPhase::Running;
            v.status.node = Some(on.id);
        }
        v
    }

    fn rule(name: &str, kind: RuleKind, vms: &[&str], nodes: &[&str]) -> PlacementRule {
        Resource::new(
            name,
            serde_json::from_value::<PlacementRuleSpec>(json!({
                "kind": kind, "vms": vms, "nodes": nodes
            }))
            .unwrap(),
        )
    }

    fn load() -> NodeLoad {
        NodeLoad {
            cpu1: Some(0.2),
            cpu5: Some(0.2),
            mem_used_mib: Some(2048),
            vms: BTreeMap::new(),
        }
    }

    #[test]
    fn a_new_node_anti_affinity_moves_running_vms_and_leaves_stopped_ones() {
        let (a, b) = (node("a"), node("b"));
        let inv = Inventory {
            vms: vec![
                vm("web1", &a, "running"),
                vm("web2", &a, "stopped"),
                vm("db", &b, "running"),
            ],
            rules: vec![rule(
                "not-a",
                RuleKind::NodeAntiAffinity,
                &["web1", "web2", "db"],
                &["a"],
            )],
            nodes: vec![a.clone(), b.clone()],
            ..Default::default()
        };
        let loads = Loads::new([(a.id, load()), (b.id, load())].into());
        let reports = BTreeMap::new();
        let health = Health::new(vec![], &reports);
        let p = preview(
            &inv,
            &loads,
            &health,
            &[],
            &PlacementSettings::default(),
            "not-a",
            unix_now(),
        );
        assert!(p.loads_known);
        assert_eq!(p.matched, 3);
        let names: Vec<&str> = p.violations.iter().map(|v| v.vm_name.as_str()).collect();
        assert_eq!(names, ["web1", "web2"]);
        assert_eq!(p.violations[0].move_to.as_deref(), Some("b"), "{p:?}");
        assert!(p.violations[0].hard && p.violations[0].running);
        // 꺼진 VM은 옮기지 않는다(다음에 켤 때 맞는 노드로).
        assert!(!p.violations[1].running && p.violations[1].move_to.is_none());
        assert_eq!(p.violations[1].stays, None);

        // 부하를 모르면 옮길 곳을 셈하지 못한다.
        let p = preview(
            &inv,
            &Loads::default(),
            &health,
            &[],
            &PlacementSettings::default(),
            "not-a",
            unix_now(),
        );
        assert!(!p.loads_known);
        assert_eq!(p.violations[0].stays.as_deref(), Some("no_loads"));
    }

    #[test]
    fn soft_rules_show_the_penalty_without_moving() {
        let (a, b) = (node("a"), node("b"));
        let inv = Inventory {
            vms: vec![vm("web1", &a, "running"), vm("web2", &a, "running")],
            rules: vec![rule(
                "spread",
                RuleKind::SoftAntiAffinity,
                &["web1", "web2"],
                &[],
            )],
            nodes: vec![a.clone(), b.clone()],
            ..Default::default()
        };
        let loads = Loads::new([(a.id, load()), (b.id, load())].into());
        let reports = BTreeMap::new();
        let health = Health::new(vec![], &reports);
        let p = preview(
            &inv,
            &loads,
            &health,
            &[],
            &PlacementSettings::default(),
            "spread",
            unix_now(),
        );
        assert_eq!(p.violations.len(), 2);
        assert!(
            p.violations
                .iter()
                .all(|v| !v.hard && v.move_to.is_none() && v.stays.is_none())
        );
    }
}
