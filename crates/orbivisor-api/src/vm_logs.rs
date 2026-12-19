//! VM 로그 읽기(계획 138-2): `GET /vms/{key}/logs` — QEMU 오류 출력과 직렬 콘솔 기록(이번·지난 실행)의 끝. VM이 이 노드에
//! 있으면 하이퍼바이저가 읽고, 다른 노드면 노드 사이 RPC `ReadVmLog`로 묻는다. 권한은 `vm.console`(직렬 콘솔 글은 콘솔
//! 화면과 같은 내용 — authz_routes), 감사 `vm.logs.read`(종류만, 글은 넣지 않음). 보내는 글은 줄마다 비밀 같은 값을 가린다.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Extension;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::types::NodeId;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::log_mask::{MASK, mask_secrets};
use orbivisor_types::node::{NodeSpec, VM_SERIAL_LOG};
use orbivisor_types::vm::{MachineType, VmSpec};
use orbivisor_types::vm_log::{
    DEFAULT_TAIL_BYTES, MAX_TAIL_BYTES, VmLogKind, VmLogQuery, VmLogTail,
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::ai::tools::dispatch::AiCallTag;
use crate::auth::Principal;
use crate::error::{ApiError, Json, Query};
use crate::resources::lookup;
use crate::state::AppState;

/// 다른 노드에서 읽는 한도
const PEER_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// 같은 사용자·VM·종류의 읽기를 다시 감사에 적기까지(따라 보기는 처음 한 번 — 설계 §보안)
const AUDIT_AGAIN_AFTER: Duration = Duration::from_secs(5 * 60);
/// 속도 제한·감사 기억의 최대 항목(넘으면 지난 것을 비운다)
const MAX_REMEMBERED: usize = 10_000;

/// 읽을 로그와 끝 크기
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct VmLogParams {
    /// 로그 종류(기본 `qemu`)
    #[serde(default)]
    pub kind: Option<VmLogKind>,
    /// 끝에서 읽을 바이트(기본 64 KiB, 1~1048576)
    #[serde(default)]
    pub tail_bytes: Option<u64>,
}

/// VM 로그의 끝
#[derive(Debug, Serialize, ToSchema)]
pub struct VmLogResponse {
    pub kind: VmLogKind,
    /// 파일이 있다(VM을 이 판에서 켠 적이 없거나 직렬 포트가 없으면 거짓).
    pub exists: bool,
    /// 끝 글(비밀 같은 값은 `••••`). 앞을 잘랐으면 첫 줄 조각은 뺐다.
    pub text: String,
    /// 파일 전체 크기(바이트)
    pub size: u64,
    /// 앞을 잘랐다.
    pub truncated: bool,
    /// 직렬 콘솔을 기록하는 VM이다(virt 보드의 PL011이 있고 암호화·기밀 VM이 아님). 거짓이면 직렬 콘솔 기록이 없다.
    pub serial_port: bool,
    /// 로그가 있는 노드(VM이 놓인 노드). 아직 어느 노드에도 놓이지 않았으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<Uuid>,
}

#[utoipa::path(get, path = "/vms/{key}/logs", tag = "vms",
    params(("key" = String, Path, description = "id or name"), VmLogParams),
    responses((status = 200, body = VmLogResponse), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn get_vm_logs(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    crate::limit::ClientIp(ip): crate::limit::ClientIp,
    Path(key): Path<String>,
    Query(params): Query<VmLogParams>,
    ai: Option<Extension<AiCallTag>>,
) -> Result<Json<VmLogResponse>, ApiError> {
    let started = Instant::now();
    let kind = params.kind.unwrap_or(VmLogKind::Qemu);
    let tail_bytes = params.tail_bytes.unwrap_or(DEFAULT_TAIL_BYTES);
    if !(1..=MAX_TAIL_BYTES).contains(&tail_bytes) {
        return Err(ApiError::bad_request(format!(
            "tail_bytes must be between 1 and {MAX_TAIL_BYTES}"
        )));
    }
    state.log_reads.check(principal.user)?;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let node = vm.status.node.or(vm.spec.node);
    let tail = match node {
        None => VmLogTail::default(),
        Some(node) => read(&state, vm.id, node, kind, tail_bytes).await?,
    };
    // 도우미가 읽은 것은 늘 적는다(대화와 잇는다 — 계획 138-4).
    if ai.is_some() || first_read(principal.user, vm.id, kind, Instant::now()) {
        crate::audit::record_action(
            &state,
            &principal,
            ip,
            "vm.logs.read".into(),
            Some(AuditTarget {
                kind: "vms".into(),
                key: vm.id.to_string(),
            }),
            format!("/vms/{}/logs", vm.id),
            200,
            started,
            format!(
                "vm={} kind={}{}",
                vm.name,
                kind.as_str(),
                crate::audit::via_assistant(ai.as_ref())
            ),
        );
    }
    Ok(Json(VmLogResponse {
        kind,
        exists: tail.exists,
        text: mask_text(&tail.text),
        size: tail.size,
        truncated: tail.truncated,
        // 직렬 콘솔을 기록하는 VM(계획 138-2): virt 보드이고 암호화·기밀 VM이 아니다(드라이버가 그런 VM은 기록하지 않는다).
        serial_port: vm.spec.machine == MachineType::Virt
            && vm.spec.encryption.is_none()
            && vm.spec.confidential.is_none(),
        node,
    }))
}

/// 노드 `node`에 있는 VM `vm`의 로그 끝: 이 노드면 하이퍼바이저, 아니면 `ReadVmLog`.
pub(crate) async fn read(
    state: &AppState,
    vm: Uuid,
    node: Uuid,
    kind: VmLogKind,
    tail_bytes: u64,
) -> Result<VmLogTail, ApiError> {
    if node == state.node {
        return state
            .hv
            .read_log(vm, kind, tail_bytes)
            .await
            .map_err(ApiError::internal);
    }
    let unreachable = |why: &str| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "node_unreachable",
            format!("cannot reach the node that holds the VM logs: {why}"),
        )
    };
    let too_old = || {
        ApiError::conflict(
            "node_too_old",
            "the node that holds the VM logs runs an older version that cannot serve them",
        )
    };
    let spec = state
        .cluster
        .get::<NodeSpec>(node)
        .map_err(ApiError::internal)?
        .ok_or_else(|| unreachable("the node is not in the cluster"))?;
    if !spec.status.features.iter().any(|f| f == VM_SERIAL_LOG) {
        return Err(too_old());
    }
    if !spec.status.online {
        return Err(unreachable("the node is offline"));
    }
    let peers = state
        .peers
        .as_ref()
        .ok_or_else(|| unreachable("no node-to-node connection"))?;
    let addr = state
        .cluster
        .members()
        .addr(NodeId(node))
        .map(str::to_string)
        .ok_or_else(|| unreachable("not a cluster member"))?;
    let query = VmLogQuery {
        vm,
        kind,
        tail_bytes,
    };
    match peers
        .read_vm_log(NodeId(node), &addr, query, PEER_READ_TIMEOUT)
        .await
    {
        Ok(Some(tail)) => Ok(tail),
        Ok(None) => Err(too_old()),
        Err(s) => Err(unreachable(s.message())),
    }
}

