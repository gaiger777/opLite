//! 제안과 승인(계획 84 §6): 모델이 할 수 있는 바꾸기는 `propose_change`뿐이고, 그것은 **아무것도 바꾸지 않는다**.
//!
//! - 만들기([`propose`]): ① 승인 때 부를 (메서드, 경로)의 경로표 규칙을 그 사용자로 **먼저** 본다(계획 71 교훈 — 권한이
//!   없으면 다른 검사·미리 보기 전에 REST와 같은 말로 거절하고, 숨은 객체의 이름을 되풀이하지 않는다). ② 금지 종류를
//!   거른다(매니페스트 종류 허용 목록 — 삭제·가지치기·사용자·권한·비밀·SDN·`AiAssistant`는 길이 없다). ③ 서버가 그
//!   사용자로 미리 보기(dry run)를 돌린다. ④ 제안을 대화에 둔다 — 카드는 모델의 글이 아니라 이 미리 보기를 보인다.
//! - 제안의 본체는 **승인 때 부를 요청**([`AiProposalRequest`])이다. 미리 보기는 그 요청의 함수([`preview`])라, 승인
//!   직전에 승인한 사람의 주체로 다시 돌려 지문([`preview_hash`])을 견준다 — 다르면 409 `proposal_stale`과 새 미리 보기.
//! - 승인([`approve`])은 대화의 주인만 하고, 저장된 요청을 **승인 요청을 보낸 그 주체**(지금 세션·토큰, 지금 권한)로 보통
//!   API 라우터에 보낸다 — 경로표·처리기·할당량·잠금이 REST와 한 길이다. 변경 출처는 `assistant`([`ApprovalTag`] — 요청
//!   확장이라 바깥 손님은 댈 수 없다), 변경 이유는 [`reason`].
//! - 만료 15분([`PROPOSAL_TTL`] — 읽을 때 판정), 대화당 대기 5개([`MAX_PENDING`]).

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use orbivisor_peer::{AiAnswer, AiOp, AiProposalAct};
use orbivisor_types::ai::{AiProposalKind, AiProposalRequest, AiProposalState, AiProposalView};
use orbivisor_types::manifest::ManifestKind;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::ResourceSpec;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use uuid::Uuid;

use super::evidence::encode;
use super::redact::truncate_chars;
use super::tools::dispatch::{AiCallTag, Api, Failure, Reply};
use super::tools::{ProposalKindInput, ProposeChangeInput, VmActionInput};
use crate::auth::{Action, Principal};
use crate::authz_routes;
use crate::error::ApiError;
use crate::limit::ClientIp;
use crate::state::AppState;

/// 제안이 사는 시간(§6.2)
pub const PROPOSAL_TTL: Duration = Duration::from_secs(15 * 60);
/// 대화 하나의 대기 중 제안 수
pub const MAX_PENDING: usize = 5;
/// `apply` 제안의 매니페스트 문서 수와 글 크기
pub const MAX_DOCUMENTS: usize = 20;
pub const MAX_MANIFEST_BYTES: usize = 64 << 10;
/// 승인이 제안을 잡고 있을 수 있는 시간(승인하던 노드가 죽으면 이 뒤에 다시 승인할 수 있다)
pub const CLAIM_TTL: Duration = Duration::from_secs(120);
/// 적용 응답에서 읽는 최대 바이트
const MAX_RESULT_BYTES: usize = 4 << 20;
/// 제안 결과에 적는 오류 문구의 최대 글자 수
const MAX_MESSAGE_CHARS: usize = 300;

/// `apply`·`history_restore` 제안이 다룰 수 있는 매니페스트 종류(§6.1). 사용자·그룹·역할·grant·realm, 비밀을 담는 종류
/// (백업 저장소·원격·알림 대상·인증서·ACME), 설정, SDN(네트워크·라우터·유동 IP·보안 그룹·로드 밸런서), 스토리지 풀·
/// 볼륨·노드 하드웨어는 없다. `AiAssistant`는 매니페스트 종류가 아예 아니다.
pub const ALLOWED_KINDS: [ManifestKind; 7] = [
    ManifestKind::Vm,
    ManifestKind::HaGroup,
    ManifestKind::PlacementRule,
    ManifestKind::AlertRule,
    ManifestKind::HaCheck,
    ManifestKind::BackupJob,
    ManifestKind::Folder,
];

/// 승인한 제안을 적용하는 요청의 표시(요청 확장 — 네트워크에서는 넣을 수 없다). 감사 미들웨어가 이 표시를 보고 변경
/// 출처를 `assistant`로 두고 감사 줄에 제안 id를 적는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApprovalTag {
    pub proposal: String,
}

/// 적용하는 요청의 변경 이유(`orbivisor-change-reason` — 설정 이력에 남는다)
pub fn reason(id: &str) -> String {
    format!("AI proposal {id} approved")
}

/// 대화 파일에 두는 제안(`proposal` 줄 — 같은 id의 마지막 줄이 지금 값이다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredProposal {
    pub view: AiProposalView,
    /// 미리 보기의 지문([`preview_hash`])
    pub preview_hash: String,
    /// 미리 보기를 돌린 때의 클러스터 리비전
    pub basis_revision: u64,
    /// 결과를 모델에게 알렸다(다음 차례의 맥락 한 줄)
    #[serde(default)]
    pub reported: bool,
}

impl StoredProposal {
    /// 아직 승인·거절할 수 있나(대기 중이거나 미리 보기가 바뀌어 다시 보는 중)
    pub fn open(&self) -> bool {
        matches!(
            self.view.state,
            AiProposalState::Pending | AiProposalState::Stale
        )
    }

