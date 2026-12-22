//! 여러 VM 한꺼번에 만들기(계획 124): `POST /vm-batch-checks`(미리 보기 — 쓰지 않음)와 `POST /vm-batches`(202 Task
//! `vm-batch-create`). 검사는 대마다 VM 만들기 미리 확인(`vm_checks::check_planned_in`)을 앞 대를 얹어 돌리고 할당량은 합계로
//! 한 번 본다. 만들기 Task는 선언형 적용(계획 73)처럼 받은 노드 메모리의 계획을 만든 사용자로 처리기(`create_volume`·
//! `create_vm`)에 넣는다. 실패한 대는 그 볼륨을 지우고 다음 대로 간다(만든 대는 남는다).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::ChangeContext;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::authz::{Action, Privilege};
use orbivisor_types::cloud_init::{IpConfig, is_crypt_hash};
use orbivisor_types::history::ChangeMeta;
use orbivisor_types::network::{NetworkSpec, USER_NETWORK};
use orbivisor_types::node::VM_BATCH;
use orbivisor_types::placement::{PlacementRule, PlacementRuleSpec, RuleKind};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::storage::VolumeSpec;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::task_failure::{TaskFailure, code};
use orbivisor_types::vm::{PowerState, Vm, VmSpec};
use orbivisor_types::vm_batch::{
    MAX_BATCH, MAX_BATCH_VOLUMES, MAX_RUNNING, NAME_SLOT, StaticRange, VmBatchCheck, VmBatchRow,
    check_range, fill, static_addresses,
};
use orbivisor_types::vm_check::{VmCheckLevel, VmCheckProblem};
use serde::Deserialize;
use serde_json::{Value, json};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{CreateRequest, check_name};
use crate::state::AppState;
use crate::tasks::failure::coded;
use crate::vm_checks::{Extra, VmCheckRequest, check_planned_in};
use crate::vms::{fill_machine, parse_spec};
use crate::volumes::CreateVolumeRequest;

/// 계획을 메모리에 두는 시간과 수(Task가 곧 가져간다)
const BATCH_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_KEPT: usize = 16;

/// 묶음 본문(`POST /vm-batches`·`/vm-batch-checks`)
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VmBatchRequest {
    /// 만들 VM 이름(1~100, 서로 다름). 이름 틀은 클라이언트가 펼친다.
    pub names: Vec<String>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// `POST /vms`의 spec. `disks[].volume`에 `{name}`(그 대의 VM 이름)을 쓸 수 있다.
    #[schema(value_type = VmSpec)]
    pub spec: Value,
    /// 대마다 만들 볼륨(`POST /volumes` 본문, 16개까지). 이름에 `{name}`이 있어야 한다(2대 이상).
    #[serde(default)]
    pub volumes: Vec<CreateVolumeRequest>,
    /// NIC 순번마다 LAN 고정 IPv4 범위(서브넷 없는 bridge·vxlan NIC만). 없으면(null) 그 NIC는 그대로(DHCP 등)
    #[serde(default)]
    pub static_ips: Vec<Option<StaticRange>>,
    /// 노드에 고르게 나누기(기본 참)
    #[serde(default = "yes")]
    pub spread: bool,
}

fn yes() -> bool {
    true
}

/// 대 하나의 요청(`{name}`·고정 주소를 채움)
#[derive(Debug, Clone)]
struct OneVm {
    name: String,
    labels: BTreeMap<String, String>,
    spec: Value,
    volumes: Vec<CreateVolumeRequest>,
    /// NIC 순번 → 고정 주소
    statics: BTreeMap<usize, IpAddr>,
}

/// 받은 노드 메모리의 계획
pub(crate) struct Plan {
    owner: Principal,
    meta: Option<ChangeMeta>,
    vms: Vec<OneVm>,
    /// 나누기(메모리 규칙 — 켜진 채 만드는 대의 노드 고르기)
    spread: Option<PlacementRule>,
    /// 남길 나누기 규칙(규칙 쓰기 권한이 있을 때)
    keep_rule: bool,
    created: Instant,
}

/// 묶음 계획 보관(Task가 한 번 가져감)과 한도
#[derive(Default)]
pub(crate) struct Batches {
    plans: Mutex<HashMap<Uuid, Plan>>,
    /// 이 노드가 받아 끝나지 않은 묶음 → 사용자(사용자마다 한도 — 보안 리뷰 2)
    users: Mutex<HashMap<Uuid, Uuid>>,
    /// 한도 세기와 Task 만들기를 한 줄로(동시 요청이 함께 한도를 지나지 않게)
    gate: tokio::sync::Mutex<()>,
    /// 사용자마다 검사 한 줄(미리 보기·만들기 — 보안 리뷰 5: 100대 검사를 한 사용자가 겹쳐 돌리지 않게)
    checking: Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>,
}

