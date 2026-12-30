//! 게스트 에이전트 API(계획 59 §8·§9): 게스트 정보 읽기와 게스트 사용자 비밀번호 설정. VM이 이 노드에서 돌면 이 노드의
//! 게스트 정보 캐시([`AppState::guest`])에, 다른 노드에서 돌면 노드 사이 RPC `GuestAgent`로 묻는다. 비밀번호는 저장하지도
//! 로그·감사·오류 문구에 넣지도 않는다.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::{GuestAgentError, GuestAgentOp, GuestAgentReply, GuestAgentRequest};
use orbivisor_types::file_restore::{GuestFileAnswer, GuestFileOp, GuestOsKind, GuestRestoreCaps};
use orbivisor_types::guest::{GuestInfoResponse, GuestInfoState, validate_guest_password};
use orbivisor_types::guest_net::{GuestApplyResponse, NetApplyRequest, exec_plan, valid_ifname};
use orbivisor_types::guest_tools::{AgentUpdate, AgentUpdateRefusal};
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::node::{
    FILE_RESTORE, GUEST_AGENT, GUEST_AGENT_UPDATE, GUEST_TOOLS_RERUN, LIVE_NIC_IP, NodeSpec,
};
use orbivisor_types::router::RouterSpec;
use orbivisor_types::task::{Task, TaskOp};
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::resources::lookup;
use crate::state::AppState;

/// 다른 노드의 캐시를 읽는 한도(지표 읽기와 같다)
const GUEST_READ_TIMEOUT: Duration = Duration::from_secs(3);
/// `refresh`로 지금 묻는 읽기의 한도. 에이전트에 명령 다섯을 묻는 데 최대 20초쯤 걸린다.
const GUEST_REFRESH_TIMEOUT: Duration = Duration::from_secs(25);
/// 비밀번호 설정의 한도(에이전트 동기화 2초 + 명령 5초, 앞 요청을 기다리는 시간)
const GUEST_PASSWORD_TIMEOUT: Duration = Duration::from_secs(15);
/// 에이전트 업데이트 미리 보기의 한도(도구 ISO 읽기 + 에이전트 잠금 기다림 30초 + 묻기)
const AGENT_UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(60);
/// 에이전트 업데이트의 한도(바이너리 쓰기 + `orbivisor-update` 120초 + 다시 답하기 120초, 넉넉히)
const AGENT_UPDATE_TIMEOUT: Duration = Duration::from_secs(600);

/// 게스트 정보 읽기의 조건
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct GuestParams {
    /// 캐시(60초마다 모음) 대신 에이전트에 지금 묻는다. VM마다 5초에 한 번이고 그 사이에는 캐시를 돌려준다.
    #[serde(default)]
    pub refresh: bool,
}

/// 게스트 사용자 비밀번호 설정
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GuestPasswordRequest {
    /// 게스트 사용자 이름(1~64바이트, 제어 문자 없음)
    pub user: String,
    /// 새 비밀번호(평문, 1~256바이트). 저장하지 않는다.
    #[schema(format = Password)]
    pub password: String,
}

/// 비밀번호는 적지 않는다.
impl fmt::Debug for GuestPasswordRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuestPasswordRequest")
            .field("user", &self.user)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// 비밀번호를 설정한 사용자
#[derive(Debug, Serialize, ToSchema)]
pub struct GuestPasswordResponse {
    pub user: String,
}

/// VM이 도는 노드(실행 중이 아니면 None)
pub(crate) fn running_node(vm: &Vm) -> Option<uuid::Uuid> {
    vm.status
        .node
        .filter(|_| matches!(vm.status.phase, VmPhase::Running | VmPhase::Stopping))
}

/// VM에 게스트 에이전트 채널이 있는지: 스펙이나 도는 QEMU(실행 중에 끈 채널은 다시 켤 때까지 남는다)
pub(crate) fn has_channel(vm: &Vm) -> bool {
    vm.spec.agent_channel() || vm.status.hardware.as_ref().is_some_and(|hw| hw.guest_agent)
}

