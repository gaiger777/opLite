//! VM 로그 읽기(계획 138-2): `GET /vms/{key}/logs` — QEMU 오류 출력과 직렬 콘솔 기록(이번·지난 실행)의 끝. VM이 이 노드에
//! 있으면 하이퍼바이저가 읽고, 다른 노드면 노드 사이 RPC `ReadVmLog`로 묻는다. 권한은 `vm.console`(직렬 콘솔 글은 콘솔
//! 화면과 같은 내용 — authz_routes), 감사 `vm.logs.read`(종류만, 글은 넣지 않음). 보내는 글은 줄마다 비밀 같은 값을 가린다.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::types::NodeId;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::node::{NodeSpec, VM_SERIAL_LOG};
use orbivisor_types::vm::{MachineType, VmSpec};
use orbivisor_types::vm_log::{
    DEFAULT_TAIL_BYTES, MAX_TAIL_BYTES, VmLogKind, VmLogQuery, VmLogTail,
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::Principal;
use crate::error::{ApiError, Json, Query};
use crate::resources::lookup;
use crate::state::AppState;

/// 다른 노드에서 읽는 한도
const PEER_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// 사용자마다 1초에 읽을 수 있는 수(따라 보기 2초 주기 여럿을 견딘다 — 설계 §보안)
const READS_PER_SECOND: u32 = 5;
/// 같은 사용자·VM·종류의 읽기를 다시 감사에 적기까지(따라 보기는 처음 한 번 — 설계 §보안)
const AUDIT_AGAIN_AFTER: Duration = Duration::from_secs(5 * 60);
/// 속도 제한·감사 기억의 최대 항목(넘으면 지난 것을 비운다)
const MAX_REMEMBERED: usize = 10_000;
/// 가린 값 자리
const MASK: &str = "••••";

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
    /// VM에 직렬 포트가 있다(virt 보드의 PL011). 없으면 직렬 콘솔 기록이 없다.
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
) -> Result<Json<VmLogResponse>, ApiError> {
    let started = Instant::now();
    let kind = params.kind.unwrap_or(VmLogKind::Qemu);
    let tail_bytes = params.tail_bytes.unwrap_or(DEFAULT_TAIL_BYTES);
    if !(1..=MAX_TAIL_BYTES).contains(&tail_bytes) {
        return Err(ApiError::bad_request(format!(
            "tail_bytes must be between 1 and {MAX_TAIL_BYTES}"
        )));
    }
    if !allow_read(principal.user, Instant::now()) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many log reads; try again in a second",
        ));
    }
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let node = vm.status.node.or(vm.spec.node);
    let tail = match node {
        None => VmLogTail::default(),
        Some(node) => read(&state, vm.id, node, kind, tail_bytes).await?,
    };
    if first_read(principal.user, vm.id, kind, Instant::now()) {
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
            format!("vm={} kind={}", vm.name, kind.as_str()),
        );
    }
    Ok(Json(VmLogResponse {
        kind,
        exists: tail.exists,
        text: mask_text(&tail.text),
        size: tail.size,
        truncated: tail.truncated,
        serial_port: vm.spec.machine == MachineType::Virt,
        node,
    }))
}

/// 노드 `node`에 있는 VM `vm`의 로그 끝: 이 노드면 하이퍼바이저, 아니면 `ReadVmLog`.
async fn read(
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

/// 사용자 `user`의 읽기를 1초 칸마다 [`READS_PER_SECOND`]번까지 받는다.
fn allow_read(user: Uuid, now: Instant) -> bool {
    static READS: Mutex<Option<HashMap<Uuid, (Instant, u32)>>> = Mutex::new(None);
    let mut guard = READS.lock().unwrap();
    let reads = guard.get_or_insert_with(HashMap::new);
    if reads.len() > MAX_REMEMBERED {
        reads.retain(|_, (at, _)| now.duration_since(*at) < Duration::from_secs(1));
    }
    let slot = reads.entry(user).or_insert((now, 0));
    if now.duration_since(slot.0) >= Duration::from_secs(1) {
        *slot = (now, 0);
    }
    slot.1 += 1;
    slot.1 <= READS_PER_SECOND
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

// TODO(138 merge): 138-1 mask와 합치기 — 아래 가리기는 138-1(노드 로그)이 따로 만드는 공용 가리기와 같은 규칙(설계 §보안)이다.

/// 값을 가리는 열쇠 말(소문자). 뒤에 `=`·`:`(따옴표·빈칸 허용)가 오면 그 값을 가린다.
const SECRET_KEYS: &[&str] = &[
    "password", "passwd", "token", "secret", "api_key", "api-key", "apikey",
];

/// 글 전체를 줄마다 가린다. PEM 개인 키 덩어리(`-----BEGIN … PRIVATE KEY-----` ~ `-----END … PRIVATE KEY-----`)는 머리·꼬리
/// 줄만 남기고 몸통 줄을 가린다. 끝만 읽어 머리 줄이 잘려 나갔으면(첫 표가 꼬리) 처음부터 꼬리까지 가린다.
fn mask_text(text: &str) -> String {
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
            out.push_str(&mask_line(body));
        }
        out.push_str(end);
    }
    out
}