impl Batches {
    /// 계획을 둔다. 가득 차면(지난 것을 걷은 뒤에도) 거절한다 — 기다리는 다른 계획을 밀어내지 않는다.
    fn keep(&self, id: Uuid, user: Uuid, plan: Plan) -> Result<(), ApiError> {
        let mut all = self.plans.lock().unwrap();
        all.retain(|_, p| p.created.elapsed() < BATCH_TTL);
        if all.len() >= MAX_KEPT {
            return Err(busy());
        }
        all.insert(id, plan);
        self.users.lock().unwrap().insert(id, user);
        Ok(())
    }

    fn take(&self, id: Uuid) -> Option<Plan> {
        self.plans
            .lock()
            .unwrap()
            .remove(&id)
            .filter(|p| p.created.elapsed() < BATCH_TTL)
    }

    /// 묶음이 끝났다(또는 Task를 만들지 못했다).
    fn finish(&self, id: Uuid) {
        self.plans.lock().unwrap().remove(&id);
        self.users.lock().unwrap().remove(&id);
    }

    /// 사용자 `user`가 이 노드에서 돌리는 묶음 수
    fn of_user(&self, user: Uuid) -> usize {
        self.users
            .lock()
            .unwrap()
            .values()
            .filter(|u| **u == user)
            .count()
    }

    fn check_lock(&self, user: Uuid) -> Arc<tokio::sync::Mutex<()>> {
        self.checking
            .lock()
            .unwrap()
            .entry(user)
            .or_default()
            .clone()
    }
}

/// 사용자마다 끝나지 않은 묶음 한도(클러스터 한도 [`MAX_RUNNING`]와 함께)
const MAX_PER_USER: usize = 2;

fn busy() -> ApiError {
    ApiError::conflict(
        "too_many_batches",
        "too many VM batches are still running; wait for one to finish",
    )
}

/// 검사 결과: 답과 대마다의 요청, 나누기 규칙(메모리)과 남길지
struct Checked {
    check: VmBatchCheck,
    vms: Vec<OneVm>,
    spread: Option<PlacementRule>,
    keep_rule: bool,
}

fn problem(at: &str, level: VmCheckLevel, code: &str, message: String) -> VmCheckProblem {
    VmCheckProblem {
        at: at.into(),
        code: code.into(),
        message,
        level,
        params: Default::default(),
    }
}

/// 본문 모양 검사(400): 개수·이름·볼륨 수·`{name}`·고정 범위 수
fn check_shape(req: &VmBatchRequest) -> Result<(), ApiError> {
    if req.names.is_empty() || req.names.len() > MAX_BATCH {
        return Err(ApiError::bad_request(format!(
            "names: give 1 to {MAX_BATCH} VM names"
        )));
    }
    let mut seen = BTreeSet::new();
    for name in &req.names {
        check_name(name)?;
        if !seen.insert(name) {
            return Err(ApiError::bad_request(format!(
                "names: {name:?} is given more than once"
            )));
        }
    }
    if req.volumes.len() > MAX_BATCH_VOLUMES {
        return Err(ApiError::bad_request(format!(
            "volumes: at most {MAX_BATCH_VOLUMES} new volumes per VM"
        )));
    }
    if req.names.len() > 1
        && let Some(v) = req.volumes.iter().find(|v| !v.name.contains(NAME_SLOT))
    {
        return Err(ApiError::bad_request(format!(
            "volumes: name {:?} must contain {NAME_SLOT} so that every VM gets its own volume",
            v.name
        )));
    }
    if req.static_ips.len() > 64 {
        return Err(ApiError::bad_request("static_ips: one entry per NIC"));
    }
    Ok(())
}

/// 그 네트워크의 NIC 순번 `nic`에 쓰는 cloud-init 고정 IPv4 주소
fn cloud_init_address(spec: &VmSpec, nic: usize) -> Option<IpAddr> {
    let net = spec.cloud_init.as_ref()?.networks.get(nic)?;
    match net.ipv4.as_ref()? {
        IpConfig::Static { address, .. } => address.split('/').next()?.parse().ok(),
        _ => None,
    }
}

