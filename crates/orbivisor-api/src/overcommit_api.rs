//! 오버커밋률(계획 86)의 보기·미리 보기·기본값: `GET /capacity`의 `limits`, `POST /overcommit/preview`, 새 클러스터
//! 기본값(×4.0·×1.0), 경보 `overcommit_exceeded`의 판정. 셈은 모두 스케줄러의 하나의 셈([`Inventory::room`]·
//! [`placement::committed`] — 켜기로 된 VM, 마이그레이션 중이면 원본·대상 둘 다)이다.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::alert::{AlertRuleSpec, AlertSubject, OvercommitResource, SubjectKind};
use orbivisor_types::capacity::Capacity;
use orbivisor_types::node::{Node, NodeSpec, OVERCOMMIT, all_have};
use orbivisor_types::overcommit::{
    LimitTotals, NodeLimits, OvercommitPreview, OvercommitPreviewNode, OvercommitPreviewRequest,
    OvercommitPreviewVm, OvercommitSettings, ratio_text,
};
use orbivisor_types::reclaim::MemoryReclaimSettings;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::simulate::ReadinessLevel;
use orbivisor_types::vm::{PowerState, Vm, VmSpec};
use uuid::Uuid;

use crate::auth::Principal;
use crate::error::{ApiError, Json};
use crate::placement::{self, Assign};
use crate::scheduler::{Inventory, overcommit_hint_with, reserve_check, vm_fits, vm_small_mib};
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
    let defined = defined_on(inv).remove(&node.id).unwrap_or_default();
    node_limits_with(inv, node, &Assign::default(), defined)
}

/// [`node_limits`]와 같되 자리는 `assign`(노드별 합의 표 [`Assign::indexed`]면 VM을 훑지 않음), 만든 모든 VM의 몫은
/// 부르는 쪽이 [`defined_on`]으로 한 번 센 것이다.
fn node_limits_with(
    inv: &Inventory,
    node: &Node,
    assign: &Assign,
    defined: (u64, u64),
) -> Option<NodeLimits> {
    let a = inv.room(node, &[], assign).allocatable?;
    let committed = placement::committed(node, inv, assign, &[]);
    Some(NodeLimits::new(&a, committed, Some(defined)))
}

/// 노드마다 놓인(`spec.node`) 모든 VM(꺼진 것 포함, 템플릿 빼고)의 공유 vCPU·보통 메모리 합
fn defined_on(inv: &Inventory) -> BTreeMap<Uuid, (u64, u64)> {
    let mut out: BTreeMap<Uuid, (u64, u64)> = BTreeMap::new();
    for v in inv.vms.iter().filter(|v| !v.spec.template) {
        if let Some(node) = v.spec.node {
            let e = out.entry(node).or_default();
            e.0 += u64::from(orbivisor_types::overcommit::vm_shared_vcpus(v));
            e.1 += u64::from(vm_small_mib(v));
        }
        // FT 보조(계획 177)의 자리
        if let Some(node) = placement::ft_secondary(v).filter(|n| Some(*n) != v.spec.node) {
            let l = placement::Load::of(v, placement::Seat::Second);
            let e = out.entry(node).or_default();
            e.0 += l.vcpus;
            e.1 += l.small_mib;
        }
    }
    out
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

/// 미리 보기 결과를 다시 쓰는 시간(같은 클러스터 리비전·같은 제안 — 웹 저장 막대가 칸을 바꿀 때마다 부른다)
const PREVIEW_TTL: Duration = Duration::from_secs(5);
/// 캐시에 두는 결과 수
const PREVIEW_ENTRIES: usize = 8;

/// 미리 보기의 캐시(리비전·정규화한 제안 → 가리기 전 결과)와 지금 셈하는 주체(주체마다 하나씩 — 넘으면 429 `busy`)
#[derive(Default)]
pub(crate) struct PreviewCache {
    entries: std::sync::Mutex<Vec<CachedPreview>>,
    running: std::sync::Mutex<BTreeSet<Uuid>>,
}

struct CachedPreview {
    revision: u64,
    proposal: OvercommitSettings,
    at: Instant,
    preview: Arc<OvercommitPreview>,
}

impl PreviewCache {
    fn get(&self, revision: u64, proposal: &OvercommitSettings) -> Option<Arc<OvercommitPreview>> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|e| e.at.elapsed() < PREVIEW_TTL);
        entries
            .iter()
            .find(|e| e.revision == revision && &e.proposal == proposal)
            .map(|e| e.preview.clone())
    }

    fn put(&self, revision: u64, proposal: OvercommitSettings, preview: Arc<OvercommitPreview>) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|e| e.at.elapsed() < PREVIEW_TTL && e.revision == revision);
        if entries.len() >= PREVIEW_ENTRIES {
            entries.remove(0);
        }
        entries.push(CachedPreview {
            revision,
            proposal,
            at: Instant::now(),
            preview,
        });
    }

    /// 주체 `user`의 자리(이미 셈하는 중이면 None)
    fn enter(&self, user: Uuid) -> Option<Running<'_>> {
        let fresh = self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(user);
        // 자리는 잠금을 놓은 뒤, 새로 들어갔을 때만 만든다(이미 셈하는 중이면 만들지 않는다 — 버려지며 잠금을 다시
        // 잡거나 남의 자리를 비우지 않게).
        fresh.then(|| Running { cache: self, user })
    }
}