/// VM이 도는 노드 `node`의 게스트 에이전트에 `op`를 묻는다: 이 노드면 [`AppState::guest`], 아니면 RPC `GuestAgent`.
/// 정보 읽기면 `info`, 파일 일이면 `file`이 든 답이다(오류는 `Err`).
async fn ask(
    state: &AppState,
    vm: uuid::Uuid,
    node: uuid::Uuid,
    op: GuestAgentOp,
    timeout: Duration,
) -> Result<GuestAgentReply, GuestAgentError> {
    let reply = |info, file| GuestAgentReply {
        info,
        error: None,
        file,
        ..GuestAgentReply::default()
    };
    if node == state.node {
        let Some(source) = &state.guest else {
            return Err(GuestAgentError::Unsupported);
        };
        return match op {
            GuestAgentOp::Info { refresh } => Ok(reply(Some(source.info(vm, refresh).await), None)),
            GuestAgentOp::SetPassword { user, password } => source
                .set_password(vm, &user, &password)
                .await
                .map(|()| reply(None, None)),
            GuestAgentOp::File { file } => {
                source.file(vm, file).await.map(|a| reply(None, Some(a)))
            }
            GuestAgentOp::UpdateAgent { dry_run } => {
                source
                    .update_agent(vm, dry_run)
                    .await
                    .map(|u| GuestAgentReply {
                        update: Some(u),
                        ..reply(None, None)
                    })
            }
            GuestAgentOp::OsPatches => Ok(GuestAgentReply {
                os_patches: source.os_patches(vm).await,
                ..reply(None, None)
            }),
        };
    }
    if state
        .cluster
        .get::<NodeSpec>(node)
        .ok()
        .flatten()
        .is_some_and(|n| !n.status.online)
    {
        return Err(GuestAgentError::Unreachable("the node is offline".into()));
    }
    let Some(peers) = &state.peers else {
        return Err(GuestAgentError::Unreachable(
            "no node-to-node connection".into(),
        ));
    };
    let Some(addr) = state
        .cluster
        .members()
        .addr(NodeId(node))
        .map(str::to_string)
    else {
        return Err(GuestAgentError::Unreachable("not a cluster member".into()));
    };
    let req = GuestAgentRequest { vm, op };
    let reply = tokio::time::timeout(
        timeout,
        peers.guest_agent(NodeId(node), &addr, req, timeout),
    )
    .await
    .map_err(|_| GuestAgentError::Unreachable("timed out".into()))??;
    match reply.error {
        Some(e) => Err(e),
        None => Ok(reply),
    }
}

/// 게스트 파일 일 하나의 한도(에이전트 잠금 기다림 30초 + 1 MiB 쓰기 30초 — `exec`은 60초까지 끝나기를 기다림)
pub(crate) const GUEST_FILE_TIMEOUT: Duration = Duration::from_secs(100);

/// 실행 중인 VM(`node`에서 돎)의 게스트 에이전트에 파일 일 하나를 한다(계획 69 §12 — 되돌려 쓰기 Task와 `restore-caps`).
/// 그 노드가 일마다 에이전트 잠금을 쥐고 놓는다. 다른 노드면 노드 사이 RPC `GuestAgent`의 `File` 갈래다.
pub(crate) async fn guest_file(
    state: &AppState,
    vm: uuid::Uuid,
    node: uuid::Uuid,
    op: GuestFileOp,
) -> Result<GuestFileAnswer, GuestAgentError> {
    let file = GuestAgentOp::File { file: op };
    let reply = Box::pin(ask(state, vm, node, file, GUEST_FILE_TIMEOUT)).await?;
    // 파일 일을 모르는 노드는 빈 답을 보낼 수 없다(요청을 풀지 못함) — 그래도 답이 없으면 모르는 것으로 본다.
    reply.file.ok_or(GuestAgentError::Unsupported)
}

/// 켜진 VM의 게스트 정보(캐시 — 지금 묻지 않음). 꺼졌거나 채널이 없거나 답하지 않으면 None(계획 67 §9.2 옮기기 계획의
/// 주소 출처 `guest-agent`).
pub(crate) async fn cached_info(
    state: &AppState,
    vm: &Vm,
) -> Option<orbivisor_types::guest::GuestInfo> {
    let node = running_node(vm)?;
    if !has_channel(vm) {
        return None;
    }
    let op = GuestAgentOp::Info { refresh: false };
    match Box::pin(ask(state, vm.id, node, op, GUEST_READ_TIMEOUT)).await {
        Ok(GuestAgentReply {
            info: Some(response),
            ..
        }) => response.info,
        _ => None,
    }
}

/// 답하지 못한 이유를 게스트 정보 상태로 바꾼다.
fn info_state(e: &GuestAgentError) -> GuestInfoState {
    match e {
        GuestAgentError::NotRunning => GuestInfoState::NotRunning,
        GuestAgentError::NoAgent => GuestInfoState::NoAgent,
        GuestAgentError::Unsupported => GuestInfoState::Unsupported,
        GuestAgentError::Unavailable(_)
        | GuestAgentError::Invalid(_)
        | GuestAgentError::Unreachable(_)
        | GuestAgentError::UpdateRefused(_) => GuestInfoState::Unreachable,
    }
}

