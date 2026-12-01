//! HA 시뮬레이션과 N+1 판정 API(계획 81 설계 §3.5·§3.6): `POST /simulate`(읽기 전용 — Raft 쓰기·Task·감사 없음)와
//! `GET /ha/readiness`(리더의 마지막 미리 고르기). 권한은 경로표의 루트 `cluster.read`, 온라인 노드가 모두 기능
//! `capacity-forecast`를 알아야 한다(아니면 409 `cluster_upgrading`).
//!
//! 시뮬레이션은 지금 `Inventory`의 **사본**을 단계마다 고친 뒤 실제 코드를 부른다: 노드 더하기(본뜬 가짜 노드), VM 더하기
//! (`schedule_with`·`ha_capacity`), 비우기(비우기 Task의 대상 고르기 [`crate::tasks::drain::target`]), 장애
//! ([`failure_outcome`] — HA 복구와 같은 조각). 같은 입력이면 같은 답이다: 노드·VM은 id 차례로 놓고, 가짜 id는 리비전·
//! 단계 번호·순번에서 만든다(시계·난수를 쓰지 않는다).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_types::capacity;
use orbivisor_types::node::{CAPACITY_FORECAST, Node, NodeSpec, PoolState, ha_capable};
use orbivisor_types::placement::NodeLoadView;
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::SettingsSpec;
use orbivisor_types::simulate::{
    HaReadinessReport, SimAddNodes, SimAddNodesResult, SimAddVms, SimAddVmsResult, SimDrain,
    SimDrainMove, SimDrainResult, SimFail, SimPlaced, SimPoolAfter, SimRefused, SimStep,
    SimStepResult, SimulateRequest, SimulateResponse,
};
use orbivisor_types::storage::{Volume, VolumeSpec, is_shared};
use orbivisor_types::vm::{
    Arch, DiskBus, DiskMove, DiskSpec, MachineType, PowerState, Vm, VmPhase, VmSpec,
};
use uuid::Uuid;

use crate::error::{ApiError, Json};
use crate::scheduler::{Inventory, disk_moves, ha_capacity, reserve_check, schedule_with};
use crate::score::{Loads, Scorer, Scoring};
use crate::simulate::{FailureOutcome, failure_outcome, readiness};
use crate::state::AppState;

/// 한 요청의 단계 수 한도
pub(crate) const MAX_STEPS: usize = 16;
/// 한 요청에서 더하는 VM 수의 합 한도
pub(crate) const MAX_ADD_VMS: u32 = 500;
/// 한 요청에서 더하는 노드 수의 합 한도
pub(crate) const MAX_ADD_NODES: u32 = 32;
/// 이보다 오래 걸리면 503 `simulation_timeout`
const TIMEOUT: Duration = Duration::from_secs(30);
/// 이 API 노드에서 동시에 도는 시뮬레이션 수(넘으면 429 `simulation_busy`)
pub(crate) const CONCURRENCY: usize = 2;