    /// 만료를 판정한다(읽을 때 — §6.4). 지금 만료로 바뀌었으면 참.
    pub fn expire(&mut self, now: u64) -> bool {
        let expired = self.open() && now >= self.view.expires;
        if expired {
            self.view.state = AiProposalState::Expired;
        }
        expired
    }

    /// 다음 차례의 맥락에 넣을 한 줄(끝난 제안만)
    pub fn note(&self) -> Option<String> {
        let id = &self.view.id;
        Some(match self.view.state {
            AiProposalState::Pending | AiProposalState::Stale => return None,
            AiProposalState::Applied => {
                format!("proposal {id}: approved by the user and applied")
            }
            AiProposalState::Failed => format!(
                "proposal {id}: approved by the user, but applying it failed ({})",
                self.view
                    .result
                    .as_ref()
                    .and_then(|r| r["message"].as_str())
                    .unwrap_or("no reason given")
            ),
            AiProposalState::Rejected => format!("proposal {id}: rejected by the user"),
            AiProposalState::Expired => format!("proposal {id}: expired without a decision"),
        })
    }
}

/// 새 제안(대화가 id·시각을 붙여 [`StoredProposal`]로 둔다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub kind: AiProposalKind,
    pub request: AiProposalRequest,
    pub target: String,
    pub action: Option<String>,
    pub preview: Value,
    pub blocked: bool,
    pub preview_hash: String,
    pub basis_revision: u64,
}

/// 제안을 둘 곳(대화)
pub trait ProposalSink: Send + Sync {
    /// 대기 중 제안이 [`MAX_PENDING`]보다 적은가
    fn room(&self) -> bool;

    /// 제안을 두고(화면에 `proposal` 이벤트) 그 보기를 돌려준다. 그사이 자리가 찼으면 오류 글.
    fn add(&self, turn: u32, draft: Draft) -> Result<AiProposalView, String>;
}

/// 제안 id: `p-<대화 id 32자>-<번호>`. 대화 id가 들어 있어 어느 노드에 온 요청이든 집 노드를 찾는다.
pub fn proposal_id(conversation: Uuid, n: u32) -> String {
    format!("p-{}-{n}", conversation.simple())
}

/// 제안 id의 대화. 꼴이 틀리면 None.
pub fn conversation_of(id: &str) -> Option<Uuid> {
    let (conversation, n) = id.strip_prefix("p-")?.split_once('-')?;
    let ok = conversation.len() == 32
        && conversation
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && !n.is_empty()
        && n.len() <= 9
        && n.bytes().all(|b| b.is_ascii_digit());
    if !ok {
        return None;
    }
    Uuid::parse_str(conversation).ok()
}

pub fn kind_str(kind: AiProposalKind) -> &'static str {
    match kind {
        AiProposalKind::Apply => "apply",
        AiProposalKind::HistoryRestore => "history_restore",
        AiProposalKind::VmAction => "vm_action",
        AiProposalKind::NodeDrain => "node_drain",
    }
}