/// VM의 게스트 정보(OS·호스트 이름·NIC와 IP·파일 시스템). VM이 도는 노드의 메모리 캐시(60초마다 모음)를 읽고,
/// `refresh`면 에이전트에 지금 묻는다(VM마다 5초에 한 번). `state`는 `answered`(정보가 있음), `no_agent`(채널이 없거나
/// 에이전트가 아직 답하지 않음), `not_running`, `unreachable`(VM이 도는 노드가 답하지 않음), `unsupported`(그 노드가
/// 게스트 에이전트를 모르는 옛 노드)다. 정보는 `answered`일 때만 있다.
#[utoipa::path(get, path = "/vms/{key}/guest", tag = "vms",
    params(("key" = String, Path, description = "id or name"), GuestParams),
    responses((status = 200, body = GuestInfoResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_guest(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
    Query(params): Query<GuestParams>,
) -> Result<Json<GuestInfoResponse>, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let only = |state| GuestInfoResponse { state, info: None };
    let Some(node) = running_node(&vm) else {
        return Ok(Json(only(GuestInfoState::NotRunning)));
    };
    if !has_channel(&vm) {
        return Ok(Json(only(GuestInfoState::NoAgent)));
    }
    let timeout = if params.refresh {
        GUEST_REFRESH_TIMEOUT
    } else {
        GUEST_READ_TIMEOUT
    };
    let op = GuestAgentOp::Info {
        refresh: params.refresh,
    };
    let response = match ask(&state, vm.id, node, op, timeout).await {
        Ok(GuestAgentReply {
            info: Some(response),
            ..
        }) => response,
        Ok(_) => only(GuestInfoState::Unsupported),
        Err(e) => {
            tracing::debug!(vm = %vm.id, error = %e, "cannot read the guest information");
            only(info_state(&e))
        }
    };
    Ok(Json(response))
}

/// 비밀번호 설정·파일 일이 실패한 이유를 API 오류로 바꾼다. 문구에 비밀번호가 들지 않는다.
pub(crate) fn agent_error(vm: &Vm, e: GuestAgentError) -> ApiError {
    match e {
        GuestAgentError::NotRunning => not_running(vm),
        GuestAgentError::NoAgent => no_channel(vm),
        GuestAgentError::Unavailable(why) => ApiError::conflict(
            "guest_agent_unavailable",
            format!("the guest agent of VM {:?} did not answer: {why}", vm.name),
        ),
        GuestAgentError::Invalid(why) => ApiError::bad_request(why),
        GuestAgentError::Unsupported => ApiError::conflict(
            "cluster_upgrading",
            format!(
                "the node running VM {:?} does not support the guest agent yet; upgrade it first",
                vm.name
            ),
        ),
        GuestAgentError::Unreachable(why) => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "node_unreachable",
            format!("the node running VM {:?} did not answer: {why}", vm.name),
        ),
        GuestAgentError::UpdateRefused(why) => {
            let code = match why {
                AgentUpdateRefusal::NoTools => "guest_tools_missing",
                AgentUpdateRefusal::Unsigned(_) => "guest_tools_unsigned",
                AgentUpdateRefusal::NotOrbivisor | AgentUpdateRefusal::Unsupported(_) => {
                    "agent_update_unsupported"
                }
            };
            let hint = match why {
                AgentUpdateRefusal::NotOrbivisor => {
                    "update qemu-guest-agent with the guest's package manager"
                }
                _ => "reinstall the guest tools and restart the VM instead",
            };
            ApiError::conflict(
                code,
                format!(
                    "cannot update the guest agent of VM {:?}: {why}; {hint}",
                    vm.name
                ),
            )
        }
    }
}

pub(crate) fn not_running(vm: &Vm) -> ApiError {
    ApiError::conflict("vm_not_running", format!("VM {:?} is not running", vm.name))
}

pub(crate) fn no_channel(vm: &Vm) -> ApiError {
    ApiError::conflict(
        "guest_agent_unavailable",
        format!(
            "VM {:?} has no guest agent channel; turn on guest_agent and restart the VM",
            vm.name
        ),
    )
}

