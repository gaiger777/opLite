//! HA 시뮬레이션과 N+1 판정 API(계획 81 설계 §3.5·§3.6): `POST /simulate`(읽기 전용 — Raft 쓰기·Task 없음, 감사 로그는
//! 다른 `POST`처럼 남는다)와 `GET /ha/readiness`(리더의 마지막 미리 고르기). 권한은 경로표의 루트 `cluster.read`, 온라인
//! 노드가 모두 기능 `capacity-forecast`를 알아야 한다(아니면 409 `cluster_upgrading`). 요청자가 볼 수 없는(폴더 권한) VM은
//! 답에서 이름·id 없이 수(`hidden_vms`)로만 낸다.
//!
//! 시뮬레이션은 지금 `Inventory`의 **사본**을 단계마다 고친 뒤 실제 코드를 부른다: 노드 더하기(본뜬 가짜 노드), VM 더하기
//! (`schedule_with`·`ha_capacity`), 비우기(비우기 Task의 대상 고르기 [`crate::tasks::drain::target`]), 장애
//! ([`failure_outcome`] — HA 복구와 같은 조각). 같은 입력이면 같은 답이다: 노드·VM은 id 차례로 놓고, 가짜 id는 리비전·
//! 단계 번호·순번에서 만든다(시계·난수를 쓰지 않는다).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_types::capacity;
use orbivisor_types::ft::FtState;
use orbivisor_types::node::{CAPACITY_FORECAST, Node, NodeSpec, PoolState, ha_capable};
use orbivisor_types::placement::{NodeLoadView, PlacementMove, PlacementStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::SettingsSpec;
use orbivisor_types::simulate::{
    HaReadiness, HaReadinessReport, SimAddNodes, SimAddNodesResult, SimAddVms, SimAddVmsResult,
    SimDrain, SimDrainMove, SimDrainResult, SimFail, SimFailure, SimPlaced, SimPoolAfter,
    SimRefused, SimStep, SimStepResult, SimulateRequest, SimulateResponse,
};
use orbivisor_types::storage::{Volume, VolumeSpec, is_shared};
use orbivisor_types::vm::{
    Arch, DiskBus, DiskMove, DiskSpec, MachineType, PowerState, Vm, VmPhase, VmSpec,
};
use uuid::Uuid;

use crate::auth::Principal;
use crate::error::{ApiError, Json};
use crate::placement::{self, Assign};
use crate::scheduler::{Inventory, disk_moves, ha_capacity, reserve_check, schedule_with};
use crate::score::{Loads, Scorer, Scoring};
use crate::simulate::{FailureOutcome, failure_outcome, readiness};
use crate::state::AppState;
use crate::tasks::drain::Blocked;

/// 한 요청의 단계 수 한도
pub(crate) const MAX_STEPS: usize = 16;
/// 한 요청에서 더하는 VM 수의 합 한도
pub(crate) const MAX_ADD_VMS: u32 = 500;
/// 한 요청에서 더하는 노드 수의 합 한도
pub(crate) const MAX_ADD_NODES: u32 = 32;
/// `add_vms`의 VM 하나의 디스크 수 한도(가짜 볼륨 id 자리이기도 하다)
pub(crate) const MAX_DISKS: usize = 16;
/// 단계 하나의 레이블 수와 키·값 길이 한도
pub(crate) const MAX_LABELS: usize = 32;
pub(crate) const MAX_LABEL_KEY: usize = 63;
pub(crate) const MAX_LABEL_VALUE: usize = 256;
/// `fail` 단계 하나의 노드 이름 수 한도
pub(crate) const MAX_FAIL_NODES: usize = 128;
/// 이보다 오래 걸리면 503 `simulation_timeout`
pub(crate) const TIMEOUT: Duration = Duration::from_secs(30);
/// 이 API 노드에서 동시에 도는 시뮬레이션 수(넘으면 429 `simulation_busy`)
pub(crate) const CONCURRENCY: usize = 2;

/// 비우기 미리 보기가 보지 않는 것(결과의 `warnings`)
pub(crate) const DRAIN_LOCAL_DISKS_WARNING: &str = "the drain preview does not check snapshots or storage migration support of VMs with disks on local pools";
/// 장애 시뮬레이션이 실제와 다른 점(결과의 `warnings`)
pub(crate) const FAIL_WARNING: &str = "failed nodes are simulated from the cluster state: target nodes are online HA nodes (not lease-checked), HA health checks are not applied, and the start concurrency limit only delays starts";

/// 온라인 노드가 모두 `capacity-forecast`를 아는지. 오프라인 옛 노드는 보지 않는다.
fn require_forecast(cluster: &orbivisor_cluster::Cluster) -> Result<(), ApiError> {
    let mut old: Vec<String> = cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .filter(|n| n.status.online && !n.status.features.iter().any(|f| f == CAPACITY_FORECAST))
        .map(|n| n.name)
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    old.sort();
    Err(ApiError::conflict(
        "cluster_upgrading",
        format!(
            "some nodes do not support capacity forecast yet ({}); upgrade them first",
            old.join(", ")
        ),
    ))
}

/// HA의 N+1 판정: 리더가 미리 고를 때마다(10초) HA 가능 노드 하나하나가 죽으면 어느 HA VM이 못 켜지고 어느 노드가
/// 넘치는지로 낸 `ok`·`degraded`·`insufficient`와 노드마다의 결과, 가장 나쁜 단일 장애 뒤 남는 메모리(`spare_mib`).
/// 결과가 오래됐으면 `stale`(리더가 복구 중이어도 판정은 복구 뒤 자리로 계속 센다). 리더가 아닌 노드는 리더에 묻는다
/// (못 물으면 503 `placement_unavailable`, 리더가 옛 판이면 409 `cluster_upgrading`). 볼 수 없는 VM은 이름 없이 수
/// (`hidden_vms`)로만. 루트 `cluster.read`.
#[utoipa::path(get, path = "/ha/readiness", tag = "placement",
    responses((status = 200, body = HaReadinessReport), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn get_readiness(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<HaReadinessReport>, ApiError> {
    require_forecast(&state.cluster)?;
    let report = crate::score::status(&state).await?.ha_readiness;
    let mut report = report.ok_or_else(|| {
        ApiError::conflict(
            "cluster_upgrading",
            "the leader does not support HA readiness yet; upgrade it first",
        )
    })?;
    if let Some(r) = &mut report.readiness {
        hidden_vms(&state, &principal)?.readiness(r);
    }
    Ok(Json(report))
}

/// 요청자가 볼 수 없는(폴더 권한 — VM의 `system.read`) VM(리뷰 1). 시뮬레이션이 만든 가짜 VM은 클러스터에 없으므로 들지
/// 않는다(요청자가 만든 것).
#[derive(Debug, Default)]
pub(crate) struct Hidden {
    ids: BTreeSet<Uuid>,
    /// 이름만 든 목록(비우기의 막힘)용
    names: BTreeSet<String>,
}

pub(crate) fn hidden_vms(state: &AppState, principal: &Principal) -> Result<Hidden, ApiError> {
    let vms = state.cluster.list::<VmSpec>()?.1;
    let owners = crate::authz::Owners::load(&state.cluster)?;
    let visible: BTreeSet<Uuid> = state
        .authz
        .filter_by(principal, vms.iter().map(|v| v.id), |id| {
            crate::authz::Owned::object(owners.vm(*id))
        })?
        .into_iter()
        .collect();
    let mut hidden = Hidden::default();
    for v in vms.iter().filter(|v| !visible.contains(&v.id)) {
        hidden.ids.insert(v.id);
        hidden.names.insert(v.name.clone());
    }
    Ok(hidden)
}

impl Hidden {
    /// 볼 수 없는 VM인지
    pub(crate) fn contains(&self, id: Uuid) -> bool {
        self.ids.contains(&id)
    }

    /// 목록에서 볼 수 없는 것을 빼고 뺀 수를 돌려준다.
    fn drop<T>(&self, items: &mut Vec<T>, id: impl Fn(&T) -> Uuid) -> u32 {
        let before = items.len();
        items.retain(|x| !self.ids.contains(&id(x)));
        u32::try_from(before - items.len()).unwrap_or(u32::MAX)
    }

    fn failure(&self, f: &mut SimFailure) {
        if self.ids.is_empty() {
            return;
        }
        let mut seen = BTreeSet::new();
        let mut note = |id: Uuid| {
            if self.ids.contains(&id) {
                seen.insert(id);
            }
        };
        f.moves.iter().for_each(|m| note(m.vm));
        f.stranded.iter().for_each(|m| note(m.vm));
        f.not_ha.iter().for_each(|m| note(m.vm));
        self.drop(&mut f.moves, |m| m.vm);
        self.drop(&mut f.stranded, |m| m.vm);
        self.drop(&mut f.not_ha, |m| m.vm);
        f.hidden_vms = u32::try_from(seen.len()).unwrap_or(u32::MAX);
    }

    pub(crate) fn readiness(&self, r: &mut HaReadiness) {
        for n in &mut r.nodes {
            n.hidden_vms = self.drop(&mut n.stranded, |s| s.vm);
        }
    }

    /// `GET /placement`(리뷰 2): HA 대비의 못 켜는 VM과 추천에서 볼 수 없는 VM을 빼고 수로만
    pub(crate) fn placement(&self, s: &mut PlacementStatus) {
        if let Some(r) = s.ha_readiness.as_mut().and_then(|h| h.readiness.as_mut()) {
            self.readiness(r);
        }
        s.hidden_recommendations = self.recommendations(&mut s.recommendations);
    }

    /// 추천에서 볼 수 없는 VM의 것을 빼고 뺀 수를 돌려준다(리뷰 2).
    pub(crate) fn recommendations(&self, moves: &mut Vec<PlacementMove>) -> u32 {
        self.drop(moves, |m| m.vm)
    }

    fn drain(&self, d: &mut SimDrainResult) {
        let moved = self.drop(&mut d.moved, |m| m.vm);
        let before = d.blocked.len();
        d.blocked.retain(|b| !self.names.contains(&b.vm_name));
        d.hidden_vms = moved + u32::try_from(before - d.blocked.len()).unwrap_or(u32::MAX);
        d.blocked.iter_mut().for_each(|b| self.refused(b));
    }

    /// 막힘 하나의 까닭에서 볼 수 없는 VM의 이름을 가린다.
    pub(crate) fn refused(&self, b: &mut SimRefused) {
        b.reason = self.mask(&b.reason);
        // 이름을 넣는 code는 볼 수 없는 VM이면 이름 없는 code로 바꾼다(`affinity_partner_hidden`·`local_cdrom_hidden`).
        if b.params.get("vm").is_some_and(|n| self.names.contains(n)) {
            b.params.remove("vm");
            if let Some(code) = &mut b.code {
                code.push_str("_hidden");
            }
        }
    }

    /// 남는 막힘 이유가 볼 수 없는 VM(묶음 구성원)의 이름을 말하면 그 이름을 가린다 — 이름을 넣는 문구는
    /// "affinity partner {이름} could not move"(비우기)와 `VM "{이름}" has ISO …`([`crate::vms::local_cdrom`]) 둘이다.
    fn mask(&self, reason: &str) -> String {
        for name in &self.names {
            if reason == format!("affinity partner {name} could not move") {
                return "an affinity partner you cannot see could not move".into();
            }
            if let Some(rest) = reason.strip_prefix(&format!("VM {name:?} ")) {
                return format!("a VM you cannot see {rest}");
            }
        }
        reason.to_string()
    }

    fn response(&self, out: &mut SimulateResponse) {
        for step in &mut out.steps {
            match step {
                SimStepResult::Fail(f) => self.failure(f),
                SimStepResult::Drain(d) => self.drain(d),
                SimStepResult::AddNodes(_) | SimStepResult::AddVms(_) => {}
            }
        }
        if let Some(r) = &mut out.readiness {
            self.readiness(r);
        }
    }
}

/// 시간을 넘겨 버린 시뮬레이션을 단계 사이에서 멈추게 하는 표지(`spawn_blocking`은 멈출 수 없다)
fn cancelled(cancel: &AtomicBool) -> Result<(), ApiError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(timeout_error());
    }
    Ok(())
}

pub(crate) fn timeout_error() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "simulation_timeout",
        format!(
            "the simulation took longer than {} seconds; try fewer steps or VMs",
            TIMEOUT.as_secs()
        ),
    )
}