/// 미리 보기의 지문: 승인 직전에 다시 돌린 미리 보기와 견준다. 그때마다 달라지는 칸(계획 id·리비전·용량 수치·지금 울릴
/// 대상)은 빼고, 사람이 승인한 **차이**만 넣는다 — 단계와 요약(`apply`·`history_restore`), 비우기 단계(`node_drain`),
/// 검사 결과 전체(`vm_action`), 막힌 까닭.
pub fn preview_hash(kind: AiProposalKind, preview: &Value) -> String {
    let material = if preview.get("error").is_some() {
        json!({ "error": preview["error"] })
    } else {
        match kind {
            AiProposalKind::Apply | AiProposalKind::HistoryRestore => {
                json!({ "steps": preview["steps"], "summary": preview["summary"] })
            }
            AiProposalKind::NodeDrain => json!({ "steps": preview["steps"] }),
            AiProposalKind::VmAction => preview.clone(),
        }
    };
    Sha256::digest(material.to_string().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 모델에게 돌려주는 요지: 제안 id와 수뿐이다(카드는 사용자에게 서버 미리 보기로 뜬다).
pub fn tool_result(view: &AiProposalView) -> Value {
    let mut summary = match view.kind {
        AiProposalKind::Apply | AiProposalKind::HistoryRestore => view.preview["summary"].clone(),
        AiProposalKind::VmAction => json!({
            "warnings": view.preview["warnings"].as_array().map_or(0, Vec::len),
        }),
        AiProposalKind::NodeDrain => {
            let step = &view.preview["steps"][0]["drain"];
            json!({
                "vms_moved": step["moved"].as_array().map_or(0, Vec::len),
                "vms_left": step["blocked"].as_array().map_or(0, Vec::len),
            })
        }
    };
    if let Some(error) = view.preview.get("error") {
        summary = json!({ "blocked_by": error["code"], "reason": error["message"] });
    }
    json!({
        "proposal": view.id,
        "state": "pending",
        "blocked": view.blocked,
        "summary": summary,
        "note": if view.blocked {
            "The server preview is blocked, so the user cannot approve this proposal as it is. Nothing was changed."
        } else {
            "The user now sees the server's preview as a plan card. Nothing was changed; it is applied only if the user approves it."
        },
    })
}

fn failure_of(e: &ApiError) -> Failure {
    Failure::of(&Reply {
        status: e.status,
        body: json!({ "code": e.code, "message": e.message }),
    })
}

fn missing(field: &str, kind: &str) -> Failure {
    Failure::input(format!("{kind} needs {field}"))
}

/// 승인 때 부를 길의 경로표 템플릿과 그 첫 인자(권한 확인의 대상)
struct Route {
    template: &'static str,
    key: String,
}

const APPLY: &str = "/apply";
const RESTORE: &str = "/history/{kind}/{key}/restore";
const VM_ACTION: &str = "/vms/{key}/actions/{action}";
const VM_MIGRATE: &str = "/vms/{key}/migrate";
const NODE_DRAIN: &str = "/nodes/{key}/drain";

/// 입력의 모양만 보고 승인 때 부를 길을 정한다(권한 확인 전에 하는 유일한 검사 — 길을 모르면 권한을 볼 수 없다).
fn route_of(input: &ProposeChangeInput) -> Result<Route, Failure> {
    let need = |value: &Option<String>, field: &str, kind: &str| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .ok_or_else(|| missing(field, kind))
    };
    Ok(match input.kind {
        ProposalKindInput::Apply => {
            need(&input.manifest, "manifest", "apply")?;
            Route {
                template: APPLY,
                key: String::new(),
            }
        }
        ProposalKindInput::HistoryRestore => {
            need(&input.name, "name", "history_restore")?;
            if input.revision.is_none() {
                return Err(missing("revision", "history_restore"));
            }
            Route {
                template: RESTORE,
                key: need(&input.object_kind, "object_kind", "history_restore")?,
            }
        }
        ProposalKindInput::VmAction => {
            let key = need(&input.vm, "vm", "vm_action")?;
            let action = input.action.ok_or_else(|| missing("action", "vm_action"))?;
            if input.target_node.is_some() && action != VmActionInput::Migrate {
                return Err(Failure::input("target_node applies only to migrate"));
            }
            Route {
                template: if action == VmActionInput::Migrate {
                    VM_MIGRATE
                } else {
                    VM_ACTION
                },
                key,
            }
        }
        ProposalKindInput::NodeDrain => Route {
            template: NODE_DRAIN,
            key: need(&input.node, "node", "node_drain")?,
        },
    })
}

/// 권한 먼저(§6.2 1): 승인 때 부를 (POST, 경로)의 경로표 규칙을 이 주체로 본다. 처리기가 권한을 보는 길(`/apply`·되돌리기 —
/// 단계마다)은 미리 보기가 같은 처리기를 지나며 보고, 노드 비우기는 처리기와 같은 루트 권한을 여기서 본다.
fn check_route(state: &AppState, principal: &Principal, route: &Route) -> Result<(), ApiError> {
    let rule = authz_routes::rule(&Method::POST, route.template)
        .ok_or_else(|| ApiError::internal("proposal route without an authorization rule"))?;
    let key = (!route.key.is_empty()).then_some(route.key.as_str());
    authz_routes::check(state, principal, rule, key)?;
    if route.template == NODE_DRAIN {
        state.authorize(principal, Action::Write, NodeSpec::KIND)?;
    }
    Ok(())
}

fn allowed_kind(kind: ManifestKind) -> Result<(), Failure> {
    if ALLOWED_KINDS.contains(&kind) {
        return Ok(());
    }
    Err(Failure::input(format!(
        "{} objects cannot be changed through a proposal (allowed: {}); tell the user to make this change themselves",
        kind.as_str(),
        ALLOWED_KINDS.map(ManifestKind::as_str).join(", ")
    )))
}

/// `apply`의 매니페스트 글을 문서들로: JSON 문서 하나(객체)나 문서 배열. 크기·수·종류 허용 목록을 본다. 가지치기·적용
/// 묶음·관리자 넘겨받기는 요청에 넣을 길이 없다(몸은 `documents`뿐이다).
fn documents(text: &str) -> Result<Vec<Value>, Failure> {
    if text.len() > MAX_MANIFEST_BYTES {
        return Err(Failure::input(format!(
            "the manifest is larger than {} KiB",
            MAX_MANIFEST_BYTES >> 10
        )));
    }
    let docs = match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(docs)) => docs,
        Ok(doc @ Value::Object(_)) => vec![doc],
        Ok(_) => {
            return Err(Failure::input(
                "the manifest must be a JSON document or an array of them",
            ));
        }
        Err(e) => return Err(Failure::input(format!("the manifest is not JSON: {e}"))),
    };
    if docs.is_empty() || docs.len() > MAX_DOCUMENTS {
        return Err(Failure::input(format!(
            "a proposal takes 1 to {MAX_DOCUMENTS} manifest documents"
        )));
    }
    for (i, doc) in docs.iter().enumerate() {
        let kind = serde_json::from_value::<ManifestKind>(doc["kind"].clone())
            .map_err(|_| Failure::input(format!("documents[{i}]: unknown manifest kind")))?;
        allowed_kind(kind)?;
    }
    Ok(docs)
}

/// 미리 보기 응답: 성공이면 몸, 409(검사 실패 — 막힘)면 `{"error": …}`를 카드에 보일 미리 보기로, 그 밖은 도구 실패.
fn previewed(reply: Reply) -> Result<Previewed, Failure> {
    if reply.ok() {
        return Ok(Previewed {
            preview: reply.body,
            blocked: false,
        });
    }
    let code = reply.body["code"].as_str().unwrap_or("error");
    if reply.status == StatusCode::CONFLICT && code != "cluster_upgrading" {
        let message = reply.body["message"].as_str().unwrap_or_default();
        return Ok(Previewed {
            preview: json!({ "error": {
                "code": code,
                "message": truncate_chars(message, MAX_MESSAGE_CHARS),
            } }),
            blocked: true,
        });
    }
    Err(Failure::of(&reply))
}

