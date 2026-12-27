//! 보안 그룹 만들기·바꾸기·지우기. 목록과 조회는 `resources`의 공통 핸들러다. 손 고침 돌려 보기(`-simulate`, 계획 89-7)도.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::authz::Privilege;
use orbivisor_types::flow_simulate::{
    GroupChange, NicChange, PathCheck, PathEnd, PolicyChange, apply_change, check_path,
};
use orbivisor_types::flow_suggest::Window;
use orbivisor_types::node::{FLOW_OBSERVE, SG_AUDIT, SG_REMOTE_GROUP, SPACES_ONLY};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::security_group::{
    Protocol, Rule, RuleError, SecurityGroup, SecurityGroupError, SecurityGroupMode,
    SecurityGroupSpec, SecurityGroupStatus,
};
use orbivisor_types::vm::VmSpec;
use serde::Deserialize;
use utoipa::ToSchema;

use crate::auth::{Principal, unix_now};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{CreateRequest, check_name, if_match, lookup};
use crate::state::AppState;

fn validate(spec: &SecurityGroupSpec) -> Result<(), ApiError> {
    spec.validate().map_err(|e| {
        let conflict = matches!(e, SecurityGroupError::Rule(_, RuleError::RemoteConflict));
        let err = ApiError::bad_request(e.to_string());
        if conflict {
            err.with_code("remote_conflict")
        } else {
            err
        }
    })
}

/// 계획 89 칸의 섞인 판 게이트와 원격 그룹 확인: 원격 그룹을 쓰면 기능 `sg-remote-group`, 기록만이면 `sg-audit`이 모든
/// 노드에 있어야 하고(409 `cluster_upgrading`), 원격 그룹은 클러스터에 있는 그룹이거나 그룹 `name` 자신이어야 한다(400
/// `remote_group_not_found`).
fn check_new_fields(
    state: &AppState,
    name: &str,
    spec: &SecurityGroupSpec,
) -> Result<(), ApiError> {
    let remotes: Vec<(usize, &str)> = spec
        .rules
        .iter()
        .enumerate()
        .filter_map(|(i, r)| r.remote_group.as_deref().map(|g| (i, g)))
        .collect();
    if !remotes.is_empty() {
        require_feature(&state.cluster, SG_REMOTE_GROUP)?;
        let (_, groups) = state.cluster.list::<SecurityGroupSpec>()?;
        for (i, g) in remotes {
            if g != name && !groups.iter().any(|x| x.name == g) {
                return Err(ApiError::bad_request(format!(
                    "rule {}: remote group {g:?} does not exist",
                    i + 1
                ))
                .with_code("remote_group_not_found"));
            }
        }
    }
    if spec.mode == SecurityGroupMode::Audit {
        require_feature(&state.cluster, SG_AUDIT)?;
    }
    Ok(())
}

/// 규칙의 원격 그룹(자기 말고)마다 `network.assign`(계획 102-3 — 다른 공간의 그룹 구성원 주소를 규칙에 쓰지 못하게)
fn require_remote_groups(
    state: &AppState,
    principal: &Principal,
    name: &str,
    spec: &SecurityGroupSpec,
) -> Result<(), ApiError> {
    state.authz.require_security_groups(
        principal,
        spec.rules
            .iter()
            .filter_map(|r| r.remote_group.as_deref())
            .filter(|g| *g != name),
    )
}

fn uses_remote_groups(spec: &SecurityGroupSpec) -> bool {
    spec.rules.iter().any(|r| r.remote_group.is_some())
}