/// "이것을 하면?"을 미리 돌려 본다(읽기 전용): 단계(`add_nodes`·`add_vms`·`drain`·`fail`)를 차례로 클러스터 상태의
/// 사본에 적용하고 단계마다 실제 코드(스케줄러·비우기 대상 고르기·HA 복구)를 부른 결과, 끝 상태의 N+1 판정과 용량.
/// `use_load: false`면 부하 없이(할당 메모리만) 결정적이다. 400: 단계 1~16·VM 합 500·노드 합 32 넘음, 모르는 노드·풀·
/// HA 그룹, 레이블 모양·수·길이, VM 하나의 디스크 16개·`fail` 노드 128개 넘음, `like`가 위트니스. 동시에 둘이 돌면 429
/// `simulation_busy`, 30초를 넘기면 503 `simulation_timeout`. 볼 수 없는 VM은 이름 없이 수(`hidden_vms`)로만. 루트
/// `cluster.read`.
#[utoipa::path(post, path = "/simulate", tag = "placement", request_body = SimulateRequest,
    responses((status = 200, body = SimulateResponse), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn simulate(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<SimulateRequest>,
) -> Result<Json<SimulateResponse>, ApiError> {
    require_forecast(&state.cluster)?;
    validate(&req)?;
    let hidden = hidden_vms(&state, &principal)?;
    let permit = state.simulations.clone().try_acquire_owned().map_err(|_| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "simulation_busy",
            format!(
                "{CONCURRENCY} simulations are already running on this node; try again shortly"
            ),
        )
    })?;
    let cluster = &state.cluster;
    let settings = crate::settings::current(cluster)?.spec;
    let (scoring, scored, loads) = if req.use_load {
        let scoring = crate::score::scorer(&state, true).await;
        let scored = !scoring.loads.nodes.is_empty();
        let loads = match scored {
            true => crate::score::status(&state)
                .await
                .map(|s| s.nodes)
                .unwrap_or_default(),
            false => Vec::new(),
        };
        (scoring, scored, loads)
    } else {
        let scoring = Scoring {
            loads: Loads::default(),
            policy: settings.placement().policy,
        };
        (scoring, false, Vec::new())
    };
    let revision = cluster.revision();
    let inv = Inventory::load(cluster)?;
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        run(
            inv, &settings, &scoring, &req, revision, scored, &loads, &stop,
        )
    });
    match tokio::time::timeout(TIMEOUT, job).await {
        Ok(Ok(out)) => out.map(|mut out| {
            hidden.response(&mut out);
            Json(out)
        }),
        Ok(Err(e)) => Err(ApiError::internal(e)),
        Err(_) => {
            // 뒤에서 도는 계산은 다음 단계(또는 VM·노드 하나) 사이에서 멈춘다.
            cancel.store(true, Ordering::Relaxed);
            Err(timeout_error())
        }
    }
}

