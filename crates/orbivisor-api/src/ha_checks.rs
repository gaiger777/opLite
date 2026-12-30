//! HA 검사 만들기·바꾸기·지우기. 목록과 조회는 `resources`의 공통 핸들러다. 다중 조건 검사(계획 82 §8)의 지금 평가
//! (`POST /ha-checks/-preview`)와 관찰 기록 요약(`GET /ha-checks/-observed`)도 여기 둔다.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_types::alert::Truth;
use orbivisor_types::ha_check::tree::{self as hatree, HaCondition, HaDecision, WarnReason};
use orbivisor_types::ha_check::{
    AUTO_PREFIX, CheckReport, CheckState, HaCheck, HaCheckObserved, HaCheckObservedList,
    HaCheckPreviewRequest, HaCheckPreviewResponse, HaCheckRole, HaCheckSpec, HaCheckStatus,
    HaCheckTarget, HaPreviewLeaf, HaPreviewNode, HaPreviewOutcome, MAX_HA_CHECKS,
};
use orbivisor_types::node::{HA_CHECKS, Node, NodeSpec, RULE_BUILDER};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::storage::{StoragePoolSpec, is_shared};
use orbivisor_types::task::{TaskOp, TaskSpec};

use crate::auth::{Action, Principal};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{CreateRequest, UpdateRequest, check_name, if_match, lookup};
use crate::state::AppState;

/// 형식(400), 자동 검사 이름(400), 덮기 노드가 있는지(400), 풀이 있고 공유인지(400), 만들 때 개수(400),
/// 모든 노드가 새 종류를 아는지(409 `cluster_upgrading`)
fn check(state: &AppState, name: &str, spec: &HaCheckSpec, creating: bool) -> Result<(), ApiError> {
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    if name.starts_with(AUTO_PREFIX) {
        return Err(ApiError::bad_request(format!(
            "names starting with {AUTO_PREFIX:?} are reserved for the automatic cluster link checks"
        )));
    }
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    for n in spec.nodes.keys() {
        if !nodes.iter().any(|node| &node.name == n) {
            return Err(ApiError::bad_request(format!("node {n:?} not found")));
        }
    }
    for name in spec.pools() {
        let pool = state
            .cluster
            .get_by_name::<StoragePoolSpec>(name)?
            .ok_or_else(|| ApiError::bad_request(format!("storage pool {name:?} not found")))?;
        if !is_shared(&pool) {
            return Err(ApiError::bad_request(
                "pool checks need a shared pool (nfs, cephfs, lvm-shared, rbd or shared dir)",
            ));
        }
    }
    // 검사 결과는 리스 갱신마다 실리므로 수를 묶는다.
    if creating && state.cluster.list::<HaCheckSpec>()?.1.len() >= MAX_HA_CHECKS {
        return Err(ApiError::bad_request(format!(
            "a cluster can have at most {MAX_HA_CHECKS} HA checks; delete one first"
        )));
    }
    // 옛 노드는 이 종류의 로그 항목을 풀지 못한다.
    require_feature(&state.cluster, HA_CHECKS)?;
    // 다중 조건·관찰 모드·역할 node(계획 82)도 옛 노드가 풀지 못한다.
    if spec.when.is_some() || spec.observe || spec.role == HaCheckRole::Node {
        require_feature(&state.cluster, RULE_BUILDER)?;
    }
    Ok(())
}