/// 규칙은 적힌 순서대로 보고 처음 맞는 것을 따른다.
#[utoipa::path(post, path = "/security-groups", tag = "security-groups",
    request_body = CreateRequest<SecurityGroupSpec>,
    responses((status = 201, body = Resource<SecurityGroupSpec, SecurityGroupStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_security_group(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<CreateRequest<SecurityGroupSpec>>,
) -> Result<(StatusCode, Json<SecurityGroup>), ApiError> {
    check_name(&req.name)?;
    // 공간·네트워크 폴더의 보안 그룹(계획 102-3). 옛 노드는 `folder` 칸을 풀지 못한다.
    if req.spec.folder.is_some() {
        require_feature(&state.cluster, SPACES_ONLY)?;
    }
    state.authz.require_new(
        &principal,
        Privilege::NetworkConfig,
        Kind::SecurityGroup,
        req.spec.folder,
    )?;
    validate(&req.spec)?;
    require_remote_groups(&state, &principal, &req.name, &req.spec)?;
    // 원격 그룹 확인과 쓰기 사이에 가리키는 그룹이 지워지지 않게(지우기와 같은 잠금)
    let _lock = if uses_remote_groups(&req.spec) {
        Some(state.vm_lock.lock().await)
    } else {
        None
    };
    check_new_fields(&state, &req.name, &req.spec)?;
    let mut group = Resource::new(req.name, req.spec);
    group.labels = req.labels;
    group.revision = state.cluster.create(&group).await?;
    Ok((StatusCode::CREATED, Json(group)))
}

/// 보안 그룹에서 바꿀 값. 주어진 필드만 바꾼다.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SecurityGroupPatch {
    /// 빈 글이면 설명을 지운다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub description: Option<String>,
    /// 규칙 전체를 이것으로 바꾼다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub rules: Option<Vec<Rule>>,
    /// `enforce` 또는 `audit`(계획 89 — 기능 `sg-audit`). 기록만 → 집행으로 올리기도 이것이다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub mode: Option<SecurityGroupMode>,
}

/// 설명이나 규칙을 바꾼다. 쓰는 VM의 노드가 곧바로 적용한다. `If-Match`가 없으면 읽은 revision에
/// 쓰고, 그 사이 바뀌었으면 다시 읽어 바꾼다.
#[utoipa::path(patch, path = "/security-groups/{key}", tag = "security-groups",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = SecurityGroupPatch,
    responses((status = 200, body = Resource<SecurityGroupSpec, SecurityGroupStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_security_group(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<SecurityGroupPatch>,
) -> Result<Json<SecurityGroup>, ApiError> {
    let expected = if_match(&headers)?;
    let _lock = if req
        .rules
        .as_ref()
        .is_some_and(|r| r.iter().any(|r| r.remote_group.is_some()))
    {
        Some(state.vm_lock.lock().await)
    } else {
        None
    };
    for _ in 0..10 {
        let group = lookup::<SecurityGroupSpec>(&state.cluster, &key)?;
        if let Some(expected) = expected
            && expected != group.revision
        {
            return Err(ClusterError::Rejected(Rejection::RevisionMismatch {
                expected,
                actual: group.revision,
            })
            .into());
        }
        let mut spec = group.spec.clone();
        if let Some(description) = &req.description {
            spec.description = Some(description.clone()).filter(|d| !d.is_empty());
        }
        if let Some(rules) = &req.rules {
            spec.rules = rules.clone();
        }
        if let Some(mode) = req.mode {
            spec.mode = mode;
        }
        validate(&spec)?;
        if spec == group.spec {
            return Ok(Json(group));
        }
        require_remote_groups(&state, &principal, &group.name, &spec)?;
        check_new_fields(&state, &group.name, &spec)?;
        match state
            .cluster
            .update_spec(group.id, Some(group.revision), group.labels.clone(), &spec)
            .await
        {
            Ok(_) => {}
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. }))
                if expected.is_none() =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        }
        return Ok(Json(lookup::<SecurityGroupSpec>(
            &state.cluster,
            &group.id.to_string(),
        )?));
    }
    Err(ApiError::conflict(
        "busy",
        "the security group kept changing while being updated; try again",
    ))
}