/// 몸의 모양과 한도
fn validate(req: &SimulateRequest) -> Result<(), ApiError> {
    if req.steps.is_empty() || req.steps.len() > MAX_STEPS {
        return Err(ApiError::bad_request(format!(
            "a simulation needs 1 to {MAX_STEPS} steps"
        )));
    }
    let (mut vms, mut nodes) = (0u32, 0u32);
    for step in &req.steps {
        match step {
            SimStep::AddNodes(a) => {
                if a.count == 0 {
                    return Err(ApiError::bad_request("add_nodes.count must be at least 1"));
                }
                labels_ok(&a.labels)?;
                nodes = nodes.saturating_add(a.count);
            }
            SimStep::AddVms(a) => {
                if a.count == 0 || a.vcpus == 0 || a.memory_mib == 0 {
                    return Err(ApiError::bad_request(
                        "add_vms needs count, vcpus and memory_mib of at least 1",
                    ));
                }
                if a.vcpus > u32::from(u16::MAX) {
                    return Err(ApiError::bad_request("add_vms.vcpus is too large"));
                }
                if a.disks.len() > MAX_DISKS {
                    return Err(ApiError::bad_request(format!(
                        "each VM in add_vms can have at most {MAX_DISKS} disks"
                    )));
                }
                if a.ha
                    .as_ref()
                    .and_then(|h| h.priority)
                    .is_some_and(|p| p > 100)
                {
                    return Err(ApiError::bad_request("add_vms.ha.priority must be 0-100"));
                }
                if a.gpus.len() > orbivisor_types::gpu::MAX_GPU_REQUESTS {
                    return Err(ApiError::bad_request(format!(
                        "add_vms takes at most {} GPU requests",
                        orbivisor_types::gpu::MAX_GPU_REQUESTS
                    )));
                }
                for g in &a.gpus {
                    g.validate()
                        .map_err(|e| ApiError::bad_request(format!("add_vms.gpus: {e}")))?;
                    if g.device.is_some() {
                        return Err(ApiError::bad_request(
                            "add_vms.gpus cannot pin a device (a simulated VM has no node)",
                        ));
                    }
                }
                labels_ok(&a.labels)?;
                vms = vms.saturating_add(a.count);
            }
            SimStep::Drain(_) => {}
            SimStep::Fail(f) => {
                if f.nodes.is_empty() == f.node_tag.is_none() {
                    return Err(ApiError::bad_request("fail needs either nodes or node_tag"));
                }
                if f.nodes.len() > MAX_FAIL_NODES {
                    return Err(ApiError::bad_request(format!(
                        "fail can name at most {MAX_FAIL_NODES} nodes"
                    )));
                }
                if let Some(tag) = &f.node_tag {
                    tag_of(tag)?;
                }
            }
        }
    }
    if vms > MAX_ADD_VMS {
        return Err(ApiError::bad_request(format!(
            "add at most {MAX_ADD_VMS} VMs in one simulation"
        )));
    }
    if nodes > MAX_ADD_NODES {
        return Err(ApiError::bad_request(format!(
            "add at most {MAX_ADD_NODES} nodes in one simulation"
        )));
    }
    Ok(())
}

fn labels_ok(labels: &BTreeMap<String, String>) -> Result<(), ApiError> {
    if labels.len() > MAX_LABELS {
        return Err(ApiError::bad_request(format!(
            "a step can set at most {MAX_LABELS} labels"
        )));
    }
    if labels.keys().any(|k| k.is_empty() || k.contains('=')) {
        return Err(ApiError::bad_request(
            "label keys must be non-empty and must not contain '='",
        ));
    }
    if labels
        .iter()
        .any(|(k, v)| k.chars().count() > MAX_LABEL_KEY || v.chars().count() > MAX_LABEL_VALUE)
    {
        return Err(ApiError::bad_request(format!(
            "label keys can be at most {MAX_LABEL_KEY} characters and values at most {MAX_LABEL_VALUE}"
        )));
    }
    Ok(())
}

/// `key=value`
fn tag_of(tag: &str) -> Result<(&str, &str), ApiError> {
    match tag.split_once('=') {
        Some((k, v)) if !k.is_empty() => Ok((k, v)),
        _ => Err(ApiError::bad_request(format!(
            "node_tag {tag:?} must look like key=value"
        ))),
    }
}

/// 가짜 id: 리비전·단계 번호·순번에서(같은 입력이면 같은 id). 머리 32비트를 모두 1로 두어 실제 id(v7)보다 뒤에 놓이고,
/// 버전 칸은 8(사용자 정의), 변형 칸은 RFC 4122다.
fn fake_id(revision: u64, step: usize, n: u32) -> Uuid {
    let raw = (0xffff_ffffu128 << 96)
        | (u128::from(revision & 0xffff_ffff_ffff) << 48)
        | ((step as u128 & 0xffff) << 32)
        | u128::from(n);
    let mut bytes = raw.to_be_bytes();
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

/// 시뮬레이션 몸통(실행기 밖에서). `cancel`이 서면 단계·VM·노드 사이에서 멈춘다.
#[allow(clippy::too_many_arguments)]
fn run(
    mut inv: Inventory,
    settings: &SettingsSpec,
    scoring: &Scoring,
    req: &SimulateRequest,
    revision: u64,
    scored: bool,
    loads: &[NodeLoadView],
    cancel: &AtomicBool,
) -> Result<SimulateResponse, ApiError> {
    // 목록 차례에 기대지 않는다(실제 상태 머신 목록도 id 차례).
    inv.nodes.sort_by_key(|n| n.id);
    inv.vms.sort_by_key(|v| v.id);
    inv.volumes.sort_by_key(|v| v.id);
    inv.pools.sort_by_key(|p| p.id);
    let scorer = scoring.scorer();
    let mut warnings = BTreeSet::new();
    let mut steps = Vec::new();
    for (i, step) in req.steps.iter().enumerate() {
        cancelled(cancel)?;
        let result = match step {
            SimStep::AddNodes(a) => SimStepResult::AddNodes(add_nodes(&mut inv, a, revision, i)?),
            SimStep::AddVms(a) => SimStepResult::AddVms(add_vms(
                &mut inv, a, settings, &scorer, revision, i, cancel,
            )?),
            SimStep::Drain(d) => SimStepResult::Drain(drain(&mut inv, d, scoring, &mut warnings)?),
            SimStep::Fail(f) => {
                warnings.insert(FAIL_WARNING.to_string());
                SimStepResult::Fail(fail(&mut inv, f, &scorer)?)
            }
        };
        steps.push(result);
    }
    let readiness = match req.readiness {
        true => {
            // 리더의 N+1([`crate::ha`]의 `plan`)과 같은 노드: HA 상태를 낸 노드 모두(꺼진·유지보수 노드도 — 리뷰 1).
            let mut cases: Vec<(&Node, FailureOutcome)> = Vec::new();
            for n in inv.nodes.iter().filter(|n| n.status.ha.is_some()) {
                cancelled(cancel)?;
                cases.push((n, failure_outcome(&inv, &[n.id], eligible, &scorer)));
            }
            Some(readiness(
                &inv,
                &cases,
                settings.ha_reserve.map(|r| reserve_check(&inv, r)),
            ))
        }
        false => None,
    };
    Ok(SimulateResponse {
        revision,
        scored,
        steps,
        readiness,
        capacity_after: capacity::build(&inv.nodes, &inv.vms, &inv.volumes, &inv.pools, loads),
        warnings: warnings.into_iter().collect(),
    })
}

/// 시뮬레이션의 HA 대상 조건: 리스 대신 Raft 상태(온라인·HA 가능·유지보수 아님·종료 표시 없음). 나머지 노드 조건은
/// 복구가 보는 그대로다.
pub(crate) fn eligible(n: &Node) -> bool {
    n.status.online && ha_capable(n) && !n.spec.maintenance && n.status.shutdown.is_none()
}

fn node_named<'a>(inv: &'a Inventory, name: &str) -> Result<&'a Node, ApiError> {
    inv.nodes
        .iter()
        .find(|n| n.name == name)
        .ok_or_else(|| ApiError::bad_request(format!("unknown node {name:?}")))
}

/// 쓰지 않은 이름 `{prefix}{n}`: `next`부터 찾고 다음 번호를 `next`에 기억한다(VM을 많이 더해도 1부터 다시 훑지 않게).
fn free_name(taken: impl Fn(&str) -> bool, prefix: &str, next: &mut u32) -> String {
    loop {
        let name = format!("{prefix}{next}");
        *next += 1;
        if !taken(&name) {
            return name;
        }
    }
}