/// 장애 시뮬레이션이 실제와 다른 점(결과의 `warnings`)
const FAIL_WARNING: &str = "failed nodes are simulated from the cluster state: target nodes are online HA nodes (not lease-checked), HA health checks are not applied, and the start concurrency limit only delays starts";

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
/// 리더가 복구 중이거나 결과가 오래됐으면 `stale`. 리더가 아닌 노드는 리더에 묻는다(못 물으면 503
/// `placement_unavailable`, 리더가 옛 판이면 409 `cluster_upgrading`). 루트 `cluster.read`.
#[utoipa::path(get, path = "/ha/readiness", tag = "placement",
    responses((status = 200, body = HaReadinessReport), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn get_readiness(
    State(state): State<Arc<AppState>>,
) -> Result<Json<HaReadinessReport>, ApiError> {
    require_forecast(&state.cluster)?;
    let report = crate::score::status(&state).await?.ha_readiness;
    report.map(Json).ok_or_else(|| {
        ApiError::conflict(
            "cluster_upgrading",
            "the leader does not support HA readiness yet; upgrade it first",
        )
    })
}

/// "이것을 하면?"을 미리 돌려 본다(읽기 전용): 단계(`add_nodes`·`add_vms`·`drain`·`fail`)를 차례로 클러스터 상태의
/// 사본에 적용하고 단계마다 실제 코드(스케줄러·비우기 대상 고르기·HA 복구)를 부른 결과, 끝 상태의 N+1 판정과 용량.
/// `use_load: false`면 부하 없이(할당 메모리만) 결정적이다. 400: 단계 1~16·VM 합 500·노드 합 32 넘음, 모르는 노드·풀·
/// HA 그룹, 레이블 모양, `like`가 위트니스. 동시에 둘이 돌면 429 `simulation_busy`, 30초를 넘기면 503
/// `simulation_timeout`. 루트 `cluster.read`.
#[utoipa::path(post, path = "/simulate", tag = "placement", request_body = SimulateRequest,
    responses((status = 200, body = SimulateResponse), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn simulate(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SimulateRequest>,
) -> Result<Json<SimulateResponse>, ApiError> {
    require_forecast(&state.cluster)?;
    validate(&req)?;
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
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        run(inv, &settings, &scoring, &req, revision, scored, &loads)
    });
    match tokio::time::timeout(TIMEOUT, job).await {
        Ok(Ok(out)) => out.map(Json),
        Ok(Err(e)) => Err(ApiError::internal(e)),
        Err(_) => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "simulation_timeout",
            format!(
                "the simulation took longer than {} seconds; try fewer steps or VMs",
                TIMEOUT.as_secs()
            ),
        )),
    }
}