/// 셈하는 동안 쥔 주체의 자리(놓으면 비운다)
struct Running<'a> {
    cache: &'a PreviewCache,
    user: Uuid,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.cache
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.user);
    }
}

/// 오버커밋 한도를 바꾸면 무엇이 바뀌나(읽기 전용 — 쓰지도 감사에 바꿈으로 적지도 않는다): 제안(없는 칸은 지금 값, 지금
/// 값도 없으면 추천값 ×4.0·×1.0)으로 노드마다 할당 가능 지금 → 제안, 합, 바로 넘치는 노드(도는 VM은 그대로, 새 켜기만
/// 막힘), 지금은 켤 수 있으나 제안으로는 어느 노드에도 들지 않는 꺼진 VM(볼 수 있는 것만 — 나머지는 수), HA N+1 판정
/// 지금 → 제안. 지금 설정에 남은 지운 노드의 덮어쓰기는 무시한다. 같은 리비전·같은 제안은 5초 동안 다시 셈하지 않고,
/// 한 주체가 셈하는 동안 그 주체의 다른 미리 보기는 429 `busy`다. 400 `invalid_overcommit`(범위)·덮어쓴 노드가 없거나
/// 위트니스, 409 `cluster_upgrading`(기능 `overcommit`). 루트 `cluster.read`.
#[utoipa::path(post, path = "/overcommit/preview", tag = "settings",
    request_body = OvercommitPreviewRequest,
    responses((status = 200, body = OvercommitPreview), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn preview(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<OvercommitPreviewRequest>,
) -> Result<Json<OvercommitPreview>, ApiError> {
    crate::cluster::require_feature(&state.cluster, OVERCOMMIT)?;
    let revision = state.cluster.revision();
    let inv = Inventory::load(&state.cluster)?;
    let mut current = inv.limits.clone();
    if let Some(c) = current.as_mut() {
        crate::settings::drop_gone_overrides(c, &inv.nodes);
    }
    let proposal = req.apply(current.as_ref());
    crate::settings::check_overcommit(&proposal, &inv.nodes)?;
    let hidden = crate::simulate_api::hidden_vms(&state, &principal)?;
    let full =
        match state.overcommit_previews.get(revision, &proposal) {
            Some(p) => p,
            None => {
                let _running = state.overcommit_previews.enter(principal.user).ok_or_else(|| {
                let mut e = ApiError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "busy",
                    "an overcommit preview of yours is still being computed; try again shortly",
                );
                e.retry_after = Some(1);
                e
            })?;
                let settings = crate::settings::current(&state.cluster)?.spec;
                let key = proposal.clone();
                let full = tokio::task::spawn_blocking(move || {
                    Arc::new(compute_full(&inv, proposal, &settings))
                })
                .await
                .map_err(|e| ApiError::internal(format!("overcommit preview stopped: {e}")))?;
                state.overcommit_previews.put(revision, key, full.clone());
                full
            }
        };
    Ok(Json(hide(&full, |id| hidden.contains(id))))
}