/// 노드 `like`를 본뜬 가짜 노드 `count`개: 상태(CPU·메모리·토폴로지·아키텍처·브리지·SDN·방화벽·펌웨어 능력·CPU 모델·HA
/// 펜싱)는 그대로, 레이블은 덮어쓰고, 공유 풀은 따라오며(노드 목록이 있으면 더함) 로컬 풀은 준비되지 않은 것으로 둔다.
fn add_nodes(
    inv: &mut Inventory,
    a: &SimAddNodes,
    revision: u64,
    step: usize,
) -> Result<SimAddNodesResult, ApiError> {
    let like = node_named(inv, &a.like)?.clone();
    if like.spec.witness {
        return Err(ApiError::bad_request(format!(
            "node {:?} is a witness node and cannot be copied",
            like.name
        )));
    }
    let mut out = SimAddNodesResult {
        nodes: Vec::new(),
        cpus: 0,
        memory_mib: 0,
        shared_pools: Vec::new(),
    };
    let mut next = 1;
    for n in 0..a.count {
        let mut node = like.clone();
        node.id = fake_id(revision, step, n);
        node.name = free_name(
            |name| inv.nodes.iter().any(|x| x.name == name),
            &format!("sim-{}-", like.name),
            &mut next,
        );
        node.labels.extend(a.labels.clone());
        node.spec.maintenance = false;
        node.status.online = true;
        node.status.shutdown = None;
        for pool in inv.pools.iter_mut() {
            if is_shared(pool) {
                if !pool.spec.nodes.is_empty() && pool.spec.nodes.contains(&like.id) {
                    pool.spec.nodes.push(node.id);
                }
            } else {
                node.status.pools.insert(
                    pool.name.clone(),
                    PoolState {
                        pool_id: pool.id,
                        ready: false,
                        error: Some("a simulated node has no local pools".into()),
                        ..Default::default()
                    },
                );
            }
        }
        out.cpus += node.status.cpus;
        out.memory_mib += node.status.memory_mib;
        out.nodes.push(node.name.clone());
        inv.nodes.push(node);
    }
    let fake = inv.nodes.last().expect("added a node");
    out.shared_pools = inv
        .pools
        .iter()
        .filter(|p| is_shared(p) && orbivisor_types::storage::pool_usable_on(p, fake))
        .map(|p| p.name.clone())
        .collect();
    out.shared_pools.sort();
    Ok(out)
}

/// 가짜 VM `count`개를 하나씩 스케줄러로 놓는다(앞 VM의 자리를 다음 VM이 센다). HA VM은 HA 용량 예약을 먼저 본다.
fn add_vms(
    inv: &mut Inventory,
    a: &SimAddVms,
    settings: &SettingsSpec,
    scorer: &Scorer,
    revision: u64,
    step: usize,
    cancel: &AtomicBool,
) -> Result<SimAddVmsResult, ApiError> {
    for d in &a.disks {
        if !inv.pools.iter().any(|p| p.name == d.pool) {
            return Err(ApiError::bad_request(format!(
                "unknown storage pool {:?}",
                d.pool
            )));
        }
    }
    if let Some(group) = a.ha.as_ref().and_then(|h| h.group.as_ref())
        && !inv.groups.iter().any(|g| &g.name == group)
    {
        return Err(ApiError::bad_request(format!("unknown HA group {group:?}")));
    }
    if let Some(group) = a.placement.as_ref().and_then(|p| p.node_group.as_ref())
        && !inv.node_groups.iter().any(|g| &g.name == group)
    {
        return Err(ApiError::bad_request(format!(
            "unknown node group {group:?}"
        )));
    }
    // 머신 타입은 클러스터 노드의 아키텍처(가장 많은 것, 같으면 aarch64)를 따른다.
    let hosts = inv.nodes.iter().filter(|n| !n.spec.witness);
    let x86 = hosts
        .clone()
        .filter(|n| n.status.arch == Some(Arch::X86_64))
        .count();
    let arm = hosts
        .filter(|n| n.status.arch == Some(Arch::Aarch64))
        .count();
    let machine = if x86 > arm {
        MachineType::Q35
    } else {
        MachineType::Virt
    };
    let mut out = SimAddVmsResult {
        placed: Vec::new(),
        refused: Vec::new(),
        pools: Vec::new(),
    };
    let mut touched = BTreeSet::new();
    let mut next = 1;
    for n in 0..a.count {
        cancelled(cancel)?;
        let name = free_name(
            |name| inv.vms.iter().any(|v| v.name == name),
            "sim-vm-",
            &mut next,
        );
        let mut spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": a.vcpus, "policy": a.cpu_policy.unwrap_or_default() },
            "memory_mib": a.memory_mib,
            "machine": machine,
            "power": "running",
        }))
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
        spec.hugepages = a.hugepages;
        spec.gpus = a.gpus.clone();
        spec.placement = a.placement.clone();
        // GPU 청구는 VM 만들기와 같은 검사(풀이 있나·프로필 규칙)를 지난다 — 가짜 VM이 모두 같으니 처음 한 번.
        if n == 0 {
            orbivisor_types::gpu::request::validate_vm(&spec, |name| {
                inv.gpu_pools
                    .iter()
                    .find(|p| p.name == name)
                    .map(|p| &p.spec)
            })
            .map_err(|e| ApiError::bad_request(format!("add_vms.gpus: {e}")))?;
        }
        spec.ha = a.ha.as_ref().map(|h| orbivisor_types::vm::VmHa {
            state: orbivisor_types::vm::HaState::Started,
            group: h.group.clone(),
            max_restart: 1,
            max_relocate: 1,
            priority: h
                .priority
                .unwrap_or(orbivisor_types::vm::DEFAULT_HA_PRIORITY),
            guest_watch: None,
        });
        let mut volumes = Vec::new();
        for (j, d) in a.disks.iter().enumerate() {
            let volume: Volume = Resource::new(
                format!("{name}-disk{j}"),
                VolumeSpec {
                    shared: false,
                    encryption: None,
                    pool: d.pool.clone(),
                    size_bytes: d.size_bytes,
                    format: orbivisor_types::runtime::ImageFormat::Qcow2,
                    content: Default::default(),
                    base: None,
                    replica_of: None,
                },
            );
            spec.disks.push(DiskSpec {
                shared: false,
                read_only: false,
                serial: None,
                wwn: None,
                volume: volume.name.clone(),
                bus: DiskBus::VirtioBlk,
                boot_order: None,
            });
            volumes.push(volume);
        }
        let mut vm: Vm = Resource::new(name.clone(), spec);
        vm.id = fake_id(revision, step, n);
        vm.labels = a.labels.clone();
        // 볼륨 id 자리: VM 자리(0..count) 뒤에 VM마다 디스크 한도만큼(겹치지 않게 — 디스크 수는 검증이 막는다).
        for (j, v) in volumes.iter_mut().enumerate() {
            v.id = fake_id(revision, step, a.count + n * MAX_DISKS as u32 + j as u32);
        }
        if let Err(c) = ha_capacity(inv, settings, &vm) {
            out.refused.push(SimRefused::new(
                name,
                crate::vms::ha_capacity_error(&vm, c).message,
            ));
            continue;
        }
        // 공유 풀의 디스크는 놓기 전부터 보인다(풀을 쓸 수 있는 노드만 고른다). 로컬 풀의 디스크는 놓은 노드에 만든다고 본다.
        let shared = |v: &Volume| {
            inv.pools
                .iter()
                .any(|p| p.name == v.spec.pool && is_shared(p))
        };
        let (now, later): (Vec<Volume>, Vec<Volume>) = volumes.into_iter().partition(shared);
        let before = inv.volumes.len();
        inv.volumes.extend(now);
        match schedule_with(&vm, inv, scorer) {
            Ok(node) => {
                for mut v in later {
                    v.status.node = Some(node);
                    inv.volumes.push(v);
                }
                for d in &a.disks {
                    touched.insert(d.pool.clone());
                }
                let node_name = inv
                    .nodes
                    .iter()
                    .find(|x| x.id == node)
                    .map(|x| x.name.clone())
                    .unwrap_or_default();
                vm.spec.node = Some(node);
                vm.status.phase = VmPhase::Running;
                vm.status.node = Some(node);
                out.placed.push(SimPlaced {
                    vm_name: name,
                    node,
                    node_name,
                });
                inv.vms.push(vm);
            }
            Err(e) => {
                inv.volumes.truncate(before);
                out.refused.push(SimRefused::new(name, e.to_string()));
            }
        }
    }
    for pool in inv.pools.iter().filter(|p| touched.contains(&p.name)) {
        let provisioned: u64 = inv
            .volumes
            .iter()
            .filter(|v| v.spec.pool == pool.name)
            .map(|v| v.spec.size_bytes)
            .sum();
        let total = pool.status.total_bytes.or_else(|| {
            inv.nodes
                .iter()
                .filter_map(|n| orbivisor_types::storage::pool_state_on(pool, n))
                .map(|s| s.total_bytes)
                .filter(|t| *t > 0)
                .max()
        });
        out.pools.push(SimPoolAfter {
            pool: pool.name.clone(),
            provisioned_bytes: provisioned,
            total_bytes: total,
            overflows: total.is_some_and(|t| provisioned > t),
        });
    }
    out.pools.sort_by(|a, b| a.pool.cmp(&b.pool));
    Ok(out)
}

