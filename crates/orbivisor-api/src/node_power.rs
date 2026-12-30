//! 노드 전원 관리(계획 93 §8·§11·§13 — DPM의 실행 몫): `NodePower`(깨우기 방법·DPM 넣기/빼기·대기 전력) 설정
//! `/nodes/{key}/power-settings`, 수동 대기 `POST /nodes/{key}/standby`(설계 §10 판정을 [`judge_off`]로 그대로 — 거절은 409
//! `dpm_refused{code, detail}`, `dry_run`은 미리 보기), 깨우기 `POST /nodes/{key}/wake`, 깨우기 시험 `POST /nodes/{key}/power-test`.
//!
//! 차례(§8.2 — `active → evacuating → powering_off → standby → waking → active`)는 [`power_sequence`] 한 걸음씩이다: 노드의
//! 사실을 모아 순수 [`advance`]로 단계를 옮기고 옮김에 딸린 일(대기 Task 만들기·유지보수 풀기·다음 깨우기 방법)을 한다. 진행은
//! `NodePower.status`(Raft)에 있고, 리더의 전원 관리자([`crate::power_manager`], 계획 93-6)가 틱마다 민다(리더가 바뀌면 새
//! 리더가 잇는다).
//!
//! 깨우기(§11.2·§11.3): WoL은 같은 서브넷의 켜진 노드에 `node-wake` Task(그 노드가 매직 패킷을 보냄), BMC(`NodeHardware.bmc`
//! 또는 펜싱의 첫 Redfish·IPMI)·명령은 이 노드가 [`PowerFence::on`](crate::power_fence::PowerFence::on)으로 하고 끝난 기록
//! Task로 남긴다. 끄기는 늘 OS 정상 종료다(BMC로 끄지 않는다 — 주인 물음 11).

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use orbivisor_types::ceph::{CEPH_NAME, CephSpec};
use orbivisor_types::dpm::{
    Asker, DpmInputs, DpmNode, DpmSettings, NodePower, NodePowerSpec, NodePowerStatus, Observed,
    OffPlan, OnSim, PowerBy, PowerPhase, TaskSeen, WakeKind, WakeMethod, WakeTry, WolCandidate,
    WolSend, advance, fill_saved, judge_off, parse_mac, wake_sender, wol_port,
};
use orbivisor_types::fence::{CommandFence, FenceMethod, NodeFenceSpec};
use orbivisor_types::hardware::Health;
use orbivisor_types::node::{DPM, Node, NodeSpec};
use orbivisor_types::node_hardware::{Bmc, NodeHardwareSpec};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::sdn::{SDN_NAME, SdnSpec};
use orbivisor_types::simulate::ReadinessLevel;
use orbivisor_types::storage::is_shared;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{PowerState, VmPhase};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::system_entry;
use crate::auth::{Action, Principal};
use crate::cluster::{missing_feature, require_feature};
use crate::error::{ApiError, Json, Query};
use crate::resources::{if_match, lookup};
use crate::scheduler::Inventory;
use crate::state::AppState;

/// 깨우기 시험의 기본 기다림(초)
pub const DEFAULT_TEST_WAKE_AFTER_SECS: u32 = 60;
/// 깨우기 시험 기다림의 상한(초)
pub const MAX_TEST_WAKE_AFTER_SECS: u32 = 3600;

fn now() -> u64 {
    crate::auth::unix_now()
}

// ---------------------------------------------------------------------------------------------------------------------
// 설정

/// 노드의 전원 관리 설정과 단계
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct NodePowerView {
    /// 노드 이름
    pub node: String,
    pub revision: u64,
    pub spec: NodePowerSpec,
    pub status: NodePowerStatus,
}

impl From<NodePower> for NodePowerView {
    fn from(p: NodePower) -> Self {
        Self {
            node: p.name,
            revision: p.revision,
            spec: p.spec,
            status: p.status,
        }
    }
}

pub(crate) fn stored(state: &AppState, node: Uuid) -> Result<Option<NodePower>, ApiError> {
    Ok(state.cluster.get::<NodePowerSpec>(node)?)
}

fn not_set(node: &Node) -> ApiError {
    ApiError::not_found(format!("node {:?} has no power settings", node.name))
}

/// 노드 `node`의 BMC 켜기 방법: 펜싱의 첫 Redfish·IPMI 방법(펜싱 계정은 전원 권한이 있음), 없으면 `NodeHardware.bmc`(하드웨어
/// 감시가 권하는 읽기 전용 계정이면 켜지 못함)
pub(crate) fn bmc_method(state: &AppState, node: Uuid) -> Result<Option<FenceMethod>, ApiError> {
    let fence = state.cluster.get::<NodeFenceSpec>(node)?.map(|f| f.spec);
    let from_fence = fence.as_ref().and_then(|f| {
        f.methods
            .iter()
            .find(|m| matches!(m, FenceMethod::Redfish(_) | FenceMethod::Ipmi(_)))
            .cloned()
    });
    if from_fence.is_some() {
        return Ok(from_fence);
    }
    let hardware = state.cluster.get::<NodeHardwareSpec>(node)?;
    Ok(hardware
        .and_then(|h| h.spec.bmc)
        .and_then(|b| b.resolve(fence.as_ref()))
        .map(|b| match b {
            Bmc::Redfish(r) => FenceMethod::Redfish(r),
            Bmc::Ipmi(i) => FenceMethod::Ipmi(i),
        }))
}