/// 몸의 모양과 한도
fn validate(req: &SimulateRequest) -> Result<(), ApiError> {
    if req.steps.is_empty() || req.steps.len() > MAX_STEPS {
        return Err(ApiError::bad_request(format!(
            "give 1 to {MAX_STEPS} steps"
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
                if a.ha
                    .as_ref()
                    .and_then(|h| h.priority)
                    .is_some_and(|p| p > 100)
                {
                    return Err(ApiError::bad_request("add_vms.ha.priority must be 0-100"));
                }
                labels_ok(&a.labels)?;
                vms = vms.saturating_add(a.count);
            }
            SimStep::Drain(_) => {}
            SimStep::Fail(f) => {
                if f.nodes.is_empty() == f.node_tag.is_none() {
                    return Err(ApiError::bad_request("fail needs either nodes or node_tag"));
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
    if labels.keys().any(|k| k.is_empty() || k.contains('=')) {
        return Err(ApiError::bad_request(
            "label keys must be non-empty and must not contain '='",
        ));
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

/// 시뮬레이션 몸통(실행기 밖에서)
fn run(
    mut inv: Inventory,
    settings: &SettingsSpec,
    scoring: &Scoring,
    req: &SimulateRequest,
    revision: u64,
    scored: bool,
    loads: &[NodeLoadView],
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
        let result = match step {
            SimStep::AddNodes(a) => SimStepResult::AddNodes(add_nodes(&mut inv, a, revision, i)?),
            SimStep::AddVms(a) => {
                SimStepResult::AddVms(add_vms(&mut inv, a, settings, &scorer, revision, i)?)
            }
            SimStep::Drain(d) => SimStepResult::Drain(drain(&mut inv, d, scoring, &mut warnings)?),
            SimStep::Fail(f) => {
                warnings.insert(FAIL_WARNING.to_string());
                SimStepResult::Fail(fail(&mut inv, f, &scorer)?)
            }
        };
        steps.push(result);
    }
    let readiness = req.readiness.then(|| {
        let cases: Vec<(&Node, FailureOutcome)> = inv
            .nodes
            .iter()
            .filter(|n| ha_capable(n) && n.status.online && !n.spec.maintenance)
            .map(|n| (n, failure_outcome(&inv, &[n.id], eligible, &scorer)))
            .collect();
        readiness(
            &inv,
            &cases,
            settings.ha_reserve.map(|r| reserve_check(&inv, r)),
        )
    });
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
fn eligible(n: &Node) -> bool {
    n.status.online && ha_capable(n) && !n.spec.maintenance && n.status.shutdown.is_none()
}

fn node_named<'a>(inv: &'a Inventory, name: &str) -> Result<&'a Node, ApiError> {
    inv.nodes
        .iter()
        .find(|n| n.name == name)
        .ok_or_else(|| ApiError::bad_request(format!("unknown node {name:?}")))
}

/// 쓰지 않은 이름 `{prefix}{n}`(n은 1부터)
fn free_name(taken: impl Fn(&str) -> bool, prefix: &str) -> String {
    (1..)
        .map(|n| format!("{prefix}{n}"))
        .find(|name| !taken(name))
        .expect("a free name")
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
    for n in 0..a.count {
        let mut node = like.clone();
        node.id = fake_id(revision, step, n);
        node.name = free_name(
            |name| inv.nodes.iter().any(|x| x.name == name),
            &format!("sim-{}-", like.name),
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
    for n in 0..a.count {
        let name = free_name(|name| inv.vms.iter().any(|v| v.name == name), "sim-vm-");
        let mut spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": a.vcpus, "policy": a.cpu_policy.unwrap_or_default() },
            "memory_mib": a.memory_mib,
            "machine": machine,
            "power": "running",
        }))
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
        spec.hugepages = a.hugepages;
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
                    pool: d.pool.clone(),
                    size_bytes: d.size_bytes,
                    format: orbivisor_types::runtime::ImageFormat::Qcow2,
                    content: Default::default(),
                    base: None,
                },
            );
            spec.disks.push(DiskSpec {
                volume: volume.name.clone(),
                bus: DiskBus::VirtioBlk,
                boot_order: None,
            });
            volumes.push(volume);
        }
        let mut vm: Vm = Resource::new(name.clone(), spec);
        vm.id = fake_id(revision, step, n);
        vm.labels = a.labels.clone();
        for (j, v) in volumes.iter_mut().enumerate() {
            v.id = fake_id(revision, step, a.count + n * 16 + j as u32);
        }
        if let Err(c) = ha_capacity(inv, settings, &vm) {
            out.refused.push(SimRefused {
                vm_name: name,
                reason: crate::vms::ha_capacity_error(&vm, c).message,
            });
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
                out.refused.push(SimRefused {
                    vm_name: name,
                    reason: e.to_string(),
                });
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
        let bundle = crate::tasks::drain::bundle(&vm, node.id, inv);
        let decision = if let Some(p) = bundle[1..].iter().find(|v| not_moved.contains(&v.id)) {
            Err(format!("affinity partner {} could not move", p.name))
        } else if let Some(reason) = bundle.iter().find_map(|v| crate::vms::local_cdrom(v, inv)) {
            Err(reason)
        } else {
            let all_moves: Vec<Vec<DiskMove>> = bundle
                .iter()
                .map(|v| disk_moves(&v.spec, inv, None))
                .collect();
            if all_moves.iter().any(|m| !m.is_empty()) {
                warnings.insert("the drain preview does not check snapshots or storage migration support of VMs with disks on local pools".into());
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
            Err(reason) => {
                not_moved.insert(vm.id);
                out.blocked.push(SimRefused {
                    vm_name: vm.name.clone(),
                    reason,
                });
            }
        }
    }
    Ok(out)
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
    let outcome = failure_outcome(inv, &failed, eligible, scorer);
    let view = outcome.view(inv);
    for n in inv.nodes.iter_mut().filter(|n| failed.contains(&n.id)) {
        n.status.online = false;
    }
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
            let out = run(inv, &settings, &scoring, &req, 7, false, &[]).unwrap();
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

    /// 가짜 id는 리비전·단계·순번에서 정해지고 서로 다르며 실제(v7) id보다 뒤다.
    #[test]
    fn fake_ids_are_stable_distinct_and_after_real_ids() {
        assert_eq!(fake_id(3, 1, 2), fake_id(3, 1, 2));
        assert_ne!(fake_id(3, 1, 2), fake_id(3, 2, 2));
        assert_ne!(fake_id(3, 1, 2), fake_id(4, 1, 2));
        assert!(fake_id(0, 0, 0) > Uuid::now_v7());
        assert_eq!(fake_id(3, 1, 2).get_version_num(), 8);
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
        let out = run(inv, &settings, &scoring, &req, 1, false, &[]).unwrap();
        let took = t.elapsed();
        eprintln!("simulate_large: add 500 VMs + readiness {took:?}");
        let SimStepResult::AddVms(r) = &out.steps[0] else {
            unreachable!()
        };
        assert_eq!(r.placed.len(), 500);
        assert!(took < Duration::from_secs(10), "{took:?}");
    }
}