/// 노드를 유지보수로 두고 비우기 Task처럼 비운다: 켜진 VM을 이름 순으로, hard `affinity` 묶음은 함께, 대상은 비우기와
/// 같은 고르기([`crate::tasks::drain::target`] — 부하는 노드 것만). 스냅샷·저장소 마이그레이션 기능 확인은 하지 않는다
/// (로컬 디스크 VM이 있으면 경고).
fn drain(
    inv: &mut Inventory,
    d: &SimDrain,
    scoring: &Scoring,
    warnings: &mut BTreeSet<String>,
) -> Result<SimDrainResult, ApiError> {
    let node = node_named(inv, &d.node)?.clone();
    for n in inv.nodes.iter_mut().filter(|n| n.id == node.id) {
        n.spec.maintenance = true;
    }
    let loads = scoring.loads.clone().without_vms();
    let scorer = Scorer {
        loads: &loads,
        policy: scoring.policy,
    };
    let mut out = SimDrainResult {
        node: node.name.clone(),
        moved: Vec::new(),
        blocked: Vec::new(),
        hidden_vms: 0,
    };
    let mut not_moved: BTreeSet<Uuid> = BTreeSet::new();
    loop {
        let next = inv
            .vms
            .iter()
            .filter(|v| {
                v.spec.node == Some(node.id)
                    && v.spec.power == PowerState::Running
                    && !v.spec.template
                    && !not_moved.contains(&v.id)
            })
            .min_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)))
            .cloned();
        let Some(vm) = next else {
            break;
        };
        // 이중화한 VM(계획 177)은 비우기 Task처럼 혼자 보조의 노드로 넘어간다. 넘긴 뒤에는 이 노드가 보조다.
        let second = vm.status.ft.as_ref().filter(|ft| {
            vm.spec.ft.is_some() && ft.primary == node.id && ft.state == FtState::Protected
        });
        if let Some(to) = second.and_then(|ft| ft.secondary)
            && let Some(to_name) = inv
                .nodes
                .iter()
                .find(|n| n.id == to)
                .map(|n| n.name.clone())
        {
            if let Some(v) = inv.vms.iter_mut().find(|v| v.id == vm.id) {
                v.spec.node = Some(to);
                v.status.node = Some(to);
                if let Some(ft) = &mut v.status.ft {
                    ft.primary = to;
                    ft.secondary = Some(node.id);
                }
            }
            out.moved.push(SimDrainMove {
                vm: vm.id,
                vm_name: vm.name.clone(),
                to,
                to_name,
            });
            continue;
        }
        let bundle = crate::tasks::drain::bundle(&vm, node.id, inv);
        let decision = if let Some(p) = bundle[1..].iter().find(|v| not_moved.contains(&v.id)) {
            Err(Blocked::coded(
                "affinity_partner",
                format!("affinity partner {} could not move", p.name),
            )
            .with("vm", p.name.clone()))
        } else if let Some((v, (iso, pool))) = bundle
            .iter()
            .find_map(|v| crate::vms::local_cdrom_iso(v, inv).map(|found| (v, found)))
        {
            let reason = crate::vms::local_cdrom(v, inv).unwrap_or_default();
            Err(Blocked::coded("local_cdrom", reason)
                .with("vm", v.name.clone())
                .with("iso", iso)
                .with("pool", pool))
        } else {
            let all_moves: Vec<Vec<DiskMove>> = bundle
                .iter()
                .map(|v| disk_moves(&v.spec, inv, None))
                .collect();
            if all_moves.iter().any(|m| !m.is_empty()) {
                warnings.insert(DRAIN_LOCAL_DISKS_WARNING.into());
            }
            crate::tasks::drain::target(
                &bundle,
                inv,
                &all_moves,
                &scorer,
                node.id,
                &node.status.hypervisor,
            )
        };
        match decision {
            Ok(target) => {
                let to_name = inv
                    .nodes
                    .iter()
                    .find(|n| n.id == target)
                    .map(|n| n.name.clone())
                    .unwrap_or_default();
                for member in &bundle {
                    if let Some(v) = inv.vms.iter_mut().find(|v| v.id == member.id) {
                        v.spec.node = Some(target);
                        v.status.node = Some(target);
                    }
                    out.moved.push(SimDrainMove {
                        vm: member.id,
                        vm_name: member.name.clone(),
                        to: target,
                        to_name: to_name.clone(),
                    });
                }
            }
            Err(blocked) => {
                not_moved.insert(vm.id);
                out.blocked.push(SimRefused {
                    vm_name: vm.name.clone(),
                    reason: blocked.message,
                    code: blocked.code.map(str::to_string),
                    params: blocked.params,
                });
            }
        }
    }
    Ok(out)
}

/// 클러스터 업그레이드 계획(계획 118)의 노드 하나 비우기: 노드를 유지보수로 두고 비우기 Task처럼 옮긴 뒤(대상은
/// [`crate::tasks::drain::target`], 부하 없이 할당 메모리로 — 결정적) 유지보수를 푼다. `stay`(잠깐 멈춤·건너뛰기를 고른 VM)는
/// 옮기지 않는다. 옮긴 VM(VM, 간 노드), 옮기지 못한 VM(VM, 까닭)과, 비운 동안 `ha_reserve`를 지키는지(설정이 없으면 None).
/// `inv`는 옮긴 끝 상태가 된다.
pub(crate) fn simulate_upgrade_drain(
    inv: &mut Inventory,
    settings: &SettingsSpec,
    node: Uuid,
    stay: &BTreeSet<Uuid>,
) -> (Vec<SimDrainMove>, Vec<(Uuid, SimRefused)>, Option<bool>) {
    let Some(name) = inv
        .nodes
        .iter()
        .find(|n| n.id == node)
        .map(|n| n.name.clone())
    else {
        return (Vec::new(), Vec::new(), None);
    };
    let scoring = Scoring {
        loads: Loads::default(),
        policy: settings.placement().policy,
    };
    let stopped: Vec<Uuid> = inv
        .vms
        .iter_mut()
        .filter(|v| stay.contains(&v.id) && v.spec.power == PowerState::Running)
        .map(|v| {
            v.spec.power = PowerState::Stopped;
            v.id
        })
        .collect();
    let mut warnings = BTreeSet::new();
    let drained = drain(inv, &SimDrain { node: name }, &scoring, &mut warnings);
    let reserve = settings.ha_reserve.map(|r| reserve_check(inv, r).ok);
    for v in inv.vms.iter_mut().filter(|v| stopped.contains(&v.id)) {
        v.spec.power = PowerState::Running;
    }
    for n in inv.nodes.iter_mut().filter(|n| n.id == node) {
        n.spec.maintenance = false;
    }
    match drained {
        Ok(d) => {
            let blocked = d
                .blocked
                .into_iter()
                .filter_map(|b| {
                    let vm = inv
                        .vms
                        .iter()
                        .find(|v| v.name == b.vm_name && v.spec.node == Some(node))?;
                    Some((vm.id, b))
                })
                .collect();
            (d.moved, blocked, reserve)
        }
        Err(e) => {
            tracing::warn!(error = %e.message, "cannot simulate the drain of an upgrade");
            (Vec::new(), Vec::new(), reserve)
        }
    }
}