/// 노드가 5초마다 링크·핑·스토리지 풀 경로를 검사하고, 리더가 `grace_secs` 넘게 실패한 검사에
/// `on_fail`대로 대응한다(경고·라이브 마이그레이션·다른 노드에서 다시 켜기·전원 끄기). `nodes`는 노드별
/// 대상이다. 모든 노드가 `ha-checks`를 알아야 한다.
#[utoipa::path(post, path = "/ha-checks", tag = "ha",
    request_body = CreateRequest<HaCheckSpec>,
    responses((status = 201, body = Resource<HaCheckSpec, HaCheckStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_ha_check(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<CreateRequest<HaCheckSpec>>,
) -> Result<(StatusCode, Json<HaCheck>), ApiError> {
    state.authorize(&principal, Action::Write, HaCheckSpec::KIND)?;
    check_name(&req.name)?;
    check(&state, &req.name, &req.spec, true)?;
    let mut c = Resource::new(req.name, req.spec);
    c.labels = req.labels;
    c.revision = state.cluster.create(&c).await?;
    Ok((StatusCode::CREATED, Json(c)))
}

/// 검사를 통째로 바꾼다. 진행 중인 실패는 새 설정으로 다시 판단한다.
#[utoipa::path(put, path = "/ha-checks/{key}", tag = "ha",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = UpdateRequest<HaCheckSpec>,
    responses((status = 200, body = Resource<HaCheckSpec, HaCheckStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn update_ha_check(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateRequest<HaCheckSpec>>,
) -> Result<Json<HaCheck>, ApiError> {
    state.authorize(&principal, Action::Write, HaCheckSpec::KIND)?;
    let c = lookup::<HaCheckSpec>(&state.cluster, &key)?;
    check(&state, &c.name, &req.spec, false)?;
    state
        .cluster
        .update_spec(c.id, if_match(&headers)?, req.labels, &req.spec)
        .await?;
    Ok(Json(lookup::<HaCheckSpec>(
        &state.cluster,
        &c.id.to_string(),
    )?))
}

#[utoipa::path(delete, path = "/ha-checks/{key}", tag = "ha",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_ha_check(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, HaCheckSpec::KIND)?;
    let c = lookup::<HaCheckSpec>(&state.cluster, &key)?;
    state
        .cluster
        .delete::<HaCheckSpec>(c.id, if_match(&headers)?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 관찰 기록 요약의 기간(ms)
const OBSERVED_WINDOW_MS: u64 = 7 * 24 * 3600 * 1000;

/// 노드 `node`가 이미 잰 결과에서 노드 잎 `leaf`의 상태를 찾는다(지금 평가 — 노드는 저장한 검사만 잰다): 같은 대상의 단일
/// 검사, 같은 잎이 있는 다중 조건 검사(리비전이 맞는 보고), 자동 클러스터 링크 검사, 링크는 노드가 알린 인터페이스. 없으면 모름.
fn measured(node: &Node, checks: &[HaCheck], leaf: &HaCondition) -> (CheckState, &'static str) {
    let reported = |name: &str| node.status.checks.iter().find(|r| r.name == name);
    if let HaCondition::ClusterLink { n } = leaf {
        return reported(&format!("{AUTO_PREFIX}{n}"))
            .map_or((CheckState::Unknown, "not measured"), |r| {
                (r.state, "cluster link")
            });
    }
    let target = match leaf {
        HaCondition::Link { iface } => HaCheckTarget::Link {
            iface: iface.clone(),
        },
        HaCondition::Ping {
            addresses,
            via,
            need,
        } => HaCheckTarget::Ping {
            addresses: addresses.clone(),
            via: via.clone(),
            need: *need,
        },
        HaCondition::Pool { name, .. } => HaCheckTarget::Pool { name: name.clone() },
        _ => return (CheckState::Unknown, "not a node condition"),
    };
    for c in checks.iter().filter(|c| c.spec.enabled) {
        if c.spec.target_for(&node.name) == Some(&target)
            && let Some(r) = reported(&c.name)
        {
            return (r.state, "another check");
        }
        if let Some(when) = &c.spec.when
            && let Some(r) = reported(&c.name).filter(|r| r.rev == Some(c.revision))
        {
            let leaves = when.node_leaves();
            let same = |l: &HaCondition| match (l, leaf) {
                (HaCondition::Pool { name: a, .. }, HaCondition::Pool { name: b, .. }) => a == b,
                (a, b) => a == b,
            };
            if let Some(i) = leaves.iter().position(|l| same(l))
                && let Some(state) = r.parts.get(i)
            {
                return (*state, "another check");
            }
        }
    }
    if let HaCondition::Link { iface } = leaf
        && let Some(i) = node.status.interfaces.iter().find(|i| &i.name == iface)
    {
        let up = i.state == "up" && i.carrier != Some(false);
        return (
            if up {
                CheckState::Ok
            } else {
                CheckState::Failing
            },
            "interfaces",
        );
    }
    (CheckState::Unknown, "not measured")
}

/// 다중 조건 검사를 저장하지 않고 지금 값으로 평가한다(계획 82 §6.2): 노드마다 참·거짓·모름, 잎마다 값, 참인 가지, 리더가
/// 할 일(과반 참 → 공유, 리더 자신 → 경고). 노드는 저장한 검사만 재므로 새 잎은 같은 대상을 재는 다른 검사·자동 클러스터 링크
/// 검사·노드가 알린 인터페이스로 보고, 없으면 모름이다(저장한 같은 이름·같은 spec이면 그 검사의 결과). 오프라인 노드는
/// 모름이고, `power_off`는 리더만 BMC를 읽으므로 오프라인 노드에서 모름이다. 형식·펜싱 안전 규칙에 어긋나면 400(가지 글과
/// 함께). 클러스터 읽기 권한이면 된다.
#[utoipa::path(post, path = "/ha-checks/-preview", tag = "ha",
    request_body = HaCheckPreviewRequest,
    responses((status = 200, body = HaCheckPreviewResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn preview_ha_check(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<HaCheckPreviewRequest>,
) -> Result<Json<HaCheckPreviewResponse>, ApiError> {
    state.authorize(&principal, Action::Read, HaCheckSpec::KIND)?;
    req.spec
        .validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let Some(when) = &req.spec.when else {
        return Err(ApiError::bad_request(
            "preview needs a check with a when condition",
        ));
    };
    let (_, checks) = state.cluster.list::<HaCheckSpec>()?;
    let (_, mut nodes) = state.cluster.list::<NodeSpec>()?;
    nodes.retain(|n| !n.spec.witness && n.status.ha.is_some());
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    let leader = state.cluster.members().leader.map(|l| l.0);
    let saved = req
        .name
        .as_deref()
        .and_then(|name| checks.iter().find(|c| c.name == name))
        .filter(|c| c.spec == req.spec);
    // 평가에 쓰는 검사(리비전은 저장된 것이 같으면 그것)
    let mut check: HaCheck = orbivisor_types::resource::Resource::new(
        req.name.clone().unwrap_or_else(|| "preview".into()),
        req.spec.clone(),
    );
    check.revision = saved.map_or(1, |c| c.revision);
    let mut notes = Vec::new();
    let mut evals = Vec::new();
    let mut guessed = false;
    for node in &nodes {
        let stale = !node.status.online;
        let report = match saved.and_then(|c| node.status.checks.iter().find(|r| r.name == c.name))
        {
            Some(r) => r.clone(),
            None => {
                guessed = true;
                let parts = when
                    .node_leaves()
                    .into_iter()
                    .map(|l| measured(node, &checks, l).0)
                    .collect();
                CheckReport::parts(check.name.clone(), parts, check.revision, None)
            }
        };
        if let Some(e) = crate::ha_tree::evaluate(&check, node, Some(&report), stale, None) {
            evals.push((node, e));
        }
    }
    if guessed {
        notes.push(
            "nodes measure a condition only after the check is saved; new conditions use what other checks and the node's interfaces already show, or stay unknown".into(),
        );
    }
    if when.has_power_off() {
        notes.push(
            "power_off is read by the leader from the BMC only while a node's lease is stale; here it is false for online nodes and unknown for offline ones".into(),
        );
    }
    let true_nodes = evals.iter().filter(|(_, e)| e.truth == Truth::True).count();
    let reporting = evals
        .iter()
        .filter(|(_, e)| e.truth != Truth::Unknown)
        .count();
    let out = evals
        .into_iter()
        .map(|(node, e)| {
            let outcome = match hatree::decide(
                e.truth,
                req.spec.action(),
                true_nodes,
                reporting,
                None,
                Some(node.id) == leader,
                0,
            ) {
                HaDecision::Nothing => HaPreviewOutcome::Nothing,
                HaDecision::Respond => HaPreviewOutcome::Respond,
                HaDecision::Warn(WarnReason::Shared) => HaPreviewOutcome::Shared,
                HaDecision::Warn(WarnReason::Leader) => HaPreviewOutcome::Leader,
                HaDecision::Warn(_) => HaPreviewOutcome::Warn,
            };
            HaPreviewNode {
                node: node.name.clone(),
                truth: e.truth,
                leaves: e
                    .leaves
                    .into_iter()
                    .map(|(truth, text)| HaPreviewLeaf { truth, text })
                    .collect(),
                branches: e.branches,
                outcome,
            }
        })
        .collect();
    Ok(Json(HaCheckPreviewResponse {
        nodes: out,
        notes,
        expression: orbivisor_types::ha_check::expr::print(when),
    }))
}

/// 관찰 모드 검사의 기록(`ha-check-observe`)을 검사마다 센다(지난 7일 — 목록의 "했을 일"). 클러스터 읽기 권한이면 된다.
#[utoipa::path(get, path = "/ha-checks/-observed", tag = "ha",
    responses((status = 200, body = HaCheckObservedList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn observed_ha_checks(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<HaCheckObservedList>, ApiError> {
    state.authorize(&principal, Action::Read, HaCheckSpec::KIND)?;
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let since = orbivisor_types::task::now_ms().saturating_sub(OBSERVED_WINDOW_MS);
    let mut by: std::collections::BTreeMap<String, HaCheckObserved> = Default::default();
    for t in &tasks {
        let TaskOp::HaCheckObserve {
            check,
            would,
            detail,
            ..
        } = &t.spec.op
        else {
            continue;
        };
        let Some(at) = t.status.finished_at.filter(|at| *at >= since) else {
            continue;
        };
        let node = nodes
            .iter()
            .find(|n| n.id == t.spec.node)
            .map_or_else(|| t.spec.node.to_string(), |n| n.name.clone());
        let e = by.entry(check.clone()).or_insert_with(|| HaCheckObserved {
            check: check.clone(),
            count: 0,
            last_at: 0,
            last_node: String::new(),
            last_would: *would,
            last_detail: String::new(),
        });
        e.count += 1;
        if at >= e.last_at {
            e.last_at = at;
            e.last_node = node;
            e.last_would = *would;
            e.last_detail = detail.clone();
        }
    }
    Ok(Json(HaCheckObservedList {
        checks: by.into_values().collect(),
    }))
}