/// 서버가 돌린 미리 보기
#[derive(Debug, Clone, PartialEq)]
pub struct Previewed {
    pub preview: Value,
    /// 승인할 수 없다(막힌 단계가 있거나 검사 실패)
    pub blocked: bool,
}

fn decode(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = segment.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// 저장된 요청의 경로를 `template`의 인자들로 푼다(고정 조각이 다르면 None).
fn params(template: &str, path: &str) -> Option<Vec<String>> {
    let want: Vec<&str> = template.split('/').collect();
    let got: Vec<&str> = path.split('/').collect();
    if want.len() != got.len() {
        return None;
    }
    let mut out = Vec::new();
    for (w, g) in want.iter().zip(&got) {
        if w.starts_with('{') {
            out.push(decode(g)?);
        } else if w != g {
            return None;
        }
    }
    Some(out)
}

/// 제안의 미리 보기를 `api`의 주체로 돌린다(§6.1 표). 저장된 요청의 함수다 — 만들 때와 승인 직전에 같은 것을 돌린다.
/// 부르는 길은 모두 허용 표의 미리 보기(`dry_run=true` 고정)다.
pub async fn preview(
    api: &Api<'_>,
    kind: AiProposalKind,
    request: &AiProposalRequest,
) -> Result<Previewed, Failure> {
    let gone = || Failure::input("the stored request of this proposal cannot be previewed");
    let body = request.body.clone();
    match kind {
        AiProposalKind::Apply => {
            let body = body.ok_or_else(gone)?;
            let mut done = previewed(api.post(APPLY, &[], body.clone()).await)?;
            done.blocked |= done.preview["summary"]["blocked"].as_u64().unwrap_or(0) > 0;
            let extra = firing_now(api, &body).await;
            if !extra.is_empty() && done.preview.is_object() {
                done.preview["extra"] = Value::Array(extra);
            }
            Ok(done)
        }
        AiProposalKind::HistoryRestore => {
            let p = params(RESTORE, &request.path).ok_or_else(gone)?;
            let reply = api
                .post(RESTORE, &[&p[0], &p[1]], body.ok_or_else(gone)?)
                .await;
            let mut done = previewed(reply)?;
            done.blocked |= done.preview["summary"]["blocked"].as_u64().unwrap_or(0) > 0;
            Ok(done)
        }
        AiProposalKind::VmAction => {
            if let Some(p) = params(VM_MIGRATE, &request.path) {
                return previewed(
                    api.post_query(VM_MIGRATE, &[&p[0]], &[], Some(body.ok_or_else(gone)?))
                        .await,
                );
            }
            let p = params(VM_ACTION, &request.path).ok_or_else(gone)?;
            let query: Vec<(&str, String)> = match request.query.as_deref() {
                None => Vec::new(),
                Some("mode=force") => vec![("mode", "force".into())],
                Some(_) => return Err(gone()),
            };
            previewed(
                api.post_query(VM_ACTION, &[&p[0], &p[1]], &query, None)
                    .await,
            )
        }
        AiProposalKind::NodeDrain => {
            let p = params(NODE_DRAIN, &request.path).ok_or_else(gone)?;
            let node = api.get("/nodes/{key}", &[&p[0]], &[]).await;
            if !node.ok() {
                return Err(Failure::of(&node));
            }
            let name = node.body["name"].as_str().ok_or_else(gone)?;
            // 부하 없이(할당만) — 결정적이라 승인 직전의 지문 견주기가 흔들리지 않는다.
            let simulate = json!({
                "steps": [{ "drain": { "node": name } }], "use_load": false, "readiness": true,
            });
            previewed(api.post("/simulate", &[], simulate).await)
        }
    }
}

/// 매니페스트에 경보 규칙·HA 검사가 있으면 "지금 울릴 대상"을 함께 보인다(§6.1 — 문서 셋까지, 실패는 그 자리에 까닭).
/// 지문에는 넣지 않는다(지금 값이라 볼 때마다 다르다).
async fn firing_now(api: &Api<'_>, body: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let docs = body["documents"].as_array().map_or(&[][..], Vec::as_slice);
    for doc in docs {
        let (template, request) = match doc["kind"].as_str() {
            Some("AlertRule") => ("/alert-rules/-preview", json!({ "spec": doc["spec"] })),
            Some("HaCheck") => (
                "/ha-checks/-preview",
                json!({ "spec": doc["spec"], "name": doc["metadata"]["name"] }),
            ),
            _ => continue,
        };
        if out.len() == 3 {
            break;
        }
        let reply = api.post(template, &[], request).await;
        let mut entry = json!({ "kind": doc["kind"], "name": doc["metadata"]["name"] });
        if reply.ok() {
            entry["firing"] = reply.body;
        } else {
            entry["error"] = json!(Failure::of(&reply).message);
        }
        out.push(entry);
    }
    out
}

/// `propose_change`를 돈다: 권한 먼저 → 자리 → 금지 종류·이름 풀기 → 미리 보기 → 대화에 둔다.
pub(crate) async fn propose(
    state: &AppState,
    api: &Api<'_>,
    turn: u32,
    sink: &dyn ProposalSink,
    input: ProposeChangeInput,
) -> Result<AiProposalView, Failure> {
    let route = route_of(&input)?;
    check_route(state, &api.principal, &route).map_err(|e| failure_of(&e))?;
    if !sink.room() {
        return Err(Failure::input(format!(
            "this conversation already has {MAX_PENDING} proposals waiting; the user must approve or reject one first"
        )));
    }
    let post = |path: String, query: Option<&str>, body: Option<Value>| AiProposalRequest {
        method: "POST".into(),
        path,
        query: query.map(str::to_string),
        body,
    };
    let (kind, mut request, target, action) = match input.kind {
        ProposalKindInput::Apply => {
            let docs = documents(input.manifest.as_deref().unwrap_or_default())?;
            let body = json!({ "documents": docs });
            (
                AiProposalKind::Apply,
                post(APPLY.into(), None, Some(body)),
                String::new(),
                None,
            )
        }
        ProposalKindInput::HistoryRestore => {
            let kind = crate::declarative::export::parse_kind(&route.key)
                .map_err(|e| Failure::input(e.message))?;
            allowed_kind(kind)?;
            let name = input.name.as_deref().unwrap_or_default().trim();
            let path = format!("/history/{}/{}/restore", kind.as_str(), encode(name));
            let body = json!({ "revision": input.revision });
            (
                AiProposalKind::HistoryRestore,
                post(path, None, Some(body)),
                String::new(),
                None,
            )
        }
        ProposalKindInput::VmAction => {
            let vm = api.get("/vms/{key}", &[&route.key], &[]).await;
            if !vm.ok() {
                return Err(Failure::of(&vm));
            }
            let (Some(id), Some(name)) = (vm.body["id"].as_str(), vm.body["name"].as_str()) else {
                return Err(Failure::input("the VM cannot be read"));
            };
            let (word, request) = match input.action {
                Some(VmActionInput::Start) => (
                    "start",
                    post(format!("/vms/{id}/actions/start"), None, None),
                ),
                Some(VmActionInput::Shutdown) => (
                    "shutdown",
                    post(format!("/vms/{id}/actions/stop"), None, None),
                ),
                Some(VmActionInput::Stop) => (
                    "stop",
                    post(format!("/vms/{id}/actions/stop"), Some("mode=force"), None),
                ),
                Some(VmActionInput::Reboot) => (
                    "reboot",
                    post(format!("/vms/{id}/actions/reboot"), None, None),
                ),
                Some(VmActionInput::Migrate) => {
                    let body = match input.target_node.as_deref().map(str::trim) {
                        Some(node) if !node.is_empty() => json!({ "node": node }),
                        _ => json!({}),
                    };
                    (
                        "migrate",
                        post(format!("/vms/{id}/migrate"), None, Some(body)),
                    )
                }
                None => return Err(missing("action", "vm_action")),
            };
            (
                AiProposalKind::VmAction,
                request,
                name.to_string(),
                Some(word.to_string()),
            )
        }
        ProposalKindInput::NodeDrain => {
            let node = api.get("/nodes/{key}", &[&route.key], &[]).await;
            if !node.ok() {
                return Err(Failure::of(&node));
            }
            let (Some(id), Some(name)) = (node.body["id"].as_str(), node.body["name"].as_str())
            else {
                return Err(Failure::input("the node cannot be read"));
            };
            (
                AiProposalKind::NodeDrain,
                post(format!("/nodes/{id}/drain"), None, None),
                name.to_string(),
                None,
            )
        }
    };
    let basis_revision = state.cluster.revision();
    let done = preview(api, kind, &request).await?;
    let mut target = target;
    if kind == AiProposalKind::HistoryRestore {
        // 대상 이름은 서버의 계획에서 읽는다(모델이 준 글이 아니라).
        let step = &done.preview["steps"][0];
        if let (Some(kind), Some(name)) = (step["kind"].as_str(), step["name"].as_str()) {
            target = format!("{kind} {name}");
        }
    }
    if action.as_deref() == Some("migrate") {
        // 대상 노드는 미리 보기가 정한 것으로 고정한다(준 이름이든 고른 것이든 id로) — 승인은 그 노드로만 옮긴다.
        match done.preview["target_id"].as_str() {
            Some(node) => request.body = Some(json!({ "node": node })),
            None if request.body == Some(json!({})) => {
                let why = done.preview["error"]["message"]
                    .as_str()
                    .unwrap_or("no target node could be chosen");
                return Err(Failure::input(format!("the VM cannot be migrated: {why}")));
            }
            None => {}
        }
    }
    let draft = Draft {
        preview_hash: preview_hash(kind, &done.preview),
        kind,
        request,
        target,
        action,
        preview: done.preview,
        blocked: done.blocked,
        basis_revision,
    };
    sink.add(turn, draft).map_err(Failure::input)
}

// ---- 승인·거절·읽기(REST 처리기가 부른다) ----

fn not_found() -> ApiError {
    ApiError::not_found("proposal not found")
}

/// 제안 하나에 할 일을 그 대화의 집 노드에서 한다. 남의 제안·없는 제안·틀린 id는 모두 같은 404다.
pub(crate) async fn call(
    state: &Arc<AppState>,
    id: &str,
    user: Uuid,
    act: AiProposalAct,
) -> Result<AiAnswer, ApiError> {
    let conversation = conversation_of(id).ok_or_else(not_found)?;
    let op = AiOp::Proposal {
        id: id.to_string(),
        user,
        act,
    };
    state
        .ai
        .conversation_call(state, conversation, op)
        .await
        .map_err(|e| {
            if e.status == StatusCode::NOT_FOUND && e.code == "not_found" {
                not_found()
            } else {
                e
            }
        })
}

fn view_of(answer: AiAnswer) -> Result<AiProposalView, ApiError> {
    match answer {
        AiAnswer::Proposal(view) => Ok(*view),
        _ => Err(ApiError::internal(
            "unexpected answer from the assistant's node",
        )),
    }
}

pub(crate) async fn get(
    state: &Arc<AppState>,
    id: &str,
    user: Uuid,
) -> Result<AiProposalView, ApiError> {
    view_of(call(state, id, user, AiProposalAct::Get).await?)
}

pub(crate) async fn reject(
    state: &Arc<AppState>,
    id: &str,
    user: Uuid,
) -> Result<AiProposalView, ApiError> {
    view_of(call(state, id, user, AiProposalAct::Reject).await?)
}

/// 승인(§6.4): 집 노드에서 제안을 잡고 → 지금 권한을 다시 보고 → 승인한 사람의 주체로 미리 보기를 다시 돌려 지문을
/// 견주고(다르면 409 `proposal_stale` + 새 미리 보기) → 막힌 제안이면 400 → 저장된 요청을 그 주체로 보통 API 라우터에
/// 보낸다. 결과는 제안에 적히고 `proposal_update`로 흐른다. 이 노드가 집이 아니어도 된다.
pub(crate) async fn approve(
    state: &Arc<AppState>,
    principal: &Principal,
    ip: IpAddr,
    id: &str,
) -> Result<AiProposalView, ApiError> {
    let user = principal.user;
    let (view, stored_hash) = match call(state, id, user, AiProposalAct::Claim).await? {
        AiAnswer::ProposalClaim {
            proposal,
            preview_hash,
        } => (*proposal, preview_hash),
        _ => {
            return Err(ApiError::internal(
                "unexpected answer from the assistant's node",
            ));
        }
    };
    // 여기서부터는 잡은 것을 꼭 놓거나(`release`) 결과를 적는다(`stale`·`finish`).
    let release = |e: ApiError| async move {
        if let Err(release) = call(state, id, user, AiProposalAct::Release).await {
            tracing::warn!(proposal = id, error = %release.message, "cannot release a claimed proposal");
        }
        e
    };
    let Some(template) = [APPLY, RESTORE, VM_ACTION, VM_MIGRATE, NODE_DRAIN]
        .into_iter()
        .find(|t| params(t, &view.request.path).is_some())
    else {
        return Err(release(ApiError::internal("proposal with an unknown route")).await);
    };
    let key = params(template, &view.request.path)
        .and_then(|p| p.into_iter().next())
        .unwrap_or_default();
    let route = Route { template, key };
    // 제안한 뒤 권한을 잃었으면 여기서 REST와 같은 거절이다.
    if let Err(e) = check_route(state, principal, &route) {
        return Err(release(e).await);
    }
    let Some(router) = state.ai.router() else {
        return Err(release(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "node_unreachable",
            "the assistant is not ready on this node",
        ))
        .await);
    };
    let tag = AiCallTag::new(view.conversation, 0, "approve");
    let api = Api::new(&router, principal.clone(), ip, tag);
    let again = match preview(&api, view.kind, &view.request).await {
        Ok(again) => again,
        Err(failure) => {
            use orbivisor_types::ai::AiToolStatus;
            let e = match failure.status {
                AiToolStatus::Forbidden => ApiError::forbidden(),
                AiToolStatus::NotFound => ApiError::not_found(
                    "the object this proposal changes was not found, or you may not see it",
                ),
                _ => ApiError::conflict("proposal_preview_failed", failure.message),
            };
            return Err(release(e).await);
        }
    };
    let hash = preview_hash(view.kind, &again.preview);
    if hash != stored_hash {
        let act = AiProposalAct::Stale {
            preview: again.preview,
            blocked: again.blocked,
            preview_hash: hash,
        };
        let fresh = view_of(call(state, id, user, act).await?)?;
        let mut e = ApiError::conflict(
            "proposal_stale",
            "the cluster changed since this proposal was made; review the new preview and approve again",
        );
        e.details = Some(serde_json::to_value(&fresh).map_err(ApiError::internal)?);
        return Err(e);
    }
    if again.blocked {
        return Err(release(
            ApiError::bad_request(
                "this proposal is blocked (see its preview) and cannot be approved",
            )
            .with_code("proposal_blocked"),
        )
        .await);
    }

    // 저장된 요청을 승인한 사람의 주체로 보통 API에 보낸다. 허용 표(미리 보기)의 길이 아니다 — 사람의 승인만 여기에 온다.
    let mut uri = format!("/api/v1{}", view.request.path);
    if let Some(query) = &view.request.query {
        uri.push('?');
        uri.push_str(query);
    }
    let request = Request::builder()
        .method(Method::POST)
        .uri(&uri)
        .header(crate::audit::CLIENT_HEADER, "assistant")
        .header(crate::audit::REASON_HEADER, reason(id))
        .header(header::CONTENT_TYPE, "application/json")
        .extension(principal.clone())
        .extension(ApprovalTag {
            proposal: id.to_string(),
        })
        .extension(ClientIp(ip))
        .body(match &view.request.body {
            Some(body) => Body::from(body.to_string()),
            None => Body::empty(),
        });
    let request = match request {
        Ok(request) => request,
        Err(e) => return Err(release(ApiError::internal(e)).await),
    };
    // 라우터의 오류는 `Infallible`이다.
    let Ok(response) = router.oneshot(request).await;
    let status = response.status();
    let body: Value = match axum::body::to_bytes(response.into_body(), MAX_RESULT_BYTES).await {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        Err(_) => Value::Null,
    };
    let applied = status.is_success();
    let mut result = json!({ "status": status.as_u16() });
    if applied {
        // Task를 돌려주는 끝점(전원·이동·비우기)은 몸이 Task이고, 적용·되돌리기는 `task` 칸이다.
        let task = body["task"]["id"].as_str().or_else(|| {
            body["spec"]["op"]
                .is_object()
                .then(|| body["id"].as_str())
                .flatten()
        });
        if let Some(task) = task {
            result["task"] = json!(task);
        }
    } else {
        result["code"] = json!(body["code"].as_str().unwrap_or("error"));
        result["message"] = json!(truncate_chars(
            body["message"].as_str().unwrap_or_default(),
            MAX_MESSAGE_CHARS
        ));
    }
    let act = AiProposalAct::Finish {
        applied,
        result: result.clone(),
    };
    match call(state, id, user, act).await.and_then(view_of) {
        Ok(view) => Ok(view),
        Err(e) => {
            // 적용은 이미 됐다(또는 거절됐다) — 집 노드에 적지 못했어도 결과를 돌려준다.
            tracing::error!(proposal = id, error = %e.message, "cannot record the result of an approved proposal");
            Ok(AiProposalView {
                state: if applied {
                    AiProposalState::Applied
                } else {
                    AiProposalState::Failed
                },
                result: Some(result),
                ..view
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(v: Value) -> ProposeChangeInput {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn ids_carry_their_conversation() {
        let conversation = Uuid::now_v7();
        let id = proposal_id(conversation, 3);
        assert_eq!(conversation_of(&id), Some(conversation));
        for bad in [
            "",
            "p-1",
            "p--1",
            "x-00000000000000000000000000000000-1",
            "p-00000000000000000000000000000000-",
            "p-00000000000000000000000000000000-x",
            "p-0000000000000000000000000000000G-1",
            "p-00000000-0000-0000-0000-000000000000-1",
            "p-00000000000000000000000000000000-1/../x",
        ] {
            assert_eq!(conversation_of(bad), None, "{bad}");
        }
    }

    /// 매니페스트 종류 허용 목록: 사용자·권한·비밀·SDN·설정·스토리지는 제안할 수 없고, 모르는 종류(삭제 시늉 포함)도 없다.
    #[test]
    fn only_listed_manifest_kinds_can_be_proposed() {
        for kind in ManifestKind::ALL {
            let doc = json!({ "apiVersion": "v1", "kind": kind.as_str(),
                "metadata": { "name": "x" }, "spec": {} })
            .to_string();
            assert_eq!(
                documents(&doc).is_ok(),
                ALLOWED_KINDS.contains(&kind),
                "{}",
                kind.as_str()
            );
        }
        for forbidden in [
            "Grant",
            "AccessRole",
            "Group",
            "Realm",
            "Settings",
            "BackupStore",
            "Remote",
            "NotificationTarget",
            "Certificate",
            "AcmeAccount",
            "AcmeDns",
            "Network",
            "Router",
            "FloatingIp",
            "SecurityGroup",
            "LoadBalancer",
            "StoragePool",
            "Volume",
            "NodeHardware",
        ] {
            let doc = json!({ "kind": forbidden, "metadata": { "name": "x" } }).to_string();
            let e = documents(&doc).unwrap_err();
            assert!(
                e.message.contains("cannot be changed"),
                "{forbidden}: {e:?}"
            );
        }
        for unknown in ["AiAssistant", "User", "Secret", "Delete", "vm", ""] {
            let doc = json!([{ "kind": unknown, "metadata": { "name": "x" } }]).to_string();
            let e = documents(&doc).unwrap_err();
            assert!(e.message.contains("unknown manifest kind"), "{unknown}");
        }
        // 한 문서라도 금지 종류면 통째로 거절한다.
        let mixed = json!([
            { "kind": "Vm", "metadata": { "name": "a" } },
            { "kind": "Grant", "metadata": { "name": "b" } },
        ])
        .to_string();
        assert!(documents(&mixed).is_err());
        // 크기와 수
        let many = Value::Array(vec![json!({ "kind": "Folder" }); MAX_DOCUMENTS + 1]).to_string();
        assert!(documents(&many).is_err());
        assert!(documents("[]").is_err());
        assert!(documents("\"Vm\"").is_err());
        assert!(documents("kind: Vm").is_err());
        let big =
            json!({ "kind": "Vm", "spec": { "description": "x".repeat(MAX_MANIFEST_BYTES) } });
        assert!(documents(&big.to_string()).is_err());
    }

    /// 승인 때 부를 길은 입력의 모양만으로 정해지고, 다섯 가지뿐이며, 모두 경로표에 있다.
    #[test]
    fn inputs_map_to_the_five_routes() {
        let route = |v: Value| route_of(&input(v)).map(|r| (r.template, r.key));
        assert_eq!(
            route(json!({ "kind": "apply", "manifest": "{}" })).unwrap(),
            (APPLY, String::new())
        );
        assert_eq!(
            route(json!({ "kind": "history_restore", "object_kind": "vm", "name": "web", "revision": 3 }))
                .unwrap(),
            (RESTORE, "vm".to_string())
        );
        assert_eq!(
            route(json!({ "kind": "vm_action", "vm": "web", "action": "stop" })).unwrap(),
            (VM_ACTION, "web".to_string())
        );
        assert_eq!(
            route(json!({ "kind": "vm_action", "vm": "web", "action": "migrate", "target_node": "n2" }))
                .unwrap(),
            (VM_MIGRATE, "web".to_string())
        );
        assert_eq!(
            route(json!({ "kind": "node_drain", "node": "n1" })).unwrap(),
            (NODE_DRAIN, "n1".to_string())
        );
        for bad in [
            json!({ "kind": "apply" }),
            json!({ "kind": "apply", "manifest": " " }),
            json!({ "kind": "history_restore", "object_kind": "vm", "name": "web" }),
            json!({ "kind": "vm_action", "vm": "web" }),
            json!({ "kind": "vm_action", "action": "stop" }),
            json!({ "kind": "vm_action", "vm": "web", "action": "stop", "target_node": "n2" }),
            json!({ "kind": "node_drain" }),
        ] {
            assert!(route(bad.clone()).is_err(), "{bad}");
        }
        for template in [APPLY, RESTORE, VM_ACTION, VM_MIGRATE, NODE_DRAIN] {
            assert!(
                authz_routes::rule(&Method::POST, template).is_some(),
                "{template}"
            );
        }
        // 지우기·모르는 종류는 입력 타입에서 이미 없다.
        for bad in [
            json!({ "kind": "delete", "vm": "web" }),
            json!({ "kind": "vm_action", "vm": "web", "action": "delete" }),
            json!({ "kind": "apply", "manifest": "{}", "prune": true }),
        ] {
            assert!(serde_json::from_value::<ProposeChangeInput>(bad).is_err());
        }
    }

    #[test]
    fn stored_paths_parse_back_to_their_parameters() {
        assert_eq!(
            params(RESTORE, "/history/Vm/web%201%2Fx/restore"),
            Some(vec!["Vm".to_string(), "web 1/x".to_string()])
        );
        assert_eq!(
            params(VM_ACTION, "/vms/abc/actions/stop"),
            Some(vec!["abc".to_string(), "stop".to_string()])
        );
        assert_eq!(params(VM_ACTION, "/vms/abc/migrate"), None);
        assert_eq!(params(VM_MIGRATE, "/vms/abc/migrate/x"), None);
        assert_eq!(params(NODE_DRAIN, "/nodes/%zz/drain"), None);
        assert_eq!(params(APPLY, "/apply"), Some(Vec::new()));
    }

    /// 지문은 사람이 승인한 차이만 본다: 계획 id·리비전·지금 울릴 대상이 달라도 같고, 단계가 다르면 다르다.
    #[test]
    fn the_hash_follows_the_diff_only() {
        let plan = |id: &str, revision: u64, action: &str| {
            json!({ "plan": id, "base_revision": revision,
                "steps": [{ "n": 1, "kind": "Vm", "name": "web", "action": action }],
                "summary": { "update": 1 }, "extra": [{ "firing": revision }] })
        };
        let kind = AiProposalKind::Apply;
        assert_eq!(
            preview_hash(kind, &plan("a", 1, "update")),
            preview_hash(kind, &plan("b", 9, "update"))
        );
        assert_ne!(
            preview_hash(kind, &plan("a", 1, "update")),
            preview_hash(kind, &plan("a", 1, "blocked"))
        );
        let drain = |revision: u64, to: &str| {
            json!({ "revision": revision, "capacity_after": { "free": revision },
                "steps": [{ "drain": { "node": "n1", "moved": [{ "vm_name": "web", "to_name": to }] } }] })
        };
        let kind = AiProposalKind::NodeDrain;
        assert_eq!(
            preview_hash(kind, &drain(1, "n2")),
            preview_hash(kind, &drain(2, "n2"))
        );
        assert_ne!(
            preview_hash(kind, &drain(1, "n2")),
            preview_hash(kind, &drain(1, "n3"))
        );
        let kind = AiProposalKind::VmAction;
        assert_ne!(
            preview_hash(kind, &json!({ "power": "running" })),
            preview_hash(kind, &json!({ "power": "stopped" }))
        );
        assert_ne!(
            preview_hash(kind, &json!({ "error": { "code": "vm_busy" } })),
            preview_hash(kind, &json!({ "error": { "code": "vm_not_running" } }))
        );
    }

    #[test]
    fn proposals_expire_when_read_and_report_once_resolved() {
        let view = AiProposalView {
            id: "p-x-1".into(),
            conversation: Uuid::nil(),
            kind: AiProposalKind::VmAction,
            state: AiProposalState::Pending,
            request: AiProposalRequest {
                method: "POST".into(),
                path: "/vms/x/actions/stop".into(),
                query: None,
                body: None,
            },
            target: "web".into(),
            action: Some("shutdown".into()),
            preview: json!({}),
            blocked: false,
            created: 1000,
            expires: 2000,
            result: None,
        };
        let mut p = StoredProposal {
            view,
            preview_hash: String::new(),
            basis_revision: 1,
            reported: false,
        };
        assert!(p.note().is_none());
        assert!(!p.expire(1999) && p.open());
        assert!(p.expire(2000) && !p.open());
        assert!(!p.expire(3000));
        assert_eq!(
            p.note().unwrap(),
            "proposal p-x-1: expired without a decision"
        );
        p.view.state = AiProposalState::Failed;
        p.view.result = Some(json!({ "status": 409, "message": "VM is busy" }));
        assert!(p.note().unwrap().ends_with("failed (VM is busy)"));
        // 끝난 제안은 만료로 바뀌지 않는다.
        assert!(!p.expire(u64::MAX));
    }
}