/// VM의 NIC가 쓰고 있거나 다른 그룹의 규칙이 원격 그룹으로 가리키면(계획 89 — `details.by_rule`) 409
/// `security_group_in_use`
#[utoipa::path(delete, path = "/security-groups/{key}", tag = "security-groups",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_security_group(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    // 경로표가 그 그룹의 `network.config`를 본다(계획 102-3).
    // VM 만들기·바꾸기와 같은 잠금: 검사와 지우기 사이에 그룹을 거는 VM이 생기지 않게.
    let _lock = state.vm_lock.lock().await;
    let group = lookup::<SecurityGroupSpec>(&state.cluster, &key)?;
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    if let Some(vm) = vms.iter().find(|vm| {
        vm.spec
            .nics
            .iter()
            .any(|n| n.security_groups.contains(&group.name))
    }) {
        return Err(ApiError::conflict(
            "security_group_in_use",
            format!(
                "security group {:?} is used by VM {:?}",
                group.name, vm.name
            ),
        ));
    }
    let (_, groups) = state.cluster.list::<SecurityGroupSpec>()?;
    if let Some((other, n)) = groups.iter().filter(|g| g.id != group.id).find_map(|g| {
        g.spec
            .rules
            .iter()
            .position(|r| r.remote_group.as_deref() == Some(group.name.as_str()))
            .map(|i| (g, i + 1))
    }) {
        let mut e = ApiError::conflict(
            "security_group_in_use",
            format!(
                "security group {:?} is the remote group of rule {n} of security group {:?}",
                group.name, other.name
            ),
        );
        e.details = Some(serde_json::json!({ "by_rule": { "group": other.name, "rule": n } }));
        return Err(e);
    }
    state
        .cluster
        .delete::<SecurityGroupSpec>(group.id, if_match(&headers)?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 보기의 `status.nics`(계획 66 §11.4): 이 그룹을 건 NIC 수를 단순 NIC(nftables)와 SDN NIC(OVN ACL)로 센다(템플릿
/// 포함 — 그룹을 지울 수 없게 하는 것과 같은 셈). 읽지 못하면 비운다.
pub(crate) fn count_nics(state: &AppState, group: &mut SecurityGroup) {
    let (Ok((_, vms)), Ok((_, networks))) = (
        state.cluster.list::<VmSpec>(),
        state
            .cluster
            .list::<orbivisor_types::network::NetworkSpec>(),
    ) else {
        return;
    };
    // 원격 그룹으로 가리켜지면 주소를 모으지 못한 구성원 수(계획 89 §7.1)
    if let Ok((_, groups)) = state.cluster.list::<SecurityGroupSpec>()
        && groups.iter().any(|g| {
            g.spec
                .rules
                .iter()
                .any(|r| r.remote_group.as_deref() == Some(group.name.as_str()))
        })
    {
        let n = orbivisor_types::security_group::group_members(&vms, &networks)
            .unresolved
            .remove(&group.name)
            .unwrap_or(0);
        group.status.unresolved_members = (n > 0).then_some(n);
    }
    let mut nics = orbivisor_types::security_group::SecurityGroupNics::default();
    for nic in vms
        .iter()
        .flat_map(|v| v.spec.nics.iter())
        .filter(|n| n.security_groups.contains(&group.name))
    {
        let sdn = networks
            .iter()
            .any(|n| n.name == nic.network && n.spec.is_sdn());
        if sdn {
            nics.sdn += 1;
        } else {
            nics.simple += 1;
        }
    }
    group.status.nics = Some(nics);
}

/// 손 고침 돌려 보기 요청(계획 89 §9.1): 그룹(이름으로 — 있으면 바꾸고 없으면 새로)과 NIC 그룹 목록, 기간
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SecurityGroupSimulateRequest {
    #[serde(default)]
    pub groups: Vec<GroupChange>,
    #[serde(default)]
    pub nics: Vec<NicChange>,
    /// 기간(유닉스 초). 없으면 지금까지 7일.
    #[serde(default)]
    #[schema(nullable = false)]
    pub window: Option<Window>,
}

/// 저장하기 전에 그룹·NIC 바뀜을 기록된 흐름에 돌려 본다(아무것도 바꾸지 않음): 바뀜이 닿는 NIC의 기간 흐름 가운데 막힐
/// 것(`would_block`)과 풀릴 것(`newly_allowed`)을 그룹마다. 보는 사람이 `network.flows`를 가진 VM의 관측된 NIC 흐름만 셈하고
/// 나머지 NIC는 `unobserved`(모름). 어디엔가 `network.flows`가 있어야 하고(403), 모든 노드가 `flow-observe`를 알아야 한다(409).
#[utoipa::path(post, path = "/security-groups/-simulate", tag = "security-groups",
    request_body = SecurityGroupSimulateRequest,
    responses((status = 200, body = crate::flow_suggestions::FlowSimulation), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn simulate_security_groups(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<SecurityGroupSimulateRequest>,
) -> Result<Json<crate::flow_suggestions::FlowSimulation>, ApiError> {
    require_feature(&state.cluster, FLOW_OBSERVE)?;
    state
        .authz
        .require_anywhere(&principal, orbivisor_types::authz::Privilege::NetworkFlows)?;
    let now = unix_now();
    let window = req.window.unwrap_or(Window {
        from: now.saturating_sub(orbivisor_types::flow_suggestion::DEFAULT_WINDOW_SECS),
        to: now,
    });
    crate::flow_suggestions::check_window(window, now)?;
    let snap = crate::flow_watches::Snapshot::load(&state.cluster)?;
    let change = PolicyChange {
        groups: req.groups,
        nics: req.nics,
    };
    Ok(Json(
        crate::flow_suggestions::simulate_change(&state, &principal, &snap, &change, window)
            .await?,
    ))
}

/// 변경 예행(계획 180)의 권한: 그룹마다 저장에 드는 것(있으면 그 그룹의, 새것이면 폴더의 `network.config`, 원격 그룹), NIC마다
/// 그 VM의 `vm.config`와 새로 거는 그룹.
pub(crate) fn require_change(
    state: &AppState,
    principal: &Principal,
    change: &PolicyChange,
) -> Result<(), ApiError> {
    for g in &change.groups {
        let old = state.cluster.get_by_name::<SecurityGroupSpec>(&g.name)?;
        match &old {
            Some(old) if !state.authz.hides(principal, old) => {
                state
                    .authz
                    .require(principal, Privilege::NetworkConfig, old)?;
            }
            // 볼 수 없는 그룹의 이름은 만들기처럼 권한부터 본다(답이 달라 이름을 알아내지 못하게).
            _ => state.authz.require_new(
                principal,
                Privilege::NetworkConfig,
                Kind::SecurityGroup,
                g.spec.folder,
            )?,
        }
        if old.is_some_and(|old| state.authz.hides(principal, &old)) {
            let (_, message) = crate::routing::name_taken(Kind::SecurityGroup, &g.name);
            return Err(ApiError::conflict("already_exists", message));
        }
        validate(&g.spec)?;
        require_remote_groups(state, principal, &g.name, &g.spec)?;
    }
    for n in &change.nics {
        let key = n.vm.to_string();
        let vm = lookup::<VmSpec>(&state.cluster, &key)?;
        state
            .authz
            .require_keyed(principal, Privilege::VmConfig, &vm, Kind::Vm, &key)?;
        let had = vm.spec.nics.get(usize::from(n.nic));
        let new = n.security_groups.iter().filter(|g| {
            !had.is_some_and(|nic| nic.security_groups.contains(g))
                && !change.groups.iter().any(|c| c.name == **g)
        });
        state
            .authz
            .require_security_groups(principal, new.map(String::as_str))?;
    }
    Ok(())
}

/// 통신 확인의 끝: VM(이름이나 id)과 NIC 순번(0부터, 기본 0), 또는 주소
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PathEndRequest {
    #[serde(default)]
    #[schema(nullable = false)]
    pub vm: Option<String>,
    #[serde(default)]
    #[schema(nullable = false)]
    pub nic: Option<u16>,
    #[serde(default)]
    #[schema(nullable = false, example = "192.0.2.10")]
    pub address: Option<String>,
}

/// 통신 확인 요청(계획 120 §3)
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SecurityGroupCheckRequest {
    pub from: PathEndRequest,
    pub to: PathEndRequest,
    pub protocol: Protocol,
    /// 목적지 포트(tcp·udp, 그 밖은 0)
    #[serde(default)]
    pub port: u16,
    /// 저장하지 않은 고침(그룹 스펙·NIC 그룹 목록)을 얹어 본다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub change: Option<PolicyChange>,
}

/// 끝 하나를 푼다: VM은 볼 수 있어야 한다(아니면 없는 것과 같은 404).
fn path_end(
    state: &AppState,
    hidden: &crate::simulate_api::Hidden,
    end: &PathEndRequest,
) -> Result<PathEnd, ApiError> {
    match (&end.vm, &end.address) {
        (Some(key), None) => {
            let vm = lookup::<VmSpec>(&state.cluster, key)?;
            if hidden.contains(vm.id) {
                return Err(ApiError::not_found(format!("VM {key:?} not found")));
            }
            Ok(PathEnd::Nic {
                vm: vm.id,
                nic: end.nic.unwrap_or(0),
            })
        }
        (None, Some(address)) if end.nic.is_none() => address
            .parse()
            .map(PathEnd::Address)
            .map_err(|_| ApiError::bad_request(format!("{address:?} is not an IP address"))),
        _ => Err(ApiError::bad_request(
            "give each end a vm (and nic) or an address",
        )),
    }
}

/// 통신 확인(아무것도 바꾸지 않음): 이 VM NIC(또는 주소)에서 저 VM NIC(또는 주소)의 프로토콜·포트로 새 연결이 보안 그룹을
/// 지나가나, 보낸 쪽 나가기와 받는 쪽 들어오기를 어느 규칙이 정했나. 판정은 노드(nftables)·OVN ACL과 같은 펼치기다. `change`는
/// 저장하지 않은 고침을 얹는다(`-simulate`와 같은 꼴). 끝 VM을 볼 수 있어야 한다. 라우팅·게스트 방화벽은 보지 않는다.
#[utoipa::path(post, path = "/security-groups/-check", tag = "security-groups",
    request_body = SecurityGroupCheckRequest,
    responses((status = 200, body = PathCheck), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn check_security_groups(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<SecurityGroupCheckRequest>,
) -> Result<Json<PathCheck>, ApiError> {
    let hidden = crate::simulate_api::hidden_vms(&state, &principal)?;
    let from = path_end(&state, &hidden, &req.from)?;
    let to = path_end(&state, &hidden, &req.to)?;
    let snap = crate::flow_watches::Snapshot::load(&state.cluster)?;
    let base = snap.world();
    let changed = req
        .change
        .as_ref()
        .map(|c| apply_change(&base, c))
        .transpose()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let world = changed.as_ref().map_or(base, |c| c.world(&base));
    check_path(&world, from, to, req.protocol, req.port)
        .map(Json)
        .map_err(|e| ApiError::bad_request(e.to_string()))
}