/// 한 줄의 비밀 같은 값을 `••••`로 바꾼다: [`SECRET_KEYS`] 뒤의 값, `Authorization:` 뒤 줄 끝까지, cephx 키
/// (`AQ` + base64 38자 + `==`).
fn mask_line(line: &str) -> Cow<'_, str> {
    let lower = line.to_ascii_lowercase();
    let bytes = line.as_bytes();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let skip = |mut j: usize, set: &[u8]| {
        while j < bytes.len() && set.contains(&bytes[j]) {
            j += 1;
        }
        j
    };
    for key in SECRET_KEYS.iter().copied().chain(["authorization"]) {
        for (at, _) in lower.match_indices(key) {
            let mut j = skip(at + key.len(), b"\"' \t");
            if j >= bytes.len() || !matches!(bytes[j], b'=' | b':') {
                continue;
            }
            j = skip(j + 1, b" \t");
            if key == "authorization" {
                ranges.push((j, bytes.len()));
                continue;
            }
            let quote = bytes.get(j).copied().filter(|b| matches!(b, b'"' | b'\''));
            if quote.is_some() {
                j += 1;
            }
            let end = (j..bytes.len())
                .find(|&k| match quote {
                    Some(q) => bytes[k] == q,
                    None => matches!(
                        bytes[k],
                        b' ' | b'\t' | b',' | b';' | b'&' | b'"' | b'\'' | b'}' | b')'
                    ),
                })
                .unwrap_or(bytes.len());
            ranges.push((j, end));
        }
    }
    // cephx 키: `AQ` + [A-Za-z0-9+/] 38자 + `==`
    let b64 = |b: u8| b.is_ascii_alphanumeric() || b == b'+' || b == b'/';
    for (at, _) in line.match_indices("AQ") {
        let end = at + 42;
        if end <= bytes.len()
            && bytes[at + 2..at + 40].iter().all(|b| b64(*b))
            && &bytes[at + 40..end] == b"=="
        {
            ranges.push((at, end));
        }
    }
    ranges.retain(|(s, e)| s < e);
    if ranges.is_empty() {
        return Cow::Borrowed(line);
    }
    ranges.sort_unstable();
    let mut out = String::with_capacity(line.len());
    let mut copied = 0;
    for (start, end) in ranges {
        if end <= copied {
            continue;
        }
        let start = start.max(copied);
        out.push_str(&line[copied..start]);
        out.push_str(MASK);
        copied = end;
    }
    out.push_str(&line[copied..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_values_after_secret_keys() {
        for (line, want) in [
            ("login password=hunter2 ok", "login password=•••• ok"),
            ("PASSWD: s3cr3t", "PASSWD: ••••"),
            ("url?token=abc&x=1", "url?token=••••&x=1"),
            (
                "client_secret = 'a b c' tail",
                "client_secret = '••••' tail",
            ),
            (
                r#"{"api_key": "k-123", "n": 1}"#,
                r#"{"api_key": "••••", "n": 1}"#,
            ),
            ("API-KEY=zz", "API-KEY=••••"),
            ("Authorization: Bearer abc.def", "Authorization: ••••"),
            ("two password=a passwd=b", "two password=•••• passwd=••••"),
        ] {
            assert_eq!(mask_line(line), want, "{line}");
        }
    }

    #[test]
    fn leaves_ordinary_lines_alone() {
        for line in [
            "[    0.000000] Booting Linux on physical CPU 0x0",
            "tokens: 5 tokenizer=x",
            "password_hash is set",
            "qemu-system-aarch64: -device foo: Property not found",
            "",
        ] {
            assert!(matches!(mask_line(line), Cow::Borrowed(_)), "{line}");
        }
    }

    #[test]
    fn masks_cephx_keys() {
        let key = format!("AQ{}==", "B".repeat(38));
        assert_eq!(mask_line(&format!("key = {key} end")), "key = •••• end");
        // 길이가 다르면 키가 아니다.
        let short = format!("AQ{}==", "B".repeat(30));
        assert_eq!(mask_line(&short), short);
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
    fn rate_limit_allows_five_reads_a_second() {
        let user = Uuid::now_v7();
        let t0 = Instant::now();
        for _ in 0..READS_PER_SECOND {
            assert!(allow_read(user, t0));
        }
        assert!(!allow_read(user, t0));
        assert!(allow_read(user, t0 + Duration::from_secs(1)));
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