#[cfg(test)]
/// [`preview`]의 셈(순수): `inv`는 지금, `proposal`은 평가할 설정, `hidden`은 이름을 보이지 않을 VM
pub(crate) fn compute_preview(
    inv: &Inventory,
    proposal: OvercommitSettings,
    settings: &SettingsSpec,
    hidden: impl Fn(Uuid) -> bool,
) -> OvercommitPreview {
    hide(&compute_full(inv, proposal, settings), hidden)
}

/// 볼 수 없는 VM을 `blocked_vms`에서 빼고 그 수를 `hidden_vms`에 적는다.
fn hide(full: &OvercommitPreview, hidden: impl Fn(Uuid) -> bool) -> OvercommitPreview {
    let mut out = full.clone();
    out.blocked_vms.retain(|v| !hidden(v.id));
    out.hidden_vms = (full.blocked_vms.len() - out.blocked_vms.len()) as u32;
    out
}

/// 가리기 전의 미리 보기. 노드별 합의 표([`Assign::indexed`] — 한도와 상관없는 합이라 지금·제안·한도 없는 사본이 함께
/// 쓴다)로 꺼진 VM마다 VM 전체를 훑지 않고, 한도 없는 사본(까닭)은 한 번만 만든다. HA 판정은 쪽마다 한 번.
fn compute_full(
    inv: &Inventory,
    proposal: OvercommitSettings,
    settings: &SettingsSpec,
) -> OvercommitPreview {
    let after = Inventory {
        limits: Some(proposal.clone()),
        ..inv.clone()
    };
    let assign = Assign::indexed(inv);
    let mut defined = defined_on(inv);
    let mut hosts: Vec<&Node> = inv.nodes.iter().filter(|n| !n.spec.witness).collect();
    hosts.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    let nodes: Vec<OvercommitPreviewNode> = hosts
        .iter()
        .filter_map(|n| {
            let d = defined.remove(&n.id).unwrap_or_default();
            Some(OvercommitPreviewNode {
                id: n.id,
                node: n.name.clone(),
                online: n.status.online,
                before: node_limits_with(inv, n, &assign, d),
                after: node_limits_with(&after, n, &assign, d)?,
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

    // 꺼진 VM(템플릿 빼고) 가운데 지금은 켤 수 있으나 제안으로는 어느 노드에도 들지 않는 것([`schedule`]과 같은 판단 —
    // 노드 조건과 hard 규칙에 맞는 노드가 있나)
    let startable = |vm: &Vm, inv: &Inventory| {
        inv.nodes.iter().any(|n| {
            vm_fits(vm, inv, n, &assign).is_ok()
                && placement::hard_violations(vm, n, inv, &assign).is_empty()
        })
    };
    let mut unlimited: Option<Inventory> = None;
    let mut blocked_vms = Vec::new();
    for vm in inv
        .vms
        .iter()
        .filter(|v| !v.spec.template && v.spec.power == PowerState::Stopped)
    {
        if !startable(vm, inv) || startable(vm, &after) {
            continue;
        }
        let unlimited = unlimited.get_or_insert_with(|| Inventory {
            limits: None,
            ..inv.clone()
        });
        blocked_vms.push(OvercommitPreviewVm {
            id: vm.id,
            name: vm.name.clone(),
            reason: overcommit_hint_with(vm, &after, unlimited, None, &assign).unwrap_or_else(
                || {
                    format!(
                        "no node has room for VM {:?} within the proposed overcommit limits",
                        vm.name
                    )
                },
            ),
        });
    }
    blocked_vms.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));

    // HA 판정은 쪽마다 한 번, 두 쪽을 함께 돈다(서로 읽기만 한다).
    let (ha_before, ha_after) = std::thread::scope(|scope| {
        let before = scope.spawn(|| ha_level(inv, settings));
        let after = ha_level(&after, settings);
        (
            before.join().expect("HA readiness of the current limits"),
            after,
        )
    });
    OvercommitPreview {
        settings: proposal,
        nodes,
        totals_before,
        totals_after,
        over,
        blocked_vms,
        hidden_vms: 0,
        ha_before,
        ha_after,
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

/// 새 클러스터의 오버커밋 기본값(계획 86 §4.4, 리뷰 I4): 클러스터를 만드는 노드(`orbivisord` bootstrap — 기능
/// `overcommit`을 아는 판, 그때 클러스터의 유일한 노드)가 처음 설정에 추천값(×4.0·×1.0)과 표지
/// `status.created_with_overcommit_defaults`를 한 번에 쓴다. 업그레이드한 클러스터는 이 길을 지나지 않으므로 VM이 없어도
/// (DR 대기·템플릿만·비운 실험실) 기본값을 받지 않고, 만든 뒤 다시 쓰는 곳이 없으므로 사람이 끈 것(`overcommit: null`)을
/// 되살리지 않는다. 이미 설정이 있으면(만들기 전에 다른 쓰기가 있었으면) 아무것도 하지 않는다.
pub async fn install_new_cluster_overcommit(cluster: &Cluster) -> Result<bool, ClusterError> {
    if cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)?
        .is_some()
    {
        return Ok(false);
    }
    let mut settings: orbivisor_types::settings::Settings =
        orbivisor_types::resource::Resource::new(
            SETTINGS_NAME,
            SettingsSpec {
                overcommit: Some(OvercommitSettings::default()),
                // 새 클러스터는 메모리 회수를 켠다(계획 188 — 업그레이드한 클러스터는 사람이 켠다).
                memory_reclaim: Some(MemoryReclaimSettings { enabled: true }),
                // 새 클러스터는 감사 기록을 1년 남긴다(계획 151-3 — 업그레이드한 클러스터는 정할 때까지 파일 수로 지운다).
                audit: Some(orbivisor_types::settings::AuditSettings {
                    retention_days: Some(
                        orbivisor_types::settings::NEW_CLUSTER_AUDIT_RETENTION_DAYS,
                    ),
                    ..Default::default()
                }),
                ..SettingsSpec::default()
            },
        );
    settings.status.created_with_overcommit_defaults = true;
    cluster.create(&settings).await?;
    Ok(true)
}

/// 경보 `overcommit_exceeded`(계획 86, 리더): 위트니스가 아닌 노드마다(규칙의 노드 거르기를 따름) 켜기로 된 VM의 몫이 설정
/// 비율의 할당 가능을 `resource`만큼 넘는지와 문구. 한도가 없으면 모두 거짓이다(울린 경보가 풀린다). 오프라인 노드도 거짓이다
/// (리뷰 M2 — 노드가 내려간 경보가 따로 알리고, 내려간 노드에 새로 켜지는 VM이 없다).
pub(crate) fn exceeded_findings(
    spec: &AlertRuleSpec,
    resource: OvercommitResource,
    inv: &Inventory,
) -> Vec<(AlertSubject, bool, Option<String>)> {
    inv.nodes
        .iter()
        .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
        .map(|n| {
            let limits = node_limits(inv, n).filter(|_| n.status.online);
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
        let base = match l.host_reserve_mib {
            0 => format!("{} MiB normal memory", l.normal_memory_mib),
            r => format!(
                "({} MiB normal memory − {r} MiB host reserve)",
                l.normal_memory_mib
            ),
        };
        parts.push(format!(
            "{} of {} MiB allocatable memory ({base} × {})",
            l.memory_committed_mib,
            l.memory_allocatable_mib,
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
        // 리뷰 M2: 오프라인 노드는 넘쳐도 울리지 않는다(노드가 내려간 경보가 알린다).
        inv.nodes[0].status.online = false;
        assert!(seen(&inv, OvercommitResource::Any).iter().all(|f| !f.1));
        inv.nodes[0].status.online = true;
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

    /// 리뷰 I3: 캐시는 같은 리비전·같은 제안만 돌려주고, 주체마다 셈 하나(놓으면 다시 들어감)
    #[test]
    fn preview_cache_keys_on_revision_and_proposal_and_runs_one_per_principal() {
        let cache = PreviewCache::default();
        let p = Arc::new(compute_preview(
            &Inventory::default(),
            OvercommitSettings::default(),
            &SettingsSpec::default(),
            none,
        ));
        let proposal = OvercommitSettings::default();
        cache.put(7, proposal.clone(), p.clone());
        assert!(cache.get(7, &proposal).is_some());
        assert!(cache.get(8, &proposal).is_none());
        let other = OvercommitSettings {
            cpu_pct: 800,
            ..Default::default()
        };
        assert!(cache.get(7, &other).is_none());
        // 새 리비전의 결과를 넣으면 옛 리비전의 것은 버린다.
        cache.put(8, other.clone(), p);
        assert!(cache.get(7, &proposal).is_none());
        assert!(cache.get(8, &other).is_some());

        let (alice, bob) = (Uuid::now_v7(), Uuid::now_v7());
        let slot = cache.enter(alice).unwrap();
        assert!(cache.enter(alice).is_none());
        assert!(cache.enter(bob).is_some());
        drop(slot);
        assert!(cache.enter(alice).is_some());
    }

    /// 리뷰 I3: 큰 클러스터(20노드 × VM 2,000 — 켜진 1,000 중 HA 절반, 꺼진 1,000)의 미리 보기가 빠르다. 꺼진 VM마다
    /// 두 번 고르고 막힌 VM마다 까닭을 내도 노드별 합의 표([`Assign::indexed`])와 한 번 만든 한도 없는 사본을 쓰므로
    /// VM 수의 제곱으로 늘지 않는다(고치기 전: 디버그 빌드 14초). 한도: release 500 ms, 디버그 빌드(CI) 5초.
    #[test]
    fn preview_of_a_large_cluster_is_fast() {
        let nodes: Vec<Node> = (0..20)
            .map(|i| node(&format!("n{i:02}"), 262_144))
            .collect();
        let mut vms = Vec::new();
        for i in 0..2000 {
            let on = &nodes[i % 20];
            let ha = (i % 4 == 0).then(|| json!({}));
            let mut v = vm(&format!("vm{i:04}"), on, 4096, ha);
            if (i / 20) % 2 == 1 {
                v.spec.power = PowerState::Stopped;
                v.spec.node = None;
            }
            vms.push(v);
        }
        let inv = Inventory {
            nodes,
            vms,
            limits: limits(1600, 100),
            ..Default::default()
        };
        // ×16.0(노드마다 128 vCPU)에서 ×1.0으로 낮춤: 노드마다 8 vCPU — 켜진 VM(노드마다 50 × 2 vCPU)으로 모두 넘쳐
        // 지금은 켤 수 있는 꺼진 VM이 모두 막힌다.
        let proposal = OvercommitPreviewRequest {
            cpu_pct: Some(100),
            ..Default::default()
        }
        .apply(inv.limits.as_ref());
        let settings = SettingsSpec::default();
        let t = std::time::Instant::now();
        let p = compute_preview(&inv, proposal, &settings, none);
        let took = t.elapsed();
        eprintln!("preview of 20 nodes × 2,000 VMs: {took:?}");
        assert_eq!(p.nodes.len(), 20);
        assert_eq!(p.over.len(), 20);
        assert_eq!(p.blocked_vms.len(), 1000);
        assert!(
            p.blocked_vms[0]
                .reason
                .contains("within the overcommit limits"),
            "{}",
            p.blocked_vms[0].reason
        );
        let bound = if cfg!(debug_assertions) {
            std::time::Duration::from_secs(5)
        } else {
            std::time::Duration::from_millis(500)
        };
        assert!(took < bound, "{took:?}");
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