/// 네트워크 `network`에서 클러스터가 아는 주소: NIC 주소(IPAM)와 cloud-init 고정 주소(템플릿 아닌 VM)
fn known_addresses(vms: &[Vm], network: &str) -> BTreeSet<IpAddr> {
    let mut used = BTreeSet::new();
    for vm in vms.iter().filter(|v| !v.spec.template) {
        for (i, nic) in vm.spec.nics.iter().enumerate() {
            if nic.network != network {
                continue;
            }
            used.extend(nic.ips.iter().map(|ip| ip.to_canonical()));
            if let Some(ip) = cloud_init_address(&vm.spec, i) {
                used.insert(ip.to_canonical());
            }
        }
    }
    used
}

/// 대 하나의 spec: `{name}` 채우기, cloud-init 호스트 이름 비우기(= VM 이름), 고정 주소 넣기
fn one_spec(
    spec: &Value,
    name: &str,
    statics: &BTreeMap<usize, IpAddr>,
    ranges: &[Option<StaticRange>],
) -> Value {
    let mut spec = spec.clone();
    if let Some(disks) = spec.get_mut("disks").and_then(Value::as_array_mut) {
        for d in disks {
            if let Some(v) = d.get("volume").and_then(Value::as_str) {
                d["volume"] = json!(fill(v, name));
            }
        }
    }
    if !statics.is_empty() && spec.get("cloud_init").is_none_or(Value::is_null) {
        spec["cloud_init"] = json!({});
    }
    if let Some(ci) = spec.get_mut("cloud_init").and_then(Value::as_object_mut) {
        ci.remove("hostname");
        if !statics.is_empty() {
            let nets = ci
                .entry("networks")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .map(std::mem::take)
                .unwrap_or_default();
            let mut nets = nets;
            let need = statics.keys().max().map_or(0, |i| i + 1);
            while nets.len() < need {
                nets.push(json!({}));
            }
            for (i, ip) in statics {
                let range = ranges[*i].expect("static NIC has a range");
                let mut ipv4 =
                    json!({ "mode": "static", "address": format!("{ip}/{}", range.prefix) });
                if let Some(gw) = range.gateway {
                    ipv4["gateway"] = json!(gw.to_string());
                }
                let entry = &mut nets[*i];
                if !entry.is_object() {
                    *entry = json!({});
                }
                entry["ipv4"] = ipv4;
            }
            ci.insert("networks".into(), Value::Array(nets));
        }
    }
    spec
}

/// 나누기 규칙 이름: `<첫 이름>-spread`(63자 안)
fn spread_name(first: &str) -> String {
    let head: String = first.chars().take(63 - "-spread".len()).collect();
    format!("{}-spread", head.trim_end_matches('-'))
}