/// 같은 사용자·VM·종류의 읽기를 [`AUDIT_AGAIN_AFTER`] 안에 처음 하는지(따라 보기의 되풀이는 감사에 적지 않는다)
fn first_read(user: Uuid, vm: Uuid, kind: VmLogKind, now: Instant) -> bool {
    type Seen = HashMap<(Uuid, Uuid, VmLogKind), Instant>;
    static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
    let mut guard = SEEN.lock().unwrap();
    let seen = guard.get_or_insert_with(HashMap::new);
    if seen.len() > MAX_REMEMBERED {
        seen.retain(|_, at| now.duration_since(*at) < AUDIT_AGAIN_AFTER);
    }
    match seen.get(&(user, vm, kind)) {
        Some(at) if now.duration_since(*at) < AUDIT_AGAIN_AFTER => false,
        _ => {
            seen.insert((user, vm, kind), now);
            true
        }
    }
}

/// 글 전체를 줄마다 공용 가리기([`mask_secrets`])로 가린다. 파일 글이라 여러 줄에 걸친 PEM 개인 키 덩어리
/// (`-----BEGIN … PRIVATE KEY-----` ~ `-----END … PRIVATE KEY-----`)는 머리·꼬리 줄만 남기고 몸통 줄을 가린다. 끝만 읽어 머리 줄이 잘려 나갔으면(첫 표가 꼬리) 처음부터 꼬리까지 가린다.
pub(crate) fn mask_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_key = text
        .lines()
        .find(|l| {
            l.contains("PRIVATE KEY-----") && (l.contains("-----BEGIN") || l.contains("-----END"))
        })
        .is_some_and(|l| l.contains("-----END"));
    for line in text.split_inclusive('\n') {
        let (body, end) = match line.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (line, ""),
        };
        let is_private = body.contains("PRIVATE KEY-----");
        if in_key {
            if body.contains("-----END") && is_private {
                in_key = false;
                out.push_str(body);
            } else {
                out.push_str(MASK);
            }
        } else if body.contains("-----BEGIN") && is_private {
            in_key = true;
            out.push_str(body);
        } else {
            out.push_str(&mask_secrets(body));
        }
        out.push_str(end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_each_line_with_the_shared_rules() {
        let key = format!("AQ{}==", "B".repeat(38));
        assert_eq!(
            mask_text(&format!("ok\nlogin password=hunter2\nkey {key}\n")),
            "ok\nlogin password=••••\nkey ••••\n"
        );
    }

    #[test]
    fn masks_private_key_blocks_but_keeps_other_lines() {
        let text = "before\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\nAAAA\n-----END OPENSSH PRIVATE KEY-----\nafter token=t\n-----BEGIN CERTIFICATE-----\nMIIB\n";
        assert_eq!(
            mask_text(text),
            "before\n-----BEGIN OPENSSH PRIVATE KEY-----\n••••\n••••\n-----END OPENSSH PRIVATE KEY-----\nafter token=••••\n-----BEGIN CERTIFICATE-----\nMIIB\n"
        );
        assert_eq!(mask_text("no newline"), "no newline");
        // 끝만 읽어 머리 줄이 잘렸어도 몸통은 가린다.
        assert_eq!(
            mask_text("AAAA\nBBBB\n-----END RSA PRIVATE KEY-----\nok\n"),
            "••••\n••••\n-----END RSA PRIVATE KEY-----\nok\n"
        );
    }

    #[test]
    fn audits_a_follow_once() {
        let (user, vm) = (Uuid::now_v7(), Uuid::now_v7());
        let t0 = Instant::now();
        assert!(first_read(user, vm, VmLogKind::Serial, t0));
        assert!(!first_read(
            user,
            vm,
            VmLogKind::Serial,
            t0 + Duration::from_secs(2)
        ));
        assert!(first_read(user, vm, VmLogKind::Qemu, t0));
        assert!(first_read(
            user,
            vm,
            VmLogKind::Serial,
            t0 + AUDIT_AGAIN_AFTER
        ));
    }
}
