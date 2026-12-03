//! 오버커밋률(계획 86)의 보기·미리 보기·기본값: `GET /capacity`의 `limits`, `POST /overcommit/preview`, 새 클러스터
//! 기본값(×4.0·×1.0), 경보 `overcommit_exceeded`의 판정. 셈은 모두 스케줄러의 하나의 셈([`Inventory::room`]·
//! [`placement::committed`] — 켜기로 된 VM, 마이그레이션 중이면 원본·대상 둘 다)이다.

use std::sync::Arc;

use axum::extract::State;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::alert::{AlertRuleSpec, AlertSubject, OvercommitResource, SubjectKind};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::capacity::Capacity;
use orbivisor_types::node::{Node, NodeSpec, OVERCOMMIT, all_have};
use orbivisor_types::overcommit::{
    LimitTotals, NodeLimits, OvercommitPreview, OvercommitPreviewNode, OvercommitPreviewRequest,
    OvercommitPreviewVm, OvercommitSettings, ratio_text,
};
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::simulate::ReadinessLevel;
use orbivisor_types::vm::{PowerState, Vm, VmSpec};
use uuid::Uuid;

use crate::auth::Principal;
use crate::error::{ApiError, Json};
use crate::placement::{self, Assign};
use crate::scheduler::{Inventory, overcommit_hint, reserve_check, schedule, vm_small_mib};
use crate::score::Scorer;
use crate::simulate::{failure_outcome, readiness};
use crate::state::AppState;

/// 한도의 셈에 드는 것만 읽은 `Inventory`(노드·VM·설정 `overcommit`): 용량 보기·경보가 쓴다.
pub(crate) fn limits_inventory(cluster: &Cluster) -> Result<Inventory, ClusterError> {
    Ok(Inventory {
        nodes: cluster.list::<NodeSpec>()?.1,
        vms: cluster.list::<VmSpec>()?.1,
        limits: cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)?
            .and_then(|s| s.spec.overcommit),
        ..Inventory::default()
    })
}

/// 노드 하나의 한도 보기(한도가 없으면 None): 할당 가능, 켜기로 된 VM의 몫(스케줄러와 같은 셈), 이 노드에 놓인(`spec.node`)
/// 모든 VM(꺼진 것 포함, 템플릿 빼고)의 몫
pub(crate) fn node_limits(inv: &Inventory, node: &Node) -> Option<NodeLimits> {
    let a = inv.room(node, &[], &Assign::default()).allocatable?;
    let committed = placement::committed(node, inv, &Assign::default(), &[]);
    let defined = inv
        .vms
        .iter()
        .filter(|v| !v.spec.template && v.spec.node == Some(node.id))
        .fold((0u64, 0u64), |(c, m), v| {
            (
                c + u64::from(orbivisor_types::overcommit::vm_shared_vcpus(v)),
                m + u64::from(vm_small_mib(v)),
            )
        });
    Some(NodeLimits::new(&a, committed, Some(defined)))
}

/// 용량 보기에 한도를 붙인다(계획 86 §5.2): 노드마다 `limits`, 합(온라인 노드), 권유 표지(`overcommit_suggested` — 모든
/// 노드가 기능을 아는데 설정이 없음). 한도가 없으면 `limits`는 없다.
pub(crate) fn attach(cap: &mut Capacity, inv: &Inventory) {
    cap.overcommit_suggested = inv.limits.is_none() && all_have(&inv.nodes, OVERCOMMIT);
    if inv.limits.is_none() {
        return;
    }
    for c in &mut cap.nodes {
        c.limits = inv
            .nodes
            .iter()
            .find(|n| n.id == c.id)
            .and_then(|n| node_limits(inv, n));
    }
    cap.totals.limits = Some(LimitTotals::sum(
        cap.nodes
            .iter()
            .filter(|c| c.online)
            .filter_map(|c| c.limits.as_ref()),
    ));
}