/// DPM 끄기 시뮬레이션(계획 93 §10 규칙 8·11 — `dpm::plan`의 `simulate_off`): 노드를 비우기 Task처럼 비우고(부하 없이 할당
/// 메모리로 — 결정적) 끈 끝 상태의 N+1·`ha_reserve`·남은 켜진 노드의 메모리 사용률. 대상 고르기는 보통 입장(오버커밋 한도)을
/// 지키므로 옮기지 못한 VM이 없으면 입장도 지난 것이다.
pub(crate) fn simulate_off(
    mut inv: Inventory,
    settings: &SettingsSpec,
    node: Uuid,
) -> orbivisor_types::dpm::OffSim {
    use orbivisor_types::dpm::OffSim;
    inv.nodes.sort_by_key(|n| n.id);
    inv.vms.sort_by_key(|v| v.id);
    inv.volumes.sort_by_key(|v| v.id);
    inv.pools.sort_by_key(|p| p.id);
    let scoring = Scoring {
        loads: Loads::default(),
        policy: settings.placement().policy,
    };
    let Some(name) = inv
        .nodes
        .iter()
        .find(|n| n.id == node)
        .map(|n| n.name.clone())
    else {
        return OffSim {
            blocked: vec![format!("node {node} is not known")],
            moves: 0,
            projected_u: Vec::new(),
            readiness: orbivisor_types::simulate::ReadinessLevel::Insufficient,
            reserve_ok: false,
            admission_ok: false,
        };
    };
    let mut warnings = BTreeSet::new();
    let drained = drain(&mut inv, &SimDrain { node: name }, &scoring, &mut warnings);
    // 끈 노드는 돌아오지 않으므로, 넘길 수 있어도 이중화한 VM이 도는 노드는 끄지 않는다.
    let ft = |m: &&SimDrainMove| {
        let vm = inv.vms.iter().find(|v| v.id == m.vm);
        vm.is_some_and(|v| v.spec.ft.is_some())
    };
    let (moves, blocked) = match drained {
        Ok(d) => (
            u32::try_from(d.moved.len()).unwrap_or(u32::MAX),
            (d.moved.iter().filter(ft).map(|m| m.vm_name.clone()))
                .chain(d.blocked.into_iter().map(|b| b.vm_name))
                .collect(),
        ),
        Err(e) => (0, vec![e.message]),
    };
    // 끈 노드: 오프라인
    for n in inv.nodes.iter_mut().filter(|n| n.id == node) {
        n.status.online = false;
    }
    let scorer = scoring.scorer();
    let cases: Vec<(&Node, FailureOutcome)> = inv
        .nodes
        .iter()
        .filter(|n| n.status.ha.is_some())
        .map(|n| (n, failure_outcome(&inv, &[n.id], eligible, &scorer)))
        .collect();
    let reserve = settings.ha_reserve.map(|r| reserve_check(&inv, r));
    let level = readiness(&inv, &cases, reserve.clone()).level;
    let projected_u = inv
        .nodes
        .iter()
        .filter(|n| n.status.online && !n.spec.witness && !n.spec.maintenance && n.id != node)
        .map(|n| {
            let used: u64 = inv
                .vms
                .iter()
                .filter_map(|v| {
                    let seat = placement::seat_on(v, n.id, &Assign::default(), false)?;
                    let copies = match seat {
                        placement::Seat::Main => 1,
                        placement::Seat::Second => 2,
                    };
                    Some(copies * u64::from(v.spec.memory_mib))
                })
                .sum();
            let u = used as f64 * 100.0 / n.status.memory_mib.max(1) as f64;
            (n.id, u as f32)
        })
        .collect();
    OffSim {
        admission_ok: true,
        blocked,
        moves,
        projected_u,
        readiness: level,
        reserve_ok: reserve.is_none_or(|r| r.ok),
    }
}

/// DPM 깨우기 시뮬레이션(계획 93 §9.3 HA 대비 — `dpm::plan`의 `simulate_on`): 대기 노드 `nodes`를 켜진(유지보수 아님) 노드로
/// 되돌린 상태의 N+1·`ha_reserve`. `nodes`가 비면 지금 상태의 판정이다(HA 관리자의 값이 아직 없을 때).
pub(crate) fn simulate_on(
    mut inv: Inventory,
    settings: &SettingsSpec,
    nodes: &[Uuid],
) -> orbivisor_types::dpm::OnSim {
    inv.nodes.sort_by_key(|n| n.id);
    inv.vms.sort_by_key(|v| v.id);
    for n in inv.nodes.iter_mut().filter(|n| nodes.contains(&n.id)) {
        n.status.online = true;
        n.spec.maintenance = false;
    }
    let scoring = Scoring {
        loads: Loads::default(),
        policy: settings.placement().policy,
    };
    let scorer = scoring.scorer();
    let cases: Vec<(&Node, FailureOutcome)> = inv
        .nodes
        .iter()
        .filter(|n| n.status.ha.is_some())
        .map(|n| (n, failure_outcome(&inv, &[n.id], eligible, &scorer)))
        .collect();
    let reserve = settings.ha_reserve.map(|r| reserve_check(&inv, r));
    orbivisor_types::dpm::OnSim {
        readiness: readiness(&inv, &cases, reserve.clone()).level,
        reserve_ok: reserve.is_none_or(|r| r.ok),
    }
}

/// 노드(이름들 또는 레이블의 노드 모두)가 죽는다: HA 복구와 같은 조각으로 옮김·못 놓음·노드 뒤 상태를 구하고, 사본에서
/// 죽은 노드를 오프라인으로, 옮긴 VM을 새 노드로 둔다(뒤 단계가 그 클러스터를 본다).
fn fail(
    inv: &mut Inventory,
    f: &SimFail,
    scorer: &Scorer,
) -> Result<orbivisor_types::simulate::SimFailure, ApiError> {
    let failed: Vec<Uuid> = match &f.node_tag {
        Some(tag) => {
            let (k, v) = tag_of(tag)?;
            let ids: Vec<Uuid> = inv
                .nodes
                .iter()
                .filter(|n| !n.spec.witness && n.labels.get(k).is_some_and(|x| x == v))
                .map(|n| n.id)
                .collect();
            if ids.is_empty() {
                return Err(ApiError::bad_request(format!("no node has label {tag:?}")));
            }
            ids
        }
        None => f
            .nodes
            .iter()
            .map(|name| node_named(inv, name).map(|n| n.id))
            .collect::<Result<_, _>>()?,
    };
    // 죽은 노드를 먼저 오프라인으로 둔다: 같이 죽은 노드가 TPM 상태를 가졌으면 사본을 가진 노드에서만 켠다(리뷰 1 —
    // 실제 복구가 보는 상태와 같게).
    for n in inv.nodes.iter_mut().filter(|n| failed.contains(&n.id)) {
        n.status.online = false;
    }
    let outcome = failure_outcome(inv, &failed, eligible, scorer);
    let view = outcome.view(inv);
    for m in &outcome.moves {
        if let Some(v) = inv.vms.iter_mut().find(|v| v.id == m.vm) {
            v.spec.node = Some(m.to);
            if m.stays_stopped {
                v.spec.power = PowerState::Stopped;
                v.status.phase = VmPhase::Stopped;
                v.status.node = None;
            } else {
                v.status.phase = VmPhase::Running;
                v.status.node = Some(m.to);
            }
            v.status.migration = None;
        }
    }
    // 못 놓은 VM과 HA가 아닌 VM은 죽은 노드에 남는다(꺼짐).
    for v in inv.vms.iter_mut() {
        if v.status.node.is_some_and(|n| failed.contains(&n)) {
            v.status.phase = VmPhase::Stopped;
            v.status.node = None;
        }
    }
    Ok(view)
}