/// 노드의 전원 관리 설정과 단계. 없으면 404.
#[utoipa::path(get, path = "/nodes/{key}/power-settings", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 200, body = NodePowerView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_power_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<NodePowerView>, ApiError> {
    state.authorize(&principal, Action::Read, NodePowerSpec::KIND)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let power = stored(&state, node.id)?.ok_or_else(|| not_set(&node))?;
    Ok(Json(power.into()))
}

/// 노드의 깨우기 방법(1~3 — `wol{mac, iface?}`·`bmc`·`command{on, status}`, 앞에서부터)·DPM 넣기/빼기(`dpm: auto|exclude`)·대기
/// 전력(`standby_w`)을 통째로 둔다(admin). 깨우기 방법이 바뀌면 깨우기 시험 기록(`wake_verified`)을 지운다. `bmc`는 하드웨어 감시의
/// BMC나 펜싱의 Redfish·IPMI 방법이 있어야 한다(400). 위트니스 400, 모든 노드가 `dpm`을 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(put, path = "/nodes/{key}/power-settings", tag = "nodes",
    params(("key" = String, Path, description = "node id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = NodePowerSpec,
    responses((status = 200, body = NodePowerView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn put_power_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(spec): Json<NodePowerSpec>,
) -> Result<Json<NodePowerView>, ApiError> {
    state.authorize(&principal, Action::Write, NodePowerSpec::KIND)?;
    let expected = if_match(&headers)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    if node.spec.witness {
        return Err(ApiError::bad_request(format!(
            "node {:?} is a witness; it runs no VMs and is never put in standby",
            node.name
        )));
    }
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    if spec.wake.contains(&WakeMethod::Bmc) && bmc_method(&state, node.id)?.is_none() {
        return Err(ApiError::bad_request(format!(
            "node {:?} has no BMC: set hardware-settings bmc or a Redfish or IPMI fencing method first",
            node.name
        )));
    }
    // 깨우기 방법 `pdu`(계획 123 §8): 콘센트를 켜고 끄므로 관리자만, 매핑한 콘센트의 PDU 모두에 쓰기 자격 증명이 있어야 한다.
    if spec.wake.contains(&WakeMethod::Pdu) {
        state.authorize(
            &principal,
            Action::Write,
            orbivisor_types::resource::Kind::Pdu,
        )?;
        require_feature(&state.cluster, orbivisor_types::node::PDU_POWER)?;
        crate::pdu::can_switch(&state, node.id)
            .map_err(|e| ApiError::bad_request(format!("wake pdu: {e}")))?;
    }
    // 옛 노드는 이 종류의 로그 항목을 풀지 못한다.
    require_feature(&state.cluster, DPM)?;
    match stored(&state, node.id)? {
        Some(old) => {
            if spec != old.spec {
                state
                    .cluster
                    .update_spec(old.id, expected, old.labels.clone(), &spec)
                    .await?;
            }
            if spec.wake != old.spec.wake && old.status.wake_verified.is_some() {
                clear_verified(&state, node.id).await?;
            }
        }
        None => {
            let mut power: NodePower = Resource::new(node.name.clone(), spec);
            power.id = node.id;
            state.cluster.create(&power).await?;
        }
    }
    let power = stored(&state, node.id)?.ok_or_else(|| not_set(&node))?;
    Ok(Json(power.into()))
}

/// 깨우기 방법이 바뀌었다 — 시험 기록을 지운다(§11.4).
async fn clear_verified(state: &AppState, node: Uuid) -> Result<(), ApiError> {
    update_status(state, node, |s| {
        s.wake_verified = None;
        true
    })
    .await
    .map(drop)
}

/// status를 다시 읽어 `edit`하고 revision 확인으로 쓴다(부딪치면 다시). `edit`이 거짓이면 쓰지 않는다.
pub(crate) async fn update_status(
    state: &AppState,
    node: Uuid,
    edit: impl Fn(&mut NodePowerStatus) -> bool,
) -> Result<Option<NodePowerStatus>, ApiError> {
    for _ in 0..10 {
        let Some(power) = stored(state, node)? else {
            return Ok(None);
        };
        let mut status = power.status.clone();
        if !edit(&mut status) {
            return Ok(None);
        }
        match state
            .cluster
            .update_status_checked::<NodePowerSpec>(node, power.revision, &status)
            .await
        {
            Ok(_) => return Ok(Some(status)),
            Err(orbivisor_cluster::ClusterError::Rejected(
                orbivisor_cluster::types::Rejection::RevisionMismatch { .. },
            )) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the node power settings kept changing while being updated; try again",
    ))
}

/// 노드의 전원 관리 설정을 지운다(admin). 끄는·대기·깨우는 중이면 409 `node_power_busy`(깨울 방법을 잃는다). 없으면 404.
#[utoipa::path(delete, path = "/nodes/{key}/power-settings", tag = "nodes",
    params(("key" = String, Path, description = "node id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_power_settings(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, NodePowerSpec::KIND)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let power = stored(&state, node.id)?.ok_or_else(|| not_set(&node))?;
    if !matches!(
        power.status.phase,
        PowerPhase::Active | PowerPhase::WakeFailed
    ) {
        return Err(ApiError::conflict(
            "node_power_busy",
            format!(
                "node {:?} is {}; wake it before removing its power settings",
                node.name,
                phase_str(power.status.phase)
            ),
        ));
    }
    require_feature(&state.cluster, DPM)?;
    state
        .cluster
        .delete::<NodePowerSpec>(node.id, if_match(&headers)?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 노드를 지울 때 그 전원 관리 설정도 지운다(없으면 아무것도 쓰지 않는다 — 옛 노드가 이 종류를 풀지 못한다).
pub(crate) async fn delete_with_node(state: &AppState, node: &Node) -> Result<(), ApiError> {
    if stored(state, node.id)?.is_some() {
        match state.cluster.delete::<NodePowerSpec>(node.id, None).await {
            Ok(_) | Err(orbivisor_cluster::ClusterError::Rejected(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

pub(crate) fn phase_str(phase: PowerPhase) -> &'static str {
    match phase {
        PowerPhase::Active => "active",
        PowerPhase::Evacuating => "evacuating",
        PowerPhase::PoweringOff => "powering_off",
        PowerPhase::Standby => "standby",
        PowerPhase::Waking => "waking",
        PowerPhase::WakeFailed => "wake_failed",
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 판단 입력

/// 지금 클러스터의 DPM 판단 입력(수동 대기의 판정 — 93-6 전원 관리자는 부하·내다보기까지 더 모은다). 부하 칸(`u_minutes`)은
/// 비우고, 규칙 11은 시뮬레이션(할당 메모리)으로 본다.
pub(crate) struct Collected {
    pub settings: DpmSettings,
    pub nodes: Vec<DpmNode>,
    pub all_have_dpm: bool,
    pub upgrading: bool,
    pub inv: Inventory,
    pub spec: orbivisor_types::settings::SettingsSpec,
    /// 설정의 "분" 하나(초, [`AppState::dpm_minute_secs`])
    pub minute_secs: u64,
}

pub(crate) fn collect(state: &AppState) -> Result<Collected, ApiError> {
    let cluster = &state.cluster;
    let spec = crate::settings::current(cluster)?.spec;
    let settings = spec
        .energy
        .as_ref()
        .and_then(|e| e.dpm.clone())
        .unwrap_or_default();
    let inv = Inventory::load(cluster)?;
    let members = cluster.members();
    let (_, tasks) = cluster.list::<TaskSpec>()?;
    let (_, powers) = cluster.list::<NodePowerSpec>()?;
    let sdn_centrals: BTreeSet<Uuid> = cluster
        .get_by_name::<SdnSpec>(SDN_NAME)?
        .map(|s| s.status.centrals.iter().map(|c| c.node).collect())
        .unwrap_or_default();
    let ceph_nodes: BTreeSet<Uuid> = cluster
        .get_by_name::<CephSpec>(CEPH_NAME)?
        .map(|c| {
            let s = &c.status;
            s.mons
                .iter()
                .map(|m| m.node)
                .chain(s.mgrs.iter().copied())
                .chain(s.osd_nodes.iter().copied())
                .chain(s.mds.iter().copied())
                .chain(s.rgw.iter().copied())
                .collect()
        })
        .unwrap_or_default();
    let open: Vec<&Task> = tasks
        .iter()
        .filter(|t| !t.status.state.is_finished())
        .collect();
    let upgrading = open.iter().any(|t| t.spec.op.is_node_upgrade());
    // 계획 94-5: HA가 GPU 자리를 기다리는 VM(`ha.waiting: insufficient_gpu`)이 쓰는 GPU 풀
    let gpu_waiting: BTreeSet<&str> = inv
        .vms
        .iter()
        .filter(|v| {
            v.status.ha.as_ref().and_then(|h| h.waiting.as_deref())
                == Some(crate::ha::INSUFFICIENT_GPU)
        })
        .flat_map(|v| v.spec.gpus.iter().map(|g| g.pool.as_str()))
        .collect();
    let nodes = inv
        .nodes
        .iter()
        .map(|n| {
            let power = powers.iter().find(|p| p.id == n.id);
            let here = |v: &&orbivisor_types::vm::Vm| {
                v.status.node == Some(n.id)
                    && !matches!(v.status.phase, VmPhase::Stopped | VmPhase::Failed)
            };
            let local_disk_vms = inv
                .vms
                .iter()
                .filter(|v| {
                    v.spec.disks.iter().any(|d| {
                        inv.volumes
                            .iter()
                            .find(|vol| vol.name == d.volume)
                            .is_some_and(|vol| {
                                vol.status.node == Some(n.id)
                                    && inv
                                        .pools
                                        .iter()
                                        .find(|p| p.name == vol.spec.pool)
                                        .is_some_and(|p| !is_shared(p))
                            })
                    })
                })
                .count();
            let hardware = n.status.hardware.as_ref();
            DpmNode {
                id: n.id,
                name: n.name.clone(),
                witness: n.spec.witness,
                voter: members
                    .voters
                    .contains_key(&orbivisor_cluster::types::NodeId(n.id)),
                leader: members.leader.map(|l| l.0) == Some(n.id),
                power: power.map(|p| p.spec.clone()),
                status: power.map(|p| p.status.clone()).unwrap_or_default(),
                sdn_central: sdn_centrals.contains(&n.id),
                sdn_gateway_spares: None,
                ceph: ceph_nodes.contains(&n.id),
                vip: false,
                busy: open.iter().any(|t| t.spec.node == n.id),
                hardware_critical: hardware.is_some_and(|h| h.overall == Health::Critical),
                bmc_reachable: hardware.and_then(|h| h.bmc.as_ref()).map(|b| b.reachable),
                local_disk_vms: u32::try_from(local_disk_vms).unwrap_or(u32::MAX),
                gpu_vms: u32::try_from(
                    inv.vms
                        .iter()
                        .filter(here)
                        .filter(|v| !v.spec.gpus.is_empty() || !v.status.gpus.is_empty())
                        .count(),
                )
                .unwrap_or(u32::MAX),
                gpu_wanted: !gpu_waiting.is_empty()
                    && gpu_pools_of(&inv, n)
                        .iter()
                        .any(|p| gpu_waiting.contains(p.as_str())),
                replica_target: inv.vms.iter().any(|v| {
                    v.spec.replication.iter().any(|r| r.node == n.id)
                        || crate::placement::ft_secondary(v) == Some(n.id)
                }),
                backup: false,
                u_minutes: Vec::new(),
                capacity_mib: n.status.memory_mib,
                move_mib: inv
                    .vms
                    .iter()
                    .filter(here)
                    .map(|v| u64::from(v.spec.memory_mib))
                    .sum(),
                idle_w: None,
                observed: Observed {
                    online: n.status.online,
                    maintenance: n.spec.maintenance,
                    ..Observed::default()
                },
            }
        })
        .collect();
    Ok(Collected {
        settings,
        nodes,
        all_have_dpm: missing_feature(cluster, DPM)?.is_empty(),
        upgrading,
        inv,
        spec,
        minute_secs: state.dpm_minute_secs,
    })
}

/// 노드 `node`가 장치를 가진 GPU 풀(풀 상태의 노드 목록 — 리더가 셈한다, 계획 94-3)
fn gpu_pools_of(inv: &Inventory, node: &orbivisor_types::node::Node) -> Vec<String> {
    inv.gpu_pools
        .iter()
        .filter(|p| p.status.nodes.iter().any(|s| s.node == node.name))
        .map(|p| p.name.clone())
        .collect()
}

impl Collected {
    /// 노드 하나를 지금 끌 수 있나(설계 §10 — `judge_off`)
    pub(crate) fn judge(
        &self,
        node: Uuid,
        asker: Asker,
    ) -> Result<OffPlan, orbivisor_types::dpm::Skip> {
        let simulate_off =
            |id: Uuid| crate::simulate_api::simulate_off(self.inv.clone(), &self.spec, id);
        let simulate_on = |_: &[Uuid]| OnSim {
            readiness: ReadinessLevel::Ok,
            reserve_ok: true,
        };
        let inputs = DpmInputs {
            settings: &self.settings,
            now: now(),
            timezone: "UTC",
            nodes: &self.nodes,
            all_have_dpm: self.all_have_dpm,
            upgrading: self.upgrading,
            joint: false,
            readiness: None,
            reserve_ok: true,
            lookahead: Default::default(),
            shortfall: false,
            minute_secs: self.minute_secs,
            simulate_off: &simulate_off,
            simulate_on: &simulate_on,
        };
        judge_off(&inputs, node, asker)
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 수동 대기·깨우기·시험

/// `POST /nodes/{key}/standby`의 질의
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct StandbyQuery {
    /// 끄지 않고 판정과 미리 보기만 돌려준다.
    #[serde(default)]
    pub dry_run: bool,
    /// 규칙 12(켜 둘 최소 노드·조절·허용 창)를 넘는다.
    #[serde(default)]
    pub ignore_limits: bool,
}

/// 수동 대기 미리 보기
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct DpmOffPreview {
    /// 노드 이름
    pub node: String,
    pub plan: OffPlan,
}

/// 거절(설계 §10 코드)
pub(crate) fn refused(node: &Node, skip: &orbivisor_types::dpm::Skip) -> ApiError {
    let mut e = ApiError::conflict(
        "dpm_refused",
        format!(
            "node {:?} cannot go to standby ({}): {}",
            node.name,
            skip.code.as_str(),
            skip.detail
        ),
    );
    e.details = Some(serde_json::json!({ "code": skip.code.as_str(), "detail": skip.detail }));
    e
}

/// 노드를 대기에 넣는다(설계 §10의 판정을 DPM과 똑같이 — 수동에는 `force`가 없다. 깨우기 시험 안 됨은 넘는다): 유지보수로 두고
/// 비운 뒤(`node-drain`) 그 노드가 OS로 꺼진다(`node-standby`). 비우기 Task를 돌려준다(202). `dry_run`이면 판정과 미리 보기만
/// (200 `DpmOffPreview`), `ignore_limits`면 규칙 12(최소 켜진 노드·조절·허용 창)를 넘는다. 거절은 409 `dpm_refused`(`details`에
/// `code`·`detail`), 모든 노드가 `dpm`을 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(post, path = "/nodes/{key}/standby", tag = "nodes",
    params(("key" = String, Path, description = "node id or name"), StandbyQuery),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = 200, body = DpmOffPreview),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn standby_node(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
    Query(q): Query<StandbyQuery>,
) -> Result<Response, ApiError> {
    // 경로표가 이 노드의 `node.power`를 봤다(계획 101).
    require_feature(&state.cluster, DPM)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let plan = judge(&state, &node, q.ignore_limits).await?;
    if q.dry_run {
        let preview = DpmOffPreview {
            node: node.name.clone(),
            plan,
        };
        return Ok((StatusCode::OK, Json(preview)).into_response());
    }
    let task = begin_standby(&state, &node, PowerBy::Manual, None, now()).await?;
    Ok((StatusCode::ACCEPTED, Json(task)).into_response())
}

/// 판정(시뮬레이션은 실행기 밖에서)
async fn judge(
    state: &Arc<AppState>,
    node: &Node,
    ignore_limits: bool,
) -> Result<OffPlan, ApiError> {
    let collected = collect(state)?;
    let id = node.id;
    let verdict =
        tokio::task::spawn_blocking(move || collected.judge(id, Asker::Manual { ignore_limits }))
            .await
            .map_err(ApiError::internal)?;
    verdict.map_err(|skip| refused(node, &skip))
}

/// `POST /nodes/{key}/power-test`의 질의
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct PowerTestQuery {
    /// 대기에 들어간 뒤 깨우기까지(초, 1~3600, 기본 60)
    #[serde(default)]
    pub wake_after_secs: Option<u32>,
    /// 규칙 12(켜 둘 최소 노드·조절·허용 창)를 넘는다.
    #[serde(default)]
    pub ignore_limits: bool,
}

/// 깨우기 시험(설계 §11.4): 노드를 지금 대기에 넣고(수동 대기와 같은 판정) 대기에 들어간 뒤 `wake_after_secs`(기본 60초)에
/// 첫 깨우기 방법부터 깨운다. 깨어나면 `wake_verified{method, at, secs}`를 쓴다(auto 모드는 이것이 있는 노드만 끈다). 실패하면
/// `wake_failed`. 비우기 Task를 돌려준다(202). 거절은 `standby`와 같다.
#[utoipa::path(post, path = "/nodes/{key}/power-test", tag = "nodes",
    params(("key" = String, Path, description = "node id or name"), PowerTestQuery),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn power_test_node(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
    Query(q): Query<PowerTestQuery>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    // 경로표가 이 노드의 `node.power`를 봤다(계획 101).
    let secs = q.wake_after_secs.unwrap_or(DEFAULT_TEST_WAKE_AFTER_SECS);
    if !(1..=MAX_TEST_WAKE_AFTER_SECS).contains(&secs) {
        return Err(ApiError::bad_request(format!(
            "wake_after_secs must be between 1 and {MAX_TEST_WAKE_AFTER_SECS}"
        )));
    }
    require_feature(&state.cluster, DPM)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    judge(&state, &node, q.ignore_limits).await?;
    let task = begin_standby(&state, &node, PowerBy::Manual, Some(secs), now()).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// `evacuating`으로 쓰고(때 `t`) 비우기를 시작한다. 비우기를 시작하지 못하면 `active`로 되돌린다.
pub(crate) async fn begin_standby(
    state: &AppState,
    node: &Node,
    by: PowerBy,
    test: Option<u32>,
    t: u64,
) -> Result<Task, ApiError> {
    let by_power = !node.spec.maintenance;
    let began = update_status(state, node.id, |s| {
        if s.phase != PowerPhase::Active {
            return false;
        }
        s.phase = PowerPhase::Evacuating;
        s.since = t;
        s.by = Some(by);
        s.task = None;
        s.maintenance_by_power = by_power;
        s.wake_try = None;
        s.last_error = None;
        s.test_wake_after_secs = test;
        true
    })
    .await?;
    if began.is_none() {
        return Err(ApiError::conflict(
            "dpm_refused",
            format!("node {:?} is no longer active", node.name),
        ));
    }
    let task = match crate::drain::start_drain(state, &node.id.to_string(), false).await {
        Ok(task) => task,
        Err(e) => {
            let why = e.message.clone();
            update_status(state, node.id, |s| {
                s.phase = PowerPhase::Active;
                s.since = t;
                s.test_wake_after_secs = None;
                s.last_error = Some(format!("cannot start the evacuation: {why}"));
                true
            })
            .await?;
            return Err(e);
        }
    };
    update_status(state, node.id, |s| {
        if s.phase != PowerPhase::Evacuating || s.task.is_some() {
            return false;
        }
        s.task = Some(task.id);
        true
    })
    .await?;
    let what = if test.is_some() {
        "power test"
    } else {
        "standby"
    };
    state.audit.record(system_entry(
        "power.standby",
        target(node),
        format!("{}: {what} started (evacuating)", by_str(by)),
    ));
    Ok(task)
}

pub(crate) fn by_str(by: PowerBy) -> &'static str {
    match by {
        PowerBy::Dpm => "dpm",
        PowerBy::Manual => "manual",
    }
}

fn target(node: &Node) -> orbivisor_types::audit::AuditTarget {
    orbivisor_types::audit::AuditTarget {
        kind: "nodes".into(),
        key: node.name.clone(),
    }
}

/// 대기·깨우기 실패 노드를 깨운다(첫 깨우기 방법부터, 방법마다 5분·모두 15분). 첫 깨우기 시도의 Task를 돌려준다(202 — WoL은
/// 보내는 노드의 Task, BMC·명령은 끝난 기록). 대기·깨우기 실패가 아니면 409 `node_not_standby`.
#[utoipa::path(post, path = "/nodes/{key}/wake", tag = "nodes",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn wake_node(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    // 경로표가 이 노드의 `node.power`를 봤다(계획 101).
    require_feature(&state.cluster, DPM)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    let power = stored(&state, node.id)?.ok_or_else(|| not_set(&node))?;
    if !matches!(
        power.status.phase,
        PowerPhase::Standby | PowerPhase::WakeFailed
    ) {
        return Err(ApiError::conflict(
            "node_not_standby",
            format!(
                "node {:?} is {}, not in standby",
                node.name,
                phase_str(power.status.phase)
            ),
        ));
    }
    let task = begin_wake(&state, &node, PowerBy::Manual, now()).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// `waking`으로 쓰고(때 `t`) 첫 방법으로 깨운다.
pub(crate) async fn begin_wake(
    state: &AppState,
    node: &Node,
    by: PowerBy,
    t: u64,
) -> Result<Task, ApiError> {
    let began = update_status(state, node.id, |s| {
        if !matches!(s.phase, PowerPhase::Standby | PowerPhase::WakeFailed) {
            return false;
        }
        s.phase = PowerPhase::Waking;
        s.since = t;
        s.by = Some(by);
        s.task = None;
        s.wake_try = Some(WakeTry { index: 0, at: t });
        s.last_error = None;
        true
    })
    .await?;
    if began.is_none() {
        return Err(ApiError::conflict(
            "node_not_standby",
            format!("node {:?} is no longer in standby", node.name),
        ));
    }
    state.audit.record(system_entry(
        "power.wake",
        target(node),
        format!("{}: waking", by_str(by)),
    ));
    attempt(state, node, 0).await
}

// ---------------------------------------------------------------------------------------------------------------------
// 깨우기 시도

/// 기록 Task(끝난 상태로 만듦 — 실행기는 실행하지 않는다)
async fn record(
    state: &AppState,
    op: TaskOp,
    target: Uuid,
    node: Uuid,
    error: Option<String>,
) -> Result<Task, ApiError> {
    let mut task: Task = Resource::new("", TaskSpec { op, target, node });
    task.name = task.id.to_string();
    let done = if error.is_some() {
        TaskState::Failed
    } else {
        TaskState::Succeeded
    };
    task.status = TaskStatus::record(done, error);
    task.revision = state.cluster.create(&task).await?;
    Ok(task)
}

/// 깨우기 방법 `index`로 한 번 깨운다. 시도의 Task를 status에 적는다.
async fn attempt(state: &AppState, node: &Node, index: usize) -> Result<Task, ApiError> {
    let power = stored(state, node.id)?.ok_or_else(|| not_set(node))?;
    let Some(method) = power.spec.wake.get(index).cloned() else {
        return Err(ApiError::conflict(
            "node_power_busy",
            format!("node {:?} has no wake method {}", node.name, index + 1),
        ));
    };
    let task = match &method {
        WakeMethod::Wol { mac, .. } => {
            let route = wol_route(state, node, mac)?;
            match route {
                Ok(wol) => {
                    let sender = wol.0;
                    crate::tasks::create_task(
                        &state.cluster,
                        TaskOp::NodeWake {
                            method: WakeKind::Wol,
                            wol: Some(wol.1),
                        },
                        node.id,
                        sender,
                    )
                    .await?
                }
                Err(why) => {
                    let op = TaskOp::NodeWake {
                        method: WakeKind::Wol,
                        wol: None,
                    };
                    record(state, op, node.id, state.node, Some(why)).await?
                }
            }
        }
        WakeMethod::Bmc => {
            let result = match bmc_method(state, node.id)? {
                Some(m) => state.fence.on(node, &m).await,
                None => Err("the node has no BMC".into()),
            };
            let op = TaskOp::NodeWake {
                method: WakeKind::Bmc,
                wol: None,
            };
            record(state, op, node.id, state.node, result.err()).await?
        }
        WakeMethod::Pdu => {
            let result = crate::pdu::switch_node(
                state,
                node,
                crate::pdu::OutletAction::Wake,
                by_str(power.status.by.unwrap_or(PowerBy::Manual)),
            )
            .await;
            let op = TaskOp::NodeWake {
                method: WakeKind::Pdu,
                wol: None,
            };
            record(state, op, node.id, state.node, result.err()).await?
        }
        WakeMethod::Command { on, status } => {
            let m = FenceMethod::Command(CommandFence {
                off: String::new(),
                status: status.clone(),
                on: Some(on.clone()),
            });
            let result = state.fence.on(node, &m).await;
            let op = TaskOp::NodeWake {
                method: WakeKind::Command,
                wol: None,
            };
            record(state, op, node.id, state.node, result.err()).await?
        }
    };
    let id = task.id;
    update_status(state, node.id, |s| {
        if s.phase != PowerPhase::Waking {
            return false;
        }
        s.task = Some(id);
        true
    })
    .await?;
    Ok(task)
}

/// WoL을 보낼 노드와 길(§11.2): 대상의 그 MAC 포트와 같은 서브넷에 주소가 있는 켜진 노드(`dpm`을 아는 — `node-wake`를 실행함),
/// 리더 먼저 → 이름 순. 없으면 까닭.
type WolRoute = Result<(Uuid, WolSend), String>;

fn wol_route(state: &AppState, node: &Node, mac: &str) -> Result<WolRoute, ApiError> {
    let Some(bytes) = parse_mac(mac) else {
        return Ok(Err(format!("bad MAC {mac}")));
    };
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let leader = state.cluster.members().leader.map(|l| l.0);
    let awake: Vec<&Node> = nodes
        .iter()
        .filter(|n| {
            n.id != node.id
                && n.status.online
                && !n.spec.witness
                && n.status.features.iter().any(|f| f == DPM)
        })
        .collect();
    let candidates: Vec<WolCandidate> = awake
        .iter()
        .map(|n| WolCandidate {
            node: n.id,
            name: &n.name,
            leader: leader == Some(n.id),
            interfaces: &n.status.interfaces,
        })
        .collect();
    let port = wol_port(
        &WakeMethod::Wol {
            mac: mac.into(),
            iface: None,
        },
        &node.status.interfaces,
    )
    .unwrap_or_else(|| mac.to_string());
    Ok(
        match wake_sender(bytes, &node.status.interfaces, &candidates) {
            Some(r) => Ok((
                r.node,
                WolSend {
                    mac: mac.to_string(),
                    iface: r.iface,
                    address: r.address.to_string(),
                },
            )),
            None => Err(format!(
                "no awake node shares a subnet with {port} of node {}",
                node.name
            )),
        },
    )
}

// ---------------------------------------------------------------------------------------------------------------------
// 차례

/// 노드의 사실(§8.2 옮김의 입력)
pub(crate) fn observe(
    state: &AppState,
    node: &Node,
    power: &NodePower,
) -> Result<Observed, ApiError> {
    let task = match power.status.task {
        None => TaskSeen::None,
        Some(id) => match state.cluster.get::<TaskSpec>(id)? {
            None => TaskSeen::None,
            Some(t) => match t.status.state {
                TaskState::Pending | TaskState::Running => TaskSeen::Running,
                TaskState::Succeeded => TaskSeen::Succeeded,
                TaskState::Failed => TaskSeen::Failed(t.status.error.unwrap_or_default()),
            },
        },
    };
    let (_, vms) = state.cluster.list::<orbivisor_types::vm::VmSpec>()?;
    let vms = vms
        .iter()
        .filter(|v| {
            (v.status.node == Some(node.id)
                && !matches!(v.status.phase, VmPhase::Stopped | VmPhase::Failed))
                || (v.spec.node == Some(node.id)
                    && v.spec.power == PowerState::Running
                    && v.status.node.is_none())
                || v.status.ft_pairs_on(node.id)
        })
        .count();
    Ok(Observed {
        online: node.status.online,
        maintenance: node.spec.maintenance,
        task,
        vms: u32::try_from(vms).unwrap_or(u32::MAX),
        bmc_power: None,
        wake_kinds: power.spec.wake.iter().map(WakeMethod::kind).collect(),
    })
}

/// 차례 한 걸음(시험과 93-6 전원 관리자가 부른다): 단계를 사실에 맞춰 옮기고([`advance`]) 옮김에 딸린 일을 한다 — 비우기가
/// 끝나면 `node-standby` Task, 대기에 들어간 깨우기 시험은 기다림 뒤 깨우기, 깨우기 시도가 실패하면 곧 다음 방법(마지막이면
/// `wake_failed`), 방법 시간이 넘으면 다음 방법, `active`로 돌아오면 우리가 켠 유지보수 풀기. 바뀐 status를 돌려준다.
pub async fn power_sequence(
    state: &AppState,
    node: Uuid,
    now: u64,
) -> Result<Option<NodePowerStatus>, ApiError> {
    power_sequence_with(state, node, now, None).await
}

/// [`power_sequence`]에 BMC로 읽은 전원(`powering_off`의 꺼짐 확인 — 전원 관리자가 읽음)을 더한 것. 깨어나 닫힌 대기 기록에는
/// 아낀 Wh(유휴 W − 대기 W, [`fill_saved`])를 채운다.
pub(crate) async fn power_sequence_with(
    state: &AppState,
    node: Uuid,
    now: u64,
    bmc_power: Option<orbivisor_types::fence::Power>,
) -> Result<Option<NodePowerStatus>, ApiError> {
    let Some(power) = stored(state, node)? else {
        return Ok(None);
    };
    let Some(target) = state.cluster.get::<NodeSpec>(node)? else {
        return Ok(None);
    };
    let mut observed = observe(state, &target, &power)?;
    observed.bmc_power = bmc_power;
    let before = &power.status;
    let mut next = advance(before, &observed, now);
    if let Some(next) = next.as_mut() {
        let idle = idle_w(&target);
        fill_saved(next, idle, power.spec.standby_w);
    }
    // 깨우기 시도가 곧바로 실패함(보낼 노드 없음·BMC 거절) — 5분을 기다리지 않고 다음 방법
    if next.is_none()
        && before.phase == PowerPhase::Waking
        && !observed.online
        && let TaskSeen::Failed(e) = &observed.task
    {
        let index = before.wake_try.map_or(0, |t| usize::from(t.index));
        let mut s = before.clone();
        s.task = None;
        if index + 1 < observed.wake_kinds.len() {
            s.wake_try = Some(WakeTry {
                index: u8::try_from(index + 1).unwrap_or(u8::MAX),
                at: now,
            });
            s.last_error = Some(format!("wake method {} failed: {e}", index + 1));
        } else {
            s.phase = PowerPhase::WakeFailed;
            s.since = now;
            s.wake_try = None;
            s.wake_failed_at = Some(now);
            s.test_wake_after_secs = None;
            s.last_error = Some(format!("every wake method failed; the last: {e}"));
        }
        next = Some(s);
    }
    // 깨우기 시험: 대기에 들어가 기다림이 지남
    let test_wake = next.is_none()
        && before.phase == PowerPhase::Standby
        && !observed.online
        && before
            .test_wake_after_secs
            .is_some_and(|secs| now >= before.since + u64::from(secs));
    if test_wake {
        begin_wake(state, &target, before.by.unwrap_or(PowerBy::Manual), now).await?;
        return Ok(stored(state, node)?.map(|p| p.status));
    }
    let Some(mut next) = next else {
        return Ok(None);
    };
    let from = before.phase;
    if from == PowerPhase::Evacuating && next.phase == PowerPhase::PoweringOff {
        // 차례가 Raft에 있으므로 같은 노드의 대기 Task가 이미 있으면 다시 만들지 않는다.
        let task =
            crate::tasks::create_task(&state.cluster, TaskOp::NodeStandby, node, node).await?;
        next.task = Some(task.id);
    }
    if next.phase == PowerPhase::Active && from != PowerPhase::Active && before.maintenance_by_power
    {
        crate::drain::set_maintenance_to(state, node, false).await?;
        next.maintenance_by_power = false;
    }
    match state
        .cluster
        .update_status_checked::<NodePowerSpec>(node, power.revision, &next)
        .await
    {
        Ok(_) => {}
        // 다른 쪽(다른 걸음·API)이 먼저 썼다 — 다음 걸음에 다시 본다.
        Err(orbivisor_cluster::ClusterError::Rejected(
            orbivisor_cluster::types::Rejection::RevisionMismatch { .. },
        )) => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let by = by_str(next.by.unwrap_or(PowerBy::Manual));
    match next.phase {
        PowerPhase::Waking if next.wake_try != before.wake_try => {
            let index = next.wake_try.map_or(0, |t| usize::from(t.index));
            attempt(state, &target, index).await?;
        }
        PowerPhase::Standby if from == PowerPhase::PoweringOff => {
            state.audit.record(system_entry(
                "power.standby",
                self::target(&target),
                format!("{by}: in standby"),
            ));
            // 깨우기 방법에 PDU가 있으면 콘센트를 끈다(계획 123 §8 — 잠금 확인 뒤). 못 끄면 감사에 남기고 넘어간다(깨우기가
            // 끄고 켜기로 다시 한다).
            if power.spec.wake.iter().any(|w| matches!(w, WakeMethod::Pdu))
                && let Err(e) =
                    crate::pdu::switch_node(state, &target, crate::pdu::OutletAction::Cut, by).await
            {
                state.audit.record(system_entry(
                    "pdu.outlet",
                    self::target(&target),
                    format!("{by}: outlets left on ({e})"),
                ));
            }
        }
        PowerPhase::Active if from != PowerPhase::Active => {
            let why = next.last_error.clone().unwrap_or_else(|| "back".into());
            state.audit.record(system_entry(
                if matches!(from, PowerPhase::Evacuating | PowerPhase::PoweringOff) {
                    "power.standby"
                } else {
                    "power.wake"
                },
                self::target(&target),
                format!("{by}: active ({why})"),
            ));
        }
        PowerPhase::WakeFailed if from != PowerPhase::WakeFailed => {
            state.audit.record(system_entry(
                "power.wake",
                self::target(&target),
                format!(
                    "{by}: wake failed ({})",
                    next.last_error.clone().unwrap_or_default()
                ),
            ));
        }
        _ => {}
    }
    Ok(stored(state, node)?.map(|p| p.status))
}

/// 노드의 유휴 W(93-1 `NodeStatus.power`)
pub(crate) fn idle_w(node: &Node) -> Option<f32> {
    node.status
        .power
        .as_ref()
        .and_then(|p| p.idle_w)
        .map(|w| w as f32)
}