/// 오버커밋 한도를 바꾸면 무엇이 바뀌나(읽기 전용 — 쓰지도 감사에 바꿈으로 적지도 않는다): 제안(없는 칸은 지금 값, 지금
/// 값도 없으면 추천값 ×4.0·×1.0)으로 노드마다 할당 가능 지금 → 제안, 합, 바로 넘치는 노드(도는 VM은 그대로, 새 켜기만
/// 막힘), 지금은 켤 수 있으나 제안으로는 어느 노드에도 들지 않는 꺼진 VM(볼 수 있는 것만 — 나머지는 수), HA N+1 판정
/// 지금 → 제안. 400 `invalid_overcommit`(범위)·덮어쓴 노드가 없거나 위트니스, 409 `cluster_upgrading`(기능 `overcommit`).
/// 루트 `cluster.read`.
#[utoipa::path(post, path = "/overcommit/preview", tag = "settings",
    request_body = OvercommitPreviewRequest,
    responses((status = 200, body = OvercommitPreview), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn preview(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<OvercommitPreviewRequest>,
) -> Result<Json<OvercommitPreview>, ApiError> {
    crate::cluster::require_feature(&state.cluster, OVERCOMMIT)?;
    let inv = Inventory::load(&state.cluster)?;
    let proposal = req.apply(inv.limits.as_ref());
    crate::settings::check_overcommit(&proposal, &inv.nodes)?;
    let settings = crate::settings::current(&state.cluster)?.spec;
    let hidden = crate::simulate_api::hidden_vms(&state, &principal)?;
    let out = tokio::task::spawn_blocking(move || {
        compute_preview(&inv, proposal, &settings, |id| hidden.contains(id))
    })
    .await
    .map_err(|e| ApiError::internal(format!("overcommit preview stopped: {e}")))?;
    Ok(Json(out))
}

/// [`preview`]의 셈(순수): `inv`는 지금, `proposal`은 평가할 설정, `hidden`은 이름을 보이지 않을 VM
pub(crate) fn compute_preview(
    inv: &Inventory,
    proposal: OvercommitSettings,
    settings: &SettingsSpec,
    hidden: impl Fn(Uuid) -> bool,
) -> OvercommitPreview {
    let after = Inventory {
        limits: Some(proposal.clone()),
        ..inv.clone()
    };
    let mut hosts: Vec<&Node> = inv.nodes.iter().filter(|n| !n.spec.witness).collect();
    hosts.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    let nodes: Vec<OvercommitPreviewNode> = hosts
        .iter()
        .filter_map(|n| {
            Some(OvercommitPreviewNode {
                id: n.id,
                node: n.name.clone(),
                online: n.status.online,
                before: node_limits(inv, n),
                after: node_limits(&after, n)?,
            })
        })
        .collect();
    let online = |f: fn(&OvercommitPreviewNode) -> Option<&NodeLimits>| {
        nodes
            .iter()
            .filter(|n| n.online)
            .filter_map(f)
            .collect::<Vec<_>>()
    };
    let totals_before = inv
        .limits
        .is_some()
        .then(|| LimitTotals::sum(online(|n| n.before.as_ref())));
    let totals_after = LimitTotals::sum(online(|n| Some(&n.after)));
    let over = nodes
        .iter()
        .filter(|n| n.after.over())
        .map(|n| n.node.clone())
        .collect();

    // 꺼진 VM(템플릿 빼고) 가운데 지금은 켤 수 있으나 제안으로는 어느 노드에도 들지 않는 것
    let mut blocked_vms = Vec::new();
    let mut hidden_vms = 0;
    for vm in inv
        .vms
        .iter()
        .filter(|v| !v.spec.template && v.spec.power == PowerState::Stopped)
    {
        if schedule(vm, inv).is_err() || schedule(vm, &after).is_ok() {
            continue;
        }
        if hidden(vm.id) {
            hidden_vms += 1;
            continue;
        }
        blocked_vms.push(OvercommitPreviewVm {
            id: vm.id,
            name: vm.name.clone(),
            reason: overcommit_hint(vm, &after, None).unwrap_or_else(|| {
                format!(
                    "no node has room for VM {:?} within the proposed overcommit limits",
                    vm.name
                )
            }),
        });
    }
    blocked_vms.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));

    let ha = |inv: &Inventory| ha_level(inv, settings);
    OvercommitPreview {
        settings: proposal,
        nodes,
        totals_before,
        totals_after,
        over,
        blocked_vms,
        hidden_vms,
        ha_before: ha(inv),
        ha_after: ha(&after),
    }
}