#[cfg(test)]
mod tests {
    use orbivisor_types::simulate::SimDrain;

    use super::*;
    use crate::simulate::tests::large;

    fn request(steps: Vec<SimStep>) -> SimulateRequest {
        SimulateRequest {
            steps,
            use_load: false,
            readiness: true,
        }
    }

    fn steps(inv: &Inventory) -> Vec<SimStep> {
        vec![
            SimStep::AddNodes(SimAddNodes {
                like: inv.nodes[0].name.clone(),
                count: 2,
                labels: BTreeMap::from([("zone".into(), "new".into())]),
            }),
            SimStep::AddVms(SimAddVms {
                count: 20,
                vcpus: 2,
                memory_mib: 2048,
                disks: vec![],
                ha: Some(orbivisor_types::simulate::SimHa {
                    group: None,
                    priority: Some(60),
                }),
                labels: BTreeMap::new(),
                cpu_policy: None,
                hugepages: None,
                gpus: vec![],
                placement: None,
            }),
            SimStep::Drain(SimDrain {
                node: inv.nodes[3].name.clone(),
            }),
            SimStep::Fail(SimFail {
                nodes: vec![inv.nodes[1].name.clone(), inv.nodes[2].name.clone()],
                node_tag: None,
            }),
        ]
    }

    /// 같은 입력이면 같은 JSON이다: 노드·VM 목록의 차례를 섞어도(id 차례로 놓는다).
    #[test]
    fn the_same_input_gives_the_same_bytes_in_any_list_order() {
        let mut inv = large();
        inv.vms.truncate(600);
        let settings = SettingsSpec::default();
        let scoring = Scoring::default();
        let req = request(steps(&inv));
        let once = |inv: Inventory| {
            let out = run(
                inv,
                &settings,
                &scoring,
                &req,
                7,
                false,
                &[],
                &AtomicBool::new(false),
            )
            .unwrap();
            serde_json::to_vec(&out).unwrap()
        };
        let first = once(inv.clone());
        assert_eq!(first, once(inv.clone()));
        let mut shuffled = inv;
        shuffled.nodes.reverse();
        shuffled.vms.reverse();
        shuffled.vms.rotate_left(17);
        assert_eq!(first, once(shuffled));
    }

    /// 이중화한 VM(계획 177)은 실제 비우기처럼 보조의 노드로 넘어간다. 보호되지 않았으면 막힌다. DPM은 그런 노드를 끄지 않는다.
    #[test]
    fn a_protected_vm_is_handed_to_its_second_copy() {
        use orbivisor_types::ft::{FtReason, FtStatus};
        let mut inv = large();
        inv.vms.truncate(1);
        inv.rules.clear();
        let (a, b) = (inv.nodes[0].id, inv.nodes[5].id);
        let vm = &mut inv.vms[0];
        vm.spec.ft = Some(Default::default());
        let mut ft = FtStatus::new(a);
        ft.state = FtState::Protected;
        ft.secondary = Some(b);
        vm.status.ft = Some(ft);
        let id = vm.id;
        let settings = SettingsSpec::default();
        assert_eq!(simulate_off(inv.clone(), &settings, a).blocked, ["vm0000"]);

        let mut later = inv.clone();
        for (from, to) in [(a, b), (b, a)] {
            let (moved, blocked, _) =
                simulate_upgrade_drain(&mut later, &settings, from, &BTreeSet::new());
            assert!(blocked.is_empty(), "{blocked:?}");
            assert_eq!((moved.len(), moved[0].vm, moved[0].to), (1, id, to));
        }

        let reason = FtReason::Waiting;
        inv.vms[0].status.ft.as_mut().unwrap().state = FtState::Unprotected { reason };
        let (moved, blocked, _) = simulate_upgrade_drain(&mut inv, &settings, a, &BTreeSet::new());
        assert!(moved.is_empty());
        assert_eq!(
            blocked[0].1.code.as_deref(),
            Some("ft_live_migration_unsupported")
        );
    }

    /// 리뷰 1: 비우기 막힘 이유에 볼 수 없는 VM의 이름이 남지 않는다(보이는 VM 이름은 그대로).
    #[test]
    fn drain_reasons_hide_names_the_caller_cannot_see() {
        let hidden = Hidden {
            ids: BTreeSet::from([Uuid::now_v7()]),
            names: BTreeSet::from(["secret".to_string()]),
        };
        let blocked = |vm: &str, reason: &str| SimRefused::new(vm, reason);
        let mut d = SimDrainResult {
            node: "a".into(),
            moved: vec![],
            blocked: vec![
                blocked("web", "affinity partner secret could not move"),
                blocked(
                    "db",
                    r#"VM "secret" has ISO "x.iso" from node-local pool "local" in a CD-ROM drive; eject it or keep ISOs in a shared pool"#,
                ),
                blocked("app", "affinity partner web could not move"),
                blocked("secret", "no node with capacity"),
                SimRefused {
                    code: Some("affinity_partner".into()),
                    params: [("vm".to_string(), "secret".to_string())].into(),
                    ..blocked("api", "affinity partner secret could not move")
                },
                SimRefused {
                    code: Some("affinity_partner".into()),
                    params: [("vm".to_string(), "web".to_string())].into(),
                    ..blocked("cache", "affinity partner web could not move")
                },
            ],
            hidden_vms: 0,
        };
        hidden.drain(&mut d);
        assert_eq!(d.hidden_vms, 1);
        let reasons: Vec<&str> = d.blocked.iter().map(|b| b.reason.as_str()).collect();
        assert_eq!(
            reasons[0],
            "an affinity partner you cannot see could not move"
        );
        assert!(
            reasons[1].starts_with("a VM you cannot see has ISO"),
            "{reasons:?}"
        );
        assert_eq!(reasons[2], "affinity partner web could not move");
        // code의 값도: 볼 수 없는 이름은 빼고 이름 없는 code로, 보이는 이름은 그대로(계획 84-9)
        assert_eq!(
            d.blocked[3].code.as_deref(),
            Some("affinity_partner_hidden")
        );
        assert!(d.blocked[3].params.is_empty());
        assert_eq!(d.blocked[4].code.as_deref(), Some("affinity_partner"));
        assert_eq!(d.blocked[4].params["vm"], "web");
        assert!(!format!("{d:?}").contains("secret"), "{d:?}");
    }

    /// 가짜 id는 리비전·단계·순번에서 정해지고 서로 다르며 실제(v7) id보다 뒤다.
    #[test]
    fn fake_ids_are_stable_distinct_and_after_real_ids() {
        assert_eq!(fake_id(3, 1, 2), fake_id(3, 1, 2));
        assert_ne!(fake_id(3, 1, 2), fake_id(3, 2, 2));
        assert_ne!(fake_id(3, 1, 2), fake_id(4, 1, 2));
        assert!(fake_id(0, 0, 0) > Uuid::now_v7());
        assert_eq!(fake_id(3, 1, 2).get_version_num(), 8);
    }