/// 묶음 검사(미리 보기와 만들기가 같음). 모양이 틀리면 400, 대상 폴더에 `vm.create`가 없으면 403이고 그 밖의 문제는 답에 모은다.
async fn check_batch(
    state: &AppState,
    principal: &Principal,
    req: &VmBatchRequest,
) -> Result<Checked, ApiError> {
    check_shape(req)?;
    let n = req.names.len();
    let mut problems = Vec::new();
    // 한 번 풀어 NIC·폴더를 본다(머신을 채운 꼴 — 못 풀면 한 대 만들기처럼 400).
    let mut probe = req.spec.clone();
    fill_machine(state, &mut probe)?;
    let base = parse_spec(probe)?;
    if req.static_ips.len() > base.nics.len() {
        return Err(ApiError::bad_request(format!(
            "static_ips has {} entries but the VM has {} NICs",
            req.static_ips.len(),
            base.nics.len()
        )));
    }

    // LAN 고정 범위: NIC마다 차례로 다음 빈 주소
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    let mut statics: Vec<BTreeMap<usize, IpAddr>> = vec![BTreeMap::new(); n];
    let mut taken: BTreeMap<String, BTreeSet<IpAddr>> = BTreeMap::new();
    for (i, range) in req.static_ips.iter().enumerate() {
        let Some(range) = range else { continue };
        let at = format!("static_ips.{i}");
        let network = &base.nics[i].network;
        // 붙일 수 있는 네트워크에만(보안 리뷰 3 — 볼 수 없는 네트워크의 쓰는 주소·서브넷 유무를 드러내지 않게): 없거나 볼 수
        // 없으면 404, `network.assign`이 없으면 403.
        let net = networks.iter().find(|net| &net.name == network);
        if network != USER_NETWORK {
            let net =
                net.ok_or_else(|| ApiError::not_found(format!("network {network:?} not found")))?;
            state
                .authz
                .require(principal, Privilege::NetworkAssign, net)?;
        }
        let managed = net.is_some_and(|net| crate::ipam::managed(&net.spec));
        if network == USER_NETWORK || managed {
            return Err(ApiError::bad_request(format!(
                "static_ips[{i}]: NIC {i} is on network {network:?}, which {}; give a static range only for a LAN bridge without subnets",
                if managed { "assigns addresses from its subnets" } else { "is QEMU NAT" }
            ))
            .with_code("static_ip_managed"));
        }
        check_range(range).map_err(|e| ApiError::bad_request(format!("static_ips[{i}]: {e}")))?;
        let used = taken
            .entry(network.clone())
            .or_insert_with(|| known_addresses(&vms, network));
        match static_addresses(range, n, used) {
            Ok(list) => {
                for (k, ip) in list.into_iter().enumerate() {
                    used.insert(IpAddr::V4(ip));
                    statics[k].insert(i, IpAddr::V4(ip));
                }
            }
            Err(e) => problems.push(problem(
                &at,
                VmCheckLevel::Error,
                "ip_exhausted",
                e.to_string(),
            )),
        }
        problems.push(problem(
            &at,
            VmCheckLevel::Warn,
            "lan_unverified",
            "only addresses known to the cluster are skipped; make sure the range is free on the LAN".into(),
        ));
    }

    // 나누기: 묶음 soft-anti-affinity(메모리), 쓸 수 있으면 남김
    let mut spread = None;
    let mut keep_rule = false;
    let mut spread_rule = None;
    if req.spread && n > 1 {
        let name = spread_name(&req.names[0]);
        spread = Some(Resource::new(
            name.clone(),
            PlacementRuleSpec {
                kind: RuleKind::SoftAntiAffinity,
                vms: req.names.clone(),
                vm_tag: None,
                nodes: Vec::new(),
                node_tag: None,
                node_group: None,
                weight: None,
                enabled: true,
                ha_may_violate: false,
            },
        ));
        let may = state
            .authorize(principal, Action::Write, PlacementRuleSpec::KIND)
            .is_ok();
        let free = state
            .cluster
            .get_by_name::<PlacementRuleSpec>(&name)?
            .is_none();
        if may && free {
            keep_rule = true;
            spread_rule = Some(name);
        } else {
            problems.push(problem(
                "spread",
                VmCheckLevel::Warn,
                "spread_rule_skipped",
                if may {
                    format!("placement rule {name:?} already exists; the VMs are spread only when they are created")
                } else {
                    "you cannot write placement rules; the VMs are spread only when they are created".into()
                },
            ));
        }
    }

    // 이미지 복사 출처(같은 출처를 모든 대가 쓴다 — 첫 대의 것으로 한 번)
    for (k, v) in req.volumes.iter().enumerate() {
        if let Some(source) = &v.source {
            let filled = CreateRequest {
                name: fill(&v.name, &req.names[0]),
                labels: v.labels.clone(),
                spec: v.spec.clone(),
            };
            if let Err(e) = crate::volumes::check_source(state, principal, &filled, source) {
                if !e.status.is_client_error() {
                    return Err(e);
                }
                problems.push(problem(
                    &format!("volumes.{k}"),
                    VmCheckLevel::Error,
                    e.code,
                    e.message,
                ));
            }
        }
    }

    // 대마다: 앞 대(MAC·주소·놓일 노드·볼륨)를 얹은 미리 확인
    let mut earlier: Vec<Vm> = Vec::new();
    let mut earlier_volumes = Vec::new();
    let mut rows = Vec::with_capacity(n);
    let mut out = Vec::with_capacity(n);
    let mut specs = Vec::with_capacity(n);
    let mut sizes = BTreeMap::new();
    for (k, name) in req.names.iter().enumerate() {
        let one = OneVm {
            name: name.clone(),
            labels: req.labels.clone(),
            spec: one_spec(&req.spec, name, &statics[k], &req.static_ips),
            volumes: req
                .volumes
                .iter()
                .map(|v| CreateVolumeRequest {
                    name: fill(&v.name, name),
                    ..v.clone()
                })
                .collect(),
            statics: statics[k].clone(),
        };
        for v in &one.volumes {
            sizes.insert(v.name.clone(), v.spec.size_bytes);
        }
        let extra = Extra {
            vms: earlier.clone(),
            volumes: earlier_volumes.clone(),
            rules: spread.iter().cloned().collect(),
            skip_quota: true,
        };
        let checked = Box::pin(check_planned_in(
            state,
            principal,
            VmCheckRequest {
                name: name.clone(),
                labels: one.labels.clone(),
                spec: one.spec.clone(),
                volumes: one
                    .volumes
                    .iter()
                    .map(|v| CreateRequest {
                        name: v.name.clone(),
                        labels: v.labels.clone(),
                        spec: v.spec.clone(),
                    })
                    .collect(),
                rules: Vec::new(),
            },
            extra,
        ))
        .await?;
        let mut ips = checked.check.ips.clone();
        ips.resize(base.nics.len(), Vec::new());
        for (i, ip) in &one.statics {
            ips[*i] = vec![*ip];
        }
        rows.push(VmBatchRow {
            name: name.clone(),
            ok: checked.check.ok,
            problems: checked.check.problems,
            node: checked.check.node,
            start_node: checked.check.start_node,
            ips,
            volumes: one.volumes.iter().map(|v| v.name.clone()).collect(),
        });
        if let Some(mut vm) = checked.vm {
            // 꺼진 채 만들 대는 켜면 놓일 노드에 놓인 것으로 본다(다음 대의 나누기·용량).
            if vm.spec.node.is_none() && checked.start.is_some() {
                vm.spec.node = checked.start;
                vm.spec.power = PowerState::Running;
            }
            earlier.push(vm);
        }
        earlier_volumes.extend(checked.volumes);
        if let Ok(spec) = fill_then_parse(state, &one.spec) {
            specs.push(spec);
        }
        out.push(one);
    }

    // 할당량은 합계로 한 번
    if let Err(e) = crate::quota::precheck_new_vms(&state.cluster, &specs, &sizes) {
        if !e.status.is_client_error() {
            return Err(e);
        }
        let params = crate::vm_checks::params_of(&e);
        let mut p = problem("quota", VmCheckLevel::Error, e.code, e.message);
        p.params = params;
        problems.push(p);
    }
    let ok = !problems.iter().any(|p| p.level == VmCheckLevel::Error) && rows.iter().all(|r| r.ok);
    Ok(Checked {
        check: VmBatchCheck {
            ok,
            problems,
            rows,
            spread_rule,
        },
        vms: out,
        spread,
        keep_rule,
    })
}