/// HA N+1 판정(리더의 미리 고르기·`POST /simulate`와 같은 함수 — [`failure_outcome`]). HA 상태를 낸 노드가 없으면 None이다.
fn ha_level(inv: &Inventory, settings: &SettingsSpec) -> Option<ReadinessLevel> {
    let scorer = Scorer::default();
    let cases: Vec<_> = inv
        .nodes
        .iter()
        .filter(|n| n.status.ha.is_some())
        .map(|n| {
            (
                n,
                failure_outcome(inv, &[n.id], crate::simulate_api::eligible, &scorer),
            )
        })
        .collect();
    if cases.is_empty() {
        return None;
    }
    let reserve = settings.ha_reserve.map(|r| reserve_check(inv, r));
    Some(readiness(inv, &cases, reserve).level)
}

/// 새 클러스터의 오버커밋 기본값(계획 86 §4.4, 리더가 부른다 — 한 번): 모든 노드가 `overcommit`을 알고 아직 보지 않았으면
/// (`status.overcommit_defaults_checked`), 템플릿 아닌 VM이 하나도 없고 설정 `overcommit`이 없을 때만 추천값(×4.0·×1.0)을
/// 쓰고(감사 `settings.update` — 시스템) 표지를 적는다. VM이 있으면(업그레이드한 클러스터) 표지만 — 한도 없는 옛 동작
/// 그대로이고 화면이 권한다. 썼으면 true다. 쓰기가 실패하면 다음 tick에 다시 본다.
pub async fn ensure_overcommit_defaults(state: &AppState, nodes: &[Node]) -> bool {
    let cluster = &state.cluster;
    if !all_have(nodes, OVERCOMMIT) {
        return false;
    }
    let Ok(settings) = crate::settings::current(cluster) else {
        return false;
    };
    if settings.status.overcommit_defaults_checked {
        return false;
    }
    let empty = |cluster: &Cluster| -> Result<bool, ClusterError> {
        Ok(!cluster
            .list::<VmSpec>()?
            .1
            .iter()
            .any(|v: &Vm| !v.spec.template))
    };
    let mut wrote = false;
    if settings.spec.overcommit.is_none() {
        match empty(cluster) {
            Ok(true) => {
                let written = crate::settings::write(cluster, None, |spec| {
                    // 그사이 사람이 정했거나 VM이 생겼으면 그대로 둔다.
                    if spec.overcommit.is_none() && empty(cluster)? {
                        spec.overcommit = Some(OvercommitSettings::default());
                    }
                    Ok(())
                })
                .await;
                match written {
                    Ok(s) if s.spec.overcommit == Some(OvercommitSettings::default()) => {
                        wrote = true;
                        let d = OvercommitSettings::default();
                        let detail = format!(
                            "settings overcommit cpu {} memory {} nodes=0 (defaults for a new cluster)",
                            ratio_text(d.cpu_pct),
                            ratio_text(d.memory_pct)
                        );
                        tracing::info!("{detail}");
                        state.audit.record(crate::audit::system_entry(
                            "settings.update",
                            AuditTarget {
                                kind: "settings".into(),
                                key: SETTINGS_NAME.into(),
                            },
                            detail,
                        ));
                    }
                    Ok(_) => {}
                    Err(e) => {
                        tracing::debug!(error = %e.message, "cannot write the overcommit defaults");
                        return false;
                    }
                }
            }
            Ok(false) => {}
            Err(_) => return false,
        }
    }
    if let Err(e) =
        crate::settings::write_status(cluster, |s| s.overcommit_defaults_checked = true).await
    {
        tracing::debug!(error = %e.message, "cannot mark the overcommit defaults as checked");
    }
    wrote
}

/// 경보 `overcommit_exceeded`(계획 86, 리더): 위트니스가 아닌 노드마다(규칙의 노드 거르기를 따름) 켜기로 된 VM의 몫이 설정
/// 비율의 할당 가능을 `resource`만큼 넘는지와 문구. 한도가 없으면 모두 거짓이다(울린 경보가 풀린다).
pub(crate) fn exceeded_findings(
    spec: &AlertRuleSpec,
    resource: OvercommitResource,
    inv: &Inventory,
) -> Vec<(AlertSubject, bool, Option<String>)> {
    inv.nodes
        .iter()
        .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
        .map(|n| {
            let limits = node_limits(inv, n);
            let holds = limits.is_some_and(|l| resource.holds(l.over_cpu, l.over_memory));
            let detail = limits.filter(|_| holds).map(|l| exceeded_text(&n.name, &l));
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: n.id,
                name: n.name.clone(),
                node: Some(n.name.clone()),
                port: None,
                component: None,
            };
            (subject, holds, detail)
        })
        .collect()
}