/// 게스트 사용자 `user`의 비밀번호를 바꾼다(`guest-set-user-password`, 설계 §9). 게스트 안 관리자 권한과 같은 무게라
/// VM 쓰기 권한이 필요하다. 비밀번호는 저장하지 않고 로그·감사(`vm guest password win user X`)·오류에 넣지 않는다.
/// 사용자 이름(1~64바이트, 제어 문자 없음)·비밀번호(1~256바이트)가 맞지 않으면 400, 모든 노드가 `guest-agent`를 알아야
/// 하고(409 `cluster_upgrading`), VM이 돌지 않으면 409 `vm_not_running`, 채널이 없거나 에이전트가 답하지 않으면 409
/// `guest_agent_unavailable`, VM이 도는 노드가 답하지 않으면 503 `node_unreachable`이다.
#[utoipa::path(post, path = "/vms/{key}/guest/password", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    request_body = GuestPasswordRequest,
    responses((status = 200, body = GuestPasswordResponse), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn set_guest_password(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<GuestPasswordRequest>,
) -> Result<Json<GuestPasswordResponse>, ApiError> {
    require_feature(&state.cluster, GUEST_AGENT)?;
    let GuestPasswordRequest { user, password } = req;
    validate_guest_password(&user, &password).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    audit.detail(format!("vm guest password {} user {user}", vm.name));
    let Some(node) = running_node(&vm) else {
        return Err(not_running(&vm));
    };
    if !has_channel(&vm) {
        return Err(no_channel(&vm));
    }
    let op = GuestAgentOp::SetPassword {
        user: user.clone(),
        password,
    };
    ask(&state, vm.id, node, op, GUEST_PASSWORD_TIMEOUT)
        .await
        .map_err(|e| agent_error(&vm, e))?;
    Ok(Json(GuestPasswordResponse { user }))
}

/// 게스트 에이전트를 다시 깐다(계획 96 §7): 자동 설치 상태를 `pending`으로 되돌려 다음 시작 때 도구 CD와 설치 부분을 단다
/// (실행 중이면 다시 켜야 한다). `guest_agent.install`이 아닌 VM은 400, 모든 노드가 `guest-tools`를 알아야 한다(409
/// `cluster_upgrading`). 모든 노드가 `guest-tools-rerun`을 알면 새 다시 깔기 표를 함께 써서 cloud-init 게스트가 같은
/// 인스턴스에서도 설치를 다시 돌게 한다(계획 141). 모르는 노드가 있으면 표 없이 지금처럼이다.
#[utoipa::path(post, path = "/vms/{key}/guest/tools/reinstall", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = orbivisor_types::guest_tools::GuestToolsStatus),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn reinstall_guest_tools(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<orbivisor_types::guest_tools::GuestToolsStatus>, ApiError> {
    use orbivisor_types::guest_tools::{GuestToolsState, GuestToolsStatus};
    require_feature(&state.cluster, orbivisor_types::node::GUEST_TOOLS)?;
    let mut vm = lookup::<VmSpec>(&state.cluster, &key)?;
    audit.detail(format!("vm guest tools reinstall {}", vm.name));
    if !vm.spec.guest_agent.is_some_and(|g| g.install) {
        return Err(ApiError::bad_request(format!(
            "VM {:?} does not install its guest agent; turn on guest_agent.install first",
            vm.name
        )));
    }
    let rerun = crate::cluster::missing_feature(&state.cluster, GUEST_TOOLS_RERUN)?.is_empty();
    let pending = GuestToolsStatus {
        state: GuestToolsState::Pending,
        since: crate::backups::now(),
        reinstall: rerun.then(reinstall_token),
        ..Default::default()
    };
    loop {
        let mut status = vm.status.clone();
        status.guest_tools = Some(pending.clone());
        match state
            .cluster
            .update_status_checked::<VmSpec>(vm.id, vm.revision, &status)
            .await
        {
            Ok(_) => return Ok(Json(pending)),
            Err(orbivisor_cluster::ClusterError::Rejected(
                orbivisor_cluster::types::Rejection::RevisionMismatch { .. },
            )) => {
                vm = lookup::<VmSpec>(&state.cluster, &vm.id.to_string())?;
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// 새 다시 깔기 표(계획 141): 무작위 8바이트의 16진 소문자 16자
fn reinstall_token() -> String {
    let mut buf = [0u8; orbivisor_types::guest_tools::REINSTALL_TOKEN_LEN / 2];
    getrandom::fill(&mut buf).expect("system random source");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// 게스트가 알린 판을 기록·작업 문구에 넣을 꼴로(보이는 ASCII만, 64자까지)
fn shown_version(v: Option<&str>) -> String {
    match v {
        Some(v) => v.chars().filter(char::is_ascii_graphic).take(64).collect(),
        None => "?".into(),
    }
}

/// VM이 도는 노드 `node`가 지난번에 확인한 보안 공지(계획 199). 그 노드에 없으면 None
pub(crate) async fn guest_patch_report(
    state: &AppState,
    vm: uuid::Uuid,
    node: uuid::Uuid,
) -> Result<Option<orbivisor_types::os_patch::OsPatchReport>, GuestAgentError> {
    let reply = Box::pin(ask(
        state,
        vm,
        node,
        GuestAgentOp::OsPatches,
        AGENT_UPDATE_CHECK_TIMEOUT,
    ))
    .await?;
    Ok(reply.os_patches)
}

/// VM이 도는 노드 `node`에 에이전트 업데이트(`dry_run`이면 미리 보기)를 보낸다(계획 140).
async fn agent_update(
    state: &AppState,
    vm: uuid::Uuid,
    node: uuid::Uuid,
    dry_run: bool,
) -> Result<AgentUpdate, GuestAgentError> {
    let timeout = if dry_run {
        AGENT_UPDATE_CHECK_TIMEOUT
    } else {
        AGENT_UPDATE_TIMEOUT
    };
    let reply = Box::pin(ask(
        state,
        vm,
        node,
        GuestAgentOp::UpdateAgent { dry_run },
        timeout,
    ))
    .await?;
    reply.update.ok_or(GuestAgentError::Unsupported)
}

/// 켜진 VM의 Orbivisor 게스트 에이전트를 VM이 도는 노드의 도구 ISO 판으로 바꾼다(계획 140 — 다시 켜지 않음). 그 노드가
/// ISO의 서명 배치(`SHA256SUMS`·`SHA256SUMS.sig`·바이너리)를 게스트의 고정 디렉터리에 쓰고 `orbivisor-update`를 부르면, 에이전트가
/// 박힌 릴리스 키로 확인해 바꾸고 다시 시작한다. 먼저 할 수 있는지 보고 Task(`vm-guest-agent-update`)를 만든다. 권한은 다시
/// 깔기와 같고 감사에 남는다(`vm guest tools update <vm> <옛 판> → <새 판>`). 모든 노드가 `guest-agent-update`를 알아야 하고
/// (409 `cluster_upgrading`), VM이 돌지 않으면 409 `vm_not_running`, 채널이 없거나 에이전트가 답하지 않으면 409
/// `guest_agent_unavailable`, 그 노드에 도구 ISO가 없으면 409 `guest_tools_missing`, 서명이 없으면 409 `guest_tools_unsigned`,
/// qemu-ga·키 없는 에이전트·정책이 막은 에이전트·Linux가 아니면 409 `agent_update_unsupported`(다시 깔기 + 다시 시작을 쓴다),
/// 노드가 답하지 않으면 503 `node_unreachable`이다.
#[utoipa::path(post, path = "/vms/{key}/guest/tools/update", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 202, body = Task), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn update_guest_tools(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, GUEST_AGENT_UPDATE)?;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    audit.detail(format!("vm guest tools update {}", vm.name));
    let Some(node) = running_node(&vm) else {
        return Err(not_running(&vm));
    };
    if !has_channel(&vm) {
        return Err(no_channel(&vm));
    }
    // 에이전트를 다시 시작하면 하던 패치의 결과를 잃는다.
    crate::snapshots::check_no_snapshot_task(&state, &vm)?;
    let plan = agent_update(&state, vm.id, node, true)
        .await
        .map_err(|e| agent_error(&vm, e))?;
    audit.detail(format!(
        "vm guest tools update {} {} → {}",
        vm.name,
        shown_version(plan.from.as_deref()),
        shown_version(plan.to.as_deref())
    ));
    let task = crate::tasks::create_task(
        &state.cluster,
        TaskOp::VmGuestAgentUpdate,
        vm.id,
        state.node,
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 에이전트 업데이트 Task(계획 140): VM이 도는 노드에 업데이트를 보내고, 끝나면 옛 판 → 새 판을 결과 문구로 남긴다. 자동
/// 설치 상태(`guest_tools`)가 있으면 그 판도 새 판으로 고친다.
pub(crate) async fn run_agent_update(
    state: &AppState,
    vm: uuid::Uuid,
) -> Result<Option<String>, String> {
    let current = state
        .cluster
        .get::<VmSpec>(vm)
        .map_err(|e| e.to_string())?
        .ok_or("the VM was deleted")?;
    let node =
        running_node(&current).ok_or_else(|| format!("VM {:?} is not running", current.name))?;
    let done = agent_update(state, vm, node, false).await.map_err(|e| {
        format!(
            "cannot update the guest agent of VM {:?}: {e}",
            current.name
        )
    })?;
    if let Some(to) = &done.to {
        let mut v = current;
        while let Some(tools) = v.status.guest_tools.as_mut() {
            tools.version = Some(to.clone());
            match state
                .cluster
                .update_status_checked::<VmSpec>(v.id, v.revision, &v.status)
                .await
            {
                Ok(_) => break,
                Err(orbivisor_cluster::ClusterError::Rejected(
                    orbivisor_cluster::types::Rejection::RevisionMismatch { .. },
                )) => match state.cluster.get::<VmSpec>(vm) {
                    Ok(Some(fresh)) => v = fresh,
                    _ => break,
                },
                Err(e) => {
                    tracing::warn!(%vm, error = %e, "cannot record the updated agent version");
                    break;
                }
            }
        }
    }
    Ok(Some(format!(
        "guest agent {} → {}",
        shown_version(done.from.as_deref()),
        shown_version(done.to.as_deref())
    )))
}

/// 노드마다 가진 게스트 도구 ISO(계획 96 §7): 판과 SHA-256, 없으면 `null`.
#[utoipa::path(get, path = "/guest-tools", tag = "nodes",
    responses((status = 200, body = Vec<NodeGuestToolsRow>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_guest_tools(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
) -> Result<Json<Vec<NodeGuestToolsRow>>, ApiError> {
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let mut rows: Vec<NodeGuestToolsRow> = nodes
        .into_iter()
        .filter(|n| !n.spec.witness)
        .map(|n| NodeGuestToolsRow {
            node: n.name,
            tools: n.status.guest_tools,
        })
        .collect();
    rows.sort_by(|a, b| a.node.cmp(&b.node));
    Ok(Json(rows))
}

/// [`list_guest_tools`]의 줄
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NodeGuestToolsRow {
    pub node: String,
    pub tools: Option<orbivisor_types::guest_tools::NodeGuestTools>,
}

/// 실행 중인 VM의 게스트 에이전트가 되돌려 쓰기에 허락하는 것과 VM이 도는 노드. VM이 돌지 않으면 409 `vm_not_running`,
/// 채널이 없거나 에이전트가 답하지 않으면 409 `guest_agent_unavailable`, 그 노드가 답하지 않으면 503 `node_unreachable`.
pub(crate) async fn vm_restore_caps(
    state: &AppState,
    vm: &Vm,
) -> Result<(uuid::Uuid, GuestRestoreCaps), ApiError> {
    let Some(node) = running_node(vm) else {
        return Err(not_running(vm));
    };
    if !has_channel(vm) {
        return Err(no_channel(vm));
    }
    match guest_file(state, vm.id, node, GuestFileOp::Caps).await {
        Ok(GuestFileAnswer::Caps { caps }) => Ok((node, caps)),
        Ok(other) => Err(ApiError::internal(format!(
            "unexpected guest agent answer {other:?}"
        ))),
        Err(e) => Err(agent_error(vm, e)),
    }
}

/// VM의 게스트 에이전트가 파일 되돌려 쓰기(계획 69 §12)에 허락하는 것: OS 갈래, 파일 쓰기(`guest-file-*`), 디렉터리
/// 만들기·덮어쓰기(`guest-exec`), 못 하는 까닭(RHEL·Rocky 에이전트는 기본으로 막는다). 웹은 "VM으로 복원" 대화상자를 열 때
/// 미리 보인다. 모든 노드가 `file-restore`를 알아야 하고(409 `cluster_upgrading`), VM이 돌지 않으면 409 `vm_not_running`,
/// 채널이 없거나 에이전트가 답하지 않으면 409 `guest_agent_unavailable`, VM이 도는 노드가 답하지 않으면 503
/// `node_unreachable`이다.
#[utoipa::path(get, path = "/vms/{key}/guest/restore-caps", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = GuestRestoreCaps), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn restore_caps(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<GuestRestoreCaps>, ApiError> {
    require_feature(&state.cluster, FILE_RESTORE)?;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let (_, caps) = vm_restore_caps(&state, &vm).await?;
    Ok(Json(caps))
}

/// 에이전트로 적용(계획 128 §6)이 막힘: 409 `guest_apply_refused`(까닭 — 웹은 콘솔 안내를 함께 보인다)
fn apply_refused(vm: &Vm, why: &str) -> ApiError {
    ApiError::conflict(
        "guest_apply_refused",
        format!(
            "the guest agent of VM {:?} did not re-apply the address: {why}; reconfigure the network from the console",
            vm.name
        ),
    )
}

/// NIC `nic`(순번 `index`)의 IPAM 주소로 게스트에 보낼 요청: IPv4 서브넷이 DHCP면 갱신, 아니면 정적 주소·게이트웨이(cloud-init과
/// 같은 규칙 — [`NetworkSpec::advertised_gateway`])·DNS. 라우터에 붙은 네트워크의 `ipv6_mode` 서브넷 주소는 RA가 주므로 넣지 않는다.
fn net_apply_request(
    state: &AppState,
    index: usize,
    nic: &orbivisor_types::vm::NicSpec,
) -> Result<NetApplyRequest, ApiError> {
    let (_, networks) = state.cluster.list::<NetworkSpec>()?;
    let net = networks
        .iter()
        .find(|n| n.name == nic.network && crate::ipam::managed(&n.spec))
        .filter(|_| !nic.ips.is_empty())
        .ok_or_else(|| {
            ApiError::bad_request(format!(
                "NIC {index} has no address from a subnet (network {:?})",
                nic.network
            ))
        })?;
    let mac = nic
        .mac
        .ok_or_else(|| ApiError::bad_request(format!("NIC {index} has no MAC address yet")))?;
    let (_, routers) = state.cluster.list::<RouterSpec>()?;
    let routed = net.spec.is_provider()
        || routers
            .iter()
            .any(|r| r.spec.interfaces.iter().any(|i| i.network == net.name));
    let mut req = NetApplyRequest {
        mac: mac.to_string(),
        dhcp: false,
        addresses: Vec::new(),
        gateways: Vec::new(),
        dns: Vec::new(),
    };
    for ip in nic.ips.iter().map(|ip| ip.to_canonical()) {
        let Some(subnet) = orbivisor_types::ipam::nic_subnet(&net.spec, ip) else {
            continue;
        };
        if ip.is_ipv4() && net.spec.subnet_dhcp(subnet) {
            req.dhcp = true;
            continue;
        }
        if !ip.is_ipv4() && routed && subnet.ipv6_mode.is_some() {
            continue;
        }
        req.addresses.push(format!("{ip}/{}", subnet.cidr.prefix));
        req.gateways
            .extend(net.spec.advertised_gateway(subnet, routed));
        for d in &subnet.dns_servers {
            if !req.dns.contains(d)
                && req.dns.len() < orbivisor_types::guest_net::MAX_NET_APPLY_ITEMS
            {
                req.dns.push(*d);
            }
        }
    }
    req.validate().map_err(|e| {
        ApiError::bad_request(format!(
            "NIC {index}: nothing to re-apply in the guest ({e})"
        ))
    })?;
    Ok(req)
}

/// 켜진 VM의 NIC `index` 주소를 게스트 안에서 다시 올린다(계획 128 §6 — "에이전트로 적용"). 서버가 고른 정해진 일만 한다:
/// Orbivisor 에이전트가 `orbivisor-net-apply`를 알리면 그것(IPAM 주소·서브넷으로 만든 요청), 아니면 에이전트가 `guest-exec`를
/// 열어 둔 때만 정해진 argv([`exec_plan`] — 게스트가 알린 인터페이스 이름은 [`valid_ifname`]으로 거름). 사용자 글은 받지 않는다.
/// 권한은 VM 설정 바꾸기(`vm.config`)와 같고 감사에 남는다. 모든 노드가 `live-nic-ip`를 알아야 하고(409 `cluster_upgrading`), 없는
/// NIC는 404, 주소를 관리하지 않는 NIC는 400, VM이 돌지 않으면 409 `vm_not_running`, 채널이 없거나 에이전트가 답하지 않으면 409
/// `guest_agent_unavailable`, 게스트가 거절·실패하면 409 `guest_apply_refused`(까닭), 노드가 답하지 않으면 503 `node_unreachable`.
#[utoipa::path(post, path = "/vms/{key}/nics/{index}/guest-apply", tag = "vms",
    params(("key" = String, Path, description = "id or name"), ("index" = usize, Path, description = "NIC index")),
    responses((status = 200, body = GuestApplyResponse), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn guest_apply(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path((key, index)): Path<(String, usize)>,
) -> Result<Json<GuestApplyResponse>, ApiError> {
    require_feature(&state.cluster, LIVE_NIC_IP)?;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    audit.detail(format!("vm nic apply {} nic{index}", vm.name));
    let nic = vm
        .spec
        .nics
        .get(index)
        .ok_or_else(|| ApiError::not_found(format!("VM {:?} has no NIC {index}", vm.name)))?;
    let request = net_apply_request(&state, index, nic)?;
    let (node, caps) = vm_restore_caps(&state, &vm).await?;
    let done = |via: &str, method: String, persistent: bool, commands: Vec<String>| {
        audit.detail(format!(
            "vm nic apply {} nic{index} via {via} {method}",
            vm.name
        ));
        Json(GuestApplyResponse {
            via: via.into(),
            method,
            persistent,
            commands,
        })
    };
    if caps.net_apply {
        let op = GuestFileOp::NetApply { request };
        return match guest_file(&state, vm.id, node, op).await {
            Ok(GuestFileAnswer::NetApplied { method, persistent }) => {
                Ok(done("orbivisor-agent", method, persistent, Vec::new()))
            }
            Ok(GuestFileAnswer::Refused { message }) => Err(apply_refused(&vm, &message)),
            Ok(other) => Err(ApiError::internal(format!(
                "unexpected guest agent answer {other:?}"
            ))),
            Err(e) => Err(agent_error(&vm, e)),
        };
    }
    if !caps.exec {
        return Err(apply_refused(
            &vm,
            caps.reason
                .as_deref()
                .unwrap_or("the guest agent allows neither orbivisor-net-apply nor guest-exec"),
        ));
    }
    // 인터페이스 이름은 게스트가 알린 값(MAC으로 찾음)이다 — 믿지 않고 거른다.
    let mac = nic.mac.map(|m| m.to_string()).unwrap_or_default();
    let name = cached_info(&state, &vm)
        .await
        .and_then(|info| {
            info.interfaces.into_iter().find(|g| {
                g.mac
                    .as_deref()
                    .is_some_and(|m| m.eq_ignore_ascii_case(&mac))
            })
        })
        .map(|g| g.name)
        .filter(|n| valid_ifname(caps.os, n))
        .ok_or_else(|| {
            apply_refused(
                &vm,
                "the guest agent did not report this NIC (by MAC) with a usable name",
            )
        })?;
    let plan = exec_plan(caps.os, &name, &request);
    if plan.is_empty() {
        return Err(apply_refused(
            &vm,
            "there is no fixed command for this guest and address mode",
        ));
    }
    let mut errors = Vec::new();
    'plan: for steps in plan {
        for argv in &steps {
            let op = GuestFileOp::Exec {
                path: argv[0].clone(),
                args: argv[1..].to_vec(),
            };
            match guest_file(&state, vm.id, node, op).await {
                Ok(GuestFileAnswer::Exited { code: 0, .. }) => {}
                Ok(GuestFileAnswer::Exited { code, stderr }) => {
                    errors.push(format!("{} exited with {code}: {stderr}", argv[0]));
                    continue 'plan;
                }
                Ok(GuestFileAnswer::Refused { message }) => {
                    errors.push(format!("{}: {message}", argv[0]));
                    continue 'plan;
                }
                Ok(other) => {
                    return Err(ApiError::internal(format!(
                        "unexpected guest agent answer {other:?}"
                    )));
                }
                Err(e) => return Err(agent_error(&vm, e)),
            }
        }
        let method = steps[0][0]
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .trim_end_matches(".exe")
            .to_string();
        let commands = steps.iter().map(|a| a.join(" ")).collect();
        // DHCP 갱신과 Windows `netsh`는 게스트 설정에 남고, Linux 정적(`nmcli device modify`)은 이번 켜짐에만이다.
        let persistent = request.dhcp || caps.os == GuestOsKind::Windows;
        return Ok(done("guest-exec", method, persistent, commands));
    }
    Err(apply_refused(&vm, &errors.join("; ")))
}

/// 노드 `node`가 꺼진 디스크에 게스트 에이전트를 넣을 수 있는지(계획 96-8): 도우미 이미지와 도구 ISO가 있어야 한다.
pub(crate) fn check_can_inject(state: &AppState, node: uuid::Uuid) -> Result<(), ApiError> {
    let node = state
        .cluster
        .get::<NodeSpec>(node)?
        .ok_or_else(|| ApiError::conflict("node_offline", "the node of the disk is gone"))?;
    if node.status.file_restore.is_none() {
        return Err(ApiError::conflict(
            "file_restore_unavailable",
            format!(
                "node {:?} has no file restore helper image, which is needed to add the guest tools",
                node.name
            ),
        ));
    }
    if node.status.guest_tools.is_none() {
        return Err(ApiError::conflict(
            "guest_tools_missing",
            format!("node {:?} has no guest tools ISO", node.name),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_become_states_or_api_errors() {
        assert_eq!(
            info_state(&GuestAgentError::Unsupported),
            GuestInfoState::Unsupported
        );
        assert_eq!(
            info_state(&GuestAgentError::Unreachable("timed out".into())),
            GuestInfoState::Unreachable
        );
        assert_eq!(
            info_state(&GuestAgentError::NoAgent),
            GuestInfoState::NoAgent
        );
        let spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt", "nics": [],
        }))
        .unwrap();
        let vm: Vm = orbivisor_types::resource::Resource::new("win", spec);
        let e = agent_error(&vm, GuestAgentError::Unavailable("timed out".into()));
        assert_eq!(
            (e.status, e.code),
            (StatusCode::CONFLICT, "guest_agent_unavailable")
        );
        let e = agent_error(&vm, GuestAgentError::Invalid("bad user".into()));
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        let e = agent_error(&vm, GuestAgentError::Unreachable("offline".into()));
        assert_eq!(e.status, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn the_password_never_shows_in_debug_output() {
        let req = GuestPasswordRequest {
            user: "Administrator".into(),
            password: "hunter2".into(),
        };
        let shown = format!("{req:?}");
        assert!(
            shown.contains("Administrator") && !shown.contains("hunter2"),
            "{shown}"
        );
    }
}