fn fill_then_parse(state: &AppState, spec: &Value) -> Result<VmSpec, ApiError> {
    let mut spec = spec.clone();
    fill_machine(state, &mut spec)?;
    parse_spec(spec)
}

/// 여러 VM 만들기를 미리 본다(아무것도 쓰지 않고 감사에도 적지 않는다 — `POST /vm-checks`와 같다): 대마다 이름·NIC 주소(IPAM
/// 예상·LAN 고정 범위)·놓일 노드·문제, 묶음 문제(할당량 합계·주소 모자람·나누기 규칙). 문제가 있어도 200이다. 기능 `vm-batch`를
/// 모르는 노드가 있으면 409 `cluster_upgrading`, 본문 모양이 틀리면 400, 대상 폴더에 `vm.create`가 없으면 403.
#[utoipa::path(post, path = "/vm-batch-checks", tag = "vms",
    request_body = VmBatchRequest,
    responses((status = 200, body = VmBatchCheck), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn check_vm_batch(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<VmBatchRequest>,
) -> Result<Json<VmBatchCheck>, ApiError> {
    require_feature(&state.cluster, VM_BATCH)?;
    let lock = state.vm_batches.check_lock(principal.user);
    let _one = lock.lock().await;
    Ok(Json(check_batch(&state, &principal, &req).await?.check))
}

/// 끝나지 않은 묶음 Task 수
fn running_batches(state: &AppState) -> Result<usize, ApiError> {
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    Ok(tasks
        .iter()
        .filter(|t| {
            matches!(t.spec.op, TaskOp::VmBatchCreate { .. }) && !t.status.state.is_finished()
        })
        .count())
}

/// 여러 VM을 한꺼번에 만든다(202 Task `vm-batch-create`): 미리 보기와 같은 검사에 오류가 있으면 409 `vm_batch_invalid`(`details`가
/// 미리 보기 답, 아무것도 만들지 않음), 끝나지 않은 묶음 Task가 3개면 409 `too_many_batches`. 통과하면 cloud-init 평문 비밀번호를
/// 대마다 crypt 해시로 바꾼 계획을 이 노드 메모리에 두고, Task가 만든 사용자로 대마다 볼륨 → VM을 만든다.
#[utoipa::path(post, path = "/vm-batches", tag = "vms",
    request_body = VmBatchRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_vm_batch(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<VmBatchRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, VM_BATCH)?;
    check_shape(&req)?;
    let full = |state: &AppState| -> Result<bool, ApiError> {
        Ok(running_batches(state)? >= MAX_RUNNING
            || state.vm_batches.of_user(principal.user) >= MAX_PER_USER)
    };
    if full(&state)? {
        return Err(busy());
    }
    let checked = {
        let lock = state.vm_batches.check_lock(principal.user);
        let _one = lock.lock().await;
        check_batch(&state, &principal, &req).await?
    };
    if !checked.check.ok {
        let errors = checked
            .check
            .problems
            .iter()
            .filter(|p| p.level == VmCheckLevel::Error)
            .count()
            + checked
                .check
                .rows
                .iter()
                .map(|r| {
                    r.problems
                        .iter()
                        .filter(|p| p.level == VmCheckLevel::Error)
                        .count()
                })
                .sum::<usize>();
        let mut e = ApiError::conflict(
            "vm_batch_invalid",
            format!("the batch has {errors} problem(s); nothing was created (see details)"),
        );
        e.details = Some(serde_json::to_value(&checked.check).expect("check"));
        return Err(e);
    }
    let mut vms = checked.vms;
    // 복구 보류(계획 143-3) 중 켜진 채 만들기는 루트 `cluster.admin`만(다른 사용자는 409 `restore_hold` — 대마다 만들기도 본다).
    if vms
        .iter()
        .any(|v| v.spec.get("power") == Some(&json!("running")))
    {
        crate::restore_hold::check_start(&state, &principal)?;
    }
    for vm in &mut vms {
        hash_password(&mut vm.spec);
    }
    let id = Uuid::now_v7();
    let names: Vec<String> = vms.iter().map(|v| v.name.clone()).collect();
    let detail = match names.as_slice() {
        [one] => format!("vm batch 1: {one}"),
        [first, .., last] => format!("vm batch {}: {first} … {last}", names.len()),
        [] => "vm batch 0".into(),
    };
    // 한도를 다시 세고 계획·Task를 한 줄로 만든다(검사하는 사이 다른 요청이 한도를 채웠을 수 있다 — 보안 리뷰 2).
    let _gate = state.vm_batches.gate.lock().await;
    if full(&state)? {
        return Err(busy());
    }
    state.vm_batches.keep(
        id,
        principal.user,
        Plan {
            owner: principal,
            meta: ChangeContext::current(),
            vms,
            spread: checked.spread,
            keep_rule: checked.keep_rule,
            created: Instant::now(),
        },
    )?;
    let task = match crate::tasks::create_task(
        &state.cluster,
        TaskOp::VmBatchCreate { batch: id, names },
        id,
        state.node,
    )
    .await
    {
        Ok(task) => task,
        Err(e) => {
            state.vm_batches.finish(id);
            return Err(e);
        }
    };
    audit.detail(detail);
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// cloud-init 평문 비밀번호를 crypt 해시로(계획에 평문을 두지 않음). 해시·가림 값은 그대로(만들기가 한 대 만들기처럼 다룬다).
fn hash_password(spec: &mut Value) {
    if let Some(p) = spec.pointer_mut("/cloud_init/password").filter(|p| {
        p.as_str()
            .is_some_and(|s| !is_crypt_hash(s) && s != orbivisor_types::cloud_init::PASSWORD_MASK)
    }) {
        let plain = p.as_str().unwrap_or_default().to_string();
        *p = json!(crate::vms::crypt_password(&plain));
    }
}

/// Task `vm-batch-create`를 돈다(Task 실행기가 부른다).
pub(crate) async fn run(
    api: Option<Arc<AppState>>,
    task: &Task,
    batch: Uuid,
) -> Result<Option<String>, String> {
    let state = api.ok_or("this node has no API to create VMs with")?;
    let plan = state.vm_batches.take(batch).ok_or_else(|| {
        state.vm_batches.finish(batch);
        coded(
            TaskFailure::new(code::VM_BATCH_EXPIRED),
            "the batch plan is gone (the node restarted or it expired); VMs already created are kept — create the rest again",
        )
    })?;
    let mut meta = plan.meta.clone().unwrap_or_default();
    meta.actor.task = Some(task.id);
    let owner = plan.owner.clone();
    let result = ChangeContext::new(meta)
        .scope(crate::audit::as_principal(
            owner,
            Box::pin(execute(&state, task.id, plan)),
        ))
        .await;
    state.vm_batches.finish(batch);
    result.map(|()| None)
}

async fn execute(state: &Arc<AppState>, task: Uuid, plan: Plan) -> Result<(), String> {
    let total = plan.vms.len();
    let mut failed = Vec::new();
    let mut first_error = None;
    for (i, vm) in plan.vms.iter().enumerate() {
        crate::declarative::task_progress(
            &state.cluster,
            task,
            &format!("{}/{total} {}", i + 1, vm.name),
            i as u64,
            total as u64,
        )
        .await;
        let result = Box::pin(one(state, task, &plan, vm)).await;
        let (action, detail) = match &result {
            Ok(()) => (
                "vm-batch.create",
                format!("created in VM batch (task {task})"),
            ),
            Err(e) => (
                "vm-batch.failed",
                format!("not created in VM batch (task {task}): {}", e.message),
            ),
        };
        record(state, &plan.owner, task, action, "vm", &vm.name, detail);
        if let Err(e) = result {
            failed.push(vm.name.clone());
            first_error.get_or_insert((e.code, e.message));
        }
    }
    // 나누기 규칙은 만든 대가 둘 이상일 때 그 대들로만 남긴다(만들 때는 메모리 규칙으로 나눴다 — 보안 리뷰 7: 없는 VM 이름의
    // 규칙을 남기지 않게).
    let created: Vec<String> = plan
        .vms
        .iter()
        .map(|v| v.name.clone())
        .filter(|n| !failed.contains(n))
        .collect();
    if plan.keep_rule
        && created.len() > 1
        && let Some(rule) = &plan.spread
    {
        let mut spec = rule.spec.clone();
        spec.vms = created;
        let made = crate::placement_rules::create_placement_rule(
            State(state.clone()),
            plan.owner.clone(),
            Json(CreateRequest {
                name: rule.name.clone(),
                labels: BTreeMap::new(),
                spec,
            }),
        )
        .await;
        match made {
            Ok(_) => record(
                state,
                &plan.owner,
                task,
                "vm-batch.rule",
                "placement-rule",
                &rule.name,
                format!("spread rule of VM batch (task {task})"),
            ),
            Err(e) => {
                tracing::warn!(task = %task, rule = %rule.name, error = %e.message, "cannot keep the spread rule")
            }
        }
    }
    if failed.is_empty() {
        return Ok(());
    }
    let (reason_code, reason) = first_error.unwrap_or_default();
    Err(coded(
        TaskFailure::new(code::VM_BATCH_PARTIAL)
            .param("created", total - failed.len())
            .param("failed", failed.join(", "))
            .param("total", total)
            .param("reason", &reason)
            .param("reason_code", reason_code),
        format!(
            "{} of {total} VMs were not created ({}): {reason}",
            failed.len(),
            failed.join(", ")
        ),
    ))
}

/// 묶음 Task의 감사 줄(만든 사용자·Task를 채움)
fn record(
    state: &AppState,
    owner: &Principal,
    task: Uuid,
    action: &str,
    kind: &str,
    key: &str,
    detail: String,
) {
    let mut entry = crate::audit::system_entry(
        action,
        AuditTarget {
            kind: kind.into(),
            key: key.into(),
        },
        detail,
    );
    entry.user = Some(owner.name.clone());
    entry.user_id = Some(owner.user);
    entry.role = Some(owner.role);
    entry.task = Some(task);
    state.audit.record(entry);
}

/// 만들 때 다시 본다: 이 대의 LAN 고정 주소를 그사이 다른 VM이 가져갔으면 409 `ip_in_use`(보안 리뷰 6).
fn statics_free(state: &AppState, vm: &OneVm) -> Result<(), ApiError> {
    if vm.statics.is_empty() {
        return Ok(());
    }
    let spec = fill_then_parse(state, &vm.spec)?;
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    for (i, ip) in &vm.statics {
        let Some(nic) = spec.nics.get(*i) else {
            continue;
        };
        let others: Vec<Vm> = vms.iter().filter(|v| v.name != vm.name).cloned().collect();
        if known_addresses(&others, &nic.network).contains(ip) {
            return Err(ApiError::conflict(
                "ip_in_use",
                format!(
                    "address {ip} on network {:?} was taken after the check",
                    nic.network
                ),
            ));
        }
    }
    Ok(())
}

/// 대 하나: (고정 주소 다시 보기) → 볼륨(Task 기다림) → (나누기면 노드 고르기) → VM. 실패하면 이 대가 만든 볼륨을 지운다.
async fn one(state: &Arc<AppState>, task: Uuid, plan: &Plan, vm: &OneVm) -> Result<(), ApiError> {
    statics_free(state, vm)?;
    let mut made: Vec<(String, Uuid)> = Vec::new();
    let result = async {
        for v in &vm.volumes {
            let (_, Json(t)) = Box::pin(crate::volumes::create_volume(
                State(state.clone()),
                plan.owner.clone(),
                Json(v.clone()),
            ))
            .await?;
            // 만들기 Task의 대상이 새 볼륨이다(지울 때 이름이 아니라 이 id로 — 보안 리뷰 1).
            made.push((v.name.clone(), t.spec.target));
            record(
                state,
                &plan.owner,
                task,
                "vm-batch.volume",
                "volume",
                &v.name,
                format!("volume of VM {} in VM batch (task {task})", vm.name),
            );
            crate::declarative::wait_task(&state.cluster, t.id).await?;
        }
        let mut spec = vm.spec.clone();
        if let Some(rule) = &plan.spread
            && let Some(node) = spread_node(state, &vm.name, &spec, rule).await
        {
            spec["node"] = json!(node);
        }
        Box::pin(crate::vms::create_vm(
            State(state.clone()),
            plan.owner.clone(),
            AuditNote::detached(),
            crate::error::Query(Default::default()),
            Json(CreateRequest {
                name: vm.name.clone(),
                labels: vm.labels.clone(),
                spec,
            }),
        ))
        .await?;
        Ok::<(), ApiError>(())
    }
    .await;
    if result.is_err() {
        for (name, id) in made {
            drop_volume(state, task, plan, &name, id).await;
        }
    }
    result
}

/// 실패한 대가 만든 볼륨을 지운다: 이 묶음이 만든 그 볼륨(id·이름이 같음)일 때만, 만든 사용자의 `storage.allocate`를 보고(경로표가
/// 보는 것과 같다 — 처리기는 보지 않는다). 없으면(만들기 Task가 실패해 이미 지움) 그대로. 실패는 기록만.
async fn drop_volume(state: &Arc<AppState>, task: Uuid, plan: &Plan, name: &str, id: Uuid) {
    let Ok(Some(volume)) = state.cluster.get::<VolumeSpec>(id) else {
        return;
    };
    if volume.name != name {
        return;
    }
    let result = async {
        // 볼륨의 권한은 그 풀의 것이다(경로표 `Object(Volume, StorageAllocate)`와 같다).
        let pool = crate::volumes::find_pool(state, &volume.spec.pool)?;
        state
            .authz
            .require(&plan.owner, Privilege::StorageAllocate, &pool)?;
        let (_, Json(t)) = Box::pin(crate::volumes::delete_volume(
            State(state.clone()),
            plan.owner.clone(),
            Path(id.to_string()),
        ))
        .await?;
        record(
            state,
            &plan.owner,
            task,
            "vm-batch.volume-delete",
            "volume",
            name,
            format!("volume of a VM not created in VM batch (task {task})"),
        );
        crate::declarative::wait_task(&state.cluster, t.id).await
    }
    .await;
    if let Err(e) = result {
        tracing::warn!(volume = %name, error = %e.message, "cannot delete the volume of a failed batch VM");
    }
}

/// 켜진 채 노드 없이 만들 대의 노드: 묶음 규칙(메모리)을 얹어 스케줄러가 고른다. 못 고르면 없음(만들기가 스스로 고르거나 까닭을 낸다).
async fn spread_node(
    state: &AppState,
    name: &str,
    spec: &Value,
    rule: &PlacementRule,
) -> Option<Uuid> {
    let spec = fill_then_parse(state, spec).ok()?;
    if spec.power != PowerState::Running || spec.node.is_some() {
        return None;
    }
    let scoring = crate::score::scorer(state, true).await;
    let mut inv = crate::scheduler::Inventory::load(&state.cluster).ok()?;
    inv.rules.push(rule.clone());
    let vm: Vm = Resource::new(name, spec);
    crate::scheduler::schedule_with(&vm, &inv, &scoring.scorer()).ok()
}