/// "Node svc02 is over its overcommit limit: 40 of 32 allocatable vCPUs (8 shared threads × 4.0); …"
fn exceeded_text(node: &str, l: &NodeLimits) -> String {
    let mut parts = Vec::new();
    if l.over_cpu {
        parts.push(format!(
            "{} of {} allocatable vCPUs ({} shared threads × {})",
            l.vcpus_committed,
            l.vcpus_allocatable,
            l.shared_threads,
            ratio_text(l.cpu_pct).trim_start_matches('×')
        ));
    }
    if l.over_memory {
        parts.push(format!(
            "{} of {} MiB allocatable memory ({} MiB normal memory × {})",
            l.memory_committed_mib,
            l.memory_allocatable_mib,
            l.normal_memory_mib,
            ratio_text(l.memory_pct).trim_start_matches('×')
        ));
    }
    format!(
        "Node {node} is over its overcommit limit: {}; running VMs keep running, new starts and moves onto it are refused",
        parts.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::simulate::tests::{node, vm};

    fn none(_: Uuid) -> bool {
        false
    }

    fn limits(cpu_pct: u16, memory_pct: u16) -> Option<OvercommitSettings> {
        Some(OvercommitSettings {
            cpu_pct,
            memory_pct,
            ..Default::default()
        })
    }

    /// 한도 보기: 할당 가능·켜기로 된 VM·만든 모든 VM(꺼진 것 포함, 템플릿 빼고)·넘침. 한도가 없으면 없다.
    #[test]
    fn node_limits_count_committed_and_defined_vms() {
        let a = node("a", 8192);
        let mut stopped = vm("off", &a, 1024, None);
        stopped.spec.power = PowerState::Stopped;
        let mut template = vm("tpl", &a, 1024, None);
        template.spec.power = PowerState::Stopped;
        template.spec.template = true;
        let mut inv = Inventory {
            nodes: vec![a.clone()],
            vms: vec![
                vm("x", &a, 4096, None),
                vm("y", &a, 2048, None),
                stopped,
                template,
            ],
            ..Default::default()
        };
        assert_eq!(node_limits(&inv, &a), None);
        inv.limits = limits(50, 50);
        let l = node_limits(&inv, &a).unwrap();
        // 8 스레드 × 0.5 = 4 vCPU, 8192 × 0.5 = 4096 MiB
        assert_eq!((l.vcpus_allocatable, l.memory_allocatable_mib), (4, 4096));
        assert_eq!((l.vcpus_committed, l.memory_committed_mib), (4, 6144));
        assert_eq!(
            (l.vcpus_defined, l.memory_defined_mib),
            (Some(6), Some(7168))
        );
        assert!(!l.over_cpu && l.over_memory && l.over());
        // 정확히 한도 = 넘침 아님
        inv.limits = limits(100, 75);
        let l = node_limits(&inv, &a).unwrap();
        assert_eq!(l.memory_allocatable_mib, 6144);
        assert!(!l.over());
    }

    /// 경보 판정: 넘친 노드만 참이고 자원 거르기를 따르며, 한도가 없으면 모두 거짓(풀림), 노드 거르기를 따른다.
    #[test]
    fn exceeded_findings_follow_the_resource_and_clear_without_limits() {
        let (a, b) = (node("a", 8192), node("b", 8192));
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![vm("x", &a, 6144, None), vm("y", &b, 1024, None)],
            limits: limits(100, 50),
            ..Default::default()
        };
        let spec: AlertRuleSpec = serde_json::from_value(json!({
            "condition": { "kind": "overcommit_exceeded" }, "severity": "warning", "targets": []
        }))
        .unwrap();
        let seen = |inv: &Inventory, resource| {
            exceeded_findings(&spec, resource, inv)
                .into_iter()
                .map(|(s, holds, detail)| (s.name, holds, detail))
                .collect::<Vec<_>>()
        };
        let got = seen(&inv, OvercommitResource::Any);
        assert_eq!(
            got,
            [
                (
                    "a".to_string(),
                    true,
                    Some(
                        "Node a is over its overcommit limit: 6144 of 4096 MiB allocatable memory \
                         (8192 MiB normal memory × 0.5); running VMs keep running, new starts and moves onto it are refused"
                            .to_string()
                    )
                ),
                ("b".to_string(), false, None),
            ]
        );
        assert!(!seen(&inv, OvercommitResource::Cpu)[0].1);
        assert!(seen(&inv, OvercommitResource::Memory)[0].1);
        // 비율을 올리면 풀린다.
        inv.limits = limits(100, 100);
        assert!(seen(&inv, OvercommitResource::Any).iter().all(|f| !f.1));
        inv.limits = None;
        assert!(seen(&inv, OvercommitResource::Any).iter().all(|f| !f.1));
        let mut only = spec.clone();
        only.nodes = vec!["b".into()];
        assert_eq!(
            exceeded_findings(&only, OvercommitResource::Any, &inv).len(),
            1
        );
    }

    /// 미리 보기: 노드마다 지금 → 제안, 합, 바로 넘치는 노드, 더는 켜지 못하는 꺼진 VM(볼 수 없는 것은 수), 지금 한도가
    /// 없으면 `before`가 없다.
    #[test]
    fn preview_shows_before_after_over_nodes_and_blocked_vms() {
        let (a, b) = (node("a", 8192), node("b", 8192));
        let stopped = |name: &str| {
            let mut v = vm(name, &a, 1024, None);
            v.spec.power = PowerState::Stopped;
            v
        };
        let (idle, secret) = (stopped("idle"), stopped("secret"));
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![
                vm("x", &a, 1024, None),
                vm("z", &a, 1024, None),
                vm("y", &b, 1024, None),
                idle.clone(),
                secret.clone(),
            ],
            ..Default::default()
        };
        let settings = SettingsSpec::default();
        // 추천값(×4.0): 8 스레드 × 4 = 32 vCPU — 아무것도 넘치지 않는다.
        let p = compute_preview(
            &inv,
            OvercommitPreviewRequest::default().apply(None),
            &settings,
            none,
        );
        assert_eq!(p.nodes.len(), 2);
        assert!(p.nodes[0].before.is_none() && p.totals_before.is_none());
        assert_eq!(p.nodes[0].after.vcpus_allocatable, 32);
        assert_eq!(p.totals_after.vcpus_allocatable, 64);
        assert!(p.over.is_empty() && p.blocked_vms.is_empty());
        assert_eq!(
            (p.ha_before, p.ha_after),
            (Some(ReadinessLevel::Ok), Some(ReadinessLevel::Ok))
        );

        // ×0.25 → 노드마다 2 vCPU: a는 x·z(4)로 넘치고 b는 y(2)로 꽉 참 → 꺼진 VM은 켤 곳이 없다.
        inv.limits = limits(400, 100);
        let req = OvercommitPreviewRequest {
            cpu_pct: Some(25),
            ..Default::default()
        };
        let proposal = req.apply(inv.limits.as_ref());
        assert_eq!((proposal.cpu_pct, proposal.memory_pct), (25, 100));
        let p = compute_preview(&inv, proposal, &settings, |id| id == secret.id);
        let a_row = &p.nodes[0];
        assert_eq!(a_row.before.unwrap().vcpus_allocatable, 32);
        assert_eq!(a_row.after.vcpus_allocatable, 2);
        assert!(a_row.after.over_cpu && !p.nodes[1].after.over_cpu);
        assert_eq!(p.over, vec!["a".to_string()]);
        assert_eq!(p.totals_before.unwrap().vcpus_allocatable, 64);
        assert_eq!(p.totals_after.over_nodes, 1);
        assert_eq!(p.blocked_vms.len(), 1);
        assert_eq!(p.blocked_vms[0].name, "idle");
        assert!(
            p.blocked_vms[0]
                .reason
                .contains("within the overcommit limits"),
            "{}",
            p.blocked_vms[0].reason
        );
        assert_eq!(p.hidden_vms, 1);
        // HA 노드에 HA VM이 없으므로 판정은 그대로
        assert_eq!(p.ha_after, Some(ReadinessLevel::Ok));
    }
}