    /// 리뷰 1: 디스크 16개짜리 VM을 여럿 더해도 가짜 VM·볼륨 id가 겹치지 않고, 이름은 앞 번호를 기억해 이어 간다.
    #[test]
    fn fake_ids_of_vms_and_disks_do_not_collide() {
        use crate::simulate::tests::node;
        let a = node("a", 1 << 20);
        let pool: orbivisor_types::storage::StoragePool = Resource::new(
            "local",
            serde_json::from_value(serde_json::json!({
                "backend": { "kind": "dir", "path": "/p" }
            }))
            .unwrap(),
        );
        let mut inv = Inventory {
            nodes: vec![a],
            pools: vec![pool],
            ..Default::default()
        };
        let add = SimAddVms {
            count: 3,
            vcpus: 1,
            memory_mib: 256,
            disks: (0..MAX_DISKS)
                .map(|_| orbivisor_types::simulate::SimDisk {
                    pool: "local".into(),
                    size_bytes: 1,
                })
                .collect(),
            ha: None,
            labels: BTreeMap::new(),
            cpu_policy: None,
            hugepages: None,
            gpus: vec![],
            placement: None,
        };
        let stop = AtomicBool::new(false);
        let out = add_vms(
            &mut inv,
            &add,
            &SettingsSpec::default(),
            &Scorer::default(),
            1,
            0,
            &stop,
        )
        .unwrap();
        assert_eq!(out.placed.len(), 3, "{:?}", out.refused);
        let ids: BTreeSet<Uuid> = (inv.vms.iter().map(|v| v.id))
            .chain(inv.volumes.iter().map(|v| v.id))
            .collect();
        assert_eq!(ids.len(), 3 + 3 * MAX_DISKS);
        let names: Vec<&str> = inv.vms.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["sim-vm-1", "sim-vm-2", "sim-vm-3"]);
        let mut next = 2;
        assert_eq!(free_name(|n| n == "x2" || n == "x3", "x", &mut next), "x4");
        assert_eq!(next, 5);
        // 멈춤 표지가 서면 다음 VM 앞에서 멈춘다.
        stop.store(true, Ordering::Relaxed);
        let err = add_vms(
            &mut inv,
            &add,
            &SettingsSpec::default(),
            &Scorer::default(),
            1,
            1,
            &stop,
        )
        .unwrap_err();
        assert_eq!(err.code, "simulation_timeout");
    }

    /// 계획 94-8b: 가짜 VM의 GPU 청구는 VM 만들기처럼 GPU 자리가 있는 노드에만 놓이고(자리가 모자라면 스케줄러 글로
    /// 거절), 없는 풀·노드 그룹·수동 장치는 400이다.
    #[test]
    fn add_vms_places_gpu_requests_on_gpu_nodes_only() {
        use orbivisor_types::gpu::{
            GpuDevice, GpuIsolation, GpuMode, GpuPoolSpec, GpuRequest, GpuSelector, NodeGpus,
        };
        use orbivisor_types::simulate::SimAddVms;

        use crate::simulate::tests::node;
        let plain = node("plain", 1 << 20);
        let mut gpu = node("gpu", 1 << 20);
        gpu.status.features = vec![orbivisor_types::node::GPU.into()];
        gpu.status.gpus = Some(NodeGpus {
            devices: vec![GpuDevice {
                address: "0000:41:00.0".into(),
                vendor_id: "10de".into(),
                device_id: "20b5".into(),
                iommu_group: Some(1),
                isolation: GpuIsolation::Isolated,
                ..Default::default()
            }],
            ..Default::default()
        });
        let pool: orbivisor_types::gpu::GpuPool = Resource::new(
            "a100",
            GpuPoolSpec {
                mode: GpuMode::Passthrough,
                select: Some(GpuSelector {
                    vendor_id: "10de".into(),
                    ..Default::default()
                }),
                devices: vec![],
                vgpu_types: vec![],
                mig_layout: vec![],
                allowed_folders: vec![],
                description: None,
                enabled: true,
            },
        );
        let mut inv = Inventory {
            nodes: vec![plain, gpu],
            gpu_pools: vec![pool],
            ..Default::default()
        };
        let add = |gpus: Vec<GpuRequest>| SimAddVms {
            count: 2,
            vcpus: 1,
            memory_mib: 256,
            disks: vec![],
            ha: None,
            labels: BTreeMap::new(),
            cpu_policy: None,
            hugepages: None,
            gpus,
            placement: None,
        };
        let stop = AtomicBool::new(false);
        let run = |inv: &mut Inventory, a: &SimAddVms| {
            add_vms(
                inv,
                a,
                &SettingsSpec::default(),
                &Scorer::default(),
                1,
                0,
                &stop,
            )
        };
        let out = run(&mut inv, &add(vec![GpuRequest::new("a100")])).unwrap();
        assert_eq!(out.placed.len(), 1, "{:?}", out.refused);
        assert_eq!(out.placed[0].node_name, "gpu");
        assert_eq!(out.refused.len(), 1);
        assert!(
            out.refused[0].reason.contains("GPU"),
            "{}",
            out.refused[0].reason
        );
        // 없는 풀
        let err = run(&mut inv, &add(vec![GpuRequest::new("nope")])).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        // 없는 노드 그룹
        let mut grouped = add(vec![]);
        grouped.placement = Some(orbivisor_types::vm::VmPlacement {
            node_group: Some("ml".into()),
            ..Default::default()
        });
        assert_eq!(
            run(&mut inv, &grouped).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        // 수동 장치는 몸 검사가 막는다
        let pinned = GpuRequest {
            device: Some("0000:41:00.0".into()),
            ..GpuRequest::new("a100")
        };
        let req = SimulateRequest {
            steps: vec![SimStep::AddVms(add(vec![pinned]))],
            use_load: false,
            readiness: false,
        };
        assert_eq!(validate(&req).unwrap_err().status, StatusCode::BAD_REQUEST);
    }

    /// 리뷰 1: 여러 노드가 함께 죽으면 사본은 죽은 노드를 오프라인으로 둔 뒤 셈한다 — TPM 상태를 가진 노드가 같이 죽었으면
    /// 사본을 가진 노드에서만 켠다(실제 복구와 같게).
    #[test]
    fn a_tpm_vm_follows_its_copy_when_the_holder_fails_too() {
        use crate::simulate::tests::{node, vm};
        let tpm = |mut n: Node| {
            n.status.firmware_caps = Some(orbivisor_types::node::FirmwareCaps {
                tpm: true,
                secure_boot: false,
            });
            n
        };
        let (a, b, c, d) = (
            tpm(node("a", 8192)),
            tpm(node("b", 8192)),
            tpm(node("c", 8192)),
            tpm(node("d", 65536)),
        );
        let mut t = vm("t", &a, 1024, Some(serde_json::json!({})));
        t.spec.firmware = orbivisor_types::vm::Firmware::Uefi;
        t.spec.tpm = true;
        t.status.phase = VmPhase::Running;
        t.status.node = Some(a.id);
        t.status.tpm_sha256 = Some("x".into());
        t.status.tpm_node = Some(b.id);
        t.status.firmware_copies = vec![c.id];
        let mut inv = Inventory {
            nodes: vec![a, b, c, d],
            vms: vec![t],
            ..Default::default()
        };
        let f = SimFail {
            nodes: vec!["a".into(), "b".into()],
            node_tag: None,
        };
        let out = fail(&mut inv, &f, &Scorer::default()).unwrap();
        assert_eq!(out.moves.len(), 1, "{out:?}");
        // 남은 메모리가 많은 d가 아니라 사본을 가진 c
        assert_eq!(out.moves[0].to_name, "c");
    }

    /// 성능(설계 §6): VM 500개 더하기 < 10 s. release에서 `--ignored simulate_large`.
    #[test]
    #[ignore]
    fn simulate_large_add_vms() {
        let inv = large();
        let settings = SettingsSpec::default();
        let scoring = Scoring::default();
        let mut add = steps(&inv);
        let SimStep::AddVms(a) = &mut add[1] else {
            unreachable!()
        };
        a.count = 500;
        let req = request(vec![add[1].clone()]);
        let t = std::time::Instant::now();
        let out = run(
            inv,
            &settings,
            &scoring,
            &req,
            1,
            false,
            &[],
            &AtomicBool::new(false),
        )
        .unwrap();
        let took = t.elapsed();
        eprintln!("simulate_large: add 500 VMs + readiness {took:?}");
        let SimStepResult::AddVms(r) = &out.steps[0] else {
            unreachable!()
        };
        assert_eq!(r.placed.len(), 500);
        assert!(took < Duration::from_secs(10), "{took:?}");
    }
}
